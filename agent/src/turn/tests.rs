use std::sync::Mutex;

use oi_kit_provider_types::base::{MessageStream, Provider, stream_from_single_message};
use oi_kit_provider_types::conversation::token_usage::Usage;
use oi_kit_provider_types::errors::ProviderError;
use oi_kit_provider_types::model::ModelConfig;

use super::*;

fn piece(id: &str, text: &str) -> Effect {
    Effect::from(Message::assistant().with_text(text).with_id(id))
}

#[test]
fn the_pieces_of_one_message_are_one_entry_and_the_effects_keep_their_order() {
    let usage = ProviderUsage::new("m".into(), Usage::default());
    let effects = [
        piece("a", "Hel"),
        piece("a", "lo"),
        Effect::Usage(Box::new(usage)),
        Effect::Conversation(ConversationEffect::SetMessageVisibility {
            message_id: "a".into(),
            user_visible: true,
            agent_visible: false,
        }),
        piece("b", "next"),
    ];
    let entries = entries(&Conversation::empty(), &effects);
    let kinds: Vec<String> = (entries.iter())
        .map(|entry| match entry {
            Entry::Message { message } => format!("message {}", message.as_concat_text()),
            Entry::Usage { .. } => "usage".into(),
            Entry::MessageEdit { target_id, .. } => format!("edit {target_id}"),
            _ => "other".into(),
        })
        .collect();
    assert_eq!(kinds, ["message Hello", "usage", "edit a", "message next"]);
}

/// A provider that answers every request with `answer` and keeps the
/// system prompt it was sent.
pub(crate) struct Answering {
    pub(crate) answer: &'static str,
    pub(crate) systems: Mutex<Vec<String>>,
}

#[async_trait]
impl Provider for Answering {
    fn get_name(&self) -> &str {
        "answering"
    }

    async fn stream(
        &self,
        _model_config: &ModelConfig,
        system: &str,
        _messages: &[Message],
        _tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        self.systems.lock().unwrap().push(system.to_string());
        Ok(stream_from_single_message(
            Message::assistant()
                .with_text(self.answer)
                .with_id("answer"),
            ProviderUsage::new("m".into(), Usage::default()),
        ))
    }
}

#[tokio::test]
async fn a_turn_answers_the_recorded_conversation_with_the_recorded_prompt_and_records_the_answer()
{
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/work")).unwrap();
    record
        .append([
            Entry::Prompt {
                sections: first_sections(Path::new("/work")),
            },
            Entry::Message {
                message: Message::user().with_text("hello").with_id("q"),
            },
        ])
        .unwrap();
    let provider = Arc::new(Answering {
        answer: "hi there",
        systems: Mutex::default(),
    });
    let model = Model {
        provider: provider.clone(),
        config: ModelConfig::new("m"),
        window: Arc::new(crate::context::Window::known(None)),
    };
    let store = Store::new(
        "s",
        record.clone(),
        crate::tools::place::Places::for_test(dir.path()),
        dir.path(),
        assembly::data(&record, dir.path()),
        None,
    );
    let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let emit = Emitter::new(events, cancel.clone());

    let run = Run {
        model,
        decisions: None,
        tasks: None,
        context: horizon_config::RawContextConfig::default(),
        services: crate::Services::default(),
        show: Arc::new(|_| {}),
    };
    let left = super::run(&store, &run, cancel, &emit).await.unwrap();

    let texts: Vec<String> = (left.folded.conversation.iter())
        .map(Message::as_concat_text)
        .collect();
    assert_eq!(texts, ["hello", "hi there"]);
    // What is recorded reads back the same.
    let again = store.load().unwrap();
    assert_eq!(again.folded.conversation.len(), 2);
    assert!(again.folded.usage.is_some());
    // The system prompt sent is the record's.
    let systems = provider.systems.lock().unwrap().clone();
    assert_eq!(systems.len(), 1);
    assert!(
        systems[0].starts_with("You are a coding agent."),
        "{}",
        systems[0]
    );
    assert!(
        systems[0].contains("Working directory: /work"),
        "{}",
        systems[0]
    );
    // The answer was streamed to the emitter as it came.
    drop(emit);
    let mut streamed = Vec::new();
    while let Some(event) = heard.recv().await {
        if let oi_kit_agent::events::AgentEvent::Message(message) = event {
            streamed.push(message.as_concat_text());
        }
    }
    assert_eq!(streamed, ["hi there"]);
}

#[test]
fn the_sections_the_parts_give_are_set_and_one_no_part_gives_is_removed_unless_the_session_started_with_it()
 {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    let set = |name: &str, text: &str| Section {
        name: name.to_string(),
        text: Some(text.to_string()),
    };
    record
        .append([
            Entry::Prompt {
                sections: vec![set("identity", "who")],
            },
            Entry::Prompt {
                sections: vec![set("skills", "old"), set("agents_md", "same")],
            },
        ])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    let given = [
        ("agents_md".to_string(), "same".to_string()),
        ("new".to_string(), "added".to_string()),
    ];
    assert_eq!(
        changes(&folded, &given),
        [
            set("new", "added"),
            Section {
                name: "skills".to_string(),
                text: None,
            },
        ]
    );
    assert!(
        changes(
            &folded,
            &[
                ("skills".to_string(), "old".to_string()),
                ("agents_md".to_string(), "same".to_string()),
            ]
        )
        .is_empty()
    );
}
