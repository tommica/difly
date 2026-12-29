//! Selects the configured agent backend implementation.
use crate::{
    agent::{
        acp::AcpBackend,
        backend::{AgentBackend, AgentEvent, AgentRequest, AgentRunHandle},
        cli::CliBackend,
    },
    settings::{AgentBackendKind, AgentSettings},
};
use std::sync::mpsc::Receiver;

pub enum ActiveAgentBackend {
    Cli(CliBackend),
    Acp(AcpBackend),
}

impl ActiveAgentBackend {
    pub fn new(settings: &AgentSettings) -> Self {
        match settings.backend {
            AgentBackendKind::Cli => Self::Cli(CliBackend::new(settings.clone())),
            AgentBackendKind::Acp => Self::Acp(AcpBackend::new(settings.clone())),
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Cli(_) => "CLI",
            Self::Acp(_) => "ACP",
        }
    }

    pub fn command_label(&self) -> String {
        match self {
            Self::Cli(backend) => backend.command_label(),
            Self::Acp(backend) => backend.command_label(),
        }
    }

    pub fn is_configured(&self) -> bool {
        match self {
            Self::Cli(backend) => backend.is_configured(),
            Self::Acp(backend) => backend.is_configured(),
        }
    }

    pub fn run(
        &self,
        request: AgentRequest,
    ) -> Result<(Receiver<AgentEvent>, AgentRunHandle), String> {
        match self {
            Self::Cli(backend) => backend.run(request),
            Self::Acp(backend) => backend.run(request),
        }
    }
}
