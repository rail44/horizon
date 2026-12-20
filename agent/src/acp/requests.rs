//! The client's requests: what answers each, the agent itself or a session
//! it holds, and the connection that brings them.

use std::sync::{Arc, PoisonError};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::{ConnectionTo, Responder, schema as v2};
use agent_client_protocol::{Agent as AcpAgent, Client, ConnectTo};
use oi_kit_provider_types::conversation::message::MessageContent;

use super::rpc::{self, Answers, AnswersLater, RpcError};
use super::{Agent, Input, Session, Work, given, internal, options, prompt, updates};
use crate::assembly;
use crate::configuration::Configuration;
use crate::parts::{Item, Server, Set};
use crate::record::{self, Entry, Folded, Record, Section, fold};
use crate::turn::first_sections;

/// A session the agent holds, as a request that names it reaches it.
struct Held {
    agent: Arc<Agent>,
    id: String,
    session: Arc<Session>,
}

/// The connection that answers the requests listed: those `of_agent` by
/// `$agent` itself, those `of_session` by the session each names, which
/// the agent holds; those `of_agent_later` and `of_session_later` by the
/// same, when what they ask is done.
macro_rules! answers {
    (
        $agent:expr,
        of_agent: [$($of_agent:ty),* $(,)?],
        of_agent_later: [$($of_agent_later:ty),* $(,)?],
        of_session: [$($of_session:ty),* $(,)?],
        of_session_later: [$($of_session_later:ty),* $(,)?] $(,)?
    ) => {{
        let builder = AcpAgent.v2().name("rad-agent");
        $(
            let agent = $agent.clone();
            let builder = builder.on_receive_request(
                async move |request: $of_agent, responder, connection: ConnectionTo<Client>| {
                    agent.out.bind(&connection);
                    rpc::answer(responder, agent.answer(request))
                },
                agent_client_protocol::on_receive_request!(),
            );
        )*
        $(
            let agent = $agent.clone();
            let builder = builder.on_receive_request(
                async move |request: $of_agent_later,
                            responder,
                            connection: ConnectionTo<Client>| {
                    agent.out.bind(&connection);
                    agent.answer_later(request, responder);
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            );
        )*
        $(
            let agent = $agent.clone();
            let builder = builder.on_receive_request(
                async move |request: $of_session, responder, connection: ConnectionTo<Client>| {
                    agent.out.bind(&connection);
                    let held = agent.holding(&request.session_id.0);
                    rpc::answer(responder, held.and_then(|held| held.answer(request)))
                },
                agent_client_protocol::on_receive_request!(),
            );
        )*
        $(
            let agent = $agent.clone();
            let builder = builder.on_receive_request(
                async move |request: $of_session_later,
                            responder,
                            connection: ConnectionTo<Client>| {
                    agent.out.bind(&connection);
                    match agent.holding(&request.session_id.0) {
                        Ok(held) => {
                            held.answer_later(request, responder);
                            Ok(())
                        }
                        Err(error) => responder.respond_with_error(error.into()),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            );
        )*
        builder
    }};
}

impl Agent {
    /// The connection a client is served on: what answers each of its
    /// requests, and what the agent does at each of its notifications.
    pub(super) fn connection(self: Arc<Self>) -> impl ConnectTo<Client> {
        let builder = answers!(
            self,
            of_agent: [
                v2::InitializeRequest,
                v2::ListSessionsRequest,
            ],
            of_agent_later: [
                v2::NewSessionRequest,
                v2::ResumeSessionRequest,
                v2::CloseSessionRequest,
                v2::SessionOptionsRequest,
            ],
            of_session: [
                v2::SetSessionConfigOptionRequest,
                v2::CancelTerminalRequest,
            ],
            of_session_later: [v2::PromptRequest],
        );
        builder.on_receive_notification(
            async move |cancel: v2::CancelSessionNotification,
                        _connection: ConnectionTo<Client>| {
                self.cancelled(&cancel);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
    }

    /// The session `request` asks the options of, folded: the one it
    /// names, as it is recorded, else one that has just started.
    fn as_opened(&self, request: &v2::SessionOptionsRequest) -> Result<Folded, RpcError> {
        given::absolute(&request.cwd.0)?;
        let Some(id) = &request.session_id else {
            return Ok(fold(&[]));
        };
        self.not_a_child(&id.0)?;
        if let Some(session) = self.held(&id.0) {
            return Ok(session.store.load().map_err(internal)?.folded);
        }
        let record = Record::at(&self.dir, &id.0);
        if !record.exists() {
            return Err(RpcError::no_session(&id.0));
        }
        Ok(fold(&record.lines().map_err(internal)?))
    }

    /// Refuses a request that names `id` when that is a task's child, held
    /// here or recorded: the client stops a child and what runs in it, and
    /// asks nothing else of it.
    fn not_a_child(&self, id: &str) -> Result<(), RpcError> {
        let child = match self.held(id) {
            Some(session) => session.child,
            None => crate::task::of(&Record::at(&self.dir, id)).is_some(),
        };
        match child {
            true => Err(RpcError::invalid_params(format!(
                "session {id} is a task another session started: it takes no such request"
            ))),
            false => Ok(()),
        }
    }

    /// Session `id` as the agent holds it; or that it holds none.
    fn holding(self: &Arc<Self>, id: &str) -> Result<Held, RpcError> {
        // (A child that ended is not held, and is still no unknown session.)
        let session = (self.held(id)).ok_or_else(|| {
            (self.not_a_child(id).err()).unwrap_or_else(|| RpcError::no_session(id))
        })?;
        Ok(Held {
            agent: self.clone(),
            id: id.to_string(),
            session,
        })
    }

    /// The client stops what session `cancel` names does.
    fn cancelled(&self, cancel: &v2::CancelSessionNotification) {
        // A session another one runs in its background is stopped by the
        // part that runs it.
        let child = Item::Subagent(cancel.session_id.0.to_string());
        let sessions: Vec<Arc<Session>> =
            (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
                .values()
                .cloned()
                .collect();
        if (sessions.iter()).any(|session| session.parts.iter().any(|part| part.cancel(&child))) {
            return;
        }
        if let Some(session) = self.held(&cancel.session_id.0) {
            session.cancel();
        }
    }
}

impl Answers<v2::InitializeRequest> for Arc<Agent> {
    /// What the agent is and takes, and, to a client that runs an
    /// agent's login in a terminal, how its providers are set up: by
    /// `rad-agent configure`.
    fn answer(&self, request: v2::InitializeRequest) -> Result<v2::InitializeResponse, RpcError> {
        let in_terminal = (request.capabilities.auth).is_some_and(|auth| auth.terminal.is_some());
        let configure = v2::AuthMethodTerminal::new(crate::configure::METHOD, "Set up providers")
            .description(
                "Chooses the providers the agent's models are of and stores their keys".to_string(),
            )
            .args(vec![crate::configure::COMMAND.to_string()]);
        Ok(v2::InitializeResponse::new(
            ProtocolVersion::V2,
            v2::Implementation::new("rad-agent", env!("CARGO_PKG_VERSION")),
        )
        .capabilities(
            v2::AgentCapabilities::new().session(
                given::advertised(&self.takes).options(v2::SessionOptionsCapabilities::new()),
            ),
        )
        .auth_methods(match in_terminal {
            true => vec![v2::AuthMethod::Terminal(configure)],
            false => Vec::new(),
        }))
    }
}

impl AnswersLater<v2::NewSessionRequest> for Arc<Agent> {
    fn answer_later(
        &self,
        request: v2::NewSessionRequest,
        responder: Responder<v2::NewSessionResponse>,
    ) {
        let agent = self.clone();
        tokio::spawn(async move {
            let configuration = agent.refresh().await.configuration;
            let _ = rpc::answer(responder, agent.new_session(request, &configuration));
        });
    }
}

impl Agent {
    /// A new session in `request`'s directory, its system prompt the agent's
    /// own sections and then, when the client gave them, its instructions;
    /// its options set as the client gave them, in their order, one this
    /// agent cannot apply passed over.
    fn new_session(
        self: &Arc<Self>,
        request: v2::NewSessionRequest,
        configuration: &Arc<Configuration>,
    ) -> Result<v2::NewSessionResponse, RpcError> {
        given::absolute(&request.cwd.0)?;
        if let Some(other) = (request.config_options.iter())
            .find(|initial| matches!(options::set_of(&initial.value), Set::Other))
        {
            return Err(RpcError::invalid_params(format!(
                "`{}` is given a value of a type this agent does not take",
                other.config_id.0
            )));
        }
        let given = given::read(
            &self.takes,
            request.system_prompt.as_ref(),
            request.mcp_servers,
        )?;
        let id = uuid::Uuid::new_v4().to_string();
        let record = Record::create(&self.dir, &id, &request.cwd.0).map_err(internal)?;
        let cwd = request.cwd.0.clone();
        let mut sections = first_sections(&request.cwd.0);
        sections.extend(given.instructions.map(|text| Section {
            name: given::INSTRUCTIONS.to_string(),
            text: Some(text),
        }));
        (record.append([Entry::Prompt { sections }])).map_err(internal)?;
        for initial in &request.config_options {
            let folded = fold(&record.lines().map_err(internal)?);
            if let Ok(entry) =
                self.option_change(&folded, configuration, &initial.config_id.0, &initial.value)
            {
                record.append([entry]).map_err(internal)?;
            }
        }
        self.hold(&id, record, &cwd, given.servers, configuration);
        let options = self.config_options(&id, configuration);
        self.list_models_for(&id, configuration.clone());
        Ok(v2::NewSessionResponse::new(v2::SessionId::new(id)).config_options(options))
    }
}

impl AnswersLater<v2::SessionOptionsRequest> for Arc<Agent> {
    /// The options a session in the request's directory would start with,
    /// or the ones the session it names has, with the models the providers
    /// list: answered once those are read. No session is made, held or
    /// told anything.
    fn answer_later(
        &self,
        request: v2::SessionOptionsRequest,
        responder: Responder<v2::SessionOptionsResponse>,
    ) {
        let agent = self.clone();
        tokio::spawn(async move {
            let configuration = agent.refresh().await.configuration;
            let folded = match agent.as_opened(&request) {
                Ok(folded) => folded,
                Err(refusal) => {
                    let _ = responder.respond_with_error(refusal.into());
                    return;
                }
            };
            if let Ok(models) = &configuration.models {
                models.groups().await;
            }
            let options = agent.options_of(&folded, &configuration);
            let _ = responder.respond(v2::SessionOptionsResponse::new().config_options(options));
        });
    }
}

impl Answers<v2::ListSessionsRequest> for Arc<Agent> {
    /// The sessions recorded here, each in the directory it works in: one
    /// held here that entered a worktree, in the worktree.
    fn answer(
        &self,
        request: v2::ListSessionsRequest,
    ) -> Result<v2::ListSessionsResponse, RpcError> {
        // The list comes whole, so no answer gave a cursor to come back with.
        if request.cursor.is_some() {
            return Err(RpcError::invalid_params(
                "this cursor is not one a `session/list` answer gave",
            ));
        }
        let within = request.cwd.as_ref();
        if let Some(within) = within {
            given::absolute(&within.0)?;
        }
        let sessions = (record::sessions(&self.dir).into_iter())
            .filter_map(|(header, written)| {
                let listed = assembly::listed(&Record::at(&self.dir, &header.id))?;
                let cwd = (self.held(&header.id)).map_or(header.cwd, |session| {
                    session.store.place().root().to_path_buf()
                });
                if within.is_some_and(|within| within.0 != cwd) {
                    return None;
                }
                let written = chrono::DateTime::from_timestamp_millis(written as i64)
                    .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
                Some(
                    v2::SessionInfo::new(v2::SessionId::new(header.id), cwd)
                        .title(listed.title)
                        .updated_at(written),
                )
            })
            .collect();
        Ok(v2::ListSessionsResponse::new(sessions))
    }
}

impl AnswersLater<v2::ResumeSessionRequest> for Arc<Agent> {
    fn answer_later(
        &self,
        request: v2::ResumeSessionRequest,
        responder: Responder<v2::ResumeSessionResponse>,
    ) {
        let agent = self.clone();
        tokio::spawn(async move {
            let configuration = agent.refresh().await.configuration;
            let answer = agent.resume_session(request, &configuration).await;
            let _ = rpc::answer(responder, answer);
        });
    }
}

impl Agent {
    /// Resumes the session `request` names, from its record; its options
    /// and what its parts show, and what it is now.
    async fn resume_session(
        self: &Arc<Self>,
        request: v2::ResumeSessionRequest,
        configuration: &Arc<Configuration>,
    ) -> Result<v2::ResumeSessionResponse, RpcError> {
        let id = request.session_id.0.to_string();
        self.not_a_child(&id)?;
        given::absolute(&request.cwd.0)?;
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
        let given = given::read(
            &self.takes,
            request.system_prompt.as_ref(),
            request.mcp_servers,
        )?;
        let session = self.resume_held(&id, given.servers, configuration).await?;
        let mut loaded = session.store.load().map_err(internal)?;
        // The client's instructions, when they are not those the session
        // has: the session's from its next turn.
        if let Some(text) = given.instructions {
            let has = (loaded.folded.sections.iter())
                .any(|(name, has)| name == given::INSTRUCTIONS && *has == text);
            if !has {
                let sections = vec![Section {
                    name: given::INSTRUCTIONS.to_string(),
                    text: Some(text),
                }];
                (session.store.record.append([Entry::Prompt { sections }])).map_err(internal)?;
                loaded = session.store.load().map_err(internal)?;
            }
        }
        // Its history, and nothing else of the session until it is whole.
        if replays {
            let root = session.store.place().root().to_path_buf();
            let history = updates::replay(&loaded.folded, &root, &configuration.calls);
            (self.out).replay(&id, history.into_iter().chain([updates::replayed()]));
        }
        // What it is now: its options, which the client reads from the
        // update, what its parts show, and then its state, which lists what
        // runs.
        let options = self.config_options(&id, configuration);
        self.update(&id, updates::options(options.clone()));
        self.list_models_for(&id, configuration.clone());
        for part in &session.parts {
            for shown in part.resumed() {
                self.show(&id, shown);
            }
        }
        let waits = (loaded.folded.conversation.iter()).any(|message| {
            (message.content.iter())
                .any(|content| matches!(content, MessageContent::ActionRequired(_)))
        });
        if session.busy() {
            self.repeat_state(&id);
        } else if waits {
            // Calls that waited for a person when the session stopped are
            // put to the client again.
            self.update(&id, updates::running());
            self.start(&id, &session, Work::Settle);
        } else {
            self.update(&id, updates::idle(None));
        }
        Ok(v2::ResumeSessionResponse::new().config_options(options))
    }

    /// Session `id` as the agent holds it, holding it from its record in
    /// `cwd` with `servers` when it does not hold it yet (a session already
    /// held here keeps the servers it has). One at a time: two resumes of
    /// one session make one session of it.
    async fn resume_held(
        self: &Arc<Self>,
        id: &str,
        servers: Vec<Server>,
        configuration: &Configuration,
    ) -> Result<Arc<Session>, RpcError> {
        if let Some(session) = self.held(id) {
            return Ok(session);
        }
        let _holding = self.holding.lock().await;
        if let Some(session) = self.held(id) {
            return Ok(session);
        }
        let record = Record::at(&self.dir, id);
        if !record.exists() {
            return Err(RpcError::no_session(id));
        }
        let header = record.header().map_err(internal)?;
        Ok(self.hold(id, record, &header.cwd, servers, configuration))
    }
}

impl AnswersLater<v2::CloseSessionRequest> for Arc<Agent> {
    /// Stops what the session does and lets it go; answered once the turn
    /// that ran has ended, and the client is told how. A session not held
    /// here is closed already.
    fn answer_later(
        &self,
        request: v2::CloseSessionRequest,
        responder: Responder<v2::CloseSessionResponse>,
    ) {
        if let Err(refusal) = self.not_a_child(&request.session_id.0) {
            let _ = responder.respond_with_error(refusal.into());
            return;
        }
        let removed = (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .remove(request.session_id.0.as_ref());
        let Some(session) = removed else {
            let _ = responder.respond(v2::CloseSessionResponse::new());
            return;
        };
        session.cancel();
        let (servers, id) = (self.servers.clone(), request.session_id.0.to_string());
        for part in &session.parts {
            for shown in part.closed() {
                self.tell(&id, &shown);
            }
        }
        tokio::spawn(async move {
            session.rests().await;
            servers.release(&id).await;
            let _ = responder.respond(v2::CloseSessionResponse::new());
        });
    }
}

impl AnswersLater<v2::PromptRequest> for Held {
    /// Holds the prompt as the session's next input, answered when it is
    /// recorded. A prompt sent again under its key is not held twice: the
    /// request is answered with the first one's message.
    fn answer_later(&self, request: v2::PromptRequest, responder: Responder<v2::PromptResponse>) {
        let Held { agent, id, session } = self;
        let prompt =
            (agent.not_a_child(id)).and_then(|()| prompt::read(&agent.takes, &request.prompt));
        let prompt = match prompt {
            Ok(prompt) => prompt,
            Err(error) => {
                let _ = responder.respond_with_error(error.into());
                return;
            }
        };
        let key = request.idempotency_key.as_ref();
        let message_id = match key {
            Some(key) => prompt::keyed_id(id, key.as_str()),
            None => format!("msg_{}", uuid::Uuid::new_v4().simple()),
        };
        // (The turns are held from the look for the message to its place in
        // the line, so that it is found waiting or recorded, and not between.)
        let mut turns = session.turns();
        if key.is_some() {
            let waiting = turns.waiting.iter_mut().find_map(|work| match work {
                Work::Input(input) if input.message_id == message_id => Some(input),
                _ => None,
            });
            if let Some(input) = waiting {
                input.asked.push(responder);
                return;
            }
            if session.store.record.has_message(&message_id) {
                let recorded = v2::PromptResponse::new(v2::MessageId::new(message_id));
                let _ = responder.respond(recorded);
                return;
            }
        }
        let work = Work::Input(Input {
            message_id,
            content: prompt.content,
            sent: prompt.sent,
            text: prompt.text,
            asked: vec![responder],
        });
        agent.start_with(id, session, turns, work);
    }
}

impl Answers<v2::SetSessionConfigOptionRequest> for Held {
    /// Records the change `request` asks for, from the session's next turn
    /// on; the options as they are then, told first as an update.
    fn answer(
        &self,
        request: v2::SetSessionConfigOptionRequest,
    ) -> Result<v2::SetSessionConfigOptionResponse, RpcError> {
        let Held { agent, id, session } = self;
        agent.not_a_child(id)?;
        let configuration = agent.live.latest().configuration;
        let loaded = session.store.load().map_err(internal)?;
        let entry = agent.option_change(
            &loaded.folded,
            &configuration,
            &request.config_id.0,
            &request.value,
        )?;
        (session.store.record.append([entry])).map_err(internal)?;
        let options = agent.config_options(id, &configuration);
        agent.update(id, updates::options(options.clone()));
        Ok(v2::SetSessionConfigOptionResponse::new(options))
    }
}

impl Answers<v2::CancelTerminalRequest> for Held {
    /// Stops the background terminal the request names.
    fn answer(
        &self,
        request: v2::CancelTerminalRequest,
    ) -> Result<v2::CancelTerminalResponse, RpcError> {
        let terminal = &*request.terminal_id.0;
        let item = Item::Terminal(terminal.to_string());
        if !(self.session.parts.iter()).any(|part| part.cancel(&item)) {
            return Err(RpcError::invalid_params(format!(
                "no running terminal {terminal}"
            )));
        }
        Ok(v2::CancelTerminalResponse::new())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::configuration::Live;
    use crate::keys::Held;

    /// An agent over `dir`, its configuration read from `config` with
    /// `keys` as the keystore.
    fn agent(
        dir: &std::path::Path,
        config: Option<&std::path::Path>,
        keys: Arc<dyn crate::Keys>,
    ) -> Arc<Agent> {
        let live = Live::start(
            config.map(std::path::Path::to_path_buf),
            |_| None,
            &crate::Home::at(dir),
            keys,
        );
        Arc::new(Agent {
            dir: dir.to_path_buf(),
            live: Arc::new(live),
            takes: crate::assembly::takes(),
            servers: Arc::default(),
            out: rpc::Out::default(),
            sessions: Mutex::default(),
            holding: tokio::sync::Mutex::new(()),
            changes: tokio::sync::Mutex::new(()),
            ending: AtomicBool::new(false),
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_resumes_of_one_session_hold_it_once() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("work");
        std::fs::create_dir_all(&cwd).unwrap();
        Record::create(dir.path(), "s", &cwd).unwrap();
        let agent = agent(dir.path(), None, Arc::new(Held::default()));
        let configuration = agent.live.latest().configuration;
        // Both wait for the one holding, as two resumes sent together do.
        let guard = agent.holding.lock().await;
        let spawn = |agent: &Arc<Agent>, configuration: &Arc<Configuration>| {
            let (agent, configuration) = (agent.clone(), configuration.clone());
            tokio::spawn(async move { agent.resume_held("s", Vec::new(), &configuration).await })
        };
        let first = spawn(&agent, &configuration);
        let second = spawn(&agent, &configuration);
        tokio::task::yield_now().await;
        drop(guard);
        let first = first.await.unwrap().unwrap();
        let second = second.await.unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(
            (agent
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner))
            .len(),
            1
        );
    }
}
