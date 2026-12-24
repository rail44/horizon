//! Compaction: once the context comes within a reserve of the window, the
//! conversation older than its most recent part (about
//! [`COMPACTION_TAIL`] tokens, cut where no tool call is parted from its
//! result) is summarized by the model in a request of its own, with
//! oi-kit's summary and its template. The model is then sent the summary,
//! the turn's prompt again when it was among what was summarized, and the
//! recent part as it was. The same is done when a request is refused as
//! too long for the window.
//!
//! The conversation is written whole (a `replace`): the older messages
//! stay in it, hidden from the model, so the person still sees them.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::compaction::proactive_compaction_tokens;
use oi_kit_agent::inference::InferenceEffect;
use oi_kit_agent::machine::MachineSession;
use oi_kit_agent::operation::{
    ConversationEffect, Emitter, Operation, OperationResult, applied, messages_since_kickoff,
    not_applicable, trailing_error, yielded_with,
};
use oi_kit_context_management::{CompactionModel, Templates, UnusableSummaryError, summarize};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{
    Message, MessageErrorKind, MessageMetadata, ToolResponse,
};
use rmcp::model::Role;

use super::{
    CHARS_PER_TOKEN, COMPACTION_RESERVE, COMPACTION_TAIL, Chars, ObservedModel, Window,
    message_chars,
};

/// How many requests refused as too long one turn recovers from.
const RECOVERIES: usize = 2;

/// The compaction operation for a model whose window is `window` tokens,
/// summarizing with `model`.
pub(crate) struct Compaction {
    model: Arc<dyn CompactionModel>,
    window: Arc<Window>,
    reserve: usize,
    tail: usize,
    templates: Templates,
}

impl Compaction {
    pub(crate) fn new(model: Arc<dyn CompactionModel>, window: Arc<Window>) -> Self {
        Self {
            model,
            window,
            reserve: COMPACTION_RESERVE,
            tail: COMPACTION_TAIL,
            templates: Templates::default(),
        }
    }

    /// Compaction with its reserve and tail given, in tokens.
    #[cfg(test)]
    pub(crate) fn with(
        model: Arc<dyn CompactionModel>,
        window: usize,
        reserve: usize,
        tail: usize,
    ) -> Self {
        Self {
            reserve,
            tail,
            ..Self::new(model, Arc::new(Window::known(Some(window))))
        }
    }
}

#[async_trait]
impl<S, E> Operation<S, E> for Compaction
where
    S: MachineSession + ObservedModel + Send + Sync + 'static,
    E: InferenceEffect + From<ConversationEffect>,
{
    fn name(&self) -> &'static str {
        "compaction"
    }

    async fn run(
        &self,
        session: &S,
        conversation: &Conversation,
        emit: &Emitter,
    ) -> Result<OperationResult<E>> {
        let Some(window) = self
            .window
            .tokens_for_session(session.observed_model())
            .await
        else {
            return not_applicable();
        };
        let recovering =
            trailing_error(conversation) == Some(MessageErrorKind::ContextLengthExceeded);
        if recovering {
            let refused = (messages_since_kickoff(conversation)?.iter())
                .filter(|message| {
                    message.error_kind() == Some(MessageErrorKind::ContextLengthExceeded)
                })
                .count();
            if refused > RECOVERIES {
                return not_applicable();
            }
        } else {
            let threshold = super::threshold(window, self.reserve);
            let over =
                proactive_compaction_tokens(session, conversation, &Chars, window, threshold)
                    .await?;
            if over.is_none()
                || !replied_since_summary(conversation.messages())
                || waits_for_results(conversation.messages())
            {
                return not_applicable();
            }
        }
        let mut messages = conversation.messages().clone();
        if recovering {
            // The refusal is not kept: the turn goes on past it.
            messages.pop();
        }
        let Some(cut) = cut(&messages, self.tail * CHARS_PER_TOKEN) else {
            return not_applicable();
        };
        let older = Conversation::new_unvalidated(messages[..cut].iter().cloned());
        match summarize(
            self.model.as_ref(),
            Some(&Chars),
            &self.templates,
            &older.agent_visible_messages(),
        )
        .await
        {
            Ok(summary) => applied([
                E::record_usage(summary.usage),
                E::from(ConversationEffect::ReplaceConversation(compacted(
                    messages,
                    cut,
                    summary.message,
                ))),
            ]),
            Err(error) => {
                let mut effects: Vec<E> = Vec::new();
                // A summary the model billed but did not give is still usage.
                if let Some(unusable) = error.downcast_ref::<UnusableSummaryError>() {
                    effects.push(E::record_usage(unusable.usage.clone()));
                }
                effects.push(E::from(emit.message(Message::assistant().with_error(
                    MessageErrorKind::Other,
                    format!("The conversation could not be compacted: {error}"),
                ))));
                yielded_with(effects)
            }
        }
    }
}

/// Where the part sent as it was starts: after about `tail` characters of
/// the messages the model is sent, counted from the end, at a message that
/// is not a tool's result (so no call is parted from its result). `None`
/// when nothing before it but a summary would be summarized.
pub(crate) fn cut(messages: &[Message], tail: usize) -> Option<usize> {
    let mut kept = 0;
    let mut at = messages.len();
    for (index, message) in messages.iter().enumerate().rev() {
        if kept >= tail {
            break;
        }
        if message.is_agent_visible() {
            kept += message_chars(message);
        }
        at = index;
    }
    let cut = (0..=at).rev().find(|&index| {
        let message = &messages[index];
        message.is_agent_visible() && !message.is_tool_response()
    })?;
    let summarized = (messages[..cut].iter())
        .any(|message| message.is_agent_visible() && !message.is_compaction_summary());
    summarized.then_some(cut)
}

/// `messages` with those before `cut` hidden from the model, and the
/// summary in their place; the turn's prompt again after it, when the
/// prompt is among them.
fn compacted(messages: Vec<Message>, cut: usize, summary: Message) -> Conversation {
    let prompt = (messages.iter()).rposition(is_prompt);
    let again = (prompt.filter(|prompt| *prompt < cut)).map(|prompt| {
        messages[prompt]
            .agent_visible_content()
            .content
            .into_iter()
            .fold(
                Message::user().with_metadata(MessageMetadata::agent_only()),
                Message::with_content,
            )
    });
    let mut compacted = Vec::with_capacity(messages.len() + 2);
    for (index, mut message) in messages.into_iter().enumerate() {
        if index == cut {
            compacted.push(summary.clone());
            compacted.extend(again.clone());
        }
        if index < cut {
            message.metadata.agent_visible = false;
        }
        compacted.push(message);
    }
    Conversation::new_unvalidated(compacted)
}

/// A person's prompt the model is sent: a user message that is no tool's
/// result, no summary and no turn context, and that no operation put
/// there. Every message an operation adds (instructions a tool reached, a
/// job's report, the turn continued) carries that operation's note; the
/// prompt sent again after a summary is the person's own words and
/// carries none.
fn is_prompt(message: &Message) -> bool {
    message.role == Role::User
        && message.is_agent_visible()
        && !message.is_tool_response()
        && !message.is_compaction_summary()
        && !message.is_turn_context()
        && (message.metadata.operations.as_ref()).is_none_or(|notes| notes.is_empty())
}

/// Whether the model answered after the last summary: compacting again
/// before it did would only summarize the summary.
fn replied_since_summary(messages: &[Message]) -> bool {
    let Some(summary) = (messages.iter())
        .rposition(|message| message.is_compaction_summary() && message.is_agent_visible())
    else {
        return true;
    };
    (messages[summary + 1..].iter())
        .any(|message| message.role == Role::Assistant && message.metadata.inference.is_some())
}

/// Whether a call the model is sent has no result yet: the conversation is
/// not cut between a call and its result.
fn waits_for_results(messages: &[Message]) -> bool {
    let visible: Vec<&Message> = (messages.iter())
        .filter(|message| message.is_agent_visible())
        .collect();
    let answered: Vec<&str> = (visible.iter())
        .flat_map(|message| &message.content)
        .filter_map(|content| content.as_tool_response())
        .map(|response: &ToolResponse| response.id.as_str())
        .collect();
    (visible.iter())
        .flat_map(|message| &message.content)
        .filter_map(|content| content.as_tool_request())
        .any(|request| !answered.contains(&request.id.as_str()))
}

impl Compaction {
    /// Its step for `turn`: when compaction is on, summarizing with the
    /// session's own model.
    pub(crate) fn step<'a>(
        turn: &crate::assembly::Turn<'a>,
    ) -> Option<crate::assembly::TurnStep<'a>> {
        if !turn.run.context.compaction {
            return None;
        }
        let model = &turn.run.model;
        let summarizer = Arc::new(oi_kit_context_management::ProviderModel::new(
            model.provider.clone(),
            model.config.clone(),
        ));
        Some(oi_kit_agent::machine::Step::Operation(Arc::new(Self::new(
            summarizer,
            model.window.clone(),
        ))))
    }
}
