use std::sync::Mutex;

use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use serde_json::json;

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
    let cwd = dir.path().canonicalize().unwrap();
    let record = Record::create(dir.path(), "s", &cwd).unwrap();
    record
        .append([
            Entry::Prompt {
                sections: first_sections(&cwd),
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
        &cwd,
        assembly::data(&record, &cwd),
        None,
    );
    let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let emit = Emitter::new(events, cancel.clone());

    let run = Run {
        model,
        decisions: None,
        tasks: None,
        context: crate::config::Context::default(),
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
        systems[0].contains(&format!("Working directory: {}", cwd.display())),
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

#[tokio::test]
async fn the_environment_section_follows_the_worktree_the_session_entered() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let worktree = dir.path().join("worktree");
    std::fs::create_dir_all(&started).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    let started = started.canonicalize().unwrap();
    let worktree = worktree.canonicalize().unwrap();
    let record = Record::create(dir.path(), "s", &started).unwrap();
    let entered = crate::tools::worktree::Entered {
        root: worktree.clone(),
        worktree: worktree.clone(),
        branch: "horizon/test".to_string(),
        base: "0000000".to_string(),
        copied: Vec::new(),
    };
    let enter = CallToolRequestParams::new("worktree_enter");
    let mut enter_result = CallToolResult::success(Vec::new());
    enter_result.structured_content = Some(serde_json::to_value(&entered).unwrap());
    record
        .append([
            Entry::Prompt {
                sections: first_sections(&started),
            },
            Entry::Message {
                message: Message::assistant()
                    .with_tool_request("enter", Ok(enter))
                    .with_id("ask-enter"),
            },
            Entry::Message {
                message: Message::user()
                    .with_tool_response("enter", Ok(enter_result))
                    .with_id("got-enter"),
            },
            Entry::Message {
                message: Message::user().with_text("go").with_id("q"),
            },
        ])
        .unwrap();
    let provider = Arc::new(Answering {
        answer: "done",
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
        &started,
        assembly::data(&record, &started),
        None,
    );
    let (events, _heard) = tokio::sync::mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let emit = Emitter::new(events, cancel.clone());
    let run = Run {
        model,
        decisions: None,
        tasks: None,
        context: crate::config::Context::default(),
        services: crate::Services::default(),
        show: Arc::new(|_| {}),
    };
    super::run(&store, &run, cancel, &emit).await.unwrap();
    let systems = provider.systems.lock().unwrap().clone();
    assert_eq!(systems.len(), 1);
    assert!(
        systems[0].contains(&format!("Working directory: {}", worktree.display())),
        "{}",
        systems[0]
    );
    assert!(
        !systems[0].contains(&format!("Working directory: {}", started.display())),
        "{}",
        systems[0]
    );
    // The record holds the section the request was sent with.
    let folded = fold(&record.lines().unwrap());
    assert!(
        folded
            .sections
            .contains(&("environment".to_string(), environment_section(&worktree))),
        "{:?}",
        folded.sections
    );
}

#[test]
fn a_session_opened_in_its_worktree_restores_the_versions_it_read_there() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let worktree = dir.path().join("worktree");
    std::fs::create_dir_all(&started).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    let file = worktree.join("a.txt");
    std::fs::write(&file, "x\n").unwrap();
    let metadata = std::fs::metadata(&file).unwrap();
    let mtime = metadata.modified().unwrap();
    let version = crate::tools::place::content_version(&metadata).unwrap();
    let record = Record::create(dir.path(), "s", &started).unwrap();
    let entered = crate::tools::worktree::Entered {
        root: worktree.clone(),
        worktree: worktree.clone(),
        branch: "horizon/test".to_string(),
        base: "0000000".to_string(),
        copied: Vec::new(),
    };
    let enter = CallToolRequestParams::new("worktree_enter");
    let mut enter_result = CallToolResult::success(Vec::new());
    enter_result.structured_content = Some(serde_json::to_value(&entered).unwrap());
    let read = CallToolRequestParams::new("fs_read")
        .with_arguments(json!({ "path": "a.txt" }).as_object().unwrap().clone());
    let mut read_result = CallToolResult::success(Vec::new());
    read_result.structured_content = Some(json!({
        "path": "a.txt",
        "content_version": version,
    }));
    record
        .append([
            Entry::Message {
                message: Message::assistant()
                    .with_tool_request("enter", Ok(enter))
                    .with_id("ask-enter"),
            },
            Entry::Message {
                message: Message::user()
                    .with_tool_response("enter", Ok(enter_result))
                    .with_id("got-enter"),
            },
            Entry::Message {
                message: Message::assistant()
                    .with_tool_request("read", Ok(read))
                    .with_id("ask-read"),
            },
            Entry::Message {
                message: Message::user()
                    .with_tool_response("read", Ok(read_result))
                    .with_id("got-read"),
            },
        ])
        .unwrap();
    let store = Store::new(
        "s",
        record.clone(),
        Places::for_test(dir.path()),
        &started,
        assembly::data(&record, &started),
        None,
    );
    let parts = assembly::session_parts(&store, record.clone(), || {
        Err(crate::provider::Unreached {
            why: "none".to_string(),
            configure: false,
        })
    });
    for part in &parts {
        part.held();
    }
    let loaded = store.load().unwrap();
    assert_eq!(
        loaded.place().recorded_mtime(&file.canonicalize().unwrap()),
        Some(mtime)
    );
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

#[test]
fn a_place_takes_new_grants_and_sandbox_keeping_its_root_temp_dir_and_versions() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let tree = dir.path().join("cache");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&tree).unwrap();
    let record = Record::create(dir.path(), "s", &work).unwrap();
    let store = Store::new(
        "s",
        record.clone(),
        Places::for_test(dir.path()),
        &work,
        assembly::data(&record, &work),
        None,
    );
    let file = work.join("a.txt");
    std::fs::write(&file, "x\n").unwrap();
    let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    let before = store.place();
    before.record_mtime(file.canonicalize().unwrap(), mtime);
    let root = before.root().to_path_buf();
    let temp = before.temp_dir().unwrap();
    let allowed = store.data.get_or_default::<crate::approval::Allowed>();
    allowed.allow_primary();

    let places = Places::new(
        vec![crate::config::ProjectGrant {
            root: work.canonicalize().unwrap(),
            trees: vec![tree.canonicalize().unwrap()],
            domains: vec!["crates.io".to_string()],
        }],
        Arc::new(crate::tools::place::NoSandbox),
        dir.path().join(".tmp"),
    );
    let sandbox = places.sandbox();
    store.set_places(places);

    let loaded = store.load().unwrap();
    let place = loaded.place();
    assert_eq!(place.root(), root);
    assert_eq!(place.temp_dir(), Some(temp));
    assert_eq!(
        place.recorded_mtime(&file.canonicalize().unwrap()),
        Some(mtime)
    );
    assert_eq!(place.grants().trees, [tree.canonicalize().unwrap()]);
    assert!(place.grants_host("crates.io"));
    assert!(Arc::ptr_eq(place.sandbox(), &sandbox));
    // What a person allowed stays with the session.
    assert!(
        store
            .data
            .get_or_default::<crate::approval::Allowed>()
            .primary()
    );
}

/// A call of `fs_read` and its result, `chars` characters long.
fn tool_pair(id: &str, chars: usize) -> [Message; 2] {
    let request = CallToolRequestParams::new("fs_read")
        .with_arguments(json!({ "path": "a.txt" }).as_object().unwrap().clone());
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

/// A provider whose first answer asks to read a file and whose later
/// answers are text; every answer names `gpt-4o` in its usage.
struct Routing {
    calls: Mutex<usize>,
}

#[async_trait]
impl Provider for Routing {
    fn get_name(&self) -> &str {
        "routing"
    }

    async fn stream(
        &self,
        _model_config: &ModelConfig,
        _system: &str,
        _messages: &[Message],
        _tools: &[rmcp::model::Tool],
    ) -> Result<MessageStream, ProviderError> {
        let mut calls = self.calls.lock().unwrap();
        *calls += 1;
        let message = if *calls == 1 {
            let request = CallToolRequestParams::new("fs_read")
                .with_arguments(json!({ "path": "a.txt" }).as_object().unwrap().clone());
            Message::assistant()
                .with_tool_request("read", Ok(request))
                .with_id("answer-1")
        } else {
            Message::assistant().with_text("done").with_id("answer-2")
        };
        Ok(stream_from_single_message(
            message,
            ProviderUsage::new(
                "gpt-4o".into(),
                Usage::new(Some(90_000), Some(0), Some(90_000)),
            ),
        ))
    }
}

#[tokio::test]
async fn an_alias_clears_its_context_in_the_run_its_first_response_names_a_model() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x\n").unwrap();
    let record = Record::create(dir.path(), "s", dir.path()).unwrap();
    let mut entries = vec![
        Entry::Prompt {
            sections: first_sections(dir.path()),
        },
        Entry::Message {
            message: Message::user().with_text("go").with_id("q"),
        },
    ];
    for message in tool_pair("old", 80_000)
        .into_iter()
        .chain(tool_pair("recent", 70_000))
    {
        entries.push(Entry::Message { message });
    }
    record.append(entries).unwrap();
    let provider = Arc::new(Routing {
        calls: Mutex::new(0),
    });
    let model = Model {
        provider,
        config: ModelConfig::new("auto"),
        window: Arc::new(crate::context::Window::new(
            "auto",
            None,
            None,
            None,
            "openai".into(),
        )),
    };
    let store = Store::new(
        "s",
        record.clone(),
        crate::tools::place::Places::for_test(dir.path()),
        dir.path(),
        assembly::data(&record, dir.path()),
        None,
    );
    let (events, _heard) = tokio::sync::mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let emit = Emitter::new(events, cancel.clone());
    let run = Run {
        model,
        decisions: None,
        tasks: None,
        context: crate::config::Context::default(),
        services: crate::Services::default(),
        show: Arc::new(|_| {}),
    };
    super::run(&store, &run, cancel, &emit).await.unwrap();
    assert!(
        record.lines().unwrap().iter().any(|line| matches!(
            &line.entry,
            Entry::MessageEdit {
                edit: MessageEdit::Cleared { .. },
                ..
            }
        )),
        "clearing did not run"
    );
}

#[tokio::test]
async fn a_model_switch_does_not_take_the_window_of_the_previous_models_usage() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", dir.path()).unwrap();
    let mut entries = vec![
        Entry::Prompt {
            sections: first_sections(dir.path()),
        },
        Entry::Message {
            message: Message::user().with_text("go").with_id("q"),
        },
    ];
    for message in tool_pair("old", 80_000)
        .into_iter()
        .chain(tool_pair("recent", 70_000))
    {
        entries.push(Entry::Message { message });
    }
    entries.push(Entry::Usage {
        usage: Box::new(ProviderUsage::new(
            "gpt-4o".into(),
            Usage::new(Some(90_000), Some(0), Some(90_000)),
        )),
    });
    entries.push(Entry::ModelChange {
        provider: "p".into(),
        model: "auto".into(),
    });
    record.append(entries).unwrap();
    let provider = Arc::new(Answering {
        answer: "done",
        systems: Mutex::default(),
    });
    let model = Model {
        provider,
        config: ModelConfig::new("auto"),
        window: Arc::new(crate::context::Window::new(
            "auto",
            None,
            None,
            None,
            "openai".into(),
        )),
    };
    let store = Store::new(
        "s",
        record.clone(),
        crate::tools::place::Places::for_test(dir.path()),
        dir.path(),
        assembly::data(&record, dir.path()),
        None,
    );
    let (events, _heard) = tokio::sync::mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let emit = Emitter::new(events, cancel.clone());
    let run = Run {
        model,
        decisions: None,
        tasks: None,
        context: crate::config::Context::default(),
        services: crate::Services::default(),
        show: Arc::new(|_| {}),
    };
    super::run(&store, &run, cancel, &emit).await.unwrap();
    assert!(
        !record.lines().unwrap().iter().any(|line| matches!(
            &line.entry,
            Entry::MessageEdit {
                edit: MessageEdit::Cleared { .. },
                ..
            }
        )),
        "clearing used the previous model's window"
    );
}
