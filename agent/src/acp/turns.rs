//! A session's turns: an input recorded and the machine run over the
//! record until it yields; while it yields on calls a person is to confirm,
//! each is put to the client (`session/request_permission`), its answer
//! recorded, and the machine run again.

use std::sync::Arc;

use agent_client_protocol_schema::v2;
use oi_kit_agent::operation::Emitter;
use oi_kit_agent::tool_approval::confirmation_response_message;
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{
    ActionRequiredData, Message, MessageContent, ToolResponse,
};
use oi_kit_provider_types::permission::Permission;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::tasks::Tasks;
use super::updates::{self, Stop};
use super::{Agent, Session, Work, tool_calls};
use crate::provider;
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
                Work::Input {
                    message_id,
                    content,
                    sent,
                } => {
                    self.input(&id, &session, message_id, content, sent, cancel)
                        .await
                }
                Work::Settle => self.settle(&id, &session, None, &cancel).await,
                // The reports were told in a turn that ran meanwhile.
                Work::Reports if !session.wakes() => continue,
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
            if matches!(stop, Stop::EndTurn) && session.wakes() {
                session.turns().waiting.push_back(Work::Reports);
            }
        }
    }

    async fn input(
        self: &Arc<Self>,
        id: &str,
        session: &Session,
        message_id: String,
        content: Vec<String>,
        sent: Option<serde_json::Value>,
        cancel: CancellationToken,
    ) -> Stop {
        // The model is sent the text made of the prompt; the client is told
        // the prompt as it sent it, kept beside the text.
        let mut input = Message::user();
        for text in content {
            input = input.with_text(text);
        }
        if let Some(sent) = sent {
            (input.metadata).set_operation_note(super::prompt::NAME, super::prompt::SENT, sent);
        }
        let input = input.with_id(message_id.clone());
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
        loop {
            // (Read again each time round: the mode and the model switched
            // while a call waited to be confirmed are the next run's.)
            let loaded = match session.store.load() {
                Ok(loaded) => loaded,
                Err(error) => return Stop::Failed(error.to_string()),
            };
            let run = match self.turn_run(id, &loaded.folded) {
                Ok(run) => run,
                Err(why) => return Stop::Failed(why),
            };
            let pending = unanswered(&loaded.folded.conversation);
            if let Err(stop) = self.confirm(id, session, pending, cancel).await {
                return stop;
            }
            self.update(id, updates::running());
            let (events, forwarding) = updates::forward(
                self.out.clone(),
                id.to_string(),
                session.store.place().root().to_path_buf(),
                self.calls.clone(),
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

    /// What one run of the machine over the session `id` is given: the
    /// model and effort switched to last, the mode, and the agent's own.
    fn turn_run(self: &Arc<Self>, id: &str, folded: &Folded) -> Result<turn::Run, String> {
        let models = self.models.as_ref().map_err(Clone::clone)?;
        let selection = provider::selection(models, folded);
        let mut model = models.model(&selection.choice)?;
        if let Some(effort) = selection.effort {
            model.config = models.with_effort(&selection.choice, model.config, effort);
        }
        Ok(turn::Run {
            model,
            decisions: self.decisions.clone(),
            tasks: Some(Arc::new(Tasks::new(self.clone()))),
            context: self.context,
            services: self.services.clone(),
            show: {
                let (agent, id) = (self.clone(), id.to_string());
                Arc::new(move |shown| agent.show(&id, shown))
            },
        })
    }

    /// Puts each of `pending` to the client and records its answer; how
    /// the turn ended when one was not answered or not recorded.
    async fn confirm(
        &self,
        id: &str,
        session: &Session,
        pending: Vec<Confirmation>,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        if pending.is_empty() {
            return Ok(());
        }
        self.update(id, updates::requires_action());
        for confirmation in pending {
            let Some(permission) = self.ask(id, &confirmation, cancel).await else {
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

    /// Puts `confirmation` to the client; its answer, or `None` when the turn
    /// was cancelled, the request withdrawn from the client, or the client
    /// cancelled the request.
    async fn ask(
        &self,
        id: &str,
        confirmation: &Confirmation,
        cancel: &CancellationToken,
    ) -> Option<Permission> {
        let input = Value::Object(confirmation.arguments.clone());
        let call = v2::ToolCallUpdate::new(confirmation.id.clone())
            .name(confirmation.tool.clone())
            .title(self.calls.shown(&confirmation.tool, &input).title)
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
        let asked = self
            .out
            .request(v2::CLIENT_METHOD_NAMES.session_request_permission, request);
        let request_id = asked.id;
        let answer = tokio::select! {
            answer = asked => answer.ok()?.ok()?,
            () = cancel.cancelled() => {
                self.withdraw(request_id);
                return None;
            }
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

    /// Stops waiting for the permission request `request` and tells the client
    /// it is withdrawn; nothing is sent for one already answered.
    fn withdraw(&self, request: u64) {
        if self.out.withdraw(request) {
            self.out.notify(
                v2::PROTOCOL_LEVEL_METHOD_NAMES.cancel_request,
                v2::CancelRequestNotification::new(request as i64),
            );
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
