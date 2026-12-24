//! Keeping a session's conversation within its model's window
//! (docs/agent-oikit-runtime-design.md, "文脈の管理"). Two operations,
//! each run once the context comes within a reserve of the window:
//! clearing, which hides the bodies of old tool results from the model and
//! can be undone, and compaction, which has the model summarize the older
//! conversation and sends the summary in its place, with the recent part
//! as it was.

mod clearing;
mod compaction;
pub(crate) mod window;

use async_trait::async_trait;
use oi_kit_context_management::TokenEstimator;
use oi_kit_provider_types::conversation::message::{Message, MessageContent, ToolResponse};

pub(crate) use clearing::{Cleared, Clearing, cleared_copy};
pub(crate) use compaction::Compaction;
pub(crate) use window::{ObservedModel, Window};

/// Characters counted as one token where a count is estimated.
pub(crate) const CHARS_PER_TOKEN: usize = 4;
/// Clearing runs once the context is within this many tokens of the window.
pub(crate) const CLEARING_RESERVE: usize = 49_152;
/// Compaction runs once the context is within this many tokens of the
/// window: room for the summary the model writes.
pub(crate) const COMPACTION_RESERVE: usize = 16_384;
/// The most recent tool results, about this many tokens of them, are kept.
pub(crate) const CLEARING_TAIL: usize = 16_384;
/// Compaction keeps about this many tokens of the most recent
/// conversation as it was.
pub(crate) const COMPACTION_TAIL: usize = 20_000;
/// Clearing runs only when it takes out at least this many tokens.
pub(crate) const CLEARING_FLOOR: usize = 16_384;

/// The share of `window` the context passes once it is within `reserve`
/// of it, as oi-kit's thresholds are given; `0`, which nothing passes,
/// when the window is no larger than the reserve.
pub(crate) fn threshold(window: usize, reserve: usize) -> f64 {
    if window <= reserve {
        return 0.0;
    }
    (window - reserve) as f64 / window as f64
}

/// The characters of `message` a request carries, as estimated: of a tool
/// result, its content (not its structured copy, which is not sent).
pub(crate) fn message_chars(message: &Message) -> usize {
    (message.content.iter())
        .map(|content| match content {
            MessageContent::ToolResponse(response) => response_chars(response),
            other => serde_json::to_string(other).map_or(0, |text| text.chars().count()),
        })
        .sum()
}

/// The characters of `response` a request carries.
pub(crate) fn response_chars(response: &ToolResponse) -> usize {
    let text = match &response.tool_result {
        Ok(result) => serde_json::to_string(&result.content),
        Err(error) => serde_json::to_string(error),
    };
    text.map_or(0, |text| text.chars().count())
}

/// Estimates a count of tokens from characters, [`CHARS_PER_TOKEN`] each.
pub(crate) struct Chars;

#[async_trait]
impl TokenEstimator for Chars {
    async fn count_chat_tokens(&self, system: &str, messages: &[Message]) -> usize {
        let chars = system.chars().count() + messages.iter().map(message_chars).sum::<usize>();
        chars / CHARS_PER_TOKEN
    }

    async fn count_text_tokens(&self, text: &str) -> usize {
        text.chars().count() / CHARS_PER_TOKEN
    }
}

#[cfg(test)]
mod tests;
