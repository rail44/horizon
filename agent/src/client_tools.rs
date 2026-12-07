//! The tools a session's client hands it: the stdio MCP servers named in
//! `session/new` and `session/resume` (docs/agent-oikit-runtime-design.md,
//! "クライアントが渡すツール"). oi-kit's extension runtime starts them, one
//! process each per session, and offers and runs their tools, named
//! `<server>__<tool>`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::action_required_manager::ActionRequiredManager;
use oi_kit_agent::extension::{Envs, ExtensionConfig, name_to_key};
use oi_kit_agent::mcp::{
    ClientContext, ExtensionHost, ExtensionLease, ExtensionManager, ExtensionSet, ExtensionSource,
    get_tool_owner,
};

use crate::parts::{Server, Take};

/// What this part takes from a session's client: the servers it hands.
pub(crate) const TAKES: Take = Take::Servers;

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
    /// Session `id`'s tools from `servers`, run in `cwd`: `None` when it
    /// is handed none; or why they cannot be its tools.
    pub(crate) fn session(
        &self,
        id: &str,
        cwd: &Path,
        servers: Vec<Server>,
    ) -> Result<Option<Arc<ClientTools>>, String> {
        if servers.is_empty() {
            return Ok(None);
        }
        let trusted = (servers.iter())
            .filter(|server| server.vouched)
            .map(|server| name_to_key(&server.name))
            .collect();
        let configs = (servers.into_iter())
            .map(|server| config(id, cwd, server))
            .collect();
        let set = ExtensionSet::new(id, Some(cwd.to_path_buf()), configs)
            .map_err(|error| error.to_string())?;
        Ok(Some(Arc::new(ClientTools {
            manager: self.manager.clone(),
            set,
            trusted,
        })))
    }

    /// Stops session `id`'s servers.
    pub(crate) async fn release(&self, id: &str) {
        self.manager.release(id).await;
    }
}

/// `server` as oi-kit's config, its process told the session it serves.
fn config(id: &str, cwd: &Path, server: Server) -> ExtensionConfig {
    let mut envs: HashMap<String, String> = server.env.into_iter().collect();
    // The board signs what a session writes with it.
    envs.insert("HORIZON_SESSION_ID".to_string(), id.to_string());
    ExtensionConfig::Stdio {
        name: server.name,
        description: String::new(),
        cmd: server.command.to_string_lossy().into_owned(),
        args: server.args,
        envs: Envs::new(envs),
        env_keys: Vec::new(),
        timeout: None,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        bundled: None,
        available_tools: Vec::new(),
    }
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
