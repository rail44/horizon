//! The line between the shell and an agent's program
//! (`horizon:ui/agent-program`), crossed by a plugin a line at a time:
//! what reading a line the program wrote, and writing one to it, cost
//! the plugin, by how long a line is. The plugin is the fixture extension
//! (`plugins/fixture`'s `reads` and `writes`), which times them itself and
//! says how long they took; the program is `sh`, writing as many lines as
//! it is asked or reading what it is sent to the end.
//!
//! The fixture is built before these run: `scripts/extensions.sh build`
//! (`--release`, with this bench's `--release-extensions`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use horizon::agent_program::AgentProgram;
use horizon::workspace::{Opening, Shell, Spawn, css, view};
use horizon_control::contract::Invoke;
use horizon_control::host::executor::ControlRequest;
use horizon_terminal_core::TerminalSize;
use horizon_ui::blitz_dom::{BaseDocument, NodeId};

use crate::{Frame, Scenario, Stage, extensions_built, support};

pub fn scenarios() -> Vec<Scenario> {
    const BYTES: &[usize] = &[64, 1024, 16_384, 262_144, 1_048_576];
    vec![
        Scenario {
            name: "agent-program/reads",
            unit: "bytes a line",
            sizes: BYTES,
            run: reads,
        },
        Scenario {
            name: "agent-program/writes",
            unit: "bytes a line",
            sizes: BYTES,
            run: writes,
        },
    ]
}

/// How many lines of `bytes` each are carried: about 16 MiB in all, from
/// 16 lines to 20000.
fn lines(bytes: usize) -> usize {
    ((16 << 20) / bytes).clamp(16, 20_000)
}

/// Each is measured this many times, a shell and a process each time.
const RUNS: usize = 3;

/// `lines` lines of `bytes` bytes, written by the program before the
/// plugin reads any, then read by it to the end.
fn reads(bytes: usize) -> Vec<Frame> {
    let lines = lines(bytes);
    let writes = format!(
        "awk 'BEGIN {{ s = sprintf(\"%{bytes}s\", \"\"); gsub(/ /, \"x\", s); \
         for (i = 0; i < {lines}; i++) print s }}'"
    );
    measured("reads", &writes, "read ")
}

/// `lines` lines of `bytes` bytes, written by the plugin to the program.
fn writes(bytes: usize) -> Vec<Frame> {
    let lines = lines(bytes);
    let reads = format!("echo '{lines} {bytes}'; exec cat > /dev/null");
    measured("writes", &reads, "wrote ")
}

/// The fixture's view `name` over a process of `sh -c script`, clicked
/// [`RUNS`] times in a shell of its own each: the frames from the click
/// until the view says what it timed (it begins `said`), and what it
/// said, printed.
fn measured(name: &str, script: &str, said: &str) -> Vec<Frame> {
    let mut frames = Vec::new();
    for _ in 0..RUNS {
        let (mut stage, shell) = shell(script);
        let request = ControlRequest::Invoke(Invoke {
            command: "new".to_string(),
            args: serde_json::json!({
                "plugin": "fixture.named", "arguments": [name], "directory": "/", "activate": true,
            }),
        });
        shell.control_answering(&request, |_| {});
        let document = stage.app.document();
        let view = std::cell::Cell::new(None);
        stage.until("the view", || {
            view.set(element_saying(&document.borrow(), "ready"));
            view.get().is_some()
        });
        let view = view.get().unwrap();
        // (What the program writes waits in the shell for the plugin.)
        std::thread::sleep(Duration::from_secs(1));
        let (x, y) = {
            let document = stage.app.document();
            let document = document.borrow();
            let bounds = document.get_client_bounding_rect(view).expect("a box");
            (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
        };
        stage.frame(|app| horizon_ui::testing::click_at(app, x as f32, y as f32));
        let text = || {
            let document = document.borrow();
            (document.get_node(view)).map_or(String::new(), |node| node.text_content())
        };
        let started = std::time::Instant::now();
        while !text().starts_with(said) {
            assert!(started.elapsed().as_secs() < 120, "nothing {said}");
            stage.frame(|_| {});
        }
        eprintln!("  {}", rate(&text()));
        frames.append(&mut stage.frames);
    }
    frames
}

/// What the view said (`<verb> <lines> lines <bytes> bytes in <took> us`),
/// with the time a line took and the bytes a second.
fn rate(said: &str) -> String {
    let words: Vec<&str> = said.split_whitespace().collect();
    let number = |at: usize| words.get(at).and_then(|word| word.parse::<f64>().ok());
    match (number(1), number(3), number(6)) {
        (Some(lines), Some(bytes), Some(took)) => format!(
            "{said}: {:.2} us a line, {:.0} MB/s",
            took / lines,
            bytes / took
        ),
        _ => said.to_string(),
    }
}

/// The page's element whose text is `text` and no more.
fn element_saying(document: &BaseDocument, text: &str) -> Option<NodeId> {
    let mut pending = vec![document.root_element().id];
    let mut found = None;
    while let Some(id) = pending.pop() {
        let node = document.get_node(id)?;
        if node.is_element() && node.text_content() == text {
            found = Some(id);
        }
        pending.extend(node.children.iter().copied());
    }
    found
}

/// A shell with the fixture extension, its default agent's program
/// `sh -c script`.
fn shell(script: &str) -> (Stage, Shell) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = extensions_built(root).join("horizon_fixture_plugin.wasm");
    assert!(
        fixture.is_file(),
        "no {}: run `scripts/extensions.sh build` first",
        fixture.display()
    );
    let mut program = AgentProgram::own(PathBuf::from("sh"));
    program.agents[0].args = vec!["-c".to_string(), script.to_string()];
    let mut shell = None;
    let mut stage = Stage::new(900, 700, css(), || {
        let spawn: Spawn = Box::new(|_| support::shell("sh", TerminalSize::new(80, 24)));
        let (root, built) = view(
            spawn,
            Opening {
                extensions: vec![fixture],
                agent_program: Some(Arc::new(program)),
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
