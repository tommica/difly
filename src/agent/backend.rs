//! Shared agent backend contract for CLI and ACP runners.
use crate::agent::context::ContextScope;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc::Receiver},
    thread,
};

type CancelHook = Box<dyn Fn() + Send + Sync>;
type CancelHookSlot = Arc<Mutex<Option<CancelHook>>>;

#[derive(Clone, Debug)]
pub enum AgentEvent {
    TextDelta(String),
    Trace(String),
    Finished,
    Error(String),
}

#[derive(Clone, Debug)]
pub struct AgentRequest {
    pub repo_root: PathBuf,
    pub user_prompt: String,
    pub context: String,
    pub scope: ContextScope,
    pub conflict_mode: bool,
}

pub trait AgentBackend: Send + Sync {
    fn run(&self, request: AgentRequest) -> Result<(Receiver<AgentEvent>, AgentRunHandle), String>;
}

/// Stops an in-flight agent turn; kills the child process on cancel or drop.
pub struct AgentRunHandle {
    pub(crate) cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(crate) child: std::sync::Arc<std::sync::Mutex<Option<std::process::Child>>>,
    pub(crate) before_kill: CancelHookSlot,
}

impl AgentRunHandle {
    pub(crate) fn new(child: std::process::Child) -> Self {
        Self {
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            child: std::sync::Arc::new(std::sync::Mutex::new(Some(child))),
            before_kill: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn on_before_kill(&self, hook: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut guard) = self.before_kill.lock() {
            *guard = Some(Box::new(hook));
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut guard) = self.before_kill.lock()
            && let Some(hook) = guard.take()
        {
            hook();
        }
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for AgentRunHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}
