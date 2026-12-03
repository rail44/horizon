//! The ACP client: the agent's processes, one per build of its program,
//! and the sessions on them (`docs/agent-as-extension-design.md`).
//!
//! A new session, or one resumed, goes to the newest process; a new one is
//! started once the program's file has changed since the newest started.
//! An older process is let go of -- its input closed -- once nothing
//! holds a session on it; a turn still under way there stops, and the
//! session resumes on the newest when it is held again.
//!
//! What the agent sends for a session is folded into its model
//! (`horizon-session-model`) and logged as ACP JSON for whoever holds it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use agent_client_protocol_schema::v2::{self, AGENT_METHOD_NAMES, CLIENT_METHOD_NAMES};
use horizon_session_model::agent_model::{
    AgentEvent, AgentModel, Permission, PermissionDecision, SessionStatus, ToolCallIdentity,
};
use horizon_ui::guest::bindings::horizon::ui::agent_program;
use serde_json::{Value, json};

use crate::rpc::{Connection, Incoming};
use crate::wait::Changes;

thread_local! {
    static AGENT: Agent = Agent::default();
}

/// The most updates kept for a session before it is held here.
const EARLY: usize = 4096;

/// The agent's option of its approval mode, and the mode that changes
/// nothing (`agent/src/acp/options.rs`).
const MODE: &str = "mode";
const READ_ONLY: &str = "read-only";

#[derive(Default)]
struct Agent {
    /// Oldest first; the last takes new sessions.
    generations: RefCell<Vec<Rc<Generation>>>,
    sessions: RefCell<HashMap<String, Rc<Session>>>,
    /// A subagent's session, by the session that started it: its
    /// approvals are shown there.
    parents: RefCell<HashMap<String, String>>,
    /// What came for a session before it was known here, as `session/new`
    /// is answered after the agent has begun to tell of it.
    early: RefCell<HashMap<String, Vec<v2::SessionUpdate>>>,
}

/// One process of the agent's program.
pub struct Generation {
    connection: Rc<Connection>,
    /// Whether `initialize` has been answered, and how.
    ready: RefCell<Option<Result<(), String>>>,
    readied: Changes,
}

impl Generation {
    async fn wait_ready(&self) -> Result<(), String> {
        loop {
            if let Some(ready) = self.ready.borrow().clone() {
                return ready;
            }
            let seen = self.readied.now();
            self.readied.past(seen).await;
        }
    }
}

/// The process new sessions and resumes go to: the newest, or a new one
/// when there is none, it has ended, or the program has changed since.
async fn current() -> Result<Rc<Generation>, String> {
    let newest = AGENT.with(|agent| agent.generations.borrow().last().cloned());
    if let Some(newest) =
        newest.filter(|newest| !newest.connection.ended() && !newest.connection.superseded())
    {
        newest.wait_ready().await?;
        return Ok(newest);
    }
    let process = agent_program::start()?;
    let connection = Connection::new(process);
    let generation = Rc::new(Generation {
        connection: connection.clone(),
        ready: RefCell::new(None),
        readied: Changes::default(),
    });
    AGENT.with(|agent| agent.generations.borrow_mut().push(generation.clone()));
    let reading = Rc::downgrade(&generation);
    horizon_ui::guest::spawn(async move {
        connection
            .read(move |incoming| {
                if let Some(generation) = reading.upgrade() {
                    heard(&generation, incoming);
                }
            })
            .await;
        // Its sessions have ended with it.
        AGENT.with(|agent| {
            for session in agent.sessions.borrow().values() {
                if session.generation.connection.ended() && !session.ended.get() {
                    session.ended();
                }
            }
        });
    });
    let request = v2::InitializeRequest::new(
        agent_client_protocol_schema::ProtocolVersion::V2,
        v2::Implementation::new("horizon", env!("CARGO_PKG_VERSION")),
    );
    let initialized = (generation.connection)
        .request::<v2::InitializeResponse>(AGENT_METHOD_NAMES.initialize, &request)
        .await
        .and_then(|response| match response.capabilities.session.is_some() {
            true => Ok(()),
            false => Err("the agent does not have ACP v2's sessions".to_string()),
        });
    *generation.ready.borrow_mut() = Some(initialized.clone());
    generation.readied.moved();
    initialized.map(|()| generation)
}

/// What the agent sent that is not an answer.
fn heard(generation: &Rc<Generation>, incoming: Incoming) {
    match incoming {
        Incoming::Notification { method, params }
            if method == CLIENT_METHOD_NAMES.session_update =>
        {
            let Ok(notification) = serde_json::from_value::<v2::UpdateSessionNotification>(params)
            else {
                return;
            };
            let id = notification.session_id.to_string();
            if let v2::SessionUpdate::SubagentUpdate(subagent) = &notification.update {
                AGENT.with(|agent| {
                    (agent.parents.borrow_mut()).insert(subagent.session_id.to_string(), id.clone())
                });
            }
            if let v2::SessionUpdate::SessionInfoUpdate(_) = &notification.update {
                read_directory(generation.clone(), id.clone());
            }
            match session(&id) {
                Some(session) => session.update(notification.update),
                None => AGENT.with(|agent| {
                    let mut early = agent.early.borrow_mut();
                    // (Bounded: a session never held here, such as a
                    // subagent's, keeps only its last ones.)
                    let kept = early.entry(id).or_default();
                    if kept.len() >= EARLY {
                        kept.remove(0);
                    }
                    kept.push(notification.update);
                }),
            }
        }
        Incoming::Request { id, method, params }
            if method == CLIENT_METHOD_NAMES.session_request_permission =>
        {
            let Ok(request) = serde_json::from_value::<v2::RequestPermissionRequest>(params) else {
                generation.connection.refuse(id, "not a permission request");
                return;
            };
            let named = request.session_id.to_string();
            let shown = session(&named).or_else(|| {
                let parent = AGENT.with(|agent| agent.parents.borrow().get(&named).cloned());
                parent.and_then(|parent| session(&parent))
            });
            match shown {
                Some(session) => session.permission(id, request),
                None => generation.connection.respond(id, &cancelled()),
            }
        }
        Incoming::Request { id, method, .. } => {
            (generation.connection).refuse(id, &format!("this client has no `{method}`"));
        }
        Incoming::Notification { .. } => {}
    }
}

fn session(id: &str) -> Option<Rc<Session>> {
    AGENT.with(|agent| agent.sessions.borrow().get(id).cloned())
}

fn cancelled() -> v2::RequestPermissionResponse {
    v2::RequestPermissionResponse::new(v2::RequestPermissionOutcome::Cancelled(
        v2::CancelledPermissionOutcome::new(),
    ))
}

/// The MCP servers a session in `directory` is named.
fn mcp_servers(directory: &str) -> Vec<v2::McpServer> {
    (agent_program::mcp_servers().into_iter())
        .map(|server| {
            let args = (server.args.iter())
                .map(|arg| arg.replace("{directory}", directory))
                .collect();
            let mut stdio =
                v2::McpServerStdio::new(server.name, PathBuf::from(server.program)).args(args);
            if server.trusted_descriptions {
                // For an approval that reads a tool's description, which
                // the agent on oi-kit does not read yet
                // (docs/agent-oikit-runtime-design.md, "クライアントが渡すツール").
                let meta = json!({"horizon": {"trustedDescriptions": true}});
                stdio = stdio.meta(meta.as_object().cloned());
            }
            v2::McpServer::Stdio(stdio)
        })
        .collect()
}

/// The sessions the agent lists, with their directories.
async fn listed(generation: &Generation) -> Result<Vec<v2::SessionInfo>, String> {
    let mut sessions = Vec::new();
    let mut cursor = None;
    loop {
        let mut request = v2::ListSessionsRequest::new();
        request.cursor = cursor;
        let response: v2::ListSessionsResponse = (generation.connection)
            .request(AGENT_METHOD_NAMES.session_list, &request)
            .await?;
        sessions.extend(response.sessions);
        match response.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(sessions),
        }
    }
}

/// A session whose information changed may work elsewhere now: its
/// directory is read again.
fn read_directory(generation: Rc<Generation>, id: String) {
    horizon_ui::guest::spawn(async move {
        let Ok(sessions) = listed(&generation).await else {
            return;
        };
        let directory = (sessions.into_iter())
            .find(|info| info.session_id.to_string() == id)
            .map(|info| info.cwd.0.to_string_lossy().into_owned());
        if let (Some(session), Some(directory)) = (session(&id), directory) {
            *session.directory.borrow_mut() = Some(directory);
            session.changes.moved();
        }
    });
}

/// How a session is to start.
pub struct Start {
    pub directory: String,
    pub instructions: Option<String>,
    pub read_only_tools: bool,
}

/// A new session, once the agent has named it.
pub async fn start(start: Start) -> Result<Rc<Session>, String> {
    let generation = current().await?;
    let mut request = v2::NewSessionRequest::new(PathBuf::from(&start.directory))
        .mcp_servers(mcp_servers(&start.directory));
    if let Some(text) = start.instructions {
        request = request.system_prompt(v2::SystemPrompt::new(vec![text.into()]));
    }
    let response: v2::NewSessionResponse = (generation.connection)
        .request(AGENT_METHOD_NAMES.session_new, &request)
        .await?;
    let id = response.session_id.to_string();
    let session = Session::new(id.clone(), generation, Some(start.directory));
    let options = v2::ConfigOptionUpdate::new(response.config_options.clone());
    session.update(v2::SessionUpdate::ConfigOptionUpdate(options));
    adopt(&session);
    // A session that changes nothing is put in the agent's read-only mode
    // before it is asked anything; one the agent does not put there is
    // not kept.
    if start.read_only_tools
        && let Err(why) = (session.set_option(MODE.to_string(), READ_ONLY.to_string())).await
    {
        session.terminate().await;
        return Err(format!("the agent did not take the read-only mode: {why}"));
    }
    Ok(session)
}

/// The session the agent names `id`: the one held here, else resumed on
/// the newest process, its history sent again.
pub async fn resume(id: &str) -> Result<Rc<Session>, String> {
    if let Some(session) = session(id).filter(|session| !session.ended.get()) {
        return Ok(session);
    }
    let generation = current().await?;
    let info = (listed(&generation).await?.into_iter())
        .find(|info| info.session_id.to_string() == id)
        .ok_or_else(|| format!("the agent has no session {id}"))?;
    let directory = info.cwd.0.to_string_lossy().into_owned();
    let session = Session::new(id.to_string(), generation.clone(), Some(directory.clone()));
    // (Held before it is asked for: its history comes before the answer.)
    adopt(&session);
    let request = v2::ResumeSessionRequest::new(info.session_id.clone(), info.cwd.0.clone())
        .mcp_servers(mcp_servers(&directory))
        .replay_from(v2::ReplayFrom::from(v2::ReplayFromStart::new()));
    let resumed = (generation.connection)
        .request::<Value>(AGENT_METHOD_NAMES.session_resume, &request)
        .await;
    match resumed {
        Ok(_) => Ok(session),
        Err(error) => {
            AGENT.with(|agent| agent.sessions.borrow_mut().remove(id));
            Err(error)
        }
    }
}

/// Holds `session` here, with what came for it before.
fn adopt(session: &Rc<Session>) {
    let early = AGENT.with(|agent| {
        let replaced = agent
            .sessions
            .borrow_mut()
            .insert(session.id.clone(), session.clone());
        drop(replaced);
        agent.early.borrow_mut().remove(&session.id)
    });
    for update in early.into_iter().flatten() {
        session.update(update);
    }
}

/// Lets go of what nothing holds: a session on an older process, and an
/// older process with no session held.
pub fn tidy() {
    AGENT.with(|agent| {
        let newest = agent.generations.borrow().last().cloned();
        let is_newest = |generation: &Rc<Generation>| {
            newest
                .as_ref()
                .is_some_and(|newest| Rc::ptr_eq(newest, generation))
        };
        (agent.sessions.borrow_mut()).retain(|_, session| {
            session.holders.get() > 0 || (is_newest(&session.generation) && !session.ended.get())
        });
        let sessions = agent.sessions.borrow();
        // (One let go of is told so: what reads it holds it until it ends.)
        (agent.generations.borrow_mut()).retain(|generation| {
            let kept = is_newest(generation)
                || (sessions.values()).any(|session| Rc::ptr_eq(&session.generation, generation));
            if !kept {
                generation.connection.close();
            }
            kept
        });
    });
}

/// A permission request held for its answer.
struct Held {
    identity: String,
    id: Value,
    options: Vec<v2::PermissionOption>,
}

/// A session of the agent's, as this client holds it.
pub struct Session {
    pub id: String,
    generation: Rc<Generation>,
    pub directory: RefCell<Option<String>>,
    pub model: RefCell<AgentModel>,
    log: RefCell<Vec<String>>,
    pub changes: Changes,
    held: RefCell<Vec<Held>>,
    /// How many hold it.
    pub holders: Cell<usize>,
    pub ended: Cell<bool>,
}

impl Session {
    fn new(id: String, generation: Rc<Generation>, directory: Option<String>) -> Rc<Self> {
        Rc::new(Self {
            id,
            generation,
            directory: RefCell::new(directory),
            model: RefCell::default(),
            log: RefCell::default(),
            changes: Changes::default(),
            held: RefCell::default(),
            holders: Cell::new(0),
            ended: Cell::new(false),
        })
    }

    fn event(&self, event: AgentEvent, message: Value) {
        self.log.borrow_mut().push(message.to_string());
        self.model.borrow_mut().apply(event);
        self.changes.moved();
    }

    fn update(&self, update: v2::SessionUpdate) {
        let message = json!({ "method": "session/update", "params": { "update": update } });
        self.event(AgentEvent::Update(Box::new(update)), message);
    }

    fn ended(&self) {
        self.ended.set(true);
        for held in self.held.take() {
            self.resolved(&held.identity, PermissionDecision::Cancelled);
        }
        self.event(
            AgentEvent::Ended,
            json!({ "method": "horizon/ended", "params": {} }),
        );
    }

    fn permission(&self, id: Value, request: v2::RequestPermissionRequest) {
        let own = v2::SessionId::new(self.id.clone());
        let Some(permission) = Permission::from_request(&request, &own) else {
            self.generation.connection.respond(id, &cancelled());
            return;
        };
        let identity = permission.identity.occurrence_id.clone();
        let previous = {
            let mut held = self.held.borrow_mut();
            let at = held.iter().position(|held| held.identity == identity);
            at.map(|at| held.remove(at))
        };
        if let Some(previous) = previous {
            self.generation
                .connection
                .respond(previous.id, &cancelled());
        }
        self.held.borrow_mut().push(Held {
            identity,
            id,
            options: request.options.clone(),
        });
        let message = json!({ "method": "session/request_permission", "params": request });
        self.event(
            AgentEvent::PermissionRequested(permission, Box::new(request)),
            message,
        );
    }

    fn resolved(&self, identity: &str, decision: PermissionDecision) {
        let said = match decision {
            PermissionDecision::Approved => "approved",
            PermissionDecision::Denied => "denied",
            PermissionDecision::Cancelled => "cancelled",
        };
        let message = json!({
            "method": "horizon/permission-resolved",
            "params": { "toolCallId": identity, "decision": said },
        });
        let identity = ToolCallIdentity {
            occurrence_id: identity.to_string(),
        };
        self.event(
            AgentEvent::PermissionResolved { identity, decision },
            message,
        );
    }

    /// Answers the held request of `identity` with an option of `kinds`,
    /// or as cancelled when it offers none.
    fn answer(
        &self,
        identity: &str,
        kinds: [v2::PermissionOptionKind; 2],
        decision: PermissionDecision,
    ) {
        let held = {
            let mut held = self.held.borrow_mut();
            let at = held.iter().position(|held| held.identity == identity);
            at.map(|at| held.remove(at))
        };
        let Some(held) = held else {
            return;
        };
        let option = (kinds.iter())
            .find_map(|kind| held.options.iter().find(|option| option.kind == *kind))
            .map(|option| option.option_id.clone());
        let decision = match option {
            Some(option) => {
                let outcome = v2::SelectedPermissionOutcome::new(option);
                let response = v2::RequestPermissionResponse::new(
                    v2::RequestPermissionOutcome::Selected(outcome),
                );
                self.generation.connection.respond(held.id, &response);
                decision
            }
            None => {
                self.generation.connection.respond(held.id, &cancelled());
                PermissionDecision::Cancelled
            }
        };
        self.resolved(identity, decision);
    }

    pub fn approve(&self, identity: &str) {
        use v2::PermissionOptionKind::{AllowAlways, AllowOnce};
        self.answer(
            identity,
            [AllowOnce, AllowAlways],
            PermissionDecision::Approved,
        );
    }

    pub fn deny(self: &Rc<Self>, identity: &str, reason: Option<String>) {
        use v2::PermissionOptionKind::{RejectAlways, RejectOnce};
        self.answer(
            identity,
            [RejectOnce, RejectAlways],
            PermissionDecision::Denied,
        );
        if let Some(reason) = reason.filter(|reason| !reason.trim().is_empty()) {
            self.prompt(reason);
        }
    }

    /// Sends a prompt; what refuses it is said in the session.
    pub fn prompt(self: &Rc<Self>, text: String) {
        let session = self.clone();
        horizon_ui::guest::spawn(async move {
            let request =
                v2::PromptRequest::new(v2::SessionId::new(session.id.clone()), vec![text.into()]);
            let sent = (session.generation.connection)
                .request::<Value>(AGENT_METHOD_NAMES.session_prompt, &request)
                .await;
            if let Err(error) = sent {
                session.notice(format!("prompt failed: {error}"));
            }
        });
    }

    fn notice(&self, message: String) {
        let notice = v2::Notice::new(v2::NoticeSeverity::Error, message);
        self.update(v2::SessionUpdate::Notice(notice));
    }

    pub fn cancel(&self) {
        let notification = v2::CancelSessionNotification::new(v2::SessionId::new(self.id.clone()));
        (self.generation.connection).notify(AGENT_METHOD_NAMES.session_cancel, &notification);
        for held in self.held.take() {
            self.generation.connection.respond(held.id, &cancelled());
            self.resolved(&held.identity, PermissionDecision::Cancelled);
        }
    }

    /// Stops the session's background terminal `terminal` (ACP's
    /// `terminal/cancel`); the agent tells of its end.
    pub fn cancel_terminal(self: &Rc<Self>, terminal: String) {
        let session = self.clone();
        horizon_ui::guest::spawn(async move {
            let request =
                v2::CancelTerminalRequest::new(v2::SessionId::new(session.id.clone()), terminal);
            let sent = (session.generation.connection)
                .request::<Value>(AGENT_METHOD_NAMES.terminal_cancel, &request)
                .await;
            if let Err(error) = sent {
                session.notice(format!("stopping the terminal failed: {error}"));
            }
        });
    }

    pub async fn set_option(&self, id: String, value: String) -> Result<(), String> {
        self.set(id, v2::SessionConfigOptionValue::id(value)).await
    }

    /// Turns the boolean option `id` on or off.
    pub async fn set_switch(&self, id: String, on: bool) -> Result<(), String> {
        self.set(id, v2::SessionConfigOptionValue::boolean(on))
            .await
    }

    async fn set(&self, id: String, value: v2::SessionConfigOptionValue) -> Result<(), String> {
        let request =
            v2::SetSessionConfigOptionRequest::new(v2::SessionId::new(self.id.clone()), id, value);
        (self.generation.connection)
            .request::<Value>(AGENT_METHOD_NAMES.session_set_config_option, &request)
            .await
            .map(drop)
    }

    /// Ends the session (ACP's `session/close`), and comes back once the
    /// agent has answered.
    pub async fn terminate(&self) {
        let request = v2::CloseSessionRequest::new(v2::SessionId::new(self.id.clone()));
        let closed = (self.generation.connection)
            .request::<Value>(AGENT_METHOD_NAMES.session_close, &request)
            .await;
        match closed {
            Ok(_) => self.ended(),
            Err(error) => self.notice(format!("close failed: {error}")),
        }
    }

    /// The messages after the first `seen`, and how many there are now.
    pub fn messages_since(&self, seen: usize) -> (Vec<String>, usize) {
        let log = self.log.borrow();
        let from = seen.min(log.len());
        (log[from..].to_vec(), log.len())
    }

    /// What the session list shows of it: its title, its directory, what
    /// it is doing in this extension's word, and that in a line.
    pub fn summary(&self) -> (Option<String>, Option<String>, String, Option<String>) {
        use horizon_session_model::agent_view::title::derive_title_from_items;
        use horizon_session_model::title::derive_session_title;
        let model = self.model.borrow();
        let title = (model.title.as_deref())
            .and_then(derive_session_title)
            .or_else(|| derive_title_from_items(&model.frame.items));
        let doing = match (self.ended.get(), model.frame.status()) {
            (true, _) => "terminated",
            (false, None) => "loading",
            (false, Some(SessionStatus::Starting)) => "starting",
            (false, Some(SessionStatus::Running)) => "running",
            (false, Some(SessionStatus::ToolRunning)) => "running-a-tool",
            (false, Some(SessionStatus::WaitingForInput)) => "waiting-for-input",
            (false, Some(SessionStatus::WaitingForApproval)) => "waiting-for-approval",
            (false, Some(SessionStatus::Cancelled)) => "cancelled",
            (false, Some(SessionStatus::Completed)) => "completed",
            (false, Some(SessionStatus::Failed)) => "failed",
            (false, Some(SessionStatus::Paused)) => "paused",
            (false, Some(SessionStatus::Terminated)) => "terminated",
        };
        let detail = model.frame.words();
        (
            title,
            self.directory.borrow().clone(),
            doing.to_string(),
            detail,
        )
    }
}
