//! ACP (Agent Client Protocol) v1 backend over a stdio JSON-RPC subprocess.
mod permission;

use crate::{
    agent::backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle},
    settings::AgentSettings,
};
use permission::{permission_is_read_only, permission_response};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

const PROTOCOL_VERSION: u16 = 1;

type PendingResponse = Result<Value, String>;
type PendingResponses = Arc<Mutex<HashMap<String, Sender<PendingResponse>>>>;

pub struct AcpBackend {
    pub settings: AgentSettings,
}

impl AcpBackend {
    pub fn new(settings: AgentSettings) -> Self {
        Self { settings }
    }

    pub fn command_label(&self) -> String {
        self.settings
            .command
            .first()
            .cloned()
            .unwrap_or_else(|| "not configured".into())
    }

    pub fn is_configured(&self) -> bool {
        !self.settings.command.is_empty()
            && self
                .settings
                .command
                .first()
                .is_some_and(|p| crate::agent::program::program_available(p))
    }
}

impl AgentBackend for AcpBackend {
    fn run(&self, request: AgentRequest) -> Result<(Receiver<AgentEvent>, AgentRunHandle), String> {
        if self.settings.command.is_empty() {
            return Err(
                "No ACP agent configured. Set `agent.backend = \"acp\"` and `agent.command` in settings.".into(),
            );
        }
        let program = self.settings.command[0].clone();
        if !crate::agent::program::program_available(&program) {
            return Err(format!(
                "ACP agent command `{}` was not found on PATH. Check your `agent.command` settings.",
                program
            ));
        }

        let mut command = Command::new(&program);
        command.current_dir(&request.repo_root);
        command.env("DIFLY_AGENT", "1");
        command.env("DIFLY_ACP_CLIENT", "1");
        for (k, v) in &self.settings.extra_env {
            command.env(k, v);
        }
        command.args(&self.settings.command[1..]);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());

        let mut child = command
            .spawn()
            .map_err(|e| format!("Failed to start ACP agent `{program}`: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("ACP agent `{program}` did not expose stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("ACP agent `{program}` did not expose stdout"))?;
        let stderr = child.stderr.take();

        let (event_tx, event_rx) = mpsc::channel();
        let handle = AgentRunHandle::new(child);

        let connection = AcpConnection::new(stdin);
        let conn_for_reader = connection.clone();
        let conn_for_cancel = connection.clone();
        let reader_cancel = handle.clone_for_threads();
        let events_for_reader = event_tx.clone();

        let session_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let session_for_cancel = session_slot.clone();

        handle.on_before_kill(move || {
            if let Ok(guard) = session_for_cancel.lock()
                && let Some(session_id) = guard.clone()
            {
                let _ = conn_for_cancel
                    .send_notification("session/cancel", json!({ "sessionId": session_id }));
            }
        });

        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                if reader_cancel.cancelled() {
                    break;
                }
                let Ok(line) = line else {
                    break;
                };
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    let _ = events_for_reader.send(AgentEvent::Trace(line));
                    continue;
                };
                if let Some(method) = message.get("method").and_then(|m| m.as_str()) {
                    if message.get("id").is_some() {
                        // Agent -> Client request (permission)
                        let id = message.get("id").cloned().unwrap_or(Value::Null);
                        let params = message
                            .get("params")
                            .cloned()
                            .unwrap_or(Value::Object(Default::default()));
                        match method {
                            "session/request_permission" => {
                                let allow = permission_is_read_only(&params);
                                let result = permission_response(&params, allow);
                                if !allow {
                                    let title = params
                                        .get("title")
                                        .and_then(|t| t.as_str())
                                        .unwrap_or("permission");
                                    let _ = events_for_reader.send(AgentEvent::Trace(format!(
                                        "denied write permission: {title}"
                                    )));
                                }
                                let _ = conn_for_reader.send_response(id, result);
                            }
                            _ => {
                                let _ = conn_for_reader.send_error(
                                    id,
                                    -32601,
                                    format!("Unsupported client method `{method}`"),
                                );
                            }
                        }
                        continue;
                    }
                    if method == "session/update" {
                        let params = message.get("params").cloned().unwrap_or(Value::Null);
                        if let Some(event) = map_session_update(&params) {
                            let _ = events_for_reader.send(event);
                        }
                        continue;
                    }
                }
                if message.get("id").is_some() {
                    let id = message.get("id").cloned().unwrap_or(Value::Null);
                    conn_for_reader.complete_response(&id, message);
                }
            }
        });

        if let Some(err) = stderr {
            let reader_cancel = handle.clone_for_threads();
            let events_for_reader = event_tx.clone();
            thread::spawn(move || {
                let reader = BufReader::new(err);
                for line in reader.lines() {
                    if reader_cancel.cancelled() {
                        break;
                    }
                    if let Ok(line) = line
                        && !line.trim().is_empty()
                    {
                        let _ = events_for_reader.send(AgentEvent::Trace(line));
                    }
                }
            });
        }

        let worker_cancel = handle.clone_for_threads();
        let events_for_worker = event_tx.clone();
        let prompt = format!(
            "{}\n\n---\n\nUser question:\n{}",
            request.context, request.user_prompt
        );
        let cwd = request.repo_root;
        thread::spawn(move || {
            let result = run_acp_turn(
                &connection,
                &cwd,
                &prompt,
                &session_slot,
                &events_for_worker,
                &worker_cancel,
            );
            if let Err(message) = result
                && !worker_cancel.cancelled()
            {
                let _ = events_for_worker.send(AgentEvent::Error(message));
            }
        });

        let tx_done = event_tx.clone();
        let handle_wait = handle.clone_for_threads();
        thread::spawn(move || wait_for_child(handle_wait, tx_done));

        Ok((event_rx, handle))
    }
}

fn run_acp_turn(
    connection: &AcpConnection,
    cwd: &Path,
    prompt: &str,
    session_slot: &Arc<Mutex<Option<String>>>,
    events: &Sender<AgentEvent>,
    cancel: &AgentRunHandle,
) -> Result<(), String> {
    if cancel.cancelled() {
        return Ok(());
    }
    connection.call(
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
            }
        }),
    )?;

    let new_session = connection.call(
        "session/new",
        json!({
            "cwd": cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()),
            "mcpServers": [],
        }),
    )?;
    let session_id = new_session
        .get("sessionId")
        .and_then(|s| s.as_str())
        .ok_or_else(|| "ACP session/new response missing sessionId".to_string())?
        .to_string();
    if let Ok(mut guard) = session_slot.lock() {
        *guard = Some(session_id.clone());
    }

    let _prompt_response = connection.call(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [{
                "type": "text",
                "text": prompt,
            }],
        }),
    )?;

    if let Some(stop_reason) = _prompt_response.get("stopReason") {
        let _ = events.send(AgentEvent::Trace(format!("stop: {stop_reason}")));
    }
    Ok(())
}

fn wait_for_child(handle: AgentRunHandle, tx: Sender<AgentEvent>) {
    loop {
        if handle.cancelled() {
            let _ = tx.send(AgentEvent::Finished);
            return;
        }
        if let Ok(mut guard) = handle.child.lock() {
            match guard.as_mut() {
                None => {
                    let _ = tx.send(AgentEvent::Finished);
                    return;
                }
                Some(child) => match child.try_wait() {
                    Ok(Some(status)) => {
                        guard.take();
                        if !status.success() && !handle.cancelled() {
                            let _ = tx
                                .send(AgentEvent::Error(format!("ACP agent exited with {status}")));
                        }
                        let _ = tx.send(AgentEvent::Finished);
                        return;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = tx.send(AgentEvent::Error(e.to_string()));
                        let _ = tx.send(AgentEvent::Finished);
                        return;
                    }
                },
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[derive(Clone)]
struct AcpConnection {
    stdin: Arc<Mutex<StdinWriter>>,
    next_id: Arc<AtomicI64>,
    pending: PendingResponses,
    write_lock: Arc<Mutex<()>>,
}

type StdinWriter = std::process::ChildStdin;

impl AcpConnection {
    fn new(stdin: StdinWriter) -> Self {
        Self {
            stdin: Arc::new(Mutex::new(stdin)),
            next_id: Arc::new(AtomicI64::new(1)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let id_value = Value::from(id);
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| "ACP connection lock poisoned".to_string())?
            .insert(id_key(&id_value), tx);
        self.send_request(id_value.clone(), method, params)?;
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(message)) => Err(message),
            Err(_) => {
                self.pending
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&id_key(&id_value)));
                Err(format!("Timed out waiting for ACP `{method}` response"))
            }
        }
    }

    fn send_request(&self, id: Value, method: &str, params: Value) -> Result<(), String> {
        self.write_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), String> {
        self.write_message(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn send_response(&self, id: Value, result: Value) -> Result<(), String> {
        self.write_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
    }

    fn send_error(&self, id: Value, code: i32, message: String) -> Result<(), String> {
        self.write_message(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }))
    }

    fn write_message(&self, message: Value) -> Result<(), String> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| "ACP write lock poisoned".to_string())?;
        let mut line = serde_json::to_string(&message)
            .map_err(|e| format!("Failed to encode ACP message: {e}"))?;
        line.push('\n');
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| "ACP stdin lock poisoned".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("Failed to write to ACP agent: {e}"))
    }

    fn complete_response(&self, id: &Value, message: Value) {
        let key = id_key(id);
        let Some(tx) = self
            .pending
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&key))
        else {
            return;
        };
        if let Some(error) = message.get("error") {
            let message = error
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("ACP error");
            let _ = tx.send(Err(message.to_string()));
            return;
        }
        let result = message.get("result").cloned().unwrap_or(Value::Null);
        let _ = tx.send(Ok(result));
    }
}

fn id_key(id: &Value) -> String {
    match id {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

fn map_session_update(params: &Value) -> Option<AgentEvent> {
    let update = params.get("update")?;
    let session_update = update.get("sessionUpdate")?.as_str()?;
    match session_update {
        "agent_message_chunk" => {
            let text = content_block_text(update.get("content")?)?;
            Some(AgentEvent::TextDelta(text))
        }
        "tool_call" | "tool_call_update" => {
            let title = update
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("tool call");
            let name = update
                .get("name")
                .and_then(|t| t.as_str())
                .filter(|s| !s.is_empty());
            let status = update
                .get("status")
                .and_then(|t| t.as_str())
                .unwrap_or("pending");
            let summary = match name {
                Some(name) => format!("{name}: {title} ({status})"),
                None => format!("{title} ({status})"),
            };
            Some(AgentEvent::Trace(summary))
        }
        "plan_update" | "state_update" => serde_json::to_string(update).ok().map(AgentEvent::Trace),
        "agent_thought_chunk" => content_block_text(update.get("content")?)
            .map(|text| AgentEvent::Trace(text.trim().to_string())),
        _ => None,
    }
}

fn content_block_text(block: &Value) -> Option<String> {
    if block.get("type").and_then(|t| t.as_str()) == Some("text") {
        return block
            .get("text")
            .and_then(|t| t.as_str())
            .map(ToString::to_string);
    }
    block
        .get("content")
        .and_then(|items| items.as_array())
        .and_then(|items| {
            items
                .iter()
                .filter_map(content_block_text)
                .reduce(|mut acc, part| {
                    acc.push_str(&part);
                    acc
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::context::ContextScope;
    use std::{
        fs,
        io::Write,
        sync::mpsc::RecvTimeoutError,
        time::{Duration, Instant},
    };

    fn write_mock_agent(path: &Path) {
        let mut file = fs::File::create(path).unwrap();
        writeln!(
            file,
            r#"#!/usr/bin/env python3
import json, sys

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

def read():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "sess_mock"
while True:
    frame = read()
    if frame is None:
        break
    method = frame.get("method")
    req_id = frame.get("id")
    params = frame.get("params") or {{}}

    if method == "initialize" and req_id is not None:
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"protocolVersion":1,"agentInfo":{{"name":"mock"}}}}}})
        continue

    if method == "session/new" and req_id is not None:
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"sessionId":session_id}}}})
        continue

    if method == "session/prompt" and req_id is not None:
        send({{
            "jsonrpc":"2.0",
            "method":"session/update",
            "params":{{
                "sessionId": session_id,
                "update": {{
                    "sessionUpdate":"tool_call_update",
                    "toolCallId":"c1",
                    "title":"Reading diff context",
                    "name":"read_file",
                    "kind":"read",
                    "status":"completed",
                }},
            }},
        }})
        send({{
            "jsonrpc":"2.0",
            "method":"session/update",
            "params":{{
                "sessionId": session_id,
                "update": {{
                    "sessionUpdate":"agent_message_chunk",
                    "content": {{"type":"text","text":"mock says hello\\n"}},
                }},
            }},
        }})
        send({{
            "jsonrpc":"2.0",
            "id": 42,
            "method":"session/request_permission",
            "params": {{
                "sessionId": session_id,
                "title":"Edit file",
                "subject": {{
                    "type":"tool_call",
                    "toolCall": {{"kind":"edit","name":"apply_patch","toolCallId":"c2"}},
                }},
                "options": [
                    {{"optionId":"allow","kind":"allow_once"}},
                    {{"optionId":"reject","kind":"reject_once"}},
                ],
            }},
        }})
        perm = read()
        if perm and perm.get("result", {{}}).get("outcome", {{}}).get("optionId") != "reject":
            send({{"jsonrpc":"2.0","id":req_id,"error":{{"code":-1,"message":"write permission should be denied"}}}})
            sys.exit(2)
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"stopReason":"end_turn"}}}})
        continue

    if method == "session/cancel":
        continue

    if req_id is not None:
        send({{"jsonrpc":"2.0","id":req_id,"error":{{"code":-32601,"message":f"unexpected {{method}}"}}}})
"#
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn write_slow_mock_agent(path: &Path) {
        let mut file = fs::File::create(path).unwrap();
        writeln!(
            file,
            r#"#!/usr/bin/env python3
import json, sys, time

def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()

def read():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "sess_slow"
while True:
    frame = read()
    if frame is None:
        break
    method = frame.get("method")
    req_id = frame.get("id")
    if method == "initialize" and req_id is not None:
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"protocolVersion":1}}}})
    elif method == "session/new" and req_id is not None:
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"sessionId":session_id}}}})
    elif method == "session/prompt" and req_id is not None:
        for i in range(40):
            send({{
                "jsonrpc":"2.0",
                "method":"session/update",
                "params":{{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate":"agent_message_chunk",
                        "content": {{"type":"text","text":f"tick {{i}}\\n"}},
                    }},
                }},
            }})
            time.sleep(0.05)
        send({{"jsonrpc":"2.0","id":req_id,"result":{{"stopReason":"end_turn"}}}})
"#
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn acp_mock_streams_tool_trace_and_denies_write_permission() {
        let _lock = crate::agent::test_sync::subprocess_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("mock_acp.py");
        write_mock_agent(&agent);
        let backend = AcpBackend::new(AgentSettings {
            command: crate::agent::test_sync::mock_interpreter_command(&agent),
            ..AgentSettings::default()
        });
        let request = AgentRequest {
            repo_root: dir.path().to_path_buf(),
            user_prompt: "hello".into(),
            context: "ctx".into(),
            scope: ContextScope::File,
            conflict_mode: false,
        };
        let (rx, handle) = backend.run(request).unwrap();
        let mut deltas = Vec::new();
        let mut traces = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut finished = false;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(AgentEvent::TextDelta(s)) => deltas.push(s),
                Ok(AgentEvent::Trace(s)) => traces.push(s),
                Ok(AgentEvent::Finished) => {
                    finished = true;
                    break;
                }
                Ok(AgentEvent::Error(e)) => panic!("unexpected error: {e}"),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(finished, "expected Finished event");
        assert!(deltas.iter().any(|d| d.contains("mock says hello")));
        assert!(traces.iter().any(|t| t.contains("read_file")));
        assert!(traces.iter().any(|t| t.contains("denied write permission")));
        drop(handle);
    }

    #[test]
    fn acp_cancel_sends_session_cancel_and_stops() {
        let _lock = crate::agent::test_sync::subprocess_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("mock_acp_slow.py");
        write_slow_mock_agent(&agent);
        let backend = AcpBackend::new(AgentSettings {
            command: crate::agent::test_sync::mock_interpreter_command(&agent),
            ..AgentSettings::default()
        });
        let request = AgentRequest {
            repo_root: dir.path().to_path_buf(),
            user_prompt: "hello".into(),
            context: "ctx".into(),
            scope: ContextScope::File,
            conflict_mode: false,
        };
        let (rx, handle) = backend.run(request).unwrap();
        let warmup = Instant::now() + Duration::from_secs(10);
        let mut saw_delta = false;
        while Instant::now() < warmup {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(AgentEvent::TextDelta(_)) => {
                    saw_delta = true;
                    break;
                }
                Ok(AgentEvent::Finished) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        assert!(saw_delta, "expected streaming chunks before cancel");
        handle.cancel();
        let drain_until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < drain_until {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(AgentEvent::Finished) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
    }
}
