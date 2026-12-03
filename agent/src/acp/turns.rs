//! A session's turns: an input recorded and the machine run over the
//! record until it yields; while it yields on calls a person is to confirm,
//! each is put to the client (`session/request_permission`), its answer
//! recorded, and the machine run again.

use std::sync::Arc;

use agent_client_protocol_schema::v2;
use oi_kit_agent::events::AgentEvent;
use oi_kit_agent::operation::Emitter;
use oi_kit_agent::tool_approval::confirmation_response_message;
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{
    ActionRequiredData, Message, MessageContent, ToolResponse,
};
use oi_kit_provider_types::permission::Permission;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::tasks::{Children, Tasks};
use super::updates::{self, Stop};
use super::{Agent, Session, Work, options, send_update, tool_calls};
use crate::judge::Judge;
use crate::record::Entry;
use crate::tools::output;
use crate::turn;

/// A call the machine waits for a person to confirm.
struct Confirmation {
    id: String,
    tool: String,
    arguments: serde_json::Map<String, Value>,
    prompt: Option<String>,
}

const ALLOW: &str = "allow_once";
const REJECT: &str = "reject_once";

impl Agent {
    /// Runs `session`'s waiting work, one turn each, until none waits.
    pub(super) async fn drive(self: Arc<Self>, id: String, session: Arc<Session>) {
        loop {
            let next = {
                let mut turns = session.turns();
                match turns.waiting.pop_front() {
                    Some(work) => {
                        let cancel = CancellationToken::new();
                        turns.cancel = Some(cancel.clone());
                        Some((work, cancel))
                    }
                    None => {
                        turns.running = false;
                        turns.cancel = None;
                        None
                    }
                }
            };
            let Some((work, cancel)) = next else {
                return;
            };
            let stop = match work {
                Work::Input { message_id, text } => {
                    self.input(&id, &session, message_id, text, cancel).await
                }
                Work::Settle => self.settle(&id, &session, None, &cancel).await,
                // The reports were told in a turn that ran meanwhile.
                Work::Reports if !session.store.jobs().wakes() => continue,
                // The turn's messages are those after the last one there is.
                Work::Reports => {
                    let last = (session.store.load().ok()).and_then(|loaded| {
                        (loaded.folded.conversation.messages().last())
                            .and_then(|message| message.id.clone())
                    });
                    self.settle(&id, &session, last, &cancel).await
                }
            };
            if let Stop::Failed(why) = &stop {
                self.update(&id, updates::failure(why));
            }
            self.update(&id, updates::idle(Some(&stop)));
            // A job that ended while the model was asked last is told in a
            // turn of its own; after a turn that was cancelled or failed, at
            // the next turn.
            if matches!(stop, Stop::EndTurn) && session.store.jobs().wakes() {
                session.turns().waiting.push_back(Work::Reports);
            }
        }
    }

    async fn input(
        self: &Arc<Self>,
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
        self.settle(id, session, Some(message_id), &cancel).await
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
        let models = match &self.models {
            Ok(models) => models,
            Err(why) => return Stop::Failed(why.clone()),
        };
        loop {
            let (pending, selection) = match session.store.load() {
                Ok(loaded) => (
                    unanswered(&loaded.folded.conversation),
                    options::selection(models, &loaded.folded, self.decisions.is_some()),
                ),
                Err(error) => return Stop::Failed(error.to_string()),
            };
            // The model and effort switched to last, as the turn starts.
            let model = match models.model(&selection.choice) {
                Ok(model) => model,
                Err(why) => return Stop::Failed(why),
            };
            let mut model = model;
            if let Some(effort) = selection.effort {
                model.config = models.with_effort(&selection.choice, model.config, effort);
            }
            let run = turn::Run {
                model,
                judge: (self.decisions.clone())
                    .filter(|_| selection.mode == options::Mode::Auto)
                    .map(|decisions| Arc::new(Judge::new(decisions))),
                continuation: self.decisions.clone().filter(|_| selection.continuation),
                // A child starts no child of its own.
                tasks: (session.store.task.is_none()).then(|| turn::Tasking {
                    tool: Arc::new(Tasks::new(self.clone())),
                    children: Arc::new(Children::new(self.clone())),
                }),
                read_only: selection.mode == options::Mode::ReadOnly,
                context: self.context,
                tell: {
                    let (agent, id) = (self.clone(), id.to_string());
                    Arc::new(move |unread| agent.update(&id, updates::skill_unread(unread)))
                },
            };
            if !pending.is_empty() {
                self.update(id, updates::requires_action());
                for confirmation in pending {
                    let Some(permission) = self.ask(id, &confirmation, cancel).await else {
                        if !self.ending.load(std::sync::atomic::Ordering::SeqCst) {
                            self.close_unanswered(id, session);
                        }
                        return Stop::Cancelled;
                    };
                    let answer =
                        confirmation_response_message(&confirmation.id, permission.clone());
                    if let Err(error) =
                        (session.store.record).append([Entry::Message { message: answer }])
                    {
                        return Stop::Failed(error.to_string());
                    }
                    if permission == Permission::AllowOnce {
                        self.update(id, tool_calls::running(&confirmation.id));
                    }
                }
            }
            self.update(id, updates::running());
            let (events, mut heard) = mpsc::unbounded_channel();
            let (out, session_id) = (self.out.clone(), id.to_string());
            let root = session.store.place().root().to_path_buf();
            let forward = tokio::spawn(async move {
                while let Some(event) = heard.recv().await {
                    match event {
                        AgentEvent::Message(message) => {
                            for update in updates::pieces(&message, &root) {
                                send_update(&out, &session_id, update);
                            }
                        }
                        AgentEvent::HistoryReplaced(conversation) => {
                            if let Some(summary) = updates::summary_of(&conversation) {
                                send_update(&out, &session_id, updates::compacted(summary));
                            }
                        }
                        _ => {}
                    }
                }
            });
            let emit = Emitter::new(events, cancel.clone());
            let before = session.store.place().root().to_path_buf();
            let ran = turn::run(&session.store, &run, cancel.clone(), &emit).await;
            drop(emit);
            let _ = forward.await;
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

    /// Puts `confirmation` to the client; its answer, or `None` when the turn
    /// was cancelled or the client cancelled the request.
    async fn ask(
        &self,
        id: &str,
        confirmation: &Confirmation,
        cancel: &CancellationToken,
    ) -> Option<Permission> {
        let input = Value::Object(confirmation.arguments.clone());
        let call = v2::ToolCallUpdate::new(confirmation.id.clone())
            .name(confirmation.tool.clone())
            .title(tool_calls::title(&confirmation.tool, &input))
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
        request.subject = Some(v2::RequestPermissionSubject::ToolCall(Box::new(
            v2::ToolCallPermissionSubject::new(call),
        )));
        let answered = self
            .out
            .request(v2::CLIENT_METHOD_NAMES.session_request_permission, request);
        let answer = tokio::select! {
            answer = answered => answer.ok()?.ok()?,
            () = cancel.cancelled() => return None,
        };
        let response: v2::RequestPermissionResponse = serde_json::from_value(answer).ok()?;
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
                let result = output::error("The call was cancelled before it ran.").into_result();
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
    use oi_kit_provider_types::conversation::message::Message;

    use super::*;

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
}
