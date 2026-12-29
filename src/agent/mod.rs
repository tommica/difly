pub mod backend;
pub mod cli;
pub mod context;
mod program;
pub mod refs;
#[cfg(test)]
mod test_sync;

pub use backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle};
pub use cli::CliBackend;
pub use context::{ContextScope, build_context, conflict_mode};
pub use refs::{FileRef, parse_refs};
