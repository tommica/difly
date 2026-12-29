//! Configurable external CLI agent runner (stdin or final-arg prompt delivery).
use crate::{
    agent::backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle},
    settings::{AgentSettings, PromptDelivery},
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

pub struct CliBackend {
    pub settings: AgentSettings,
}

impl CliBackend {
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

impl AgentBackend for CliBackend {
    fn run(
        &self,
        request: AgentRequest,
    ) -> Result<(mpsc::Receiver<AgentEvent>, AgentRunHandle), String> {
        if self.settings.command.is_empty() {
            return Err(
                "No agent CLI configured. Add an `agent` section to your Difly settings file."
                    .into(),
            );
        }
        let program = self.settings.command[0].clone();
        if !crate::agent::program::program_available(&program) {
            return Err(format!(
                "Agent command `{}` was not found on PATH. Check your `agent.command` settings.",
                program
            ));
        }
        let full_prompt = format!(
            "{}\n\n---\n\nUser question:\n{}",
            request.context, request.user_prompt
        );
        let mut command = Command::new(&program);
        command.current_dir(&request.repo_root);
        command.env("DIFLY_AGENT", "1");
        for (k, v) in &self.settings.extra_env {
            command.env(k, v);
        }
        match self.settings.prompt_via {
            PromptDelivery::Stdin => {
                command.args(&self.settings.command[1..]);
                command.stdin(Stdio::piped());
            }
            PromptDelivery::FinalArg => {
                if self.settings.command.len() > 1 {
                    command.args(&self.settings.command[1..self.settings.command.len() - 1]);
                }
                command.arg(full_prompt.clone());
            }
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| format!("Failed to start `{}`: {e}", program))?;

        if matches!(self.settings.prompt_via, PromptDelivery::Stdin)
            && let Some(mut stdin) = child.stdin.take()
        {
            stdin
                .write_all(full_prompt.as_bytes())
                .map_err(|e| format!("Failed to write prompt to `{}`: {e}", program))?;
        }

        let (tx, rx) = mpsc::channel();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let handle = AgentRunHandle::new(child);

        if let Some(out) = stdout {
            let handle = handle.clone_for_threads();
            let tx = tx.clone();
            thread::spawn(move || {
                let reader = BufReader::new(out);
                for line in reader.lines() {
                    if handle.cancelled() {
                        break;
                    }
                    match line {
                        Ok(line) => {
                            let _ = tx.send(AgentEvent::TextDelta(format!("{line}\n")));
                        }
                        Err(e) => {
                            let _ = tx.send(AgentEvent::Error(e.to_string()));
                            break;
                        }
                    }
                }
            });
        }

        if let Some(err) = stderr {
            let handle = handle.clone_for_threads();
            let tx = tx.clone();
            thread::spawn(move || {
                let reader = BufReader::new(err);
                for line in reader.lines() {
                    if handle.cancelled() {
                        break;
                    }
                    match line {
                        Ok(line) if !line.trim().is_empty() => {
                            let _ = tx.send(AgentEvent::Trace(line));
                        }
                        Ok(_) => {}
                        Err(e) => {
                            let _ = tx.send(AgentEvent::Trace(e.to_string()));
                            break;
                        }
                    }
                }
            });
        }

        let tx_done = tx.clone();
        let handle_wait = handle.clone_for_threads();
        thread::spawn(move || {
            loop {
                if handle_wait.cancelled() {
                    let _ = tx_done.send(AgentEvent::Finished);
                    return;
                }
                if let Ok(mut guard) = handle_wait.child.lock() {
                    match guard.as_mut() {
                        None => {
                            let _ = tx_done.send(AgentEvent::Finished);
                            return;
                        }
                        Some(child) => match child.try_wait() {
                            Ok(Some(status)) => {
                                guard.take();
                                if !status.success() && !handle_wait.cancelled() {
                                    let _ = tx_done.send(AgentEvent::Error(format!(
                                        "Agent exited with {status}"
                                    )));
                                }
                                let _ = tx_done.send(AgentEvent::Finished);
                                return;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                let _ = tx_done.send(AgentEvent::Error(e.to_string()));
                                let _ = tx_done.send(AgentEvent::Finished);
                                return;
                            }
                        },
                    }
                }
                thread::sleep(std::time::Duration::from_millis(50));
            }
        });

        Ok((rx, handle))
    }
}

impl AgentRunHandle {
    pub(crate) fn clone_for_threads(&self) -> Self {
        Self {
            cancel: self.cancel.clone(),
            child: self.child.clone(),
            before_kill: self.before_kill.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::context::ContextScope;
    use std::{fs, io::Write, sync::mpsc::RecvTimeoutError, time::Duration};

    #[test]
    fn drawer_slow_script_paces_output() {
        let _lock = crate::agent::test_sync::subprocess_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_agent_slow.py");
        let mut file = fs::File::create(&script).unwrap();
        writeln!(
            file,
            "import sys, time\n\
             sys.stdin.read()\n\
             print('slow agent started\\n', flush=True)\n\
             time.sleep(2.5)\n\
             print('slow agent done\\n', flush=True)\n"
        )
        .unwrap();
        drop(file);
        let backend = CliBackend::new(AgentSettings {
            command: crate::agent::test_sync::mock_interpreter_command(&script),
            ..AgentSettings::default()
        });
        let request = AgentRequest {
            repo_root: dir.path().to_path_buf(),
            user_prompt: "hello".into(),
            context: "ctx".into(),
            scope: ContextScope::File,
            conflict_mode: false,
        };
        let (rx, _handle) = backend.run(request).unwrap();
        let start = std::time::Instant::now();
        let mut saw_started = false;
        let mut saw_done = false;
        while start.elapsed() < Duration::from_secs(6) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(AgentEvent::TextDelta(delta)) => {
                    if delta.contains("slow agent started") {
                        saw_started = true;
                    }
                    if delta.contains("slow agent done") {
                        saw_done = true;
                        break;
                    }
                }
                Ok(AgentEvent::Finished) => break,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(saw_started, "expected started line");
        assert!(saw_done, "expected done line");
        assert!(
            start.elapsed() >= Duration::from_millis(2300),
            "expected pacing between agent lines (elapsed {:?})",
            start.elapsed()
        );
    }

    #[test]
    fn slow_mock_stays_alive_before_first_stdout_line() {
        let _lock = crate::agent::test_sync::subprocess_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_agent_slow.py");
        let mut file = fs::File::create(&script).unwrap();
        writeln!(
            file,
            "import sys, time\n\
             sys.stdin.read()\n\
             time.sleep(2.0)\n\
             print('slow chunk 0')\n"
        )
        .unwrap();
        drop(file);
        let backend = CliBackend::new(AgentSettings {
            command: crate::agent::test_sync::mock_interpreter_command(&script),
            ..AgentSettings::default()
        });
        let request = AgentRequest {
            repo_root: dir.path().to_path_buf(),
            user_prompt: "hello".into(),
            context: "ctx".into(),
            scope: ContextScope::File,
            conflict_mode: false,
        };
        let (rx, _handle) = backend.run(request).unwrap();
        let start = std::time::Instant::now();
        let mut saw_delta = false;
        while start.elapsed() < Duration::from_secs(5) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(AgentEvent::TextDelta(_)) => {
                    saw_delta = true;
                    break;
                }
                Ok(AgentEvent::Finished) => break,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(
            start.elapsed() >= Duration::from_millis(1500),
            "expected a silent period before stdout (elapsed {:?})",
            start.elapsed()
        );
        assert!(saw_delta, "expected stdout after the silent period");
    }

    #[test]
    fn streams_stdout_stderr_and_cancels_cleanly() {
        let _lock = crate::agent::test_sync::subprocess_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_agent.py");
        let mut file = fs::File::create(&script).unwrap();
        writeln!(
            file,
            "import sys\n\
             sys.stdin.read()\n\
             print('line1')\n\
             print()\n\
             print('line2')\n\
             print('line2', file=sys.stderr)\n"
        )
        .unwrap();
        drop(file);
        let backend = CliBackend::new(AgentSettings {
            command: crate::agent::test_sync::mock_interpreter_command(&script),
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
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut finished = false;
        while std::time::Instant::now() < deadline {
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
        handle.cancel();
        assert!(finished, "expected Finished event");
        assert!(deltas.iter().any(|d| d.contains("line1")));
        assert!(
            deltas.concat().contains("line1\n\nline2\n"),
            "blank stdout lines should be preserved: {:?}",
            deltas
        );
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(AgentEvent::Trace(s)) => traces.push(s),
                Ok(AgentEvent::Finished) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        assert!(traces.iter().any(|t| t.contains("line2")));
    }
}
