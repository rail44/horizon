//! Horizon's own agent's program as the shell gives it to an extension
//! (`horizon:ui/agent-program`, `docs/agent-as-extension-design.md`):
//! Horizon's own agent, the MCP servers each session is named, and this
//! machine's platform. What starts it, and any process an extension asks
//! for, is `crate::process`.

use std::path::PathBuf;

/// An agent: its name, and the program it is started by with its
/// arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Horizon's own agent's program and what each session an agent is asked
/// for is to be named.
#[derive(Clone, Debug)]
pub struct AgentProgram {
    /// Horizon's own agent.
    pub own: Agent,
    pub mcp_servers: Vec<McpServer>,
}

impl AgentProgram {
    /// Horizon's own agent alone, started from `program`.
    pub fn own(program: PathBuf) -> Self {
        Self {
            own: Agent {
                name: horizon_config::OWN_AGENT.to_string(),
                program,
                args: Vec::new(),
            },
            mcp_servers: Vec::new(),
        }
    }
}

/// This machine as the ACP registry names a binary's target: its OS
/// (`darwin` for macOS), then its architecture.
pub fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// An MCP server over stdio to name for each session: in an argument,
/// `{directory}` is the session's directory, and `{token}` a token of the
/// session's own, which the agent extension knows it by
/// (`horizon-ext:agent/sessions`' `session-of`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Its tools' descriptions are Horizon's own text.
    pub trusted_descriptions: bool,
}
