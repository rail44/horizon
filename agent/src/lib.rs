//! Horizon's agent: an ACP agent whose loop is goose's oi-kit
//! (docs/agent-oikit-runtime-design.md). The binary serves one client over
//! its standard input and output.

mod acp;
mod places;
mod provider;
mod record;
mod turn;

use std::path::PathBuf;

/// What the process is started with, read from its environment and
/// `config.toml`.
pub struct Start {
    pub sessions: PathBuf,
    pub model: Result<ModelChoice, String>,
}

/// The model sessions run on.
pub struct ModelChoice(provider::Model);

impl Start {
    /// `config` and the environment `var` reads.
    pub fn read(config: &horizon_config::RawConfig, var: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            sessions: places::sessions_dir(&var),
            model: provider::default_model(config, &var).map(ModelChoice),
        }
    }
}

/// Serves the client on the process's standard input and output until it
/// closes them.
pub async fn serve_stdio(start: Start) -> anyhow::Result<()> {
    acp::serve(
        tokio::io::BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        start.sessions,
        start.model.map(|ModelChoice(model)| model),
    )
    .await
}
