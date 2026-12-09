//! The agent as an ACP v2 agent over its standard input and output: one
//! client, which starts, lists, resumes, prompts, cancels and closes
//! sessions.

mod given;
mod options;
mod prompt;
mod requests;
mod rpc;
mod tasks;
mod tool_calls;
mod turns;
mod updates;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol::v2::{Responder, schema as v2};
use agent_client_protocol::{ConnectTo, Stdio};
use tokio_util::sync::CancellationToken;

use crate::client_tools::Servers;
use crate::decision::Decisions;
use crate::parts::{Calls, Part, Server, Settings, Show, Shown, Take};
use crate::provider::{Models, Unreached};
use crate::record::{Entry, Folded, Record};
use crate::tools::place::Places;
use crate::turn::Store;
use crate::{DecisionModel, ModelChoice, Services, Start};
use crate::{assembly, provider};
use rpc::{Out, RpcError};

/// Serves the client on the process's standard input and output until it
/// closes them, with what the process was `start`ed with. Sessions are
/// recorded in its sessions directory; their turns run on one of its models,
/// or end at once with why there is none.
pub async fn serve(start: Start) -> anyhow::Result<()> {
    let decisions = match start.decisions {
        Some(Ok(DecisionModel(decisions))) => Some(decisions),
        Some(Err(why)) => {
            eprintln!("horizon-agent: no decision model: {why}");
            None
        }
        None => None,
    };
    let agent = Arc::new(Agent {
        dir: start.sessions,
        models: start.model.map(|ModelChoice(models)| Arc::new(models)),
        settings: assembly::settings(decisions.is_some()),
        takes: assembly::takes(),
        decisions: decisions.map(Arc::new),
        places: start.places,
        calls: assembly::calls(&start.services),
        services: start.services,
        context: start.context,
        servers: Arc::default(),
        out: Out::default(),
        sessions: Mutex::default(),
        ending: AtomicBool::new(false),
    });
    let served = agent.clone().connection().connect_to(Stdio::new()).await;
    agent.end();
    served.map_err(|error| anyhow::anyhow!("{}: {}", error.code, error.message))
}

struct Agent {
    dir: PathBuf,
    models: Result<Arc<Models>, Unreached>,
    /// The decision model the judge and the continuation check ask.
    decisions: Option<Arc<Decisions>>,
    places: Places,
    /// What every session's turns are given beyond where they work.
    services: Services,
    /// What shows the sessions' tool calls.
    calls: Calls,
    /// The settings the parts give a session.
    settings: Vec<Arc<dyn Settings>>,
    /// What the parts take from a session's client.
    takes: Vec<Take>,
    /// Whether clearing and compaction run.
    context: horizon_config::RawContextConfig,
    /// The MCP servers the client hands its sessions.
    servers: Arc<Servers>,
    out: Out,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// Whether the client is gone: a turn it stops leaves what waits for a
    /// person in the record, to be asked again when the session is resumed.
    ending: AtomicBool,
}

/// A session this client has started or resumed.
struct Session {
    store: Arc<Store>,
    /// What the session's parts show its client, and when.
    parts: Vec<Arc<dyn Part>>,
    turns: Mutex<Turns>,
    /// Whether another session started it, as a task: the client neither
    /// made nor resumed it.
    child: bool,
    /// Told when no task runs its turns any more.
    rested: tokio::sync::Notify,
    /// The state the client was told last, without its background list:
    /// told again when the list changes.
    state: Mutex<Option<v2::StateUpdate>>,
}

/// What a session's turns are doing.
#[derive(Default)]
struct Turns {
    /// Whether a task is running turns.
    running: bool,
    /// Work that came during a turn.
    waiting: VecDeque<Work>,
    /// What stops the turn that is running.
    cancel: Option<CancellationToken>,
}

/// What a session's turns do next.
enum Work {
    Input(Input),
    /// Put the calls that wait for a person, after a resume, to the client.
    Settle,
    /// Tell the model of the background jobs that ended.
    Reports,
}

/// A prompt, from when it came until it is recorded as the conversation's
/// next message.
struct Input {
    /// The id its message gets.
    message_id: String,
    /// The text blocks the message is made of.
    content: Vec<String>,
    /// The blocks as they were sent, where some are not text.
    sent: Option<serde_json::Value>,
    /// What it asks, as the session's parts are told it.
    text: String,
    /// The requests that brought it: more than one when it was sent again
    /// under its key.
    asked: Vec<Responder<v2::PromptResponse>>,
}

impl Input {
    /// Answers the requests that brought the input: with its message's id
    /// once it is recorded, with `refusal` when it is not going to be.
    fn answer(asked: Vec<Responder<v2::PromptResponse>>, with: Result<&str, &RpcError>) {
        for responder in asked {
            let _ = match with {
                Ok(id) => responder.respond(v2::PromptResponse::new(v2::MessageId::new(id))),
                Err(refusal) => responder.respond_with_error(refusal.clone().into()),
            };
        }
    }
}

impl Agent {
    /// Session `id`'s config options: its mechanisms' alone when there is
    /// no model to run on; none when there is no such session here.
    fn config_options(&self, id: &str) -> Vec<v2::SessionConfigOption> {
        let Some(session) = self.held(id) else {
            return Vec::new();
        };
        let Ok(loaded) = session.store.load() else {
            return Vec::new();
        };
        self.options_of(&loaded.folded)
    }

    /// The config options of a session as `folded`: its mechanisms' alone
    /// when there is no model to run on.
    fn options_of(&self, folded: &Folded) -> Vec<v2::SessionConfigOption> {
        let mut options = match &self.models {
            Ok(models) => {
                let selection = provider::selection(models, folded);
                let groups = models.groups_read().unwrap_or_default();
                options::options(models, &selection, groups)
            }
            Err(_) => Vec::new(),
        };
        let settings = (self.settings.iter()).flat_map(|part| part.settings(folded));
        options.extend(options::of_settings(settings.collect()));
        options
    }

    /// The entry that records setting the option `config_id` to `value`
    /// for a session as `folded`; why not, for an option it does not have
    /// or a value the option does not take.
    fn option_change(
        &self,
        folded: &Folded,
        config_id: &str,
        value: &v2::SessionConfigOptionValue,
    ) -> Result<Entry, RpcError> {
        let set = options::set_of(value);
        match (self.settings.iter()).find_map(|part| part.set(config_id, set)) {
            Some(value) => Ok(Entry::OptionChange {
                config_id: config_id.to_string(),
                value: value.map_err(RpcError::invalid_params)?,
            }),
            None => {
                let models = (self.models.as_ref())
                    .map_err(|why| RpcError::invalid_params(format!("no option to set: {why}")))?;
                let selection = provider::selection(models, folded);
                options::change(models, &selection, config_id, value)
            }
        }
    }

    /// Reads the models the providers list, when they were not read yet,
    /// and then tells session `id` its options again.
    fn list_models_for(self: &Arc<Self>, id: &str) {
        let Ok(models) = &self.models else {
            return;
        };
        if models.groups_read().is_some() {
            return;
        }
        let (agent, models, id) = (self.clone(), models.clone(), id.to_string());
        tokio::spawn(async move {
            models.groups().await;
            let options = agent.config_options(&id);
            if !options.is_empty() {
                agent.update(&id, updates::options(options));
            }
        });
    }

    /// Queues `work` for `session`; whether this started the task that
    /// runs it (none was running).
    fn start(self: &Arc<Self>, id: &str, session: &Arc<Session>, work: Work) -> bool {
        self.start_with(id, session, session.turns(), work)
    }

    /// [`Self::start`], by one that holds the session's `turns`.
    fn start_with(
        self: &Arc<Self>,
        id: &str,
        session: &Arc<Session>,
        mut turns: MutexGuard<'_, Turns>,
        work: Work,
    ) -> bool {
        turns.waiting.push_back(work);
        let start = !std::mem::replace(&mut turns.running, true);
        drop(turns);
        if start {
            tokio::spawn(self.clone().drive(id.to_string(), session.clone()));
        }
        start
    }

    /// Holds session `id`, working in `cwd`, its tools knowing the versions
    /// of the files its record says it read and wrote, and with the tools
    /// of `servers`, which start apart from the request. A server that does
    /// not start is told of, and the session goes on without its tools.
    fn hold(
        self: &Arc<Self>,
        id: &str,
        record: Record,
        cwd: &std::path::Path,
        servers: Vec<Server>,
    ) -> Arc<Session> {
        let client_tools = match self.servers.session(id, cwd, servers) {
            Ok(client_tools) => client_tools,
            Err(why) => {
                self.update(id, updates::server_not_started(&why));
                None
            }
        };
        if let Some(client_tools) = client_tools.clone() {
            let (out, id) = (self.out.clone(), id.to_string());
            tokio::spawn(async move {
                for (name, error) in client_tools.start().await {
                    let why = format!("MCP server `{name}` did not start: {error}");
                    out.update(&id, updates::server_not_started(&why));
                }
            });
        }
        let data = assembly::data(&record, cwd);
        let store = Store::new(
            id,
            record.clone(),
            self.places.clone(),
            cwd,
            data,
            client_tools,
        );
        let parts = assembly::session_parts(&store, record, self.models.clone());
        let (agent, session_id) = (Arc::downgrade(self), id.to_string());
        let show: Show = Arc::new(move |shown| {
            if let Some(agent) = agent.upgrade() {
                agent.show(&session_id, shown);
            }
        });
        for part in &parts {
            part.show_to(show.clone());
            part.held();
        }
        let session = Arc::new(Session {
            store: Arc::new(store),
            parts,
            turns: Mutex::default(),
            child: false,
            rested: tokio::sync::Notify::new(),
            state: Mutex::default(),
        });
        (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .insert(id.to_string(), session.clone());
        session
    }

    /// Holds child `id` of a session, working in `cwd` with `handed`, its
    /// parent's client tools when it shares them.
    fn hold_task(
        &self,
        id: &str,
        record: Record,
        cwd: &std::path::Path,
        handed: Option<Arc<crate::client_tools::ClientTools>>,
    ) -> Arc<Session> {
        let data = assembly::data(&record, cwd);
        let store = Store::new(id, record, self.places.clone(), cwd, data, handed);
        let session = Arc::new(Session {
            store: Arc::new(store),
            parts: Vec::new(),
            turns: Mutex::default(),
            child: true,
            rested: tokio::sync::Notify::new(),
            state: Mutex::default(),
        });
        (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .insert(id.to_string(), session.clone());
        session
    }

    /// Lets session `id` go.
    fn release(&self, id: &str) {
        (self.sessions.lock().unwrap_or_else(PoisonError::into_inner)).remove(id);
    }

    fn held(&self, id: &str) -> Option<Arc<Session>> {
        (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .get(id)
            .cloned()
    }

    /// Tells session `id`'s client `update`; a state, with the session's
    /// background list.
    fn update(&self, id: &str, update: v2::SessionUpdate) {
        let update = match (update, self.held(id)) {
            (v2::SessionUpdate::StateUpdate(state), Some(session)) => {
                *session.state.lock().unwrap_or_else(PoisonError::into_inner) = Some(state.clone());
                with_background(state, &session)
            }
            (update, _) => update,
        };
        self.out.update(id, update);
    }

    /// Tells session `id`'s client what one of its parts shows.
    fn tell(&self, id: &str, shown: &Shown) {
        if let Some(update) = updates::shown(shown) {
            self.out.update(id, update);
        }
    }

    /// Tells session `id`'s client its state again, with its background
    /// list as it is now.
    fn repeat_state(&self, id: &str) {
        let Some(session) = self.held(id) else {
            return;
        };
        let state = (session.state.lock().unwrap_or_else(PoisonError::into_inner)).clone();
        let state = match state {
            // Told again, an idle state ends no turn.
            Some(v2::StateUpdate::Idle(idle)) => v2::StateUpdate::Idle(idle.stop_reason(None)),
            Some(state) => state,
            None => v2::StateUpdate::Idle(v2::IdleStateUpdate::new()),
        };
        self.out.update(id, with_background(state, &session));
    }

    /// Shows session `id`'s client what one of its parts shows; when what
    /// runs in its background changed, the list again, and a turn when
    /// what a part has for the model starts one.
    fn show(self: &Arc<Self>, id: &str, shown: Shown) {
        if shown != Shown::Background {
            self.tell(id, &shown);
            return;
        }
        self.repeat_state(id);
        if let Some(session) = self.held(id)
            && session.wakes()
            && !self.ending.load(Ordering::SeqCst)
        {
            self.start(id, &session, Work::Reports);
        }
    }

    /// The client is gone: every turn stops, and every background job ends.
    fn end(&self) {
        self.ending.store(true, Ordering::SeqCst);
        for session in (self.sessions.lock().unwrap_or_else(PoisonError::into_inner)).values() {
            session.cancel();
            for part in &session.parts {
                part.ended();
            }
        }
    }
}

impl Session {
    fn turns(&self) -> MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn busy(&self) -> bool {
        self.turns().running
    }

    /// Waits until no task runs the session's turns.
    async fn rests(&self) {
        loop {
            let rested = self.rested.notified();
            tokio::pin!(rested);
            rested.as_mut().enable();
            if !self.busy() {
                return;
            }
            rested.await;
        }
    }

    /// Whether what one of its parts has for the model starts a turn.
    fn wakes(&self) -> bool {
        self.parts.iter().any(|part| part.wakes())
    }

    /// Stops the turn that runs, and drops the inputs that wait.
    fn cancel(&self) {
        let mut turns = self.turns();
        for work in turns.waiting.drain(..) {
            if let Work::Input(input) = work {
                Input::answer(input.asked, Err(&RpcError::cancelled()));
            }
        }
        if let Some(cancel) = &turns.cancel {
            cancel.cancel();
        }
    }
}

/// `state` as an update, with what `session`'s parts run as its background
/// list.
fn with_background(state: v2::StateUpdate, session: &Session) -> v2::SessionUpdate {
    let items: Vec<v2::BackgroundWork> = (session.parts.iter())
        .flat_map(|part| part.background())
        .map(|item| updates::item(&item))
        .collect();
    v2::SessionUpdate::StateUpdate(match state {
        v2::StateUpdate::Running(running) => v2::StateUpdate::Running(running.background(items)),
        v2::StateUpdate::Idle(idle) => v2::StateUpdate::Idle(idle.background(items)),
        v2::StateUpdate::RequiresAction(waiting) => {
            v2::StateUpdate::RequiresAction(waiting.background(items))
        }
        state => state,
    })
}

fn internal(error: impl std::fmt::Display) -> RpcError {
    RpcError::internal(error.to_string())
}
