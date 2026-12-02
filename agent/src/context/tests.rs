use std::path::Path;

use oi_kit_agent::machine::MachineSession;
use oi_kit_agent::operation::{Emitter, Operation, OperationResult};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::MessageContent;
use oi_kit_provider_types::conversation::token_usage::{ProviderUsage, Usage};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::clearing::plan;
use super::*;
use crate::record::{Entry, MessageEdit, Record, fold};

#[test]
fn the_threshold_is_the_window_less_the_reserve_and_nothing_passes_a_window_no_larger() {
    assert_eq!(threshold(100_000, 20_000), 0.8);
    assert_eq!(threshold(16_384, COMPACTION_RESERVE), 0.0);
    assert_eq!(threshold(8_000, COMPACTION_RESERVE), 0.0);
}

/// A call of `fs_read` on `path`, and its result, `chars` characters long.
fn call(id: &str, path: &str, chars: usize) -> [Message; 2] {
    let request = CallToolRequestParams::new("fs_read")
        .with_arguments(json!({ "path": path }).as_object().unwrap().clone());
    let result = CallToolResult::success(vec![ContentBlock::text("x".repeat(chars))]);
    [
        Message::assistant()
            .with_tool_request(id, Ok(request))
            .with_id(format!("ask-{id}")),
        Message::user()
            .with_tool_response(id, Ok(result))
            .with_id(format!("got-{id}")),
    ]
}

fn conversation(calls: &[(&str, usize)]) -> Vec<Message> {
    let mut messages = vec![Message::user().with_text("go").with_id("prompt")];
    for (id, chars) in calls {
        messages.extend(call(id, &format!("{id}.txt"), *chars));
    }
    messages
}

#[test]
fn the_results_older_than_the_tail_are_planned_to_be_cleared() {
    let messages = conversation(&[("a", 4_000), ("b", 4_000), ("c", 4_000)]);
    // A tail of one result's size keeps the last one only.
    let planned: Vec<String> = (plan(&messages, 1_000).into_iter())
        .map(|cleared| cleared.message_id)
        .collect();
    assert_eq!(planned, ["got-a", "got-b"]);
    // A tail larger than all of them keeps all of them.
    assert!(plan(&messages, 100_000).is_empty());
}

#[test]
fn a_cleared_copy_is_the_models_only_and_names_the_call_it_stands_for() {
    let messages = conversation(&[("a", 4_000)]);
    let [cleared] = plan(&messages, 0).try_into().unwrap();
    let copy = cleared_copy(&messages[2], &cleared.placeholders);
    assert_eq!(copy.id.as_deref(), Some("got-a.cleared"));
    assert!(copy.is_agent_visible() && !copy.is_user_visible());
    let text = (copy.content.iter())
        .find_map(MessageContent::as_tool_response_text)
        .unwrap();
    assert!(text.contains("fs_read path=\"a.txt\""), "{text}");
    assert!(message_chars(&copy) < message_chars(&messages[2]) / 10);
}

#[test]
fn a_cleared_result_is_folded_hidden_from_the_model_with_its_placeholder_in_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/work")).unwrap();
    let messages = conversation(&[("a", 4_000), ("b", 40)]);
    let [cleared] = plan(&messages, 10).try_into().unwrap();
    record
        .append((messages.into_iter()).map(|message| Entry::Message { message }))
        .unwrap();
    record
        .append([
            Entry::Usage {
                usage: Box::new(ProviderUsage::new("m".into(), Usage::default())),
            },
            Entry::MessageEdit {
                target_id: cleared.message_id,
                edit: MessageEdit::Cleared {
                    placeholders: cleared.placeholders,
                },
            },
        ])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    let ids = |messages: Vec<Message>| -> Vec<String> {
        messages
            .into_iter()
            .map(|message| message.id.unwrap())
            .collect()
    };
    let all = folded.conversation.messages().clone();
    assert_eq!(
        ids(folded.conversation.agent_visible_messages()),
        ["prompt", "ask-a", "got-a.cleared", "ask-b", "got-b"]
    );
    let shown: Vec<Message> = all.into_iter().filter(Message::is_user_visible).collect();
    assert_eq!(ids(shown), ["prompt", "ask-a", "got-a", "ask-b", "got-b"]);
    assert!(folded.cleared_chars > 3_500, "{}", folded.cleared_chars);
}

/// A session whose last request used `tokens`.
struct Used {
    tokens: Option<i64>,
}

impl MachineSession for Used {
    fn id(&self) -> &str {
        "s"
    }

    fn conversation(&self) -> Option<&Conversation> {
        None
    }

    fn reported_context_tokens(&self) -> Option<i64> {
        self.tokens
    }
}

enum Out {
    Cleared(Cleared),
}

impl From<Cleared> for Out {
    fn from(cleared: Cleared) -> Self {
        Self::Cleared(cleared)
    }
}

/// What `clearing` clears of `messages` once the last request used `tokens`.
async fn clear(clearing: &Clearing, tokens: i64, messages: Vec<Message>) -> Vec<String> {
    let (events, _heard) = tokio::sync::mpsc::unbounded_channel();
    let emit = Emitter::new(events, CancellationToken::new());
    let session = Used {
        tokens: Some(tokens),
    };
    let conversation = Conversation::new_unvalidated(messages);
    let result = Operation::<Used, Out>::run(clearing, &session, &conversation, &emit)
        .await
        .unwrap();
    match result {
        OperationResult::NotApplicable => Vec::new(),
        OperationResult::Applied(step) => (step.effects.into_iter())
            .map(|Out::Cleared(cleared)| cleared.message_id)
            .collect(),
    }
}

#[tokio::test]
async fn clearing_runs_once_within_the_reserve_of_the_window_and_only_when_it_takes_out_enough() {
    // A window of 100k tokens, cleared within 20k of it, keeping 1k tokens
    // of results and taking out at least 2k.
    let clearing = Clearing::with(100_000, 20_000, 1_000, 2_000);
    let messages = conversation(&[("a", 20_000), ("b", 20_000)]);
    // The last result, 5k tokens, came after the request that used them.
    assert!(clear(&clearing, 74_000, messages.clone()).await.is_empty());
    assert_eq!(clear(&clearing, 81_000, messages).await, ["got-a"]);
    // Too little to take out.
    let small = conversation(&[("a", 4_000), ("b", 20_000)]);
    assert!(clear(&clearing, 81_000, small).await.is_empty());
}
