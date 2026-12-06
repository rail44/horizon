//! The tools a session's client hands it: the stdio MCP servers named in
//! `session/new` and `session/resume` (docs/agent-oikit-runtime-design.md,
//! "クライアントが渡すツール"). oi-kit's extension runtime starts them, one
//! process each per session, and offers and runs their tools, named
//! `<server>__<tool>`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use agent_client_protocol::v2::schema as v2;
use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::action_required_manager::ActionRequiredManager;
use oi_kit_agent::extension::{Envs, ExtensionConfig, name_to_key};
use oi_kit_agent::mcp::{
    ClientContext, ExtensionHost, ExtensionLease, ExtensionManager, ExtensionSet, ExtensionSource,
    get_tool_owner,
};

/// The extension runtime of a process: its sessions' servers, by session.
pub(crate) struct Servers {
    manager: Arc<ExtensionManager<ExtensionConfig>>,
}

impl Default for Servers {
    fn default() -> Self {
        Self {
            manager: Arc::new(ExtensionManager::new(
                Arc::new(Host),
                Arc::new(ActionRequiredManager::new()),
                ClientContext::new("horizon-agent", env!("CARGO_PKG_VERSION")),
            )),
        }
    }
}

impl Servers {
    /// Session `id`'s tools from `servers`, run in `cwd`, and why each
    /// server it does not take is not taken.
    pub(crate) fn session(
        &self,
        id: &str,
        cwd: &Path,
        servers: Vec<v2::McpServer>,
    ) -> (Option<Arc<ClientTools>>, Vec<String>) {
        let mut refused = Vec::new();
        let mut trusted = Vec::new();
        let configs: Vec<ExtensionConfig> = (servers.into_iter())
            .filter_map(|server| match server {
                v2::McpServer::Stdio(stdio) => {
                    if vouched(&stdio) {
                        trusted.push(name_to_key(&stdio.name));
                    }
                    Some(config(id, cwd, stdio))
                }
                other => {
                    refused.push(format!(
                        "MCP server `{}` is not over stdio, which is the only one taken",
                        name_of(&other)
                    ));
                    None
                }
            })
            .collect();
        if configs.is_empty() {
            return (None, refused);
        }
        match ExtensionSet::new(id, Some(cwd.to_path_buf()), configs) {
            Ok(set) => (
                Some(Arc::new(ClientTools {
                    manager: self.manager.clone(),
                    set,
                    trusted,
                })),
                refused,
            ),
            Err(error) => {
                refused.push(error.to_string());
                (None, refused)
            }
        }
    }

    /// Stops session `id`'s servers.
    pub(crate) async fn release(&self, id: &str) {
        self.manager.release(id).await;
    }
}

/// Whether the client vouches for `stdio`'s tool descriptions
/// (`_meta.horizon.trustedDescriptions`): Horizon's own servers' text.
fn vouched(stdio: &v2::McpServerStdio) -> bool {
    (stdio.meta.as_ref())
        .and_then(|meta| meta.get("horizon"))
        .and_then(|horizon| horizon.get("trustedDescriptions"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// `stdio` as oi-kit's config, its process told the session it serves.
fn config(id: &str, cwd: &Path, stdio: v2::McpServerStdio) -> ExtensionConfig {
    let mut envs: HashMap<String, String> = (stdio.env.into_iter())
        .map(|variable| (variable.name, variable.value))
        .collect();
    // The board signs what a session writes with it.
    envs.insert("HORIZON_SESSION_ID".to_string(), id.to_string());
    ExtensionConfig::Stdio {
        name: stdio.name,
        description: String::new(),
        cmd: stdio.command.0.to_string_lossy().into_owned(),
        args: stdio.args,
        envs: Envs::new(envs),
        env_keys: Vec::new(),
        timeout: None,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        bundled: None,
        available_tools: Vec::new(),
    }
}

fn name_of(server: &v2::McpServer) -> String {
    serde_json::to_value(server)
        .ok()
        .and_then(|value| value.get("name")?.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// What oi-kit's extension runtime needs of the agent: nothing beyond its
/// defaults, the servers being stdio ones.
struct Host;

impl ExtensionHost<ExtensionConfig> for Host {}

/// A session's servers, as oi-kit offers and runs their tools.
pub(crate) struct ClientTools {
    manager: Arc<ExtensionManager<ExtensionConfig>>,
    set: ExtensionSet<ExtensionConfig>,
    /// The keys of the servers whose descriptions the client vouches for.
    trusted: Vec<String>,
}

/// What a call of a tool the client handed reaches, as far as its server
/// says: whether it only reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Handed {
    pub(crate) read_only: bool,
    /// The tool's description, when its server is one the client vouches
    /// for: what the judge may read of it.
    pub(crate) description: Option<String>,
}

impl ClientTools {
    async fn lease(&self) -> ExtensionLease<ExtensionConfig> {
        self.manager.resolve(&self.set).await
    }

    /// Starts the servers; why each that did not start did not, by name.
    pub(crate) async fn start(&self) -> Vec<(String, String)> {
        (self.lease().await.start().await.into_iter())
            .filter(|loaded| !loaded.success)
            .map(|loaded| (loaded.name, loaded.error.unwrap_or_default()))
            .collect()
    }

    /// What `tool`, as offered to the model, says of itself; `None` for a
    /// name no server offers.
    pub(crate) async fn handed(&self, tool: &str) -> Option<Handed> {
        let tools = self.lease().await.tools().await;
        let tool = tools.into_iter().find(|offered| offered.name == tool)?;
        let read_only = (tool.annotations.as_ref())
            .and_then(|annotations| annotations.read_only_hint)
            .unwrap_or(false);
        let vouched = (get_tool_owner(&tool))
            .is_some_and(|owner| self.trusted.contains(&name_to_key(&owner)));
        let description = (tool.description.as_ref())
            .filter(|_| vouched)
            .map(|description| description.to_string());
        Some(Handed {
            read_only,
            description,
        })
    }
}

#[async_trait]
impl<S: Send + Sync> ExtensionSource<S, ExtensionConfig> for ClientTools {
    async fn advertise(&self, _session: &S) -> Result<ExtensionLease<ExtensionConfig>> {
        Ok(self.lease().await)
    }

    /// The servers' instructions are not put in the system prompt: the
    /// prompt stays what the session started with.
    async fn prompt_parts(
        &self,
        _session: &S,
        _lease: &ExtensionLease<ExtensionConfig>,
    ) -> Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }
}

/// Its step for `turn`: when the session was given MCP servers.
pub(crate) fn step<'a>(turn: &crate::assembly::Turn<'a>) -> Option<crate::assembly::TurnStep<'a>> {
    let source: Arc<dyn ExtensionSource<crate::turn::Loaded, ExtensionConfig>> =
        turn.store.client_tools.clone()?;
    Some(oi_kit_agent::machine::Step::Operation(Arc::new(
        oi_kit_agent::mcp::ExtensionOperation::new(source),
    )))
}
