//! A session's turns: an input recorded and the machine run over the
//! record until it yields; while it yields on calls a person is to confirm,
//! each is put to the client (`session/request_permission`), its answer
//! recorded, and the machine run again.

use std::collections::BTreeMap;
use std::sync::Arc;

use agent_client_protocol::v2::schema as v2;
use oi_kit_agent::operation::Emitter;
use oi_kit_agent::tool_approval::confirmation_response_message;
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{
    ActionRequiredData, Message, MessageContent, ToolResponse,
};
use oi_kit_provider_types::permission::Permission;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::rpc::{self, RpcError};
use super::tasks::Tasks;
use super::updates::{self, Stop};
use super::{Agent, Input, Session, Work, tool_calls};
use crate::configuration::Configuration;
use crate::judge;
use crate::parts::Calls;
use crate::provider::{self, Unreached};
use crate::record::{Entry, Folded};
use crate::tools::output;
use crate::turn;

/// A call the machine waits for a person to confirm.
struct Confirmation {
    id: String,
    tool: String,
    arguments: serde_json::Map<String, Value>,
    prompt: Option<String>,
}

/// What a turn starts from.
enum Turn {
    /// A prompt, recorded as this message.
    Input(Box<Message>),
    Settle,
    Reports,
}

impl Session {
    /// Records `input` as the conversation's next message and answers the
    /// requests that brought it: with the message's id, or, when it could
    /// not be recorded, with why. The message, when it is recorded.
    fn record(&self, input: Input) -> Option<Message> {
        for part in &self.parts {
            part.prompted(&input.text);
        }
        // The model is sent the text made of the prompt; the client is told
        // the prompt as it sent it, kept beside the text.
        let mut message = Message::user();
        for text in input.content {
            message = message.with_text(text);
        }
        if let Some(sent) = input.sent {
            (message.metadata).set_operation_note(super::prompt::NAME, super::prompt::SENT, sent);
        }
        let message = message.with_id(input.message_id.clone());
        let entry = Entry::Message {
            message: message.clone(),
        };
        match self.store.record.append([entry]) {
            Ok(_) => {
                Input::answer(input.asked, Ok(&input.message_id));
                Some(message)
            }
            Err(error) => {
                let refusal = RpcError::internal(error.to_string());
                Input::answer(input.asked, Err(&refusal));
                None
            }
        }
    }
}

const ALLOW: &str = "allow_once";
const REJECT: &str = "reject_once";

impl Agent {
    /// Runs `session`'s waiting work, one turn each, until none waits.
    pub(super) async fn drive(self: Arc<Self>, id: String, session: Arc<Session>) {
        loop {
            // (The files are checked before the prompt is recorded, so that
            // a title is made with the models as they are now.)
            let _ = self.refresh().await;
            let (turn, cancel) = {
                let mut turns = session.turns();
                let Some(work) = turns.waiting.pop_front() else {
                    turns.running = false;
                    turns.cancel = None;
                    session.rested.notify_waiters();
                    return;
                };
                let turn = match work {
                    // (Recorded while the turns are held: what drops the
                    // inputs that wait finds this one waiting or recorded.)
                    Work::Input(input) => match session.record(input) {
                        Some(message) => Turn::Input(Box::new(message)),
                        None => continue,
                    },
                    Work::Settle => Turn::Settle,
                    Work::Reports => Turn::Reports,
                };
                let cancel = CancellationToken::new();
                turns.cancel = Some(cancel.clone());
                (turn, cancel)
            };
            let stop = match turn {
                Turn::Input(message) => {
                    if let Some(update) = updates::whole(&message) {
                        self.update(&id, update);
                    }
                    self.settle(&id, &session, message.id, &cancel).await
                }
                Turn::Settle => self.settle(&id, &session, None, &cancel).await,
                // The reports were told in a turn that ran meanwhile.
                Turn::Reports if !session.wakes() => continue,
                // The turn's messages are those after the last one there is.
                Turn::Reports => {
                    let last = (session.store.load().ok()).and_then(|loaded| {
                        (loaded.folded.conversation.messages().last())
                            .and_then(|message| message.id.clone())
                    });
                    self.settle(&id, &session, last, &cancel).await
                }
            };
            self.update(&id, updates::idle(Some(&stop)));
            // A job that ended while the model was asked last is told in a
            // turn of its own; after a turn that was cancelled or failed, at
            // the next turn.
            if matches!(stop, Stop::EndTurn) && session.wakes() {
                session.turns().waiting.push_back(Work::Reports);
            }
        }
    }

    /// Runs the machine until it yields with nothing to confirm; how the
    /// turn ended. The turn's messages are those after `after` (the last
    /// input the person gave, when `None`).
    pub(super) async fn settle(
        self: &Arc<Self>,
        id: &str,
        session: &Session,
        after: Option<String>,
        cancel: &CancellationToken,
    ) -> Stop {
        // (Before anything that can fail: a turn that fails was at work.)
        self.at_work(id, session);
        let current = self.refresh().await;
        let configuration = current.configuration;
        if let Some(unusable) = &current.unusable {
            self.tell_unusable(id, session, unusable);
        }
        session.store.set_places(configuration.places.clone());
        loop {
            // (Read again each time round: the mode and the model switched
            // while a call waited to be confirmed are the next run's. What
            // the files said when the turn started stays.)
            let loaded = match session.store.load() {
                Ok(loaded) => loaded,
                Err(error) => return Stop::Failed(error.to_string()),
            };
            let run = match self.turn_run(id, &loaded.folded, &configuration) {
                Ok(run) => run,
                Err(stop) => return stop,
            };
            let pending = unanswered(&loaded.folded.conversation);
            let judged = judge::kept(&loaded.folded);
            if let Err(stop) = self
                .confirm(id, session, pending, &judged, cancel, &configuration.calls)
                .await
            {
                return stop;
            }
            self.at_work(id, session);
            let (events, forwarding) = updates::forward(
                self.out.clone(),
                id.to_string(),
                session.store.place().root().to_path_buf(),
                configuration.calls.clone(),
            );
            let emit = Emitter::new(events, cancel.clone());
            let before = session.store.place().root().to_path_buf();
            let ran = turn::run(&session.store, &run, cancel.clone(), &emit).await;
            drop(emit);
            let _ = forwarding.await;
            // The session moved into a worktree: the client reads its
            // directory again.
            if session.store.place().root() != before {
                self.update(id, updates::moved());
            }
            if cancel.is_cancelled() {
                return Stop::Cancelled;
            }
            let loaded = match ran {
                Ok(loaded) => loaded,
                Err(error) => return Stop::Failed(error.to_string()),
            };
            if unanswered(&loaded.folded.conversation).is_empty() {
                return self.ended(id, &loaded.folded.conversation, after.as_deref());
            }
        }
    }

    /// Tells session `id`'s client that it is at work, when that is not
    /// what it was told last.
    fn at_work(&self, id: &str, session: &Session) {
        let told = (session.state.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        let running = matches!(&*told, Some(v2::StateUpdate::Running(_)));
        drop(told);
        if !running {
            self.update(id, updates::running());
        }
    }

    /// What one run of the machine over the session `id` is given: the
    /// model and effort switched to last, the mode, and what the
    /// configuration `configuration` says; how the turn ends when there is
    /// no model to run on.
    fn turn_run(
        self: &Arc<Self>,
        id: &str,
        folded: &Folded,
        configuration: &Arc<Configuration>,
    ) -> Result<turn::Run, Stop> {
        let unreached = |unreached: Unreached| match unreached.configure {
            true => Stop::Unauthenticated(unreached.why),
            false => Stop::Failed(unreached.why),
        };
        let models = (configuration.models.as_ref()).map_err(|why| unreached(why.clone()))?;
        let selection = provider::selection(models, folded);
        let mut model = models.model(&selection.choice).map_err(unreached)?;
        if let Some(effort) = selection.effort {
            model.config = models.with_effort(&selection.choice, model.config, effort);
        }
        Ok(turn::Run {
            model,
            decisions: configuration.decisions.clone(),
            tasks: Some(Arc::new(Tasks::new(self.clone(), configuration.clone()))),
            context: configuration.context,
            services: configuration.services.clone(),
            show: {
                let (agent, id) = (self.clone(), id.to_string());
                Arc::new(move |shown| agent.show(&id, shown))
            },
        })
    }

    /// Puts each of `pending` to the client and records its answer; how
    /// the turn ended when one was not answered or not recorded. `judged`
    /// is what the judge answered of the calls, by their id.
    async fn confirm(
        &self,
        id: &str,
        session: &Session,
        pending: Vec<Confirmation>,
        judged: &BTreeMap<String, judge::Verdict>,
        cancel: &CancellationToken,
        calls: &Calls,
    ) -> Result<(), Stop> {
        if pending.is_empty() {
            return Ok(());
        }
        self.update(id, updates::requires_action());
        for confirmation in pending {
            let Some(permission) = self
                .ask(
                    id,
                    &confirmation,
                    judged.get(&confirmation.id),
                    cancel,
                    calls,
                )
                .await
            else {
                if !self.ending.load(std::sync::atomic::Ordering::SeqCst) {
                    self.close_unanswered(id, session);
                }
                return Err(Stop::Cancelled);
            };
            let answer = confirmation_response_message(&confirmation.id, permission.clone());
            (session.store.record)
                .append([Entry::Message { message: answer }])
                .map_err(|error| Stop::Failed(error.to_string()))?;
            if permission == Permission::AllowOnce {
                self.update(id, tool_calls::running(&confirmation.id));
            }
        }
        Ok(())
    }

    /// Puts `confirmation` to the client, with what the judge answered of
    /// its call when `judged`; its answer, or `None` when the turn was
    /// cancelled, the request withdrawn from the client, or the client
    /// cancelled the request.
    async fn ask(
        &self,
        id: &str,
        confirmation: &Confirmation,
        judged: Option<&judge::Verdict>,
        cancel: &CancellationToken,
        calls: &Calls,
    ) -> Option<Permission> {
        let input = Value::Object(confirmation.arguments.clone());
        let call = v2::ToolCallUpdate::new(confirmation.id.clone())
            .name(confirmation.tool.clone())
            .title(calls.shown(&confirmation.tool, &input).title)
            .raw_input(input);
        let mut request = v2::RequestPermissionRequest::new(
            v2::SessionId::new(id),
            (confirmation.prompt.clone())
                .unwrap_or_else(|| format!("Allow `{}`?", confirmation.tool)),
            vec![
                v2::PermissionOption::new(ALLOW, "Allow", v2::PermissionOptionKind::AllowOnce),
                v2::PermissionOption::new(REJECT, "Reject", v2::PermissionOptionKind::RejectOnce),
            ],
        );
        // What the judge answered about the call, beside why it is asked.
        if let Some(verdict) = judged {
            request = request.description(verdict.escalation());
        }
        request.subject = Some(v2::RequestPermissionSubject::ToolCall(Box::new(
            v2::ToolCallPermissionSubject::new(call),
        )));
        // Dropped at the turn's cancel, the request is withdrawn from the
        // client.
        let asked = self.out.request(request)?;
        let response = tokio::select! {
            answer = asked.block_task() => match answer {
                Ok(response) => response,
                // The client went, which answers nothing: the call waits
                // until the turn is stopped.
                Err(error) if rpc::client_gone(&error) => {
                    cancel.cancelled().await;
                    return None;
                }
                Err(_) => return None,
            },
            () = cancel.cancelled() => return None,
        };
        match response.outcome {
            v2::RequestPermissionOutcome::Selected(selected) => {
                Some(match &*selected.option_id.0 {
                    ALLOW => Permission::AllowOnce,
                    _ => Permission::DenyOnce,
                })
            }
            _ => None,
        }
    }

    /// Answers every call of the session that has no answer as cancelled, so
    /// the record does not end on calls waiting for a person.
    fn close_unanswered(&self, id: &str, session: &Session) {
        let Ok(loaded) = session.store.load() else {
            return;
        };
        let messages = loaded.folded.conversation.messages();
        let answered: Vec<&str> = (messages.iter())
            .flat_map(|message| &message.content)
            .filter_map(|content| {
                content
                    .as_tool_response()
                    .map(|response| response.id.as_str())
            })
            .collect();
        let mut responses = Message::user();
        for content in messages.iter().flat_map(|message| &message.content) {
            if let MessageContent::ToolRequest(request) = content
                && !answered.contains(&request.id.as_str())
            {
                let result = output::error(output::CANCELLED).into_result();
                responses = responses.with_tool_response(request.id.clone(), Ok(result.clone()));
                self.update(
                    id,
                    tool_calls::answered(&ToolResponse {
                        id: request.id.clone(),
                        tool_result: Ok(result),
                        metadata: None,
                    }),
                );
            }
        }
        if !responses.content.is_empty() {
            let _ = (session.store.record).append([Entry::Message {
                message: responses.with_generated_id_if_missing(),
            }]);
        }
    }

    /// How a turn that ran to rest ended, with its messages sent whole.
    fn ended(&self, id: &str, conversation: &Conversation, after: Option<&str>) -> Stop {
        let messages = conversation.messages();
        let start = match after {
            Some(after) => messages
                .iter()
                .rposition(|message| message.id.as_deref() == Some(after)),
            None => messages.iter().rposition(|message| {
                message.role == rmcp::model::Role::User
                    && !message.is_tool_response()
                    && message.is_user_visible()
            }),
        }
        .map_or(messages.len(), |at| at + 1);
        let mut failed = None;
        for message in &messages[start..] {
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
}

/// The calls of `conversation` a person was asked to confirm and has not
/// answered, and that have no response.
fn unanswered(conversation: &Conversation) -> Vec<Confirmation> {
    let mut asked = Vec::new();
    let mut settled: Vec<String> = Vec::new();
    for content in conversation.iter().flat_map(|message| &message.content) {
        match content {
            MessageContent::ActionRequired(action) => match &action.data {
                ActionRequiredData::ToolConfirmation {
                    id,
                    tool_name,
                    arguments,
                    prompt,
                } => asked.push(Confirmation {
                    id: id.clone(),
                    tool: tool_name.clone(),
                    arguments: arguments.clone(),
                    prompt: prompt.clone(),
                }),
                ActionRequiredData::ToolConfirmationResponse { id, .. } => settled.push(id.clone()),
                _ => {}
            },
            MessageContent::ToolResponse(response) => settled.push(response.id.clone()),
            _ => {}
        }
    }
    asked.retain(|confirmation| !settled.contains(&confirmation.id));
    asked
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use oi_kit_provider_types::conversation::message::Message;

    use super::*;
    use crate::configuration::Live;

    fn asked(id: &str) -> Message {
        Message::assistant().with_action_required(
            id.to_string(),
            "bash".to_string(),
            serde_json::Map::new(),
            Some("Allow?".to_string()),
        )
    }

    #[test]
    fn a_confirmation_is_unanswered_until_answered_or_responded_to() {
        let conversation = Conversation::new_unvalidated([asked("a"), asked("b"), asked("c")]);
        let ids = |conversation: &Conversation| -> Vec<String> {
            unanswered(conversation)
                .into_iter()
                .map(|confirmation| confirmation.id)
                .collect()
        };
        assert_eq!(ids(&conversation), ["a", "b", "c"]);
        let conversation = Conversation::new_unvalidated([
            asked("a"),
            asked("b"),
            asked("c"),
            confirmation_response_message("a", Permission::AllowOnce),
            Message::user().with_tool_response("b", Ok(output::error("x").into_result())),
        ]);
        assert_eq!(ids(&conversation), ["c"]);
    }

    /// A keystore that is locked: it answers no key while it is.
    struct Locked {
        keys: crate::keys::Held,
        locked: AtomicBool,
    }

    impl crate::Keys for Locked {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            if self.locked.load(Ordering::SeqCst) {
                return Err("the keystore is locked".to_string());
            }
            self.keys.get(name)
        }

        fn set(&self, name: &str, key: &str) -> Result<(), String> {
            self.keys.set(name, key)
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.keys.remove(name)
        }
    }

    /// An agent over `dir`, its configuration read from `config` with
    /// `keys` as the keystore.
    fn agent(
        dir: &std::path::Path,
        config: &std::path::Path,
        keys: Arc<dyn crate::Keys>,
    ) -> Arc<Agent> {
        let live = Live::start(
            Some(config.to_path_buf()),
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

    #[tokio::test]
    async fn a_turn_tells_once_of_a_keystore_that_does_not_answer_and_takes_the_change_once_it_does()
     {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[context]\ncompaction = true\n").unwrap();
        let keys = Arc::new(Locked {
            keys: crate::keys::Held::of(&[("web_search.exa", "search-key")]),
            locked: AtomicBool::new(false),
        });
        let agent = agent(
            dir.path(),
            &config,
            Arc::clone(&keys) as Arc<dyn crate::Keys>,
        );
        let record = crate::record::Record::create(dir.path(), "s", &work).unwrap();
        let configuration = agent.live.latest().configuration;
        let session = agent.hold("s", record, &work, Vec::new(), &configuration);
        let cancel = CancellationToken::new();

        // Locked, a change is not taken, and the turn tells the session.
        keys.locked.store(true, Ordering::SeqCst);
        std::fs::write(&config, "[context]\ncompaction = false\n").unwrap();
        let _ = agent.settle("s", &session, None, &cancel).await;
        assert!(agent.live.latest().configuration.context.compaction);
        let told = session.told_unusable.load(Ordering::SeqCst);
        assert_ne!(told, 0, "the session was told of the change");

        // The same change on the next turn: not told again.
        let _ = agent.settle("s", &session, None, &cancel).await;
        assert_eq!(session.told_unusable.load(Ordering::SeqCst), told);
        assert!(agent.live.latest().configuration.context.compaction);

        // Unlocked, the change is taken without a file changing.
        keys.locked.store(false, Ordering::SeqCst);
        let _ = agent.settle("s", &session, None, &cancel).await;
        assert!(!agent.live.latest().configuration.context.compaction);
    }
}
