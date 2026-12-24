use std::path::Path;
use std::sync::Arc;

use oi_kit_agent::machine::MachineSession;
use oi_kit_agent::operation::{Emitter, Operation, OperationResult};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::MessageContent;
use oi_kit_provider_types::conversation::token_usage::{ProviderUsage, Usage};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::clearing::plan;
use super::compaction::cut;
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

impl ObservedModel for Used {}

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

#[test]
fn the_recent_part_is_cut_off_where_no_call_is_parted_from_its_result() {
    let messages = conversation(&[("a", 4_000), ("b", 4_000)]);
    // The last result alone fills the tail; its call stays with it.
    assert_eq!(cut(&messages, 1_000), Some(3));
    assert_eq!(messages[3].id.as_deref(), Some("ask-b"));
    // A tail that holds everything leaves nothing to summarize.
    assert_eq!(cut(&messages, 100_000), None);
}

/// A model that summarizes with `SUMMARY`.
struct Summarizing;

#[async_trait]
impl oi_kit_context_management::CompactionModel for Summarizing {
    async fn complete(
        &self,
        _system: &str,
        _messages: &[Message],
    ) -> Result<(Message, ProviderUsage), oi_kit_provider_types::errors::ProviderError> {
        Ok((
            Message::assistant().with_text("SUMMARY"),
            ProviderUsage::new("m".into(), Usage::default()),
        ))
    }
}

/// What a test of compaction reads of its effects: the conversation it
/// replaced, if any.
enum Effect {
    Replaced(Conversation),
    Other,
}

impl From<Message> for Effect {
    fn from(_message: Message) -> Self {
        Self::Other
    }
}

impl From<oi_kit_agent::operation::ConversationEffect> for Effect {
    fn from(effect: oi_kit_agent::operation::ConversationEffect) -> Self {
        match effect {
            oi_kit_agent::operation::ConversationEffect::ReplaceConversation(replaced) => {
                Self::Replaced(replaced)
            }
            _ => Self::Other,
        }
    }
}

impl oi_kit_agent::inference::InferenceEffect for Effect {
    fn record_usage(_usage: ProviderUsage) -> Self {
        Self::Other
    }
}

/// The conversation `compaction` replaces `messages` with once the last
/// request used `tokens`; `None` when it does not.
async fn compact(
    compaction: &Compaction,
    tokens: i64,
    messages: Vec<Message>,
) -> Option<Conversation> {
    let (events, _heard) = tokio::sync::mpsc::unbounded_channel();
    let emit = Emitter::new(events, CancellationToken::new());
    let session = Used {
        tokens: Some(tokens),
    };
    let conversation = Conversation::new_unvalidated(messages);
    let result = Operation::<Used, Effect>::run(compaction, &session, &conversation, &emit)
        .await
        .unwrap();
    let OperationResult::Applied(step) = result else {
        return None;
    };
    step.effects.into_iter().find_map(|effect| match effect {
        Effect::Replaced(replaced) => Some(replaced),
        Effect::Other => None,
    })
}

fn sent(conversation: &Conversation) -> Vec<String> {
    (conversation.agent_visible_messages().into_iter())
        .map(|message| match message.id {
            Some(id) => id,
            None => message.as_concat_text(),
        })
        .collect()
}

#[tokio::test]
async fn compaction_sends_the_summary_the_prompt_again_and_the_recent_part_as_it_was() {
    // A window of 100k tokens, compacted within 20k of it, keeping 250
    // tokens (1k characters) of the recent conversation.
    let compaction = Compaction::with(Arc::new(Summarizing), 100_000, 20_000, 250);
    let messages = conversation(&[("a", 4_000), ("b", 4_000)]);
    assert!(
        compact(&compaction, 70_000, messages.clone())
            .await
            .is_none()
    );

    let compacted = compact(&compaction, 81_000, messages).await.unwrap();
    let sent = sent(&compacted);
    assert!(sent[0].contains("SUMMARY"), "{sent:?}");
    assert_eq!(sent[1..], ["go", "ask-b", "got-b"]);
    // The person still sees all of it.
    let shown: Vec<String> = (compacted.iter())
        .filter(|message| message.is_user_visible())
        .filter_map(|message| message.id.clone())
        .collect();
    assert_eq!(shown, ["prompt", "ask-a", "got-a", "ask-b", "got-b"]);
}

#[tokio::test]
async fn the_prompt_sent_again_is_the_persons_not_instructions_a_tool_reached() {
    let compaction = Compaction::with(Arc::new(Summarizing), 100_000, 20_000, 250);
    let mut messages = conversation(&[("a", 4_000), ("b", 4_000)]);
    let mut instructions = Message::user()
        .with_text("<instructions>\nlib's\n</instructions>")
        .with_visibility(false, true)
        .with_id("instructions");
    (instructions.metadata).set_operation_note(
        "nested_instructions",
        "files",
        serde_json::json!({ "lib/AGENTS.md": "0" }),
    );
    messages.insert(3, instructions);
    let compacted = compact(&compaction, 81_000, messages).await.unwrap();
    assert_eq!(sent(&compacted)[1..], ["go", "ask-b", "got-b"]);
}

#[tokio::test]
async fn the_prompt_sent_again_is_the_persons_not_a_jobs_report() {
    let compaction = Compaction::with(Arc::new(Summarizing), 100_000, 20_000, 250);
    let mut messages = conversation(&[("a", 4_000), ("b", 4_000)]);
    let mut report = Message::user()
        .with_text("job 1 ended")
        .with_visibility(false, true)
        .with_id("report");
    (report.metadata).set_operation_note("job_reports", "job", serde_json::json!(1));
    messages.insert(3, report);
    let compacted = compact(&compaction, 81_000, messages).await.unwrap();
    assert_eq!(sent(&compacted)[1..], ["go", "ask-b", "got-b"]);
}

#[tokio::test]
async fn the_prompt_sent_again_is_the_persons_not_the_turn_continued() {
    let compaction = Compaction::with(Arc::new(Summarizing), 100_000, 20_000, 250);
    let mut messages = conversation(&[("a", 4_000), ("b", 4_000)]);
    let mut continued = Message::user().with_text("Continue.").with_id("continued");
    (continued.metadata).set_operation_note("continuation", "continue", serde_json::json!(true));
    messages.insert(3, continued);
    let compacted = compact(&compaction, 81_000, messages).await.unwrap();
    assert_eq!(sent(&compacted)[1..], ["go", "ask-b", "got-b"]);
}

#[tokio::test]
async fn a_request_refused_as_too_long_is_compacted_and_the_refusal_is_not_kept() {
    let compaction = Compaction::with(Arc::new(Summarizing), 100_000, 20_000, 250);
    let mut messages = conversation(&[("a", 4_000), ("b", 4_000)]);
    messages.push(
        Message::assistant()
            .with_error(
                oi_kit_provider_types::conversation::message::MessageErrorKind::ContextLengthExceeded,
                "too long",
            )
            .with_id("refused"),
    );
    // Whatever the last request used.
    let compacted = compact(&compaction, 10, messages).await.unwrap();
    assert!(
        compacted
            .iter()
            .all(|message| message.id.as_deref() != Some("refused"))
    );
    assert_eq!(sent(&compacted)[1..], ["go", "ask-b", "got-b"]);
}
