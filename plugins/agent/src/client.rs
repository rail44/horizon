//! The ACP client: each agent's processes, one per build of its program,
//! and the sessions on them (`docs/agent-as-extension-design.md`).
//!
//! A session is of one of the agents the shell gives (Horizon's own
//! first, then the configuration's). A new session of an agent, or one
//! resumed, goes to that agent's newest process; a new one is started once
//! the program's file has changed since the newest started. An older
//! process is let go of -- its input closed -- once nothing holds a
//! session on it; a turn still under way there stops, and the session
//! resumes on the newest when it is held again.
//!
//! The workspace knows a session by the agent's own id when that is a
//! UUID, else by one made from the agent's name and its own ([`known`]);
//! a session resumed by that id is looked for among the agents' sessions,
//! Horizon's own first.
//!
//! What the agent sends for a session is folded into its model
//! (`horizon-session-model`) and logged as ACP JSON for whoever holds it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use agent_client_protocol_schema::v2::{self, AGENT_METHOD_NAMES, CLIENT_METHOD_NAMES};
use horizon_session_model::agent_display::local;
use horizon_session_model::agent_model::{
    AgentEvent, AgentModel, OptionValue, Permission, PermissionDecision, ToolCallIdentity,
};
use horizon_ui::guest::bindings::horizon::ui::{agent_program, process};
use serde_json::{Value, json};

use crate::rpc::{self, Connection, Incoming};
use crate::summary::Summary;
use crate::surfaces::Surfaces;
use crate::wait::{Changes, Doing};

thread_local! {
    static AGENT: Agent = Agent::default();
}

/// The most updates kept for a session before it is held here.
const EARLY: usize = 4096;

/// The agent's option of its approval mode, and the mode that changes
/// nothing (`agent/src/acp/options.rs`).
const MODE: &str = "mode";
const READ_ONLY: &str = "read-only";

/// The namespace of the ids made for sessions their agents name by what
/// is not a UUID.
const NAMESPACE: uuid::Uuid = uuid::Uuid::from_u128(0x6d1f_3c2a_9b4e_4f7a_8c05_2e91_b7d4_a36c);

/// The id the workspace knows the session the agent `agent` names `own`
/// by: `own` when it is a UUID, else one made from the two, the same every
/// run.
pub fn known(agent: &str, own: &str) -> String {
    match uuid::Uuid::parse_str(own) {
        Ok(id) => id.hyphenated().to_string(),
        Err(_) => uuid::Uuid::new_v5(&NAMESPACE, format!("{agent}\n{own}").as_bytes())
            .hyphenated()
            .to_string(),
    }
}

#[derive(Default)]
struct Agent {
    /// Each agent's processes, by its name, oldest first; the last takes
    /// new sessions.
    generations: RefCell<HashMap<String, Vec<Rc<Generation>>>>,
    /// The agents being started, by their names.
    starting: Doing<String, Result<Rc<Generation>, String>>,
    /// By the workspace's id.
    sessions: RefCell<HashMap<String, Rc<Session>>>,
    /// The sessions being resumed, by the workspace's id.
    resuming: Doing<String, Result<Option<Rc<Session>>, String>>,
    /// A subagent's session, by the session that started it, both by the
    /// workspace's id: its approvals are shown there.
    parents: RefCell<HashMap<String, String>>,
    /// What came for a session before it was known here, by the
    /// workspace's id, as `session/new` is answered after the agent has
    /// begun to tell of it.
    early: RefCell<HashMap<String, Vec<v2::SessionUpdate>>>,
    /// The workspace's id of the session whose MCP servers were given
    /// each token: they are named before the agent names the session.
    tokens: RefCell<HashMap<String, String>>,
}

/// What a prompt carries besides its text.
pub enum Carried {
    /// A file, by the directory it is under and its path from there.
    File { directory: String, path: String },
    /// An image, by its media type and its bytes in base64.
    Image { mime_type: String, data: String },
}

/// The most bytes of a file whose text is embedded in a prompt: a larger
/// one is linked to.
const TEXT_MOST: u64 = 256 << 10;

/// The most bytes of an image file sent in a prompt: what an image pasted
/// may be.
const IMAGE_MOST: u64 = 16 << 20;

/// One process of an agent's program.
pub struct Generation {
    /// The agent's name.
    agent: String,
    connection: Rc<Connection>,
    /// Whether `initialize` has been answered, and how.
    ready: RefCell<Option<Result<(), String>>>,
    readied: Changes,
    /// What its sessions take, as `initialize`'s answer advertised it.
    takes: RefCell<v2::SessionCapabilities>,
}

impl Generation {
    /// Whether the agent takes stdio MCP servers for its sessions: only
    /// then are they sent.
    fn takes_stdio_mcp(&self) -> bool {
        (self.takes.borrow().mcp.as_ref()).is_some_and(|mcp| mcp.stdio.is_some())
    }

    /// Whether the agent tells the options of a session not made, and
    /// takes them as one starts (`session.options`).
    fn takes_options(&self) -> bool {
        self.takes.borrow().options.is_some()
    }

    /// The MCP servers a session in `directory` is given, told apart by
    /// `token`, and a warning naming those it is not, when the agent takes
    /// none.
    fn mcp_servers(&self, directory: &str, token: &str) -> (Vec<v2::McpServer>, Option<String>) {
        let servers = mcp_servers(directory, token);
        if servers.is_empty() || self.takes_stdio_mcp() {
            return (servers, None);
        }
        let names: Vec<String> = (servers.iter())
            .filter_map(|server| match server {
                v2::McpServer::Stdio(stdio) => Some(stdio.name.clone()),
                _ => None,
            })
            .collect();
        let left = format!(
            "MCP servers not given: the agent does not take stdio MCP servers ({})",
            names.join(", ")
        );
        (Vec::new(), Some(left))
    }
}

impl Generation {
    /// The workspace's id of the session this agent names `own`.
    fn known(&self, own: &str) -> String {
        known(&self.agent, own)
    }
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

/// The newest process of the agent `name`, if it has one.
fn newest(name: &str) -> Option<Rc<Generation>> {
    AGENT.with(|agent| (agent.generations.borrow().get(name)).and_then(|all| all.last().cloned()))
}

/// The newest process of the agent `name`, where it goes on and its
/// program has not changed since.
async fn running(name: &str) -> Option<Rc<Generation>> {
    let newest = newest(name).filter(|newest| !newest.connection.ended())?;
    (!newest.connection.superseded().await).then_some(newest)
}

/// The process of the agent `name` new sessions and resumes go to.
///
/// An agent is being started, running, or neither. Being started, whoever
/// asks is given how that start ends, failed or not: a start waits on its
/// person and on what is downloaded, and the sessions asked for meanwhile
/// (a workspace restoring its sessions asks for each at once) are of the
/// process it starts, or are told why there is none. Running, it is its
/// newest process. Neither -- never started, its last start failed, its
/// process has ended or its program has changed since -- it is started
/// now.
async fn current(name: &str) -> Result<Rc<Generation>, String> {
    let starting = AGENT.with(|agent| agent.starting.clone());
    if !starting.going(&name.to_string())
        && let Some(running) = running(name).await
    {
        running.wait_ready().await?;
        return Ok(running);
    }
    let name = name.to_string();
    (starting.once(name.clone(), move || start_agent(name))).await
}

/// A new process of the agent `name`, once it has answered `initialize`.
async fn start_agent(name: String) -> Result<Rc<Generation>, String> {
    let name = name.as_str();
    let agent = (crate::agents::agents().into_iter())
        .find(|agent| agent.name == name)
        .ok_or_else(|| format!("no agent is named `{name}`"))?;
    let command = match &agent.registry {
        Some(id) => crate::registry::command(name, id).await?,
        None => agent.command,
    };
    let process = process::start(name.to_string(), command, true).await?;
    let connection = Connection::new(process);
    let generation = Rc::new(Generation {
        agent: name.to_string(),
        connection: connection.clone(),
        ready: RefCell::new(None),
        readied: Changes::default(),
        takes: RefCell::default(),
    });
    AGENT.with(|agent| {
        (agent.generations.borrow_mut().entry(name.to_string()))
            .or_default()
            .push(generation.clone())
    });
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
        .and_then(|response| {
            if response.protocol_version != agent_client_protocol_schema::ProtocolVersion::V2 {
                return Err(format!(
                    "the agent speaks ACP {}, not 2",
                    serde_json::to_value(response.protocol_version).unwrap_or_default()
                ));
            }
            match response.capabilities.session {
                Some(takes) => {
                    *generation.takes.borrow_mut() = takes;
                    Ok(())
                }
                None => Err("the agent does not have ACP v2's sessions".to_string()),
            }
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
            let id = generation.known(&notification.session_id.to_string());
            if let v2::SessionUpdate::SubagentUpdate(subagent) = &notification.update {
                let child = generation.known(&subagent.session_id.to_string());
                AGENT.with(|agent| (agent.parents.borrow_mut()).insert(child, id.clone()));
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
                let refused = "not a permission request";
                (generation.connection).refuse(id, rpc::INVALID_PARAMS, refused);
                return;
            };
            let named = generation.known(&request.session_id.to_string());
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
            let refused = format!("this client has no `{method}`");
            (generation.connection).refuse(id, rpc::METHOD_NOT_FOUND, &refused);
        }
        // A request the agent no longer waits on: one answered, or not
        // one of the permission requests held, is let be.
        Incoming::Notification { method, params } if method == "$/cancel_request" => {
            let Some(id) = params.get("requestId") else {
                return;
            };
            let sessions: Vec<Rc<Session>> =
                AGENT.with(|agent| agent.sessions.borrow().values().cloned().collect());
            for session in sessions {
                if Rc::ptr_eq(&session.generation, generation) && session.withdrawn(id) {
                    return;
                }
            }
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

/// A token for the MCP servers of one session.
fn new_token() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The workspace's id of the session whose MCP servers were given
/// `token`.
pub fn session_of(token: &str) -> Option<String> {
    AGENT.with(|agent| agent.tokens.borrow().get(token).cloned())
}

/// Keeps that the MCP servers of the session `id` were given `token`.
fn given(token: String, id: &str) {
    AGENT.with(|agent| agent.tokens.borrow_mut().insert(token, id.to_string()));
}

/// The MCP servers a session in `directory` is named, its token `token`.
fn mcp_servers(directory: &str, token: &str) -> Vec<v2::McpServer> {
    (agent_program::mcp_servers().into_iter())
        .map(|server| {
            let args = (server.args.iter())
                .map(|arg| {
                    arg.replace("{directory}", directory)
                        .replace("{token}", token)
                })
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

/// What a session of an agent would start with, before there is one.
pub struct Offered {
    pub options: Vec<v2::SessionConfigOption>,
    pub commands: Vec<v2::AvailableCommand>,
}

/// What a session of the agent `agent` in `directory` would start with
/// (ACP's `session/options`): nothing, for an agent that does not tell it
/// of a session not made.
pub async fn offered(agent: &str, directory: &str) -> Result<Offered, String> {
    let generation = current(agent).await?;
    if !generation.takes_options() {
        return Ok(Offered {
            options: Vec::new(),
            commands: Vec::new(),
        });
    }
    let request = v2::SessionOptionsRequest::new(PathBuf::from(directory));
    let response: v2::SessionOptionsResponse = (generation.connection)
        .request(AGENT_METHOD_NAMES.session_options, &request)
        .await?;
    Ok(Offered {
        options: response.config_options,
        commands: response.available_commands,
    })
}

/// Whether the agent `agent` takes images in a prompt, as its newest
/// process said; `false` while it has none.
pub fn takes_images(agent: &str) -> bool {
    newest(agent).is_some_and(|generation| {
        let takes = generation.takes.borrow();
        (takes.prompt.as_ref()).is_some_and(|prompt| prompt.image.is_some())
    })
}

pub use horizon_session_model::agent_display::past::Past;

/// The sessions the agent `agent` lists in `directory`, in its order, each
/// by the workspace's id of it.
pub async fn past(agent: &str, directory: &str) -> Result<Vec<Past>, String> {
    let generation = current(agent).await?;
    let sessions = listed(&generation, Some(directory)).await?;
    Ok((sessions.into_iter())
        // (An agent that does not read the `cwd` lists every directory's.)
        .filter(|info| info.cwd.0 == std::path::Path::new(directory))
        .map(|info| Past {
            id: generation.known(&info.session_id.to_string()),
            title: info.title,
            updated_at: info.updated_at,
        })
        .collect())
}

/// The sessions the agent lists, with their directories: those in
/// `within`, where one is named.
async fn listed(
    generation: &Generation,
    within: Option<&str>,
) -> Result<Vec<v2::SessionInfo>, String> {
    let mut sessions = Vec::new();
    let mut cursor = None;
    loop {
        let within = within.map(|within| v2::AbsolutePath::from(PathBuf::from(within)));
        let mut request = v2::ListSessionsRequest::new().cwd(within);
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
        let Ok(sessions) = listed(&generation, None).await else {
            return;
        };
        let directory = (sessions.into_iter())
            .find(|info| generation.known(&info.session_id.to_string()) == id)
            .map(|info| info.cwd.0.to_string_lossy().into_owned());
        if let (Some(session), Some(directory)) = (session(&id), directory) {
            *session.directory.borrow_mut() = Some(directory);
            session.changes.moved();
        }
    });
}

/// How a session is to start.
pub struct Start {
    /// The agent it is of; none, the default.
    pub agent: Option<String>,
    pub directory: String,
    pub read_only_tools: bool,
    /// What its options are set to as it starts (`configOptions`), for an
    /// agent that takes them.
    pub options: Vec<v2::InitialSessionConfigOption>,
}

/// A new session, once the agent has named it.
pub async fn start(start: Start) -> Result<Rc<Session>, String> {
    let agent = start.agent.unwrap_or_else(crate::agents::default_agent);
    let generation = current(&agent).await?;
    let token = new_token();
    let (servers, left) = generation.mcp_servers(&start.directory, &token);
    let mut request =
        v2::NewSessionRequest::new(PathBuf::from(&start.directory)).mcp_servers(servers);
    if generation.takes_options() {
        request = request.config_options(start.options);
    }
    let response: v2::NewSessionResponse = (generation.connection)
        .request(AGENT_METHOD_NAMES.session_new, &request)
        .await?;
    let own = response.session_id.to_string();
    let session = Session::new(own, generation, Some(start.directory));
    given(token, &session.id);
    let options = v2::ConfigOptionUpdate::new(response.config_options.clone());
    session.update(v2::SessionUpdate::ConfigOptionUpdate(options));
    session.offered(response.available_commands);
    adopt(&session);
    session.surfaces.follow();
    if let Some(left) = left {
        session.warn(left);
    }
    // A session that changes nothing is put in the agent's read-only mode
    // before it is asked anything; one the agent does not put there is
    // not kept.
    if start.read_only_tools {
        // (Only an option the agent offers is set.)
        let offered = (session.model.borrow().options.iter()).any(|option| {
            option.config_id == MODE
                && matches!(&option.value, OptionValue::Select { choices, .. }
                    if choices.iter().any(|choice| choice.value == READ_ONLY))
        });
        let set = match offered {
            true => {
                session
                    .set_option(MODE.to_string(), READ_ONLY.to_string())
                    .await
            }
            false => Err("it offers no read-only mode".to_string()),
        };
        if let Err(why) = set {
            session.terminate().await;
            return Err(format!("the agent did not take the read-only mode: {why}"));
        }
    }
    Ok(session)
}

/// The session the workspace knows as `id` ([`find`]), or why it is not
/// held here.
pub async fn resume(id: &str) -> Result<Rc<Session>, String> {
    (find(id).await?).ok_or_else(|| format!("no agent has the session {id}"))
}

/// The session the workspace knows as `id`, where it is held here and has
/// not ended: one being resumed is waited for. A session held nowhere is
/// not resumed for this, and is given as not running.
pub async fn held(id: &str) -> Result<Rc<Session>, String> {
    let missing = format!("the session {id} is not running");
    let resuming = AGENT.with(|agent| agent.resuming.clone());
    let waiting = id.to_string();
    if resuming.going(&waiting) {
        let fallback = missing.clone();
        let resumed = resuming
            .once(waiting, move || async move { Err(fallback) })
            .await;
        if let Ok(Some(session)) = resumed
            && !session.ended.get()
        {
            return Ok(session);
        }
        return Err(missing);
    }
    match session(id).filter(|session| !session.ended.get()) {
        Some(session) => Ok(session),
        None => Err(missing),
    }
}

/// The session the workspace knows as `id`: the one held here, else
/// resumed on the newest process of the agent that lists it (each asked
/// in turn, Horizon's own first), its history sent again. None: every
/// agent was asked, and none has it.
pub async fn find(id: &str) -> Result<Option<Rc<Session>>, String> {
    let (resuming, id) = (AGENT.with(|agent| agent.resuming.clone()), id.to_string());
    if !resuming.going(&id)
        && let Some(session) = session(&id).filter(|session| !session.ended.get())
    {
        return Ok(Some(session));
    }
    (resuming.once(id.clone(), move || find_and_resume(id))).await
}

async fn find_and_resume(id: String) -> Result<Option<Rc<Session>>, String> {
    let id = id.as_str();
    let mut refused = Vec::new();
    for agent in crate::agents::agents() {
        let listed = match current(&agent.name).await {
            Ok(generation) => listed(&generation, None).await.map(|all| (generation, all)),
            Err(error) => Err(error),
        };
        match listed {
            Ok((generation, all)) => {
                let info = (all.into_iter())
                    .find(|info| generation.known(&info.session_id.to_string()) == id);
                if let Some(info) = info {
                    return resume_on(generation, info).await.map(Some);
                }
            }
            Err(error) => refused.push(format!("{}: {error}", agent.name)),
        }
    }
    match refused.is_empty() {
        true => Ok(None),
        false => Err(format!(
            "no agent asked has the session {id}, and not every one could be ({})",
            refused.join("; ")
        )),
    }
}

/// The session `info` its agent's process `generation` lists, resumed
/// there.
async fn resume_on(
    generation: Rc<Generation>,
    info: v2::SessionInfo,
) -> Result<Rc<Session>, String> {
    let directory = info.cwd.0.to_string_lossy().into_owned();
    let own = info.session_id.to_string();
    let session = Session::new(own, generation.clone(), Some(directory.clone()));
    let id = session.id.clone();
    if let Some(title) = info.title {
        session.update(v2::SessionUpdate::SessionInfoUpdate(
            v2::SessionInfoUpdate::new().title(title),
        ));
    }
    // (Held before it is asked for: its history comes before the answer.)
    adopt(&session);
    let token = new_token();
    let (servers, left) = generation.mcp_servers(&directory, &token);
    given(token, &id);
    let request = v2::ResumeSessionRequest::new(info.session_id.clone(), info.cwd.0.clone())
        .mcp_servers(servers)
        .replay_from(v2::ReplayFrom::from(v2::ReplayFromStart::new()));
    let resumed = (generation.connection)
        .request::<Value>(AGENT_METHOD_NAMES.session_resume, &request)
        .await;
    match resumed {
        Ok(answer) => {
            // (An answer that does not read as one leaves the session as
            // its updates made it.)
            if let Ok(answer) = serde_json::from_value::<v2::ResumeSessionResponse>(answer) {
                // Its options, whole, as the answer has them.
                let options = v2::ConfigOptionUpdate::new(answer.config_options);
                session.update(v2::SessionUpdate::ConfigOptionUpdate(options));
                session.offered(answer.available_commands);
            }
            session.surfaces.follow();
            if let Some(left) = left {
                session.warn(left);
            }
            Ok(session)
        }
        Err(error) => {
            AGENT.with(|agent| agent.sessions.borrow_mut().remove(&id));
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

/// Lets go of what nothing holds: a session on an older process of its
/// agent, and an older process with no session held.
pub fn tidy() {
    AGENT.with(|agent| {
        let is_newest = |generation: &Rc<Generation>| {
            (agent.generations.borrow().get(&generation.agent))
                .and_then(|all| all.last())
                .is_some_and(|newest| Rc::ptr_eq(newest, generation))
        };
        (agent.sessions.borrow_mut()).retain(|_, session| {
            session.holders.get() > 0 || (is_newest(&session.generation) && !session.ended.get())
        });
        let sessions = agent.sessions.borrow();
        // (One let go of is told so: what reads it holds it until it ends.)
        for all in agent.generations.borrow_mut().values_mut() {
            let newest = all.last().cloned();
            all.retain(|generation| {
                let kept = newest
                    .as_ref()
                    .is_some_and(|newest| Rc::ptr_eq(newest, generation))
                    || (sessions.values())
                        .any(|session| Rc::ptr_eq(&session.generation, generation));
                if !kept {
                    generation.connection.close();
                }
                kept
            });
        }
    });
}

/// A permission request held for its answer.
struct Held {
    identity: String,
    id: Value,
    options: Vec<v2::PermissionOption>,
    /// Asked by a subagent of the session, not the session itself.
    child: bool,
}

/// A session of an agent's, as this client holds it.
pub struct Session {
    /// What the workspace, and whoever holds it, knows it by ([`known`]).
    pub id: String,
    /// What its agent names it by.
    own: v2::SessionId,
    generation: Rc<Generation>,
    pub directory: RefCell<Option<String>>,
    pub model: RefCell<AgentModel>,
    log: RefCell<Vec<String>>,
    pub changes: Changes,
    held: RefCell<Vec<Held>>,
    /// How many hold it.
    pub holders: Cell<usize>,
    pub ended: Cell<bool>,
    /// What its agent showed.
    pub surfaces: Surfaces,
}

impl Session {
    pub(crate) fn agent_name(&self) -> &str {
        &self.generation.agent
    }

    /// The session its agent's process `generation` names `own`.
    fn new(own: String, generation: Rc<Generation>, directory: Option<String>) -> Rc<Self> {
        Rc::new(Self {
            id: generation.known(&own),
            model: RefCell::new(AgentModel::of_session(own.clone())),
            own: v2::SessionId::new(own),
            generation,
            directory: RefCell::new(directory),
            log: RefCell::default(),
            changes: Changes::default(),
            held: RefCell::default(),
            holders: Cell::new(0),
            ended: Cell::new(false),
            surfaces: Surfaces::new(),
        })
    }

    fn event(&self, event: AgentEvent, message: Value) {
        self.log.borrow_mut().push(message.to_string());
        self.model.borrow_mut().apply(event);
        self.changes.moved();
    }

    fn update(&self, update: v2::SessionUpdate) {
        let message = json!({ "method": "session/update", "params": { "update": update } });
        let call = match &update {
            v2::SessionUpdate::ToolCallUpdate(call) => Some(call.tool_call_id.to_string()),
            _ => None,
        };
        let is_state = matches!(update, v2::SessionUpdate::StateUpdate(_));
        self.log.borrow_mut().push(message.to_string());
        self.model
            .borrow_mut()
            .apply(AgentEvent::Update(Box::new(update)));
        // (Before whoever follows the session is told: a turn drawn has the
        // surfaces its calls showed.)
        if let Some(call) = call {
            self.surfaces.called(&call, &self.model.borrow());
        }
        if is_state {
            self.surfaces.rested(&self.model.borrow());
        }
        self.changes.moved();
    }

    /// The commands an answer to `session/new` or `session/resume` says
    /// the agent offers. An agent that lists them in its updates alone
    /// leaves the answer's list empty, which takes nothing away.
    fn offered(&self, commands: Vec<v2::AvailableCommand>) {
        if !commands.is_empty() {
            let update = v2::AvailableCommandsUpdate::new(commands);
            self.update(v2::SessionUpdate::AvailableCommandsUpdate(update));
        }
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
        let Some(permission) = Permission::from_request(&request, &self.own, &id) else {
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
            id: id.clone(),
            options: request.options.clone(),
            child: request.session_id != self.own,
        });
        // The log names this session as its readers know it: by the
        // workspace's id (a subagent's request keeps its own).
        let mut logged = request.clone();
        if logged.session_id == self.own {
            logged.session_id = v2::SessionId::new(self.id.clone());
        }
        let message = json!({ "method": "session/request_permission", "id": id, "params": logged });
        self.event(
            AgentEvent::PermissionRequested(permission, Box::new(request)),
            message,
        );
    }

    fn resolved(&self, identity: &str, decision: PermissionDecision) {
        let message = json!({
            "method": "horizon/permission-resolved",
            "params": { "toolCallId": identity, "decision": decision },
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
    ) -> bool {
        let held = {
            let mut held = self.held.borrow_mut();
            let at = held.iter().position(|held| held.identity == identity);
            at.map(|at| held.remove(at))
        };
        let Some(held) = held else {
            return false;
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
        true
    }

    /// Answers the held request of `identity` with the option the agent
    /// offered as `option`; an option it did not offer answers nothing.
    pub fn choose(&self, identity: &str, option: &str) {
        let held = {
            let mut held = self.held.borrow_mut();
            let at = held.iter().position(|held| {
                held.identity == identity
                    && held
                        .options
                        .iter()
                        .any(|offered| offered.option_id.to_string() == option)
            });
            at.map(|at| held.remove(at))
        };
        let Some(held) = held else {
            return;
        };
        let kind = (held.options.iter())
            .find(|offered| offered.option_id.to_string() == option)
            .map(|offered| offered.kind.clone());
        let decision = match kind {
            Some(v2::PermissionOptionKind::RejectOnce | v2::PermissionOptionKind::RejectAlways) => {
                PermissionDecision::Denied
            }
            _ => PermissionDecision::Approved,
        };
        let outcome = v2::SelectedPermissionOutcome::new(option.to_string());
        let response =
            v2::RequestPermissionResponse::new(v2::RequestPermissionOutcome::Selected(outcome));
        self.generation.connection.respond(held.id, &response);
        self.resolved(identity, decision);
    }

    /// Answers the held request of `identity` as approved; `false` where
    /// nothing waits under it.
    pub fn approve(&self, identity: &str) -> bool {
        use v2::PermissionOptionKind::{AllowAlways, AllowOnce};
        self.answer(
            identity,
            [AllowOnce, AllowAlways],
            PermissionDecision::Approved,
        )
    }

    /// Answers the held request of `identity` as denied, and sends `reason`
    /// after it; `false` where nothing waits under it.
    pub fn deny(self: &Rc<Self>, identity: &str, reason: Option<String>) -> bool {
        use v2::PermissionOptionKind::{RejectAlways, RejectOnce};
        let answered = self.answer(
            identity,
            [RejectOnce, RejectAlways],
            PermissionDecision::Denied,
        );
        if answered && let Some(reason) = reason.filter(|reason| !reason.trim().is_empty()) {
            self.prompt(reason);
        }
        answered
    }

    /// Whether the agent takes images in a prompt: only then is one sent.
    pub fn takes_images(&self) -> bool {
        let takes = self.generation.takes.borrow();
        (takes.prompt.as_ref()).is_some_and(|prompt| prompt.image.is_some())
    }

    /// Whether the agent takes files embedded in a prompt: only then is a
    /// file's text sent, and a link to it otherwise.
    fn takes_embedded(&self) -> bool {
        let takes = self.generation.takes.borrow();
        (takes.prompt.as_ref()).is_some_and(|prompt| prompt.embedded_context.is_some())
    }

    /// The block of a prompt the file at `path` under `directory` is: an
    /// image, where it is one and the agent takes images; its text, where
    /// the agent takes files embedded; a link to it otherwise, and where
    /// it is too large, is not text, or cannot be read.
    async fn file_block(&self, directory: &str, path: &str) -> v2::ContentBlock {
        use base64::Engine;
        use horizon_ui::guest::{finder, read_under};

        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let uri = local::url(&format!("{}/{path}", directory.trim_end_matches('/')));
        let link =
            || v2::ContentBlock::ResourceLink(v2::ResourceLink::new(name.clone(), uri.clone()));
        // (Read under the session's directory, which holds every path
        // under it.)
        let read = async |most: u64| {
            let directory = (finder::directory(self.id.clone()).await).map_err(drop)?;
            read_under(&directory, path, most).await.map_err(drop)
        };
        if let Some(mime_type) = local::image_type(&name) {
            if !self.takes_images() {
                return link();
            }
            return match read(IMAGE_MOST).await {
                Ok(bytes) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    let image = v2::ImageContent::new(data, mime_type).uri(uri.clone());
                    v2::ContentBlock::Image(image)
                }
                Err(_) => link(),
            };
        }
        if !self.takes_embedded() {
            return link();
        }
        match read(TEXT_MOST).await.map(String::from_utf8) {
            Ok(Ok(text)) => v2::ContentBlock::Resource(v2::EmbeddedResource::new(
                v2::EmbeddedResourceResource::TextResourceContents(v2::TextResourceContents::new(
                    text,
                    uri.clone(),
                )),
            )),
            _ => link(),
        }
    }

    /// Sends a prompt; what refuses it is said in the session.
    pub fn prompt(self: &Rc<Self>, text: String) {
        self.prompt_with(text, Vec::new());
    }

    /// Sends a prompt of `text` and what it carries; what refuses it is
    /// said in the session.
    pub fn prompt_with(self: &Rc<Self>, text: String, carried: Vec<Carried>) {
        let session = self.clone();
        horizon_ui::guest::spawn(async move {
            // (Said in the session.)
            let _ = session.prompted(text, carried).await;
        });
    }

    /// Sends a prompt of `text` now, not waiting for the agent to take it:
    /// what waits for its answer, saying in the session what refused it.
    /// `None` where it could not be sent, which is said in the session too.
    pub fn prompt_sent(
        self: &Rc<Self>,
        text: String,
    ) -> Option<impl std::future::Future<Output = ()> + 'static> {
        let blocks: Vec<v2::ContentBlock> = vec![text.into()];
        let request = v2::PromptRequest::new(self.own.clone(), blocks);
        match (self.generation.connection).begin(AGENT_METHOD_NAMES.session_prompt, &request) {
            Ok(answered) => {
                let session = self.clone();
                Some(async move {
                    if let Err(error) = answered.take().await {
                        session.notice(format!("prompt failed: {}", error.message));
                    }
                })
            }
            Err(error) => {
                self.notice(format!("prompt failed: {}", error.message));
                None
            }
        }
    }

    /// Sends a prompt of `text` and what it carries, and comes back once
    /// the agent has taken it; what refuses it is said in the session too.
    pub async fn prompted(&self, text: String, carried: Vec<Carried>) -> Result<(), String> {
        let mut blocks: Vec<v2::ContentBlock> = Vec::new();
        if !text.is_empty() || carried.is_empty() {
            blocks.push(text.into());
        }
        for carried in carried {
            blocks.push(match carried {
                Carried::File { directory, path } => self.file_block(&directory, &path).await,
                Carried::Image { mime_type, data } => {
                    v2::ContentBlock::Image(v2::ImageContent::new(data, mime_type))
                }
            });
        }
        let request = v2::PromptRequest::new(self.own.clone(), blocks);
        let sent = (self.generation.connection)
            .request::<Value>(AGENT_METHOD_NAMES.session_prompt, &request)
            .await;
        if let Err(error) = &sent {
            self.notice(format!("prompt failed: {error}"));
        }
        sent.map(|_| ())
    }

    /// Says in the session what went wrong.
    pub fn notice(&self, message: String) {
        let notice = v2::Notice::new(v2::NoticeSeverity::Error, message);
        self.update(v2::SessionUpdate::Notice(notice));
    }

    /// Says in the session what it goes on without.
    fn warn(&self, message: String) {
        let notice = v2::Notice::new(v2::NoticeSeverity::Warning, message);
        self.update(v2::SessionUpdate::Notice(notice));
    }

    pub fn cancel(&self) {
        let notification = v2::CancelSessionNotification::new(self.own.clone());
        (self.generation.connection).notify(AGENT_METHOD_NAMES.session_cancel, &notification);
        // Its calls are shown cancelled from now (ACP's "preemptively mark").
        let message = json!({ "method": "horizon/cancel-sent", "params": {} });
        self.event(AgentEvent::CancelSent, message);
        // The requests of the work cancelled are answered cancelled; a
        // subagent's, and one for work in the background, stay open (ACP:
        // `session/cancel` does not cover them).
        let held = self.held.take();
        let (cancelled_work, open): (Vec<Held>, Vec<Held>) = held
            .into_iter()
            .partition(|held| !held.child && !self.model.borrow().in_background(&held.identity));
        *self.held.borrow_mut() = open;
        for held in cancelled_work {
            self.generation.connection.respond(held.id, &cancelled());
            self.resolved(&held.identity, PermissionDecision::Cancelled);
        }
    }

    /// The agent no longer waits for the answer to its request `id`
    /// (`$/cancel_request`): its prompt goes, answered cancelled. Whether
    /// it was this session's is told by the id.
    fn withdrawn(&self, id: &Value) -> bool {
        let held = {
            let mut held = self.held.borrow_mut();
            let at = held.iter().position(|held| held.id == *id);
            at.map(|at| held.remove(at))
        };
        let Some(held) = held else {
            return false;
        };
        self.generation.connection.respond(held.id, &cancelled());
        self.resolved(&held.identity, PermissionDecision::Cancelled);
        true
    }

    /// Stops the session's background terminal `terminal` (ACP's
    /// `terminal/cancel`); the agent tells of its end.
    pub fn cancel_terminal(self: &Rc<Self>, terminal: String) {
        let session = self.clone();
        horizon_ui::guest::spawn(async move {
            let request = v2::CancelTerminalRequest::new(session.own.clone(), terminal);
            let sent = (session.generation.connection)
                .request::<Value>(AGENT_METHOD_NAMES.terminal_cancel, &request)
                .await;
            if let Err(error) = sent {
                session.notice(format!("stopping the terminal failed: {error}"));
            }
        });
    }

    /// Stops the session's child `child` (ACP's `session/cancel` on the
    /// child, which the agent lets the client send while it runs).
    pub fn cancel_child(&self, child: String) {
        let notification = v2::CancelSessionNotification::new(v2::SessionId::new(child));
        (self.generation.connection).notify(AGENT_METHOD_NAMES.session_cancel, &notification);
    }

    pub async fn set_option(&self, id: String, value: String) -> Result<(), String> {
        self.set(id, v2::SessionConfigOptionValue::id(value)).await
    }

    /// Turns the boolean option `id` on or off.
    pub async fn set_switch(&self, id: String, on: bool) -> Result<(), String> {
        self.set(id, v2::SessionConfigOptionValue::boolean(on))
            .await
    }

    /// Sets an option; the answer's options, whole, are the session's.
    async fn set(&self, id: String, value: v2::SessionConfigOptionValue) -> Result<(), String> {
        let request = v2::SetSessionConfigOptionRequest::new(self.own.clone(), id, value);
        let answer: v2::SetSessionConfigOptionResponse = (self.generation.connection)
            .request(AGENT_METHOD_NAMES.session_set_config_option, &request)
            .await?;
        let options = v2::ConfigOptionUpdate::new(answer.config_options);
        self.update(v2::SessionUpdate::ConfigOptionUpdate(options));
        Ok(())
    }

    /// Ends the session (ACP's `session/close`), and comes back once the
    /// agent has answered.
    pub async fn terminate(&self) {
        let request = v2::CloseSessionRequest::new(self.own.clone());
        let closed = (self.generation.connection)
            .call::<Value>(AGENT_METHOD_NAMES.session_close, &request)
            .await;
        match closed {
            // (One the agent does not have is as closed.)
            Ok(_) => self.ended(),
            Err(refusal) if refusal.code == Some(rpc::RESOURCE_NOT_FOUND) => self.ended(),
            Err(refusal) => self.notice(format!("close failed: {}", refusal.message)),
        }
    }

    /// The messages after the first `seen`, and how many there are now.
    pub fn messages_since(&self, seen: usize) -> (Vec<String>, usize) {
        let log = self.log.borrow();
        let from = seen.min(log.len());
        (log[from..].to_vec(), log.len())
    }

    /// What the session list shows of it: its title, its directory, what
    /// it does, and that in a line.
    pub fn summary(&self) -> Summary {
        use horizon_session_model::agent_view::title::derive_title_from_items;
        use horizon_session_model::title::derive_session_title;
        let model = self.model.borrow();
        let title = (model.title.as_deref())
            .and_then(derive_session_title)
            .or_else(|| derive_title_from_items(&model.frame.items));
        let doing = crate::summary::doing(self.ended.get(), model.frame.status());
        let detail = model.frame.words();
        Summary {
            title,
            directory: self.directory.borrow().clone(),
            doing,
            detail,
        }
    }
}
