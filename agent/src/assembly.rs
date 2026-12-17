//! Where the agent's parts are put together: a turn's steps, the groups of
//! built-in tools, what shows a session's tool calls, the settings the
//! parts give a session, and the parts of a session a person started.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use oi_kit_agent::exit_on_error::ExitOnErrorOperation;
use oi_kit_agent::machine::Step;
use oi_kit_agent::tool::ToolOperation;
use oi_kit_agent::unhandled_tool_calls::UnhandledToolCallsOperation;

use crate::context::{Clearing, Compaction};
use crate::parts::Data;
use crate::parts::{Calls, Part, Settings, ShowsCalls, Take};
use crate::provider::{self, Models, Unreached};
use crate::record::{Folded, Record, fold};
use crate::reports::JobReports;
use crate::titles::{self, Titling};
use crate::tools::jobs::{self, Jobs, JobsPart};
use crate::tools::worktree::WorktreePart;
use crate::tools::{Group, Provider, bash, fs, web, worktree};
use crate::turn::{self, Effect, Loaded, Run, Store};
use crate::{Services, approval, client_tools, continuation, instructions, skills, task};

/// What a turn's mechanisms read to tell whether they run on it, gathered
/// once at its start.
pub(crate) struct Turn<'a> {
    pub(crate) store: &'a Store,
    pub(crate) run: &'a Run,
    /// The session's record as the turn starts.
    pub(crate) folded: Folded,
    /// The model's window in tokens, when it is known.
    pub(crate) window: Option<usize>,
}

/// One step of a turn.
pub(crate) type TurnStep<'a> = Step<'a, Loaded, Effect>;

impl Turn<'_> {
    /// Whether there is a decision model.
    pub(crate) fn judging(&self) -> bool {
        self.run.decisions.is_some()
    }

    /// Whether the session is a task's child.
    pub(crate) fn is_child(&self) -> bool {
        self.store.data.get::<task::Task>().is_some()
    }
}

/// The steps of `turn`, in the order they run; each mechanism that runs
/// only on some turns gives its step or `None` from what `turn` holds.
///
/// Clearing before compaction, which then reads what is left. Compaction
/// before the exit on an error, as it recovers from a request too long for
/// the window. The approval before the tools, so no call it would ask about
/// runs unasked; the unclaimed calls answered before the model is asked
/// again; the instructions of the directories the calls reached, and the
/// reports of jobs and children that ended, once the calls are answered;
/// the continuation check before the model is asked, on a reply that
/// ended the turn.
pub(crate) fn steps<'a>(turn: &Turn<'a>) -> Vec<TurnStep<'a>> {
    let run = turn.run;
    let (prompting, root) = (
        &run.services.prompting,
        turn.store.place().root().to_path_buf(),
    );
    let groups = tool_groups(&run.services);
    let mut tools = ToolOperation::new();
    for group in groups.iter().cloned() {
        tools = tools.with_provider(Arc::new(Provider(group)));
    }
    if let Some(tasks) = task::tools(turn) {
        tools = tools.with_provider(tasks);
    }
    let steps = [
        Clearing::step(turn),
        Compaction::step(turn),
        Some(Step::Operation(Arc::new(ExitOnErrorOperation))),
        Some(approval::step(turn, groups)),
        Some(Step::Operation(Arc::new(tools))),
        client_tools::step(turn),
        Some(Step::Operation(Arc::new(instructions::Repository::read(
            prompting,
            &root,
            turn.window,
        )))),
        skills::step(turn),
        Some(Step::Operation(
            Arc::new(UnhandledToolCallsOperation::new()),
        )),
        Some(Step::Operation(Arc::new(instructions::Nested::new(
            prompting.clone(),
            turn.window,
        )))),
        Some(Step::Operation(Arc::new(JobReports))),
        continuation::step(turn),
        Some(turn::inference(turn)),
    ];
    steps.into_iter().flatten().collect()
}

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

/// What the agent takes from a session's client: the files a prompt
/// carries and the instructions a new session is given, which the
/// conversation and its system prompt hold, and what the client tools take.
pub(crate) fn takes() -> Vec<Take> {
    vec![Take::Files, client_tools::TAKES, Take::Instructions]
}

/// The keys the parts take, which `rad-agent configure` asks for.
pub(crate) fn keys() -> Vec<&'static crate::parts::KeyTaken> {
    vec![&web::search::KEY]
}

/// The parts of a session a person started, of `store` and its `record`:
/// the versions of the files it read, its jobs and children, its title
/// (made with one of the models `models` gives now) and its worktree.
pub(crate) fn session_parts(
    store: &Store,
    record: Record,
    models: impl Fn() -> Result<Arc<Models>, Unreached> + Send + Sync + 'static,
) -> Vec<Arc<dyn Part>> {
    let maker: titles::Maker = Box::new(move |folded| {
        let models = models().ok()?;
        let selection = provider::selection(&models, folded);
        models.titling(&selection.choice).ok()
    });
    vec![
        Arc::new(fs::Versions::new(store.place(), record.clone())),
        Arc::new(JobsPart(store.data.get_or_default::<Jobs>())),
        Arc::new(Titling::new(record.clone(), maker)),
        Arc::new(WorktreePart::new(record)),
    ]
}

/// What a session's line in the list of sessions says, read from `record`
/// alone, without holding the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) title: Option<String>,
}

/// The line of the session of `record` in the list of sessions: its title;
/// `None` for a task's child, shown through the session that started it.
pub(crate) fn listed(record: &Record) -> Option<Listed> {
    if task::of(record).is_some() {
        return None;
    }
    Some(Listed {
        title: titles::listed(record),
    })
}

/// What the parts of the session of `record`, started in `started_in`,
/// keep as it is opened: its jobs, none of which runs any more, as they
/// ran in an agent process that is gone; and, for a task's child, the task
/// that started it, with no jobs of its own.
pub(crate) fn data(record: &Record, started_in: &Path) -> Data {
    let data = Data::default();
    let task = task::of(record);
    let jobs = data.insert(Jobs::new(
        Some(record.clone()),
        task.is_some()
            .then_some("a task's session runs no background jobs"),
    ));
    if let Some(task) = task {
        data.insert(task);
    }
    if let Ok(lines) = record.lines() {
        let (started, tasks) = jobs::recorded(&fold(&lines));
        jobs.lost_tasks(tasks.into_iter().collect());
        let started = (started.into_iter())
            .map(|(id, (command, log))| jobs::Listing {
                id,
                command,
                cwd: started_in.to_path_buf(),
                log: PathBuf::from(log),
            })
            .collect();
        jobs.lost(started);
    }
    data
}

/// Where the session of `folded` works when not where it was started: the
/// worktree it entered last.
pub(crate) fn root(folded: &Folded) -> Option<PathBuf> {
    worktree::entered(&folded.conversation).map(|entered| entered.root)
}

#[cfg(test)]
mod tests;
