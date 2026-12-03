//! The agent view, the agent extension's (`plugins/agent`), in a pane of
//! the whole shell, over a session of the scripted agent
//! (`horizon-scripted-agent`) with histories of several lengths.
//!
//! The extension and the scripted agent are built before these run:
//! `scripts/extensions.sh build` and `cargo build --workspace`.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use horizon::workspace::{Opening, Shell, Spawn, css, view};
use horizon_control::contract::{EnvelopeBody, Invoke};
use horizon_control::host::executor::ControlRequest;
use horizon_terminal_core::TerminalSize;

use crate::{Frame, Scenario, Stage, commit, extensions_profile, support, wheel};

pub fn scenarios() -> Vec<Scenario> {
    const TURNS: &[usize] = &[10, 100, 1000];
    vec![
        Scenario {
            name: "agent/show",
            unit: "turns",
            sizes: TURNS,
            run: show,
        },
        Scenario {
            name: "agent/streaming",
            unit: "turns",
            sizes: TURNS,
            run: streaming,
        },
        Scenario {
            name: "agent/flood",
            unit: "chunks",
            sizes: &[100, 1000, 10_000],
            run: flood,
        },
        Scenario {
            name: "agent/typing",
            unit: "turns",
            sizes: TURNS,
            run: typing,
        },
        Scenario {
            name: "agent/scroll",
            unit: "turns",
            sizes: TURNS,
            run: scroll,
        },
    ]
}

const SIZE: (u32, u32) = (900, 700);

/// A shell with the extensions it comes with, its agent the scripted one,
/// whose sessions come with `turns` turns of history.
fn shell(turns: usize) -> (Stage, Shell) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let program = root.join("target/debug/horizon-scripted-agent");
    assert!(
        program.is_file(),
        "no {}: run `cargo build --workspace` first",
        program.display()
    );
    // SAFETY: the scenarios run one at a time, on this thread; the agent
    // reads it when it is started.
    unsafe { std::env::set_var("HORIZON_SCRIPTED_HISTORY", turns.to_string()) };
    let extensions = horizon::extension::own_in(&root.join("target").join(extensions_profile()));
    let mut shell = None;
    let mut stage = Stage::new(SIZE.0, SIZE.1, css(), || {
        let spawn: Spawn = Box::new(|_| support::shell("sh", TerminalSize::new(80, 24)));
        let (root, built) = view(
            spawn,
            Opening {
                extensions,
                agent_program: Some(Arc::new(horizon::agent_program::AgentProgram::own(program))),
                ..Opening::default()
            },
        );
        shell = Some(built);
        root
    });
    let shell = shell.unwrap();
    stage.until("the extensions", || shell.extensions_read());
    (stage, shell)
}

/// `horizon new agent`, and the session's id once the agent has named it.
fn new_session(stage: &mut Stage, shell: &Shell) -> String {
    let (given, answers) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "new".to_string(),
        args: serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
    });
    shell.control_answering(&request, move |body| _ = given.send(body));
    let answer = RefCell::new(None);
    stage.until("the session", || {
        let mut answer = answer.borrow_mut();
        if answer.is_none() {
            *answer = answers.try_recv().ok();
        }
        answer.is_some()
    });
    match answer.into_inner() {
        Some(EnvelopeBody::Ok {
            session_id: Some(session),
        }) => session,
        other => panic!("{other:?}"),
    }
}

/// What the CLI's `send` does: the agent extension's command.
/// Its answer comes as the frames go on: [`refused`] says whether it
/// came refused.
fn send(shell: &Shell, session: &str, text: &str) -> Answer {
    let (given, answer) = std::sync::mpsc::channel();
    let request = ControlRequest::Invoke(Invoke {
        command: "plugin-command".to_string(),
        args: serde_json::json!({
            "extension": "agent", "name": "send",
            "arguments": [format!("\"{session}\""), format!("\"{text}\"")],
        }),
    });
    shell.control_answering(&request, move |body| _ = given.send(body));
    answer
}

/// What a command will be answered.
type Answer = std::sync::mpsc::Receiver<EnvelopeBody>;

/// Fails if the command was answered otherwise than with its result.
fn refused(answer: &Answer) {
    if let Ok(answer) = answer.try_recv() {
        assert!(
            matches!(answer, EnvelopeBody::Answered { .. }),
            "{answer:?}"
        );
    }
}

/// The view over a session with `turns` turns of history, all shown.
fn opened_on(turns: usize) -> (Stage, Shell, String) {
    let (mut stage, shell) = shell(turns);
    let session = new_session(&mut stage, &shell);
    stage.until_text("the history", &format!("answer {turns}"));
    // The list is built for what is in view over a few layouts.
    for _ in 0..4 {
        stage.settle();
    }
    (stage, shell, session)
}

/// A new session's whole history, from the agent through the extension
/// into the view: every frame from asking for the session until its last
/// turn is shown. How long that took in all is printed.
fn show(turns: usize) -> Vec<Frame> {
    let mut frames = Vec::new();
    for _ in 0..3 {
        let (mut stage, shell) = shell(turns);
        let started = Instant::now();
        let request = ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({ "plugin": "agent", "directory": "/tmp", "activate": true }),
        });
        shell.control_answering(&request, |_| {});
        let last = format!("answer {turns}");
        let document = stage.app.document();
        loop {
            stage.frame(|_| {});
            let shown = (document.borrow().root_element().text_content()).contains(&last);
            if shown {
                break;
            }
            assert!(started.elapsed().as_secs() < 120, "no history");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        eprintln!(
            "  {turns} turns shown in {:.2?}, {} frames",
            started.elapsed(),
            stage.frames.len()
        );
        frames.append(&mut stage.frames);
    }
    frames
}

/// An answer arriving a message at a time after the history: frames until
/// its last part is shown.
fn streaming(turns: usize) -> Vec<Frame> {
    let (mut stage, shell, session) = opened_on(turns);
    let answer = send(&shell, &session, "stream 100");
    let document = stage.app.document();
    let started = Instant::now();
    loop {
        stage.frame(|_| {});
        refused(&answer);
        let shown = (document.borrow().root_element().text_content()).contains("part 100");
        if shown {
            break;
        }
        assert!(started.elapsed().as_secs() < 60, "no last part");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    stage.frames
}

/// One message in `chunks` pieces of 64 bytes, which the agent sends as
/// fast as it writes them: every frame until its last piece is shown. How
/// long that took in all, and in how many frames, is printed.
fn flood(chunks: usize) -> Vec<Frame> {
    let (mut stage, shell, session) = opened_on(10);
    let answer = send(&shell, &session, &format!("flood {chunks} 64"));
    let document = stage.app.document();
    let started = Instant::now();
    loop {
        stage.frame(|_| {});
        refused(&answer);
        let shown = (document.borrow().root_element().text_content()).contains("flood done");
        if shown {
            break;
        }
        assert!(started.elapsed().as_secs() < 300, "no last piece");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let took = started.elapsed();
    eprintln!(
        "  {chunks} chunks shown in {took:.2?}, {} frames, {:.0} chunks/s",
        stage.frames.len(),
        chunks as f64 / took.as_secs_f64()
    );
    stage.frames
}

/// Text typed into the message field under the history.
fn typing(turns: usize) -> Vec<Frame> {
    let (mut stage, _shell, _session) = opened_on(turns);
    // (Into the field first.)
    let field = {
        let document = stage.app.document();
        let root = document.borrow().root_element().id;
        horizon_ui::testing::find(&stage.app, root, "field")[0]
    };
    let (x, y) = {
        let document = stage.app.document();
        let document = document.borrow();
        let bounds = document.get_client_bounding_rect(field).expect("a box");
        (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
    };
    horizon_ui::testing::click_at(&stage.app, x as f32, y as f32);
    stage.settle();
    for _ in 0..100 {
        stage.frame(|app| commit(app, "あ"));
    }
    // (What is typed hides the field's prompt.)
    let document = stage.app.document();
    let typed = !(document.borrow().root_element().text_content()).contains("Write a message");
    assert!(typed, "nothing was typed");
    stage.frames
}

/// The wheel turned back through the history.
fn scroll(turns: usize) -> Vec<Frame> {
    let (mut stage, _shell, _session) = opened_on(turns);
    for _ in 0..200 {
        stage.frame(|app| wheel(app, (450., 300.), 120.));
    }
    stage.frames
}
