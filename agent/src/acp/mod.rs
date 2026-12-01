//! The agent as an ACP v2 agent over its standard input and output: one
//! client, which starts, lists, resumes, prompts, cancels and closes
//! sessions.

mod rpc;
mod system_prompt;
mod updates;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use agent_client_protocol_schema::v2;
use agent_client_protocol_schema::{ProtocolVersion, v2::AGENT_METHOD_NAMES as METHODS};
use oi_kit_agent::operation::Emitter;
use oi_kit_provider_types::conversation::message::Message;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::provider::Model;
use crate::record::{self, Entry, Record, Section};
use crate::turn::{self, Store, first_sections};
use rpc::{Incoming, Out, RpcError};
use updates::Stop;

/// Serves the client that writes `input` and reads `output` until it closes
/// `input`. Sessions are recorded in `sessions`; their turns run on
/// `model`, or end at once with why there is none.
pub async fn serve(
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin + Send + 'static,
    sessions: PathBuf,
    model: Result<crate::provider::Model, String>,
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
        model,
        out,
        sessions: Mutex::default(),
    });
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        match rpc::parse(&line) {
            Some(Incoming::Request { id, method, params }) => {
                let answer = agent.request(&method, params);
                agent.out.respond(id, answer);
            }
            Some(Incoming::Notification { method, params }) => agent.notified(&method, params),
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
    model: Result<Model, String>,
    out: Out,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

/// A session this client has started or resumed.
struct Session {
    store: Arc<Store>,
    turns: Mutex<Turns>,
}

/// What a session's turns are doing.
#[derive(Default)]
struct Turns {
    /// Whether a task is running turns.
    running: bool,
    /// Inputs that came during a turn, each with the id its message gets.
    waiting: VecDeque<(String, String)>,
    /// What stops the turn that is running.
    cancel: Option<CancellationToken>,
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
        if method == METHODS.session_close {
            return answer(self.close(read(params)?));
        }
        Err(RpcError::method_not_found(method))
    }

    fn notified(&self, method: &str, params: Value) {
        if method == METHODS.session_cancel
            && let Ok(cancel) = read::<v2::CancelSessionNotification>(params)
            && let Some(session) = self.held(&cancel.session_id.0)
        {
            session.cancel();
        }
    }

    fn initialize(&self, request: v2::InitializeRequest) -> v2::InitializeResponse {
        let _ = request;
        v2::InitializeResponse::new(
            ProtocolVersion::V2,
            v2::Implementation::new("horizon-agent", env!("CARGO_PKG_VERSION")),
        )
        .capabilities(v2::AgentCapabilities::new().session(v2::SessionCapabilities::new()))
    }

    /// A new session in `request`'s directory, its system prompt the agent's
    /// own sections and then, when the client gave them, `instructions`.
    fn new_session(
        &self,
        request: v2::NewSessionRequest,
        instructions: Option<String>,
    ) -> Result<v2::NewSessionResponse, RpcError> {
        let id = uuid::Uuid::new_v4().to_string();
        let record = Record::create(&self.dir, &id, &request.cwd.0).map_err(internal)?;
        let mut sections = first_sections(&request.cwd.0);
        sections.extend(instructions.map(|text| Section {
            name: "instructions".to_string(),
            text: Some(text),
        }));
        (record.append([Entry::Prompt { sections }])).map_err(internal)?;
        self.hold(&id, record);
        Ok(v2::NewSessionResponse::new(v2::SessionId::new(id)))
    }

    fn list(&self) -> v2::ListSessionsResponse {
        let sessions = (record::sessions(&self.dir).into_iter())
            .map(|header| v2::SessionInfo::new(v2::SessionId::new(header.id), header.cwd))
            .collect();
        v2::ListSessionsResponse::new(sessions)
    }

    fn resume(
        &self,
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
                record.header().map_err(internal)?;
                self.hold(&id, record)
            }
        };
        let loaded = session.store.load().map_err(internal)?;
        for update in updates::replay(&loaded.folded.conversation) {
            self.update(&id, update);
        }
        if !session.busy() {
            self.update(&id, updates::idle(None));
        }
        Ok(v2::ResumeSessionResponse::new())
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
        let start = {
            let mut turns = session.turns();
            turns.waiting.push_back((message_id.clone(), text));
            !std::mem::replace(&mut turns.running, true)
        };
        if start {
            tokio::spawn(self.clone().drive(id, session));
        }
        Ok(v2::PromptResponse::new(v2::MessageId::new(message_id)))
    }

    fn close(&self, request: v2::CloseSessionRequest) -> v2::CloseSessionResponse {
        let removed = (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .remove(request.session_id.0.as_ref());
        if let Some(session) = removed {
            session.cancel();
        }
        v2::CloseSessionResponse::new()
    }

    /// Runs `session`'s waiting inputs, one turn each, until none waits.
    async fn drive(self: Arc<Self>, id: String, session: Arc<Session>) {
        loop {
            let next = {
                let mut turns = session.turns();
                match turns.waiting.pop_front() {
                    Some(input) => {
                        let cancel = CancellationToken::new();
                        turns.cancel = Some(cancel.clone());
                        Some((input, cancel))
                    }
                    None => {
                        turns.running = false;
                        turns.cancel = None;
                        None
                    }
                }
            };
            let Some(((message_id, text), cancel)) = next else {
                return;
            };
            let stop = self.turn(&id, &session, message_id, text, cancel).await;
            if let Stop::Failed(why) = &stop {
                self.update(&id, updates::failure(why));
            }
            self.update(&id, updates::idle(Some(&stop)));
        }
    }

    async fn turn(
        &self,
        id: &str,
        session: &Session,
        message_id: String,
        text: String,
        cancel: CancellationToken,
    ) -> Stop {
        let input = Message::user().with_text(text).with_id(message_id.clone());
        if let Err(error) = (session.store.record).append([Entry::Message {
            message: input.clone(),
        }]) {
            return Stop::Failed(error.to_string());
        }
        if let Some(update) = updates::whole(&input) {
            self.update(id, update);
        }
        self.update(id, updates::running());
        let model = match &self.model {
            Ok(model) => model,
            Err(why) => return Stop::Failed(why.clone()),
        };
        let (events, mut heard) = mpsc::unbounded_channel();
        let out = self.out.clone();
        let session_id = id.to_string();
        let forward = tokio::spawn(async move {
            while let Some(event) = heard.recv().await {
                if let oi_kit_agent::events::AgentEvent::Message(message) = event {
                    for update in updates::pieces(&message) {
                        send_update(&out, &session_id, update);
                    }
                }
            }
        });
        let emit = Emitter::new(events, cancel.clone());
        let ran = turn::run(&session.store, model, cancel.clone(), &emit).await;
        drop(emit);
        let _ = forward.await;
        if cancel.is_cancelled() {
            return Stop::Cancelled;
        }
        let loaded = match ran {
            Ok(loaded) => loaded,
            Err(error) => return Stop::Failed(error.to_string()),
        };
        let messages = loaded.folded.conversation.messages();
        let after = (messages.iter())
            .rposition(|message| message.id.as_deref() == Some(message_id.as_str()))
            .map_or(messages.len(), |at| at + 1);
        let mut failed = None;
        for message in &messages[after..] {
            if message.error_kind().is_some() {
                failed = Some(message.error().map_or_else(
                    || "the model's request failed".to_string(),
                    |error| error.message.clone(),
                ));
            } else if let Some(update) = updates::whole(message) {
                self.update(id, update);
            }
        }
        failed.map_or(Stop::EndTurn, Stop::Failed)
    }

    fn hold(&self, id: &str, record: Record) -> Arc<Session> {
        let session = Arc::new(Session {
            store: Arc::new(Store {
                id: id.to_string(),
                record,
            }),
            turns: Mutex::default(),
        });
        (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .insert(id.to_string(), session.clone());
        session
    }

    fn held(&self, id: &str) -> Option<Arc<Session>> {
        (self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
            .get(id)
            .cloned()
    }

    fn update(&self, id: &str, update: v2::SessionUpdate) {
        send_update(&self.out, id, update);
    }

    /// The client is gone: every turn stops.
    fn end(&self) {
        for session in (self.sessions.lock().unwrap_or_else(PoisonError::into_inner)).values() {
            session.cancel();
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
