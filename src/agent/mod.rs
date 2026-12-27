pub mod acp;
pub mod backend;
pub mod cli;
pub mod context;
mod program;
pub mod refs;
mod runtime;
#[cfg(test)]
mod test_sync;

pub use acp::AcpBackend;
pub use backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle};
pub use cli::CliBackend;
pub use context::{ContextScope, build_context, conflict_mode};
pub use refs::{FileRef, parse_refs};
pub use runtime::ActiveAgentBackend;
