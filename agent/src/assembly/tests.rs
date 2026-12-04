use std::path::Path;
use std::sync::{Arc, Mutex};

use oi_kit_provider_types::model::ModelConfig;
use serde_json::Value;

use super::*;
use crate::approval::Mode;
use crate::decision::Decisions;
use crate::provider::Model;
use crate::record::{Entry, fold};
use crate::task::Task;
use crate::turn::tests::Answering;

/// A session's record in `dir`, a task's child when `child`, with
/// `options` set.
fn record(dir: &Path, child: bool, options: &[(&str, Value)]) -> Record {
    let record = Record::create(dir, "s", dir).unwrap();
    if child {
        let task = Task {
            parent: "parent".to_string(),
            role: "explore".to_string(),
        };
        record.append([Entry::from(task.state())]).unwrap();
    }
    let options = options
        .iter()
        .map(|(config_id, value)| Entry::OptionChange {
            config_id: config_id.to_string(),
            value: value.clone(),
        });
    record.append(options).unwrap();
    record
}

fn store(dir: &Path, record: Record) -> Store {
    let data = data(&record, dir);
    Store::new(
        "s",
        record,
        crate::tools::place::Places::for_test(dir),
        dir,
        data,
        None,
    )
}

/// What a turn runs with: a decision model when `judging`, a `task` tool,
/// and clearing and compaction as `context` has them.
fn run(judging: bool, context: horizon_config::RawContextConfig) -> Run {
    let provider = Arc::new(Answering {
        answer: "",
        systems: Mutex::default(),
    });
    let tasks: Arc<dyn oi_kit_agent::tool::ToolProvider<Loaded>> =
        Arc::new(Provider(Arc::new(bash::Shell)));
    Run {
        model: Model {
            provider,
            config: ModelConfig::new("m"),
            window: Arc::new(crate::context::Window::known(None)),
        },
        decisions: judging.then(|| Arc::new(Decisions::for_test())),
        tasks: Some(tasks),
        context,
        services: Services::default(),
        show: Arc::new(|_| {}),
    }
}

fn turn<'a>(store: &'a Store, run: &'a Run, window: Option<usize>) -> Turn<'a> {
    Turn {
        store,
        run,
        folded: fold(&store.record.lines().unwrap()),
        window,
    }
}

fn context(clearing: bool, compaction: bool) -> horizon_config::RawContextConfig {
    horizon_config::RawContextConfig {
        clearing,
        compaction,
    }
}

#[test]
fn clearing_and_compaction_run_only_with_a_known_window_and_as_the_settings_have_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), record(dir.path(), false, &[]));
    let both = run(false, context(true, true));
    assert!(Clearing::step(&turn(&store, &both, None)).is_none());
    assert!(Compaction::step(&turn(&store, &both, None)).is_none());
    assert!(Clearing::step(&turn(&store, &both, Some(1000))).is_some());
    assert!(Compaction::step(&turn(&store, &both, Some(1000))).is_some());
    let neither = run(false, context(false, false));
    assert!(Clearing::step(&turn(&store, &neither, Some(1000))).is_none());
    assert!(Compaction::step(&turn(&store, &neither, Some(1000))).is_none());
}

#[test]
fn a_session_a_person_started_is_given_the_task_tools_and_a_child_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let run = run(false, context(false, false));
    let started = store(dir.path(), record(dir.path(), false, &[]));
    assert!(task::tools(&turn(&started, &run, None)).is_some());
    let other = tempfile::tempdir().unwrap();
    let child = store(other.path(), record(other.path(), true, &[]));
    assert!(task::tools(&turn(&child, &run, None)).is_none());
}

#[test]
fn the_continuation_check_runs_with_a_decision_model_unless_turned_off_or_on_a_child() {
    let dir = tempfile::tempdir().unwrap();
    let started = store(dir.path(), record(dir.path(), false, &[]));
    let without = run(false, context(false, false));
    assert!(continuation::step(&turn(&started, &without, None)).is_none());
    let with = run(true, context(false, false));
    assert!(continuation::step(&turn(&started, &with, None)).is_some());

    let off_dir = tempfile::tempdir().unwrap();
    let off = record(
        off_dir.path(),
        false,
        &[(continuation::SETTING, Value::Bool(false))],
    );
    let off = store(off_dir.path(), off);
    assert!(continuation::step(&turn(&off, &with, None)).is_none());

    let child_dir = tempfile::tempdir().unwrap();
    let child = store(child_dir.path(), record(child_dir.path(), true, &[]));
    assert!(continuation::step(&turn(&child, &with, None)).is_none());
}

#[test]
fn the_judge_decides_first_only_in_auto() {
    let dir = tempfile::tempdir().unwrap();
    let started = store(dir.path(), record(dir.path(), false, &[]));
    let without = run(false, context(false, false));
    assert!(approval::judge(&turn(&started, &without, None)).is_none());
    let with = run(true, context(false, false));
    assert!(approval::judge(&turn(&started, &with, None)).is_some());

    let ask_dir = tempfile::tempdir().unwrap();
    let ask = record(
        ask_dir.path(),
        false,
        &[(approval::SETTING, Value::from(approval::ASK))],
    );
    let ask = store(ask_dir.path(), ask);
    assert!(approval::judge(&turn(&ask, &with, None)).is_none());
}

#[test]
fn the_approval_keeps_the_sessions_mode_for_its_tools() {
    let dir = tempfile::tempdir().unwrap();
    let options = [(approval::SETTING, Value::from(approval::READ_ONLY))];
    let store = store(dir.path(), record(dir.path(), false, &options));
    let run = run(true, context(false, false));
    let _ = approval::step(&turn(&store, &run, None), Vec::new());
    assert_eq!(store.data.get::<Mode>().as_deref(), Some(&Mode::ReadOnly));
}

#[test]
fn the_client_tools_run_only_when_the_session_was_given_servers() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), record(dir.path(), false, &[]));
    let run = run(false, context(false, false));
    assert!(client_tools::step(&turn(&store, &run, None)).is_none());
}

#[test]
fn a_session_is_listed_with_its_title_and_a_child_is_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let started = record(dir.path(), false, &[]);
    let given = titles::Given {
        title: "Fix the build".to_string(),
        by: titles::By::Task,
    };
    started.append([Entry::from(given.state())]).unwrap();
    assert_eq!(
        listed(&started),
        Some(Listed {
            title: Some("Fix the build".to_string())
        })
    );
    let other = tempfile::tempdir().unwrap();
    assert_eq!(listed(&record(other.path(), true, &[])), None);
}
