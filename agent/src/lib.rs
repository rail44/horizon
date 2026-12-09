//! Horizon's agent: an ACP agent whose loop is goose's oi-kit
//! (docs/agent-oikit-runtime-design.md). The binary serves one client over
//! its standard input and output.

mod acp;
mod approval;
mod assembly;
mod client_tools;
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
mod titles;
mod tools;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use horizon_sandbox::runtime::FenceRuntime;
pub use keys::Keys;
pub use prompting::Prompting;
pub use provider::Unreached;
pub use provider::setup::Home;
pub use tools::place::Places;

/// What the process is started with, read from its environment,
/// `config.toml`, what is set up beside it, and the keystore.
pub struct Start {
    pub sessions: PathBuf,
    pub model: Result<ModelChoice, Unreached>,
    /// The decision model, when one is configured; why it is not reached.
    pub decisions: Option<Result<DecisionModel, String>>,
    pub places: Places,
    pub services: Services,
    /// Whether clearing and compaction run.
    pub context: horizon_config::RawContextConfig,
}

/// What every session's turns are given beyond where they work: the search
/// service `web_search` asks, when there is one, and where a prompt reads
/// files from.
#[derive(Clone, Default)]
pub struct Services {
    pub(crate) search: Option<Arc<dyn tools::web::Search>>,
    pub(crate) prompting: Arc<Prompting>,
}

/// The decision model the judge and the continuation check ask.
pub struct DecisionModel(decision::Decisions);

/// The models sessions run on.
pub struct ModelChoice(provider::Models);

impl Start {
    /// `config`, the environment `var` reads, what is set up at `home`,
    /// and `keys`.
    pub fn read(
        config: &horizon_config::RawConfig,
        var: impl Fn(&str) -> Option<String>,
        home: &Home,
        keys: &dyn Keys,
    ) -> Self {
        let fence = (config.sandbox.fence_path()).unwrap_or_else(|| fence_on_path(&var));
        let model = match provider::set_up(home) {
            Ok(set_up) => provider::Models::read(config, set_up, keys),
            Err(why) => Err(Unreached {
                why,
                configure: false,
            }),
        };
        let setup = home.setup().unwrap_or_else(|why| {
            eprintln!("horizon-agent: {why}");
            provider::setup::Setup::default()
        });
        // A key that is not read is none: the search goes without one.
        let exa = keys.get(tools::web::search::EXA_KEY).unwrap_or_default();
        Self {
            sessions: places::sessions_dir(&var),
            model: model.map(ModelChoice),
            decisions: decision::Decisions::read(config, &setup, keys, judge::TIMEOUT)
                .map(|reached| reached.map(DecisionModel)),
            places: Places::new(
                horizon_config::project_grants(config),
                Arc::new(FenceRuntime::new(fence)),
                std::env::temp_dir().join("horizon-agent"),
            ),
            services: Services {
                search: match tools::web::search::Exa::with_key(exa) {
                    Some(exa) => Some(Arc::new(exa) as Arc<dyn tools::web::Search>),
                    None => (tools::web::search::ExaPublic::new())
                        .map(|exa| Arc::new(exa) as Arc<dyn tools::web::Search>),
                },
                prompting: Arc::new(Prompting::new(
                    var("HOME").map(PathBuf::from),
                    horizon_config::trusted_projects(config),
                )),
            },
            context: config.context,
        }
    }
}

/// `fence` as found on `PATH`, or the bare name (which then fails to
/// start, and the sandbox reads as unavailable).
fn fence_on_path(var: impl Fn(&str) -> Option<String>) -> PathBuf {
    (var("PATH").iter())
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("fence"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from("fence"))
}

/// Serves the client on the process's standard input and output until it
/// closes them.
pub async fn serve_stdio(start: Start) -> anyhow::Result<()> {
    acp::serve(start).await
}
