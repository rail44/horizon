//! The agent as an ACP v2 agent over its standard input and output: one
//! client, which starts, lists, resumes, prompts, cancels and closes
//! sessions.

mod options;
mod prompt;
mod rpc;
mod system_prompt;
mod tasks;
mod tool_calls;
mod turns;
mod updates;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use agent_client_protocol_schema::v2;
use agent_client_protocol_schema::{ProtocolVersion, v2::AGENT_METHOD_NAMES as METHODS};
use oi_kit_provider_types::conversation::message::MessageContent;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::client_tools::Servers;
use crate::decision::Decisions;
use crate::parts::{Calls, Item, Part, Settings, Show, Shown};
use crate::provider::Models;
use crate::record::{self, Entry, Record, Section};
use crate::tools::place::Places;
use crate::turn::{Store, first_sections};
use crate::{DecisionModel, ModelChoice, Services, Start};
use crate::{assembly, provider};
use rpc::{Incoming, Out, RpcError};

/// Serves the client that writes `input` and reads `output` until it closes
/// `input`, with what the process was `start`ed with. Sessions are recorded
/// in its sessions directory; their turns run on one of its models, or end
/// at once with why there is none.
pub async fn serve(
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin + Send + 'static,
    start: Start,
) -> anyhow::Result<()> {
    let decisions = match start.decisions {
        Some(Ok(DecisionModel(decisions))) => Some(decisions),
        Some(Err(why)) => {
            eprintln!("horizon-agent: no decision model: {why}");
            None
        }
        None => None,
    };
    let (out, mut outgoing) = Out::new();
    let writer = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            let mut line = serde_json::to_vec(&message)?;
            line.push(b'\n');
            output.write_all(&line).await?;
            output.flush().await?;
        }
        anyhow::Ok(())
    });
    let agent = Arc::new(Agent {
        dir: start.sessions,
        models: start.model.map(|ModelChoice(models)| Arc::new(models)),
        settings: assembly::settings(decisions.is_some()),
        decisions: decisions.map(Arc::new),
        places: start.places,
        calls: assembly::calls(&start.services),
        services: start.services,
        context: start.context,
        servers: Arc::default(),
        out,
        sessions: Mutex::default(),
        ending: AtomicBool::new(false),
    });
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        match rpc::parse(&line) {
            Some(Incoming::Request { id, method, params }) => {
                let answer = agent.request(&method, params);
                agent.out.respond(id, answer);
            }
            Some(Incoming::Notification { method, params }) => agent.notified(&method, params),
            Some(Incoming::Response { id, result }) => agent.out.answered(&id, result),
            None => {}
        }
    }
    agent.end();
    drop(agent);
    writer.await??;
    Ok(())
}

struct Agent {
    dir: PathBuf,
    models: Result<Arc<Models>, String>,
    /// The decision model the judge and the continuation check ask.
    decisions: Option<Arc<Decisions>>,
    places: Places,
    /// What every session's turns are given beyond where they work.
    services: Services,
    /// What shows the sessions' tool calls.
    calls: Calls,
    /// The settings the parts give a session.
    settings: Vec<Arc<dyn Settings>>,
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
    /// An input, with the id its message gets and the text blocks it is made
    /// of.
    Input {
        message_id: String,
        content: Vec<String>,
        /// The blocks as they were sent, where some are not text.
        sent: Option<serde_json::Value>,
    },
    /// Put the calls that wait for a person, after a resume, to the client.
    Settle,
    /// Tell the model of the background jobs that ended.
    Reports,
}

impl Agent {
    fn request(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        if method == METHODS.initialize {
            return answer(self.initialize(read(params)?));
        }
        if method == METHODS.session_new {
            return answer(self.new_session(read(params)?)?);
        }
        if method == METHODS.session_list {
            return answer(self.list());
        }
        if method == METHODS.session_resume {
            return answer(self.resume(read(params)?)?);
        }
        if method == METHODS.session_prompt {
            return answer(self.prompt(read(params)?)?);
        }
        if method == METHODS.session_set_config_option {
            return answer(self.set_config_option(read(params)?)?);
        }
        if method == METHODS.session_close {
            return answer(self.close(read(params)?));
        }
        if method == METHODS.terminal_cancel {
            return answer(self.cancel_terminal(read(params)?)?);
        }
        Err(RpcError::method_not_found(method))
    }

    fn notified(&self, method: &str, params: Value) {
        if method == METHODS.session_cancel
            && let Ok(cancel) = read::<v2::CancelSessionNotification>(params)
        {
            // A session another one runs in its background is stopped by
            // the part that runs it.
            let child = Item::Subagent(cancel.session_id.0.to_string());
            let sessions: Vec<Arc<Session>> =
                (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
                    .values()
                    .cloned()
                    .collect();
            if (sessions.iter()).any(|session| session.parts.iter().any(|part| part.cancel(&child)))
            {
                return;
            }
            if let Some(session) = self.held(&cancel.session_id.0) {
                session.cancel();
            }
        }
    }

    fn initialize(&self, request: v2::InitializeRequest) -> v2::InitializeResponse {
        let _ = request;
        v2::InitializeResponse::new(
            ProtocolVersion::V2,
            v2::Implementation::new("horizon-agent", env!("CARGO_PKG_VERSION")),
        )
        .capabilities(
            v2::AgentCapabilities::new().session(
                v2::SessionCapabilities::new()
                    .prompt(
                        v2::PromptCapabilities::new()
                            .embedded_context(v2::PromptEmbeddedContextCapabilities::new()),
                    )
                    .mcp(v2::McpCapabilities::new().stdio(v2::McpStdioCapabilities::new()))
                    .system_prompt(system_prompt::advertised()),
            ),
        )
    }

    /// A new session in `request`'s directory, its system prompt the agent's
    /// own sections and then, when the client gave them, its instructions.
    fn new_session(
        self: &Arc<Self>,
        request: v2::NewSessionRequest,
    ) -> Result<v2::NewSessionResponse, RpcError> {
        let instructions = system_prompt::read(request.system_prompt.as_ref())?;
        let id = uuid::Uuid::new_v4().to_string();
        let record = Record::create(&self.dir, &id, &request.cwd.0).map_err(internal)?;
        let cwd = request.cwd.0.clone();
        let mut sections = first_sections(&request.cwd.0);
        sections.extend(instructions.map(|text| Section {
            name: "instructions".to_string(),
            text: Some(text),
        }));
        (record.append([Entry::Prompt { sections }])).map_err(internal)?;
        self.hold(&id, record, &cwd, request.mcp_servers);
        let options = self.config_options(&id);
        self.list_models_for(&id);
        Ok(v2::NewSessionResponse::new(v2::SessionId::new(id)).config_options(options))
    }

    /// The sessions recorded here, each in the directory it works in: one
    /// held here that entered a worktree, in the worktree.
    fn list(&self) -> v2::ListSessionsResponse {
        let sessions = (record::sessions(&self.dir).into_iter())
            .filter_map(|header| {
                let listed = assembly::listed(&Record::at(&self.dir, &header.id))?;
                let cwd = (self.held(&header.id)).map_or(header.cwd, |session| {
                    session.store.place().root().to_path_buf()
                });
                Some(v2::SessionInfo::new(v2::SessionId::new(header.id), cwd).title(listed.title))
            })
            .collect();
        v2::ListSessionsResponse::new(sessions)
    }

    fn resume(
        self: &Arc<Self>,
        request: v2::ResumeSessionRequest,
    ) -> Result<v2::ResumeSessionResponse, RpcError> {
        let id = request.session_id.0.to_string();
        // Whether the client asked for the conversation again; from its
        // start is the one place this agent replays from.
        let replays = match &request.replay_from {
            None => false,
            Some(v2::ReplayFrom::Start(_)) => true,
            Some(_) => {
                return Err(RpcError::invalid_params(
                    "this agent replays a session only from its start",
                ));
            }
        };
        let session = match self.held(&id) {
            Some(session) => session,
            None => {
                let record = Record::at(&self.dir, &id);
                if !record.exists() {
                    return Err(RpcError::invalid_params(format!("no session {id}")));
                }
                let header = record.header().map_err(internal)?;
                // A session already held here keeps the servers it has.
                self.hold(&id, record, &header.cwd, request.mcp_servers)
            }
        };
        let loaded = session.store.load().map_err(internal)?;
        // Its options, before its history: the client reads them from the
        // update.
        let options = self.config_options(&id);
        self.update(&id, updates::options(options.clone()));
        self.list_models_for(&id);
        if replays {
            let root = session.store.place().root().to_path_buf();
            for update in updates::replay(&loaded.folded.conversation, &root, &self.calls) {
                self.update(&id, update);
            }
            self.update(&id, updates::replayed());
        }
        // What its parts show, before a state lists what runs.
        for part in &session.parts {
            for shown in part.resumed() {
                self.show(&id, shown);
            }
        }
        // Calls that waited for a person when the session stopped are put to
        // the client again.
        if session.busy() {
            return Ok(v2::ResumeSessionResponse::new().config_options(options.clone()));
        }
        let waits = (loaded.folded.conversation.iter()).any(|message| {
            (message.content.iter())
                .any(|content| matches!(content, MessageContent::ActionRequired(_)))
        });
        if waits && self.start(&id, &session, Work::Settle) {
            return Ok(v2::ResumeSessionResponse::new().config_options(options.clone()));
        }
        self.update(&id, updates::idle(None));
        Ok(v2::ResumeSessionResponse::new().config_options(options.clone()))
    }

    fn prompt(
        self: &Arc<Self>,
        request: v2::PromptRequest,
    ) -> Result<v2::PromptResponse, RpcError> {
        let id = request.session_id.0.to_string();
        let session = (self.held(&id))
            .ok_or_else(|| RpcError::invalid_params(format!("no session {id} here")))?;
        let prompt = prompt::read(&request.prompt)?;
        let message_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        for part in &session.parts {
            part.prompted(&prompt.text);
        }
        let work = Work::Input {
            message_id: message_id.clone(),
            content: prompt.content,
            sent: prompt.sent,
        };
        self.start(&id, &session, work);
        Ok(v2::PromptResponse::new(v2::MessageId::new(message_id)))
    }

    fn close(&self, request: v2::CloseSessionRequest) -> v2::CloseSessionResponse {
        let removed = (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .remove(request.session_id.0.as_ref());
        if let Some(session) = removed {
            session.cancel();
            let (servers, id) = (self.servers.clone(), request.session_id.0.to_string());
            for part in &session.parts {
                for shown in part.closed() {
                    self.tell(&id, &shown);
                }
            }
            tokio::spawn(async move { servers.release(&id).await });
        }
        v2::CloseSessionResponse::new()
    }

    /// Session `id`'s config options: its mechanisms' alone when there is
    /// no model to run on; none when there is no such session here.
    fn config_options(&self, id: &str) -> Vec<v2::SessionConfigOption> {
        let Some(session) = self.held(id) else {
            return Vec::new();
        };
        let Ok(loaded) = session.store.load() else {
            return Vec::new();
        };
        let mut options = match &self.models {
            Ok(models) => {
                let selection = provider::selection(models, &loaded.folded);
                let groups = models.groups_read().unwrap_or_default();
                options::options(models, &selection, groups)
            }
            Err(_) => Vec::new(),
        };
        let settings = (self.settings.iter()).flat_map(|part| part.settings(&loaded.folded));
        options.extend(options::of_settings(settings.collect()));
        options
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

    /// Records the change `request` asks for, from the session's next turn
    /// on; the options as they are then, told first as an update.
    fn set_config_option(
        &self,
        request: v2::SetSessionConfigOptionRequest,
    ) -> Result<v2::SetSessionConfigOptionResponse, RpcError> {
        let id = request.session_id.0.to_string();
        let session = (self.held(&id))
            .ok_or_else(|| RpcError::invalid_params(format!("no session {id} here")))?;
        let config_id = request.config_id.0.to_string();
        let set = options::set_of(&request.value);
        let entry = match (self.settings.iter()).find_map(|part| part.set(&config_id, set)) {
            Some(value) => Entry::OptionChange {
                config_id,
                value: value.map_err(RpcError::invalid_params)?,
            },
            None => {
                let models = (self.models.as_ref())
                    .map_err(|why| RpcError::invalid_params(format!("no option to set: {why}")))?;
                let loaded = session.store.load().map_err(internal)?;
                let selection = provider::selection(models, &loaded.folded);
                options::change(models, &selection, &config_id, &request.value)?
            }
        };
        (session.store.record.append([entry])).map_err(internal)?;
        let options = self.config_options(&id);
        self.update(&id, updates::options(options.clone()));
        Ok(v2::SetSessionConfigOptionResponse::new(options))
    }

    /// Queues `work` for `session`; whether this started the task that
    /// runs it (none was running).
    fn start(self: &Arc<Self>, id: &str, session: &Arc<Session>, work: Work) -> bool {
        let start = {
            let mut turns = session.turns();
            turns.waiting.push_back(work);
            !std::mem::replace(&mut turns.running, true)
        };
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
        servers: Vec<v2::McpServer>,
    ) -> Arc<Session> {
        let (client_tools, refused) = self.servers.session(id, cwd, servers);
        for why in refused {
            self.update(id, updates::server_not_started(&why));
        }
        if let Some(client_tools) = client_tools.clone() {
            let (out, id) = (self.out.clone(), id.to_string());
            tokio::spawn(async move {
                for (name, error) in client_tools.start().await {
                    let why = format!("MCP server `{name}` did not start: {error}");
                    send_update(&out, &id, updates::server_not_started(&why));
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
        send_update(&self.out, id, update);
    }

    /// Tells session `id`'s client what one of its parts shows.
    fn tell(&self, id: &str, shown: &Shown) {
        if let Some(update) = updates::shown(shown) {
            send_update(&self.out, id, update);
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
        send_update(&self.out, id, with_background(state, &session));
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

    /// Stops the background terminal a `terminal/cancel` request names.
    fn cancel_terminal(
        &self,
        request: v2::CancelTerminalRequest,
    ) -> Result<v2::CancelTerminalResponse, RpcError> {
        let (session_id, terminal) = (&*request.session_id.0, &*request.terminal_id.0);
        let session = (self.held(session_id))
            .ok_or_else(|| RpcError::invalid_params(format!("no session {session_id} here")))?;
        let item = Item::Terminal(terminal.to_string());
        if !(session.parts.iter()).any(|part| part.cancel(&item)) {
            return Err(RpcError::invalid_params(format!(
                "no running terminal {terminal}"
            )));
        }
        Ok(v2::CancelTerminalResponse::new())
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
    fn turns(&self) -> std::sync::MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn busy(&self) -> bool {
        self.turns().running
    }

    /// Whether what one of its parts has for the model starts a turn.
    fn wakes(&self) -> bool {
        self.parts.iter().any(|part| part.wakes())
    }

    /// Stops the turn that runs, and drops the inputs that wait.
    fn cancel(&self) {
        let mut turns = self.turns();
        turns.waiting.clear();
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

fn send_update(out: &Out, id: &str, update: v2::SessionUpdate) {
    out.notify(
        v2::CLIENT_METHOD_NAMES.session_update,
        v2::UpdateSessionNotification::new(v2::SessionId::new(id), update),
    );
}

fn read<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|error| RpcError::invalid_params(error.to_string()))
}

fn answer(value: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(internal)
}

fn internal(error: impl std::fmt::Display) -> RpcError {
    RpcError::internal(error.to_string())
}
