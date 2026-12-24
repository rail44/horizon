use std::io::Write;

use oi_kit_provider_types::conversation::message::Message;
use oi_kit_provider_types::conversation::token_usage::{ProviderUsage, Usage};

use super::*;

fn message(id: &str, text: &str) -> Entry {
    Entry::Message {
        message: Message::user().with_text(text).with_id(id),
    }
}

fn texts(folded: &Folded) -> Vec<String> {
    (folded.conversation.iter())
        .map(Message::as_concat_text)
        .collect()
}

fn section(name: &str, text: Option<&str>) -> Section {
    Section {
        name: name.to_string(),
        text: text.map(str::to_string),
    }
}

#[test]
fn each_entry_follows_the_one_before_and_the_branch_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/work")).unwrap();
    let leaf = record
        .append([message("a", "one"), message("b", "two")])
        .unwrap();
    let lines = record.lines().unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].parent_id, None);
    assert_eq!(lines[1].parent_id.as_deref(), Some(lines[0].id.as_str()));
    assert_eq!(leaf.as_deref(), Some(lines[1].id.as_str()));

    // A second `Record` of the same file finds the leaf in the file.
    Record::at(dir.path(), "s")
        .append([message("c", "three")])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    assert_eq!(texts(&folded), ["one", "two", "three"]);
    assert_eq!(record.header().unwrap().cwd, PathBuf::from("/work"));
}

#[test]
fn an_entry_after_an_earlier_one_starts_a_branch_and_only_it_is_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record
        .append([message("a", "one"), message("b", "two")])
        .unwrap();
    let first = record.lines().unwrap()[0].id.clone();
    record
        .write_after(Some(first), [message("c", "again")])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    assert_eq!(texts(&folded), ["one", "again"]);
    // The left branch is still in the file.
    assert_eq!(record.lines().unwrap().len(), 3);
}

#[test]
fn an_edit_changes_the_message_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record
        .append([
            message("a", "one"),
            Entry::MessageEdit {
                target_id: "a".into(),
                edit: MessageEdit::Visibility {
                    user_visible: true,
                    agent_visible: false,
                },
            },
            Entry::MessageEdit {
                target_id: "a".into(),
                edit: MessageEdit::Note {
                    operation: "op".into(),
                    key: "seen".into(),
                    value: serde_json::json!(true),
                },
            },
        ])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    let message = &folded.conversation.messages()[0];
    assert!(!message.metadata.agent_visible);
    assert_eq!(
        message.metadata.operation_note("op", "seen"),
        Some(&serde_json::json!(true))
    );
}

#[test]
fn prompt_entries_set_and_remove_sections_by_name_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record
        .append([
            Entry::Prompt {
                sections: vec![section("a", Some("A")), section("b", Some("B"))],
            },
            Entry::Prompt {
                sections: vec![
                    section("a", None),
                    section("c", Some("C")),
                    section("b", Some("B2")),
                ],
            },
        ])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    assert_eq!(
        folded.sections,
        [
            ("b".to_string(), "B2".to_string()),
            ("c".to_string(), "C".to_string())
        ]
    );
}

#[test]
fn a_line_that_does_not_read_is_left_out_and_one_of_a_type_not_known_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record.append([message("a", "one")]).unwrap();
    let mut file = OpenOptions::new()
        .append(true)
        .open(dir.path().join("s.jsonl"))
        .unwrap();
    writeln!(
        file,
        r#"{{"type":"from_a_later_agent","id":"x","parentId":null,"timestamp":0}}"#
    )
    .unwrap();
    write!(file, r#"{{"type":"message","id":"torn"#).unwrap();
    drop(file);
    let lines = record.lines().unwrap();
    assert_eq!(lines.len(), 2);
    assert!(matches!(lines[1].entry, Entry::Unknown));
}

#[test]
fn the_sessions_are_listed_newest_first_and_other_files_are_not() {
    let dir = tempfile::tempdir().unwrap();
    Record::create(dir.path(), "older", Path::new("/a")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    Record::create(dir.path(), "newer", Path::new("/b")).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
    std::fs::write(dir.path().join("broken.jsonl"), "{").unwrap();
    let ids: Vec<String> = sessions(dir.path())
        .into_iter()
        .map(|(header, _)| header.id)
        .collect();
    assert_eq!(ids, ["newer", "older"]);
}

#[test]
fn a_record_of_another_version_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("s.jsonl"),
        r#"{"type":"session","version":99,"id":"s","timestamp":0,"cwd":"/","oiKit":"x"}"#,
    )
    .unwrap();
    let error = Record::at(dir.path(), "s").header().unwrap_err();
    assert!(error.to_string().contains("version 99"), "{error}");
}

#[test]
fn a_line_of_a_type_this_agent_does_not_know_keeps_its_place_on_the_branch() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record.append([message("a", "one")]).unwrap();
    let first = record.lines().unwrap()[0].id.clone();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(dir.path().join("s.jsonl"))
        .unwrap();
    writeln!(
        file,
        r#"{{"id":"x","parentId":"{first}","timestamp":1,"type":"not_known","what":1}}"#
    )
    .unwrap();
    drop(file);
    Record::at(dir.path(), "s")
        .append([message("b", "two")])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    assert_eq!(texts(&folded), ["one", "two"]);
}

#[test]
fn what_a_part_keeps_is_read_back_under_its_name_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record.keep(State::of("a", &1)).unwrap();
    record.keep(State::of("b", &"other")).unwrap();
    record.keep(State::of("a", &2)).unwrap();
    let folded = fold(&record.lines().unwrap());
    let kept: Vec<_> = folded.states("a").cloned().collect();
    assert_eq!(kept, [serde_json::json!(1), serde_json::json!(2)]);
    assert_eq!(
        record.states_within("b", 1024),
        [serde_json::json!("other")]
    );
}

#[test]
fn a_usage_before_a_model_change_is_not_the_model_that_runs() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    let usage = |model: &str| Entry::Usage {
        usage: Box::new(ProviderUsage::new(model.into(), Usage::default())),
    };
    record.append([usage("old")]).unwrap();
    assert_eq!(fold(&record.lines().unwrap()).observed_model(), Some("old"));
    record
        .append([Entry::ModelChange {
            provider: "p".into(),
            model: "new".into(),
        }])
        .unwrap();
    assert_eq!(fold(&record.lines().unwrap()).observed_model(), None);
    record.append([usage("new-actual")]).unwrap();
    assert_eq!(
        fold(&record.lines().unwrap()).observed_model(),
        Some("new-actual")
    );
}

#[test]
fn a_replaced_conversation_keeps_the_observed_model() {
    let dir = tempfile::tempdir().unwrap();
    let record = Record::create(dir.path(), "s", Path::new("/")).unwrap();
    record
        .append([
            Entry::Usage {
                usage: Box::new(ProviderUsage::new("gpt-4o".into(), Usage::default())),
            },
            Entry::Replace {
                conversation: Vec::new(),
            },
        ])
        .unwrap();
    let folded = fold(&record.lines().unwrap());
    assert!(folded.usage.is_none());
    assert_eq!(folded.observed_model(), Some("gpt-4o"));
    record
        .append([Entry::ModelChange {
            provider: "p".into(),
            model: "new".into(),
        }])
        .unwrap();
    assert_eq!(fold(&record.lines().unwrap()).observed_model(), None);
}
