//! Configurable external CLI agent runner (stdin or final-arg prompt delivery).
use crate::{
    agent::backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle},
    settings::{AgentSettings, PromptDelivery},
};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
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
                .is_some_and(|p| program_available(p))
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
        if !program_available(&program) {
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
                        Ok(line) if !line.is_empty() => {
                            let _ = tx.send(AgentEvent::TextDelta(format!("{line}\n")));
                        }
                        Ok(_) => {}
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

fn program_available(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::context::ContextScope;
    use std::{fs, io::Write, sync::mpsc::RecvTimeoutError, time::Duration};

    #[test]
    fn streams_stdout_stderr_and_cancels_cleanly() {
        let _lock = crate::agent::test_sync::subprocess_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_agent.sh");
        let mut file = fs::File::create(&script).unwrap();
        writeln!(
            file,
            "#!/bin/sh\n\
             cat\n\
             echo line1\n\
             echo line2 >&2\n\
             while read line; do :; done\n"
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        drop(file);
        let backend = CliBackend::new(AgentSettings {
            command: vec!["sh".into(), script.to_string_lossy().into_owned()],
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
