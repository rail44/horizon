//! Clearing: once the context comes within a reserve of the window, the
//! tool results older than the most recent ones (about [`CLEARING_TAIL`]
//! tokens of them) are hidden from the model, each sent as one line that
//! names the call and how to see it again. It runs only when that takes
//! out at least [`CLEARING_FLOOR`] tokens, so the prompt cache is lost
//! seldom. A result is hidden by a `cleared` edit of the record: the
//! record keeps it whole and the person still sees it.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::compaction::proactive_compaction_tokens;
use oi_kit_agent::machine::MachineSession;
use oi_kit_agent::operation::{Emitter, Operation, OperationResult, applied, not_applicable};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent, ToolResponse};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::Value;

use super::{
    CHARS_PER_TOKEN, CLEARING_FLOOR, CLEARING_RESERVE, CLEARING_TAIL, Chars, ObservedModel, Window,
    message_chars, response_chars,
};
use crate::text::cut;

const NAME: &str = "clearing";
/// The note a message sent in place of a cleared one carries.
const COPY_NOTE: &str = "copy";

/// One message whose tool results are cleared, with the text sent in
/// place of each, by its tool call's id.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cleared {
    pub(crate) message_id: String,
    pub(crate) placeholders: BTreeMap<String, String>,
}

/// The clearing operation for a model whose window is `window` tokens.
pub(crate) struct Clearing {
    window: Arc<Window>,
    reserve: usize,
    tail: usize,
    floor: usize,
}

impl Clearing {
    pub(crate) fn new(window: Arc<Window>) -> Self {
        Self {
            window,
            reserve: CLEARING_RESERVE,
            tail: CLEARING_TAIL,
            floor: CLEARING_FLOOR,
        }
    }

    /// Clearing with its reserve, tail and floor given, in tokens.
    #[cfg(test)]
    pub(crate) fn with(window: usize, reserve: usize, tail: usize, floor: usize) -> Self {
        Self {
            window: Arc::new(Window::known(Some(window))),
            reserve,
            tail,
            floor,
        }
    }
}

#[async_trait]
impl<S, E> Operation<S, E> for Clearing
where
    S: MachineSession + ObservedModel + Send + Sync + 'static,
    E: From<Cleared> + Send + 'static,
{
    fn name(&self) -> &'static str {
        NAME
    }

    async fn run(
        &self,
        session: &S,
        conversation: &Conversation,
        _emit: &Emitter,
    ) -> Result<OperationResult<E>> {
        let Some(window) = self
            .window
            .tokens_for_session(session.observed_model())
            .await
        else {
            return not_applicable();
        };
        let threshold = super::threshold(window, self.reserve);
        let over =
            proactive_compaction_tokens(session, conversation, &Chars, window, threshold).await?;
        if over.is_none() {
            return not_applicable();
        }
        let plan = plan(conversation.messages(), self.tail * CHARS_PER_TOKEN);
        let recovered: usize = (plan.iter())
            .filter_map(|cleared| {
                let message = (conversation.iter())
                    .find(|message| message.id.as_deref() == Some(cleared.message_id.as_str()))?;
                let copy = cleared_copy(message, &cleared.placeholders);
                Some(message_chars(message).saturating_sub(message_chars(&copy)))
            })
            .sum();
        if recovered / CHARS_PER_TOKEN < self.floor {
            return not_applicable();
        }
        applied(plan.into_iter().map(E::from))
    }
}

/// The messages of tool results to clear: those the model is sent, older
/// than the most recent `tail` characters of them.
pub(crate) fn plan(messages: &[Message], tail: usize) -> Vec<Cleared> {
    let results: Vec<&Message> = (messages.iter())
        .filter(|message| {
            message.is_agent_visible()
                && !is_copy(message)
                && message.id.is_some()
                && (message.content.iter()).any(|content| content.as_tool_response().is_some())
        })
        .collect();
    let mut kept = 0;
    let mut older = results.len();
    for (at, message) in results.iter().enumerate().rev() {
        if kept >= tail {
            break;
        }
        kept += message_chars(message);
        older = at;
    }
    (results[..older].iter())
        .filter_map(|message| {
            let placeholders: BTreeMap<String, String> = (message.content.iter())
                .filter_map(MessageContent::as_tool_response)
                .map(|response| (response.id.clone(), placeholder(messages, response)))
                .collect();
            Some(Cleared {
                message_id: message.id.clone()?,
                placeholders,
            })
        })
        .collect()
}

/// `message` as the model is sent it once the results of `placeholders`
/// are cleared: each such result's body is its placeholder's text. The
/// copy is the model's only, and its id is the message's own, marked.
pub(crate) fn cleared_copy(message: &Message, placeholders: &BTreeMap<String, String>) -> Message {
    let mut copy = message.clone();
    copy.id = message.id.as_ref().map(|id| format!("{id}.cleared"));
    copy.metadata.user_visible = false;
    copy.metadata.agent_visible = true;
    (copy.metadata).set_operation_note(NAME, COPY_NOTE, Value::Bool(true));
    for content in &mut copy.content {
        if let MessageContent::ToolResponse(response) = content
            && let Some(text) = placeholders.get(&response.id)
        {
            response.tool_result = Ok(CallToolResult::success(vec![ContentBlock::text(
                text.clone(),
            )]));
        }
    }
    copy
}

fn is_copy(message: &Message) -> bool {
    (message.metadata.operation_note(NAME, COPY_NOTE)).is_some()
}

/// The line sent in place of `response`: its tool, the argument that says
/// what it was run on, and its size.
fn placeholder(messages: &[Message], response: &ToolResponse) -> String {
    let request = (messages.iter())
        .flat_map(|message| &message.content)
        .filter_map(MessageContent::as_tool_request)
        .find(|request| request.id == response.id)
        .and_then(|request| request.tool_call.as_ref().ok());
    let described = match request {
        Some(call) => {
            let arguments = Value::Object(call.arguments.clone().unwrap_or_default());
            match key_argument(&arguments) {
                Some(argument) => format!("{} {argument}", call.name),
                None => call.name.to_string(),
            }
        }
        None => "a tool".to_string(),
    };
    let chars = response_chars(response);
    format!(
        "[An old tool result was cleared to save context: {described} ({chars} characters). \
         Run the tool again to see it.]"
    )
}

/// The argument of a call that says what it ran on, cut to 120 characters.
fn key_argument(arguments: &Value) -> Option<String> {
    ["path", "command", "pattern", "query", "url"]
        .iter()
        .find_map(|key| {
            let value = arguments.get(key)?.as_str()?;
            let (cut, truncated) = cut(value, 120);
            let more = if truncated { "…" } else { "" };
            Some(format!("{key}=\"{cut}{more}\""))
        })
}

impl Clearing {
    /// Its step for `turn`: when clearing is on.
    pub(crate) fn step<'a>(
        turn: &crate::assembly::Turn<'a>,
    ) -> Option<crate::assembly::TurnStep<'a>> {
        turn.run.context.clearing.then(|| {
            oi_kit_agent::machine::Step::Operation(Arc::new(Self::new(
                turn.run.model.window.clone(),
            )))
        })
    }
}
