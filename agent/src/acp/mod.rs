//! The agent as an ACP v2 agent over its standard input and output: one
//! client, which starts, lists, resumes, prompts, cancels and closes
//! sessions.

mod options;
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
use crate::provider::Models;
use crate::record::{self, Entry, Record, Section};
use crate::titles;
use crate::tools::jobs;
use crate::tools::place::Places;
use crate::tools::worktree;
use crate::turn::{Store, first_sections};
use rmcp::model::Role;
use rpc::{Incoming, Out, RpcError};

/// Serves the client that writes `input` and reads `output` until it closes
/// `input`. Sessions are recorded in `sessions`; their turns run on one of
/// `models`, or end at once with why there is none.
pub async fn serve(
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin + Send + 'static,
    sessions: PathBuf,
    models: Result<Models, String>,
    decisions: Option<Decisions>,
    places: Places,
    context: horizon_config::RawContextConfig,
) -> anyhow::Result<()> {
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
        dir: sessions,
        models: models.map(Arc::new),
        decisions: decisions.map(Arc::new),
        places,
        context,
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
    turns: Mutex<Turns>,
    /// The state the client was told last, without its background list:
    /// told again when the list changes.
    state: Mutex<Option<Value>>,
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
    /// Whether a title was asked for here: a second request can come
    /// before the first is in the record.
    titling: bool,
}

/// What a session's turns do next.
enum Work {
    /// An input, with the id its message gets.
    Input { message_id: String, text: String },
    /// Put the calls that wait for a person, after a resume, to the client.
    Settle,
    /// Tell the model of the background jobs that ended.
    Reports,
}

impl Agent {
    fn request(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        if method == METHODS.initialize {
            let mut answered = answer(self.initialize(read(params)?))?;
            system_prompt::advertise(&mut answered);
            return Ok(answered);
        }
        if method == METHODS.session_new {
            let instructions = system_prompt::read(&params)?;
            return answer(self.new_session(read(params)?, instructions)?);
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
        if method == TERMINAL_CANCEL {
            return self.cancel_terminal(&params);
        }
        Err(RpcError::method_not_found(method))
    }

    fn notified(&self, method: &str, params: Value) {
        if method == METHODS.session_cancel
            && let Ok(cancel) = read::<v2::CancelSessionNotification>(params)
            && let Some(session) = self.held(&cancel.session_id.0)
        {
            // A child is stopped as its parent's background work.
            match (session.store.task.as_ref()).and_then(|task| self.held(&task.parent)) {
                Some(parent) => {
                    let (jobs, child) = (parent.store.jobs().clone(), cancel.session_id.0);
                    tokio::spawn(async move { jobs.stop_task(&child).await });
                }
                None => session.cancel(),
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
                    .mcp(v2::McpCapabilities::new().stdio(v2::McpStdioCapabilities::new())),
            ),
        )
    }

    /// A new session in `request`'s directory, its system prompt the agent's
    /// own sections and then, when the client gave them, `instructions`.
    fn new_session(
        self: &Arc<Self>,
        request: v2::NewSessionRequest,
        instructions: Option<String>,
    ) -> Result<v2::NewSessionResponse, RpcError> {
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
        // A task's session is shown through the session that started it.
        let sessions = (record::sessions(&self.dir).into_iter())
            .filter(|header| header.task.is_none())
            .map(|header| {
                let cwd = (self.held(&header.id)).map_or(header.cwd, |session| {
                    session.store.place().root().to_path_buf()
                });
                let title = titles::listed(&Record::at(&self.dir, &header.id));
                v2::SessionInfo::new(v2::SessionId::new(header.id), cwd).title(title)
            })
            .collect();
        v2::ListSessionsResponse::new(sessions)
    }

    fn resume(
        self: &Arc<Self>,
        request: v2::ResumeSessionRequest,
    ) -> Result<v2::ResumeSessionResponse, RpcError> {
        let id = request.session_id.0.to_string();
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
        let root = session.store.place().root().to_path_buf();
        for update in updates::replay(&loaded.folded.conversation, &root) {
            self.update(&id, update);
        }
        // Its running jobs and children, before a state lists them.
        for listing in session.store.jobs().running() {
            self.update_json(&id, updates::terminal_started(&listing));
        }
        for (child, description) in session.store.jobs().tasks_running() {
            self.tell_task(&id, &child, Some(&description), "running");
        }
        if let Some(title) = titles::of(&loaded.folded) {
            self.update(&id, updates::titled(&title));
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
        // A session that works in a worktree has the client read its
        // directory again.
        if (session.store.entered().ok().flatten()).is_some() {
            self.update(&id, updates::moved());
        }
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
        let text: String = (request.prompt.iter())
            .filter_map(|block| match block {
                v2::ContentBlock::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        let message_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        let titling = self.titling(&session);
        let work = Work::Input {
            message_id: message_id.clone(),
            text: text.clone(),
        };
        self.start(&id, &session, work);
        if let Some(model) = titling {
            let (agent, record) = (self.clone(), session.store.record.clone());
            tokio::spawn(async move {
                let Some(title) = titles::title(&model, &text).await else {
                    return;
                };
                let given = titles::Given {
                    title: title.clone(),
                    by: titles::By::Model,
                };
                if record.keep(given.state()).is_ok() {
                    agent.update(&id, updates::titled(&title));
                }
            });
        }
        Ok(v2::PromptResponse::new(v2::MessageId::new(message_id)))
    }

    /// What a title is made with for `session`, when what it is about to be
    /// asked is the first thing a person asks it and it has no title yet.
    fn titling(&self, session: &Session) -> Option<crate::provider::Model> {
        let models = self.models.as_ref().ok()?;
        let loaded = session.store.load().ok()?;
        let asked = (loaded.folded.conversation.iter()).any(|message| {
            message.role == Role::User && message.is_user_visible() && !message.is_tool_response()
        });
        if asked || titles::of(&loaded.folded).is_some() || session.store.task.is_some() {
            return None;
        }
        if std::mem::replace(&mut session.turns().titling, true) {
            return None;
        }
        let selection = options::selection(models, &loaded.folded, self.decisions.is_some());
        models.titling(&selection.choice).ok()
    }

    fn close(&self, request: v2::CloseSessionRequest) -> v2::CloseSessionResponse {
        let removed = (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .remove(request.session_id.0.as_ref());
        if let Some(session) = removed {
            session.cancel();
            session.store.jobs().close();
            let (servers, id) = (self.servers.clone(), request.session_id.0.to_string());
            tokio::spawn(async move { servers.release(&id).await });
            // The worktree the session entered goes with it, unless it holds
            // work; then it stays, and the client is told where.
            if let Ok(Some(entered)) = session.store.entered()
                && let Err(why) = worktree::remove_if_unused(&entered)
            {
                self.update(&request.session_id.0, updates::worktree_kept(&why));
            }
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
        let judging = self.decisions.is_some();
        let Ok(models) = &self.models else {
            let mechanisms = options::mechanisms(&loaded.folded, judging);
            return options::mechanism_options(mechanisms, judging);
        };
        let selection = options::selection(models, &loaded.folded, judging);
        let groups = models.groups_read().unwrap_or_default();
        options::options(models, &selection, groups, judging)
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
        let judging = self.decisions.is_some();
        let entry = match options::change_mechanism(judging, &request.config_id.0, &request.value) {
            Some(entry) => entry?,
            None => {
                let models = (self.models.as_ref())
                    .map_err(|why| RpcError::invalid_params(format!("no option to set: {why}")))?;
                let loaded = session.store.load().map_err(internal)?;
                let selection = options::selection(models, &loaded.folded, judging);
                options::change(models, &selection, &request.config_id.0, &request.value)?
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
        let store = Store::new(id, record, self.places.clone(), cwd, client_tools);
        if let Ok(loaded) = store.load() {
            restore_versions(&store.place(), &loaded.folded.conversation);
        }
        let (agent, session_id) = (Arc::downgrade(self), id.to_string());
        store.jobs().watch(Arc::new(move |event| {
            if let Some(agent) = agent.upgrade() {
                agent.job_event(&session_id, event);
            }
        }));
        let session = Arc::new(Session {
            store: Arc::new(store),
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
        let store = Store::new(id, record, self.places.clone(), cwd, handed);
        let session = Arc::new(Session {
            store: Arc::new(store),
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
        if let v2::SessionUpdate::StateUpdate(_) = &update
            && let Some(session) = self.held(id)
            && let Ok(state) = serde_json::to_value(&update)
        {
            *session.state.lock().unwrap_or_else(PoisonError::into_inner) = Some(state.clone());
            self.update_json(id, with_background(state, &session));
            return;
        }
        send_update(&self.out, id, update);
    }

    /// Tells session `id`'s client `update`, given as JSON: a kind the
    /// runtime's ACP types do not have.
    fn update_json(&self, id: &str, update: Value) {
        (self.out).notify(
            v2::CLIENT_METHOD_NAMES.session_update,
            serde_json::json!({ "sessionId": id, "update": update }),
        );
    }

    /// Tells session `id`'s client its state again, with its background
    /// list as it is now.
    fn repeat_state(&self, id: &str) {
        let Some(session) = self.held(id) else {
            return;
        };
        let state = (session.state.lock().unwrap_or_else(PoisonError::into_inner)).clone();
        let mut state = state
            .or_else(|| serde_json::to_value(updates::idle(None)).ok())
            .unwrap_or(Value::Null);
        // Told again, an idle state ends no turn.
        if let Some(state) = state.as_object_mut() {
            state.remove("stopReason");
        }
        self.update_json(id, with_background(state, &session));
    }

    /// What session `id`'s client is told of a job that started or ended;
    /// a job that ended on its own starts a turn that tells the model.
    fn job_event(self: &Arc<Self>, id: &str, event: jobs::Event) {
        match &event {
            jobs::Event::Started(listing) => {
                self.update_json(id, updates::terminal_started(listing));
            }
            jobs::Event::Ended { .. } | jobs::Event::TaskEnded => {
                if let jobs::Event::Ended { id: job, ending } = &event {
                    self.update_json(id, updates::terminal_ended(job, ending));
                }
                // The list without it, before a turn the report starts
                // says it runs.
                self.repeat_state(id);
                if let Some(session) = self.held(id)
                    && session.store.jobs().wakes()
                    && !self.ending.load(Ordering::SeqCst)
                {
                    self.start(id, &session, Work::Reports);
                }
                return;
            }
        }
        self.repeat_state(id);
    }

    /// Stops the background job a `terminal/cancel` request names.
    fn cancel_terminal(&self, params: &Value) -> Result<Value, RpcError> {
        let (Some(session_id), Some(terminal)) =
            (params["sessionId"].as_str(), params["terminalId"].as_str())
        else {
            return Err(RpcError::invalid_params(
                "`sessionId` and `terminalId` are required",
            ));
        };
        let session = (self.held(session_id))
            .ok_or_else(|| RpcError::invalid_params(format!("no session {session_id} here")))?;
        let jobs = session.store.jobs().clone();
        if !(jobs.running().iter()).any(|listing| listing.id == terminal) {
            return Err(RpcError::invalid_params(format!(
                "no running terminal {terminal}"
            )));
        }
        let terminal = terminal.to_string();
        tokio::spawn(async move { jobs.stop(&terminal).await });
        Ok(serde_json::json!({}))
    }

    /// The client is gone: every turn stops, and every background job ends.
    fn end(&self) {
        self.ending.store(true, Ordering::SeqCst);
        for session in (self.sessions.lock().unwrap_or_else(PoisonError::into_inner)).values() {
            session.cancel();
            session.store.jobs().end_all_now();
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

    /// Stops the turn that runs, and drops the inputs that wait.
    fn cancel(&self) {
        let mut turns = self.turns();
        turns.waiting.clear();
        if let Some(cancel) = &turns.cancel {
            cancel.cancel();
        }
    }
}

/// The versions of the files the conversation's calls read and wrote.
fn restore_versions(
    place: &crate::tools::place::Place,
    conversation: &oi_kit_provider_types::conversation::Conversation,
) {
    let contents = || conversation.iter().flat_map(|message| &message.content);
    let names: HashMap<&str, &str> = contents()
        .filter_map(|content| match content {
            MessageContent::ToolRequest(request) => (request.tool_call.as_ref().ok())
                .map(|call| (request.id.as_str(), call.name.as_ref())),
            _ => None,
        })
        .collect();
    let answered = contents().filter_map(|content| {
        let response = content.as_tool_response()?;
        let output = response
            .tool_result
            .as_ref()
            .ok()?
            .structured_content
            .as_ref()?;
        Some((*names.get(response.id.as_str())?, output))
    });
    crate::tools::fs::restore_versions(place, answered);
}

/// The method a client stops a background job with (ACP v2's "Cancelling
/// terminals"), which the runtime's ACP types do not have.
const TERMINAL_CANCEL: &str = "terminal/cancel";

/// `state`, a state update, with `session`'s running jobs as its background
/// list.
fn with_background(mut state: Value, session: &Session) -> Value {
    let jobs = session.store.jobs();
    let terminals = (jobs.running().into_iter())
        .map(|listing| serde_json::json!({ "type": "terminal", "terminalId": listing.id }));
    let children = (jobs.tasks_running().into_iter())
        .map(|(child, _)| serde_json::json!({ "type": "subagent", "sessionId": child }));
    state["background"] = Value::Array(terminals.chain(children).collect());
    state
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
