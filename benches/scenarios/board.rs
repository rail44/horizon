//! The board's list and a task's thread, the board extension's
//! (`plugins/board`), in a pane of the whole shell over a project's store
//! on disk, with several numbers of tasks and of posts.
//!
//! The extension is built before these run: `scripts/extensions.sh build`.

use std::path::{Path, PathBuf};

use horizon::workspace::{Opening, Shell, Spawn, css, view};
use horizon_board::{BoardEvent, Comment, Item, sample_envelopes};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_terminal_core::TerminalSize;

use crate::{Frame, Scenario, Stage, character, support, wheel};

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "board/select",
            unit: "tasks",
            sizes: &[10, 100, 1000],
            run: select,
        },
        Scenario {
            name: "board/list-scroll",
            unit: "tasks",
            sizes: &[10, 100, 1000],
            run: list_scroll,
        },
        Scenario {
            name: "board/thread-step",
            unit: "posts",
            sizes: &[10, 100, 1000],
            run: thread_step,
        },
        Scenario {
            name: "board/thread-scroll",
            unit: "posts",
            sizes: &[10, 100, 1000],
            run: thread_scroll,
        },
    ]
}

/// A shell `width` wide with the extensions it comes with, over a project
/// (a repository) in a directory of its own whose board holds `items`,
/// and a pane of the board's view `given` (`horizon new ..`) made there.
fn board(width: u32, items: Vec<Item>, given: &[&str]) -> Stage {
    let scratch = std::env::temp_dir().join(format!("hzb-scenario-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let project = scratch.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // SAFETY: the scenarios run one at a time, on this thread; the shell
    // reads it as it lends the extension its data.
    unsafe { std::env::set_var("HORIZON_DATA_HOME", scratch.join("data")) };
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap();
    assert!(made.success());
    write(&project, &scratch.join("data"), items);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let extensions = horizon::extension::own_in(&root.join("target/debug"));
    let mut shell = None::<Shell>;
    let mut stage = Stage::new(width, 800, css(), || {
        let spawn: Spawn = Box::new(|_| support::shell("sh", TerminalSize::new(80, 24)));
        let (root, built) = view(
            spawn,
            Opening {
                extensions,
                ..Opening::default()
            },
        );
        shell = Some(built);
        root
    });
    let shell = shell.unwrap();
    stage.until("the extensions", || shell.extensions_read());
    let answer = shell.control(&ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({
            "plugin": given[0],
            "arguments": &given[1..],
            "directory": project,
            "activate": true,
        }),
    }));
    assert!(matches!(answer, EnvelopeBody::Ok { .. }), "{answer:?}");
    stage
}

/// `items` as the store of `project`'s board under the data home `data`.
fn write(project: &Path, data: &Path, items: Vec<Item>) {
    let root: PathBuf = horizon_project::project_root(project).expect("the project");
    let events = horizon_board::events_path_in(data, &root);
    std::fs::create_dir_all(events.parent().unwrap()).unwrap();
    let envelopes = sample_envelopes(
        (items.into_iter()).map(|item| BoardEvent::ItemStored { id: item.id, item }),
    );
    let written: String = (envelopes.iter())
        .map(|envelope| serde_json::to_string(envelope).unwrap() + "\n")
        .collect();
    std::fs::write(events, written).unwrap();
}

/// `count` open tasks, every tenth with two children.
fn tasks(count: usize) -> Vec<Item> {
    let mut items = Vec::new();
    for id in 1..=count as u64 {
        items.push(Item {
            id,
            title: format!("{id} 番目のタスク: 一覧の行に収まらない長さの題名を持つもの"),
            rank: format!("{id:08}"),
            status: match id % 3 {
                0 => "doing".to_string(),
                1 => "review".to_string(),
                _ => String::new(),
            },
            ..Item::default()
        });
        if id % 10 == 0 {
            for child in 1..=2 {
                items.push(Item {
                    id: id * 10_000 + child,
                    title: format!("{id} の子タスク {child}"),
                    rank: format!("{child:08}"),
                    parent: Some(id),
                    ..Item::default()
                });
            }
        }
    }
    items
}

fn list(count: usize) -> Stage {
    let mut stage = board(600, tasks(count), &["board.list"]);
    stage.until_text("the tasks", "1 番目のタスク");
    stage
}

/// The selection moved down the list a row at a time.
fn select(count: usize) -> Vec<Frame> {
    let mut stage = list(count);
    for _ in 0..100.min(count - 1) {
        stage.frame(|app| character(app, 'j'));
    }
    stage.frames
}

fn list_scroll(count: usize) -> Vec<Frame> {
    let mut stage = list(count);
    for _ in 0..100 {
        stage.frame(|app| wheel(app, (300., 400.), -120.));
    }
    stage.frames
}

/// A task's thread of `posts` posts, laid out.
fn thread(posts: usize) -> Stage {
    let mut task = Item {
        id: 1,
        title: "投稿の多いタスク".to_string(),
        rank: "a".to_string(),
        status: "doing".to_string(),
        ..Item::default()
    };
    for post in 0..posts {
        task.comments.push(Comment {
            id: format!("c{post}"),
            author: if post % 2 == 0 { "agent" } else { "owner" }.to_string(),
            text: format!(
                "{post} 番目の投稿です。\n\n- 確認した点を箇条書きで書く\n- `cargo nextest run` の結果を書く\n\n続きは次の投稿に書きます。"
            ),
            at: None,
            source: None,
        });
    }
    let mut stage = board(700, vec![task], &["board.thread", "1"]);
    stage.until_text("the page", "投稿の多いタスク");
    for _ in 0..4 {
        stage.settle();
    }
    stage
}

/// The cursor moved up a thread a post at a time.
fn thread_step(posts: usize) -> Vec<Frame> {
    let mut stage = thread(posts);
    for _ in 0..100.min(posts - 1) {
        stage.frame(|app| character(app, 'k'));
    }
    stage.frames
}

/// The wheel turned through a task's thread of `posts` posts.
fn thread_scroll(posts: usize) -> Vec<Frame> {
    let mut stage = thread(posts);
    for step in 0..100 {
        // Up from the end and back down to it.
        let up = if step < 50 { 120. } else { -120. };
        stage.frame(|app| wheel(app, (350., 400.), up));
    }
    stage.frames
}
