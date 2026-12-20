//! Horizon's agent: an ACP agent whose loop is goose's oi-kit
//! (docs/agent-oikit-runtime-design.md). The binary serves one client over
//! its standard input and output.

mod acp;
mod approval;
mod assembly;
mod client_tools;
pub mod config;
mod configuration;
pub mod configure;
mod context;
mod continuation;
mod decision;
mod instructions;
mod judge;
pub mod keys;
mod parts;
mod places;
mod prompting;
mod provider;
mod record;
mod reports;
mod skills;
mod task;
mod text;
mod titles;
mod tools;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

pub use keys::Keys;
pub use prompting::Prompting;
pub use provider::Unreached;
pub use provider::setup::Home;
pub use tools::place::Places;

/// What the process is started with: where its sessions' records are, and
/// its configuration, read from its files and read again when they change.
pub struct Start {
    pub(crate) sessions: PathBuf,
    pub(crate) live: Arc<configuration::Live>,
}

/// What every session's turns are given beyond where they work: the search
/// service `web_search` asks, when there is one, and where a prompt reads
/// files from.
#[derive(Clone, Default)]
pub struct Services {
    pub(crate) search: Option<Arc<dyn tools::web::Search>>,
    pub(crate) prompting: Arc<Prompting>,
}

impl Start {
    /// `config` is the path of `config.toml`, `var` reads the environment,
    /// what is set up is at `home`, and `keys` is the operating system's
    /// keystore.
    pub fn read(
        config: Option<PathBuf>,
        var: impl Fn(&str) -> Option<String>,
        home: &Home,
        keys: Arc<dyn Keys>,
    ) -> Self {
        Self {
            sessions: places::sessions_dir(&var),
            live: Arc::new(configuration::Live::start(config, &var, home, keys)),
        }
    }
}

/// Serves the client on the process's standard input and output until it
/// closes them.
pub async fn serve_stdio(start: Start) -> anyhow::Result<()> {
    acp::serve(start).await
}
