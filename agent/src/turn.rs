//! A turn: oi-kit's state machine run over a session's record. The machine
//! loads the session from the record before each pass and the effects of a
//! pass are written to it, so the record is all the turn's state.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::exit_on_error::ExitOnErrorOperation;
use oi_kit_agent::inference::{
    InferenceEffect, InferenceRequestPreparer, InferenceRunner, PreparedInferenceRequest,
};
use oi_kit_agent::machine::{EffectHandler, MachineSession, SessionLoader, StateMachine, Step};
use oi_kit_agent::operation::{ConversationEffect, Emitter, InferenceInput, MachineEffect};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::token_usage::ProviderUsage;
use tokio_util::sync::CancellationToken;

use oi_kit_agent::tool::ToolOperation;
use oi_kit_agent::tool_approval::ToolApprovalOperation;
use oi_kit_agent::unhandled_tool_calls::UnhandledToolCallsOperation;

use crate::approval::Tiers;
use crate::provider::Model;
use crate::record::{Entry, Folded, MessageEdit, Record, Section, fold};
use crate::tools::place::Place;
use crate::tools::{BuiltIn, HasPlace};

/// What a pass of the machine does, as the record keeps it.
pub(crate) enum Effect {
    Conversation(ConversationEffect),
    Usage(Box<ProviderUsage>),
}

impl MachineEffect for Effect {
    fn ensure_message_ids(&mut self) {
        if let Self::Conversation(effect) = self {
            effect.ensure_message_ids();
        }
    }
}

impl From<Message> for Effect {
    fn from(message: Message) -> Self {
        Self::Conversation(ConversationEffect::AppendMessage(message))
    }
}

impl InferenceEffect for Effect {
    fn record_usage(usage: ProviderUsage) -> Self {
        Self::Usage(Box::new(usage))
    }
}

/// A session as a pass of the machine sees it: its record, folded, and
/// where its tools work.
pub(crate) struct Loaded {
    id: String,
    pub(crate) folded: Folded,
    place: Arc<Place>,
}

impl HasPlace for Loaded {
    fn place(&self) -> &Arc<Place> {
        &self.place
    }
}

impl MachineSession for Loaded {
    fn id(&self) -> &str {
        &self.id
    }

    fn conversation(&self) -> Option<&Conversation> {
        Some(&self.folded.conversation)
    }

    fn reported_context_tokens(&self) -> Option<i64> {
        (self.folded.usage.as_ref()).and_then(|usage| usage.usage.total_tokens)
    }
}

/// The record a turn loads its session from and writes its effects to.
pub(crate) struct Store {
    pub(crate) id: String,
    pub(crate) record: Record,
    pub(crate) place: Arc<Place>,
}

impl Store {
    pub(crate) fn load(&self) -> Result<Loaded> {
        Ok(Loaded {
            id: self.id.clone(),
            folded: fold(&self.record.lines()?),
            place: self.place.clone(),
        })
    }
}

#[async_trait]
impl SessionLoader<Loaded> for Store {
    async fn load(&self, _session_id: &str) -> Result<Loaded> {
        Store::load(self)
    }
}

#[async_trait]
impl EffectHandler<Loaded, Effect> for Store {
    async fn apply_effects(
        &self,
        session: &Loaded,
        effects: &mut [Effect],
        _emit: &Emitter,
    ) -> Result<()> {
        self.record
            .append(entries(&session.folded.conversation, effects))?;
        Ok(())
    }
}

/// The entries `effects` are, in their order. The messages of a pass come
/// in the pieces they were streamed in; pieces of one message (one id) are
/// put together into one entry.
fn entries(conversation: &Conversation, effects: &[Effect]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut messages = Conversation::empty();
    for effect in effects {
        let entry = match effect {
            Effect::Conversation(ConversationEffect::AppendMessage(message)) => {
                messages.push(message.clone());
                continue;
            }
            Effect::Conversation(ConversationEffect::ReplaceConversation(replacement)) => {
                Entry::Replace {
                    conversation: replacement.messages().clone(),
                }
            }
            Effect::Conversation(ConversationEffect::SetMessageVisibility {
                message_id,
                user_visible,
                agent_visible,
            }) => Entry::MessageEdit {
                target_id: message_id.clone(),
                edit: MessageEdit::Visibility {
                    user_visible: *user_visible,
                    agent_visible: *agent_visible,
                },
            },
            Effect::Conversation(ConversationEffect::SetMessageOperationNote {
                message_id,
                operation,
                key,
                value,
            }) => Entry::MessageEdit {
                target_id: message_id.clone(),
                edit: MessageEdit::Note {
                    operation: operation.clone(),
                    key: key.clone(),
                    value: value.clone(),
                },
            },
            Effect::Conversation(ConversationEffect::PatchToolRequestMeta {
                tool_call_id,
                patch,
            }) => {
                let Some(target_id) = requesting(conversation, &messages, tool_call_id) else {
                    continue;
                };
                Entry::MessageEdit {
                    target_id,
                    edit: MessageEdit::ToolMeta {
                        tool_call_id: tool_call_id.clone(),
                        patch: patch.clone(),
                    },
                }
            }
            Effect::Usage(usage) => Entry::Usage {
                usage: usage.clone(),
            },
        };
        flush(&mut messages, &mut entries);
        entries.push(entry);
    }
    flush(&mut messages, &mut entries);
    entries
}

fn flush(messages: &mut Conversation, entries: &mut Vec<Entry>) {
    let messages = std::mem::replace(messages, Conversation::empty());
    (entries)
        .extend((messages.messages().iter().cloned()).map(|message| Entry::Message { message }));
}

/// The id of the message holding the tool request `tool_call_id`, among
/// the recorded ones and those of this pass.
fn requesting(recorded: &Conversation, pass: &Conversation, tool_call_id: &str) -> Option<String> {
    (recorded.iter().chain(pass.iter()))
        .rev()
        .find(|message| {
            message.content.iter().any(|content| {
                matches!(content, MessageContent::ToolRequest(request) if request.id == tool_call_id)
            })
        })
        .and_then(|message| message.id.clone())
}

/// The sections a session's system prompt starts with: who the agent is,
/// and where it was started.
pub(crate) fn first_sections(cwd: &Path) -> Vec<Section> {
    [
        ("identity", "You are a coding agent.".to_string()),
        (
            "environment",
            format!(
                "Working directory: {}\nOperating system: {}",
                cwd.display(),
                std::env::consts::OS
            ),
        ),
    ]
    .into_iter()
    .map(|(name, text)| Section {
        name: name.to_string(),
        text: Some(text),
    })
    .collect()
}

/// Sends the system prompt the record holds, whatever the operations
/// contribute: the prefix stays what the session started with.
struct RecordedPrompt;

#[async_trait]
impl InferenceRequestPreparer<Loaded> for RecordedPrompt {
    async fn prepare(
        &self,
        session: &Loaded,
        _conversation: &Conversation,
        input: InferenceInput,
    ) -> Result<PreparedInferenceRequest> {
        let system_prompt = (session.folded.sections.iter())
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        Ok(PreparedInferenceRequest {
            system_prompt,
            tools: input.tools,
            additional_messages: Vec::new(),
        })
    }
}

/// Runs the machine over `store` until it yields or `cancel` stops it; the
/// session as it was left.
pub(crate) async fn run(
    store: &Store,
    model: &Model,
    cancel: CancellationToken,
    emit: &Emitter,
) -> Result<Loaded> {
    let inference = InferenceRunner::new(model.provider.clone(), model.config.clone())
        .with_request_preparer(Arc::new(RecordedPrompt));
    // The approval before the tools, so no call it would ask about runs
    // unasked; the unclaimed calls answered before the model is asked again.
    let steps: Vec<Step<'_, Loaded, Effect>> = vec![
        Step::Operation(Arc::new(ExitOnErrorOperation)),
        Step::Operation(Arc::new(ToolApprovalOperation::new(Arc::new(Tiers)))),
        Step::Operation(Arc::new(
            ToolOperation::new().with_provider(Arc::new(BuiltIn)),
        )),
        Step::Operation(Arc::new(UnhandledToolCallsOperation::new())),
        Step::Inference(Arc::new(inference)),
    ];
    StateMachine::new(steps, cancel)
        .run(store, &store.id, emit)
        .await
}

#[cfg(test)]
mod tests;
