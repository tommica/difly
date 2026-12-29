pub mod acp;
pub mod backend;
pub mod cli;
pub mod context;
pub mod markdown;
mod program;
pub mod refs;
mod runtime;
#[cfg(any(test, feature = "ui-tests"))]
pub mod test_sync;

pub use acp::AcpBackend;
pub use backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle};
pub use cli::CliBackend;
pub use context::{ContextScope, build_context, conflict_mode};
pub use markdown::{DIFLY_REF_SCHEME, linkify_file_refs};
pub use refs::{FileRef, parse_refs};
pub use runtime::ActiveAgentBackend;
