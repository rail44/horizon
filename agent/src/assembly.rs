//! Where the agent's parts are put together, beside a turn's steps
//! (`turn::steps`): the groups of built-in tools, what shows a session's
//! tool calls, the settings the parts give a session, and the parts of a
//! session a person started.

use std::sync::Arc;

use crate::parts::{Calls, Part, Settings, ShowsCalls};
use crate::provider::{self, Models};
use crate::record::Record;
use crate::titles::{self, Titling};
use crate::tools::jobs::JobsPart;
use crate::tools::worktree::WorktreePart;
use crate::tools::{Group, bash, fs, web, worktree};
use crate::turn::Store;
use crate::{Services, approval, continuation, skills};

/// The groups of built-in tools a session is given: the file tools, `bash`,
/// the web tools with the agent's search service, and the worktree.
pub(crate) fn tool_groups(services: &Services) -> Vec<Arc<dyn Group>> {
    vec![
        Arc::new(fs::Files),
        Arc::new(bash::Shell),
        Arc::new(web::Web::new(services.search.clone())),
        Arc::new(worktree::Worktree),
    ]
}

/// What shows a session's tool calls to its client: the built-in groups
/// and the skills' loading.
pub(crate) fn calls(services: &Services) -> Calls {
    let groups = tool_groups(services).into_iter().map(|group| {
        let shows: Arc<dyn ShowsCalls> = group;
        shows
    });
    let skills: Arc<dyn ShowsCalls> = Arc::new(skills::Loading);
    Calls::new(groups.chain([skills]).collect())
}

/// The settings the parts give a session: the approval mode, and the
/// continuation check when there is a decision model (`judging`).
pub(crate) fn settings(judging: bool) -> Vec<Arc<dyn Settings>> {
    vec![
        Arc::new(approval::Modes { judging }),
        Arc::new(continuation::Toggle { judging }),
    ]
}

/// The parts of a session a person started, of `store` and its `record`:
/// the versions of the files it read, its jobs and children, its title
/// (made with one of `models`) and its worktree.
pub(crate) fn session_parts(
    store: &Store,
    record: Record,
    models: Result<Arc<Models>, String>,
) -> Vec<Arc<dyn Part>> {
    let maker: titles::Maker = Box::new(move |folded| {
        let models = models.as_ref().ok()?;
        let selection = provider::selection(models, folded);
        models.titling(&selection.choice).ok()
    });
    vec![
        Arc::new(fs::Versions::new(store.place(), record.clone())),
        Arc::new(JobsPart(store.jobs().clone())),
        Arc::new(Titling::new(record.clone(), maker)),
        Arc::new(WorktreePart::new(record)),
    ]
}
