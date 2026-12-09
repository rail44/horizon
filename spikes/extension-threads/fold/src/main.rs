//! Times the agent extension's fold of a session's log as
//! `plugins/agent/src/shown.rs` does it: each message parsed and applied
//! to the model, then the model adapted into the transcript. Each argument
//! is a log, one `session/update` message a line.

use std::time::{Duration, Instant};

use horizon_session_model::agent_model::{AgentEvent, AgentModel};
use horizon_session_model::agent_view::adapter::{SettledUnits, adapt, unix_epoch_ms};
use serde_json::Value;

/// As `shown::event_of` reads a `session/update`.
fn event_of(message: &str) -> Option<AgentEvent> {
    let message: Value = serde_json::from_str(message).ok()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let update = serde_json::from_value(params.get("update")?.clone()).ok()?;
    Some(AgentEvent::Update(Box::new(update)))
}

const TIMES: u32 = 10;

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("board") {
        args.next();
        return board(&args.next().expect("an events.jsonl"));
    }
    for path in args {
        let log = std::fs::read_to_string(&path).expect("the log");
        let messages: Vec<&str> = log.lines().collect();

        // Opened: the whole log at once, as one turn of the task.
        let mut opened = Duration::ZERO;
        let mut parsed = Duration::ZERO;
        let mut longest_message = Duration::ZERO;
        let mut adapted = Duration::ZERO;
        let mut model = AgentModel::of_session("bench");
        let mut settled = SettledUnits::default();
        for _ in 0..TIMES {
            model = AgentModel::of_session("bench");
            settled = SettledUnits::default();
            let began = Instant::now();
            for message in &messages {
                let one = Instant::now();
                let event = event_of(message);
                let took = one.elapsed();
                parsed += took;
                if let Some(event) = event {
                    model.apply(event);
                }
                longest_message = longest_message.max(one.elapsed());
            }
            let adapting = Instant::now();
            let _ = adapt(&model, false, unix_epoch_ms(), &mut settled);
            adapted += adapting.elapsed();
            opened += began.elapsed();
        }

        // Updated: one more message, and the transcript adapted again
        // with what the ended turns were worded as kept.
        let last = messages.last().copied().unwrap_or("{}");
        let mut updated = Duration::ZERO;
        let mut longest_update = Duration::ZERO;
        for _ in 0..TIMES {
            let began = Instant::now();
            if let Some(event) = event_of(last) {
                model.apply(event);
            }
            let _ = adapt(&model, false, unix_epoch_ms(), &mut settled);
            let took = began.elapsed();
            updated += took;
            longest_update = longest_update.max(took);
        }

        let name = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().into_owned();
        println!(
            "{}: {} messages, {} KiB; opened in {:?} (parsing {:?}, adapting {:?}, longest message {:?}); \
             an update in {:?} (longest {:?})",
            &name[..8],
            messages.len(),
            log.len() >> 10,
            opened / TIMES,
            parsed / TIMES,
            adapted / TIMES,
            longest_message,
            updated / TIMES,
            longest_update,
        );
    }
}

/// Times the board views' reads as `plugins/board/src/list.rs` and
/// `thread.rs` make them, each over the whole `events`.
fn board(events: &str) {
    let store = horizon_board::Store::own(std::path::PathBuf::from(events));
    let (mut listed, mut shown) = (Duration::ZERO, Duration::ZERO);
    let mut items = 0;
    for _ in 0..TIMES {
        let began = Instant::now();
        items = store.list(None, true).expect("listed").items.len();
        let _ = store.read_positions("owner").expect("read");
        listed += began.elapsed();
        let began = Instant::now();
        let _ = store.show(1).expect("shown");
        let _ = store.read_positions("owner").expect("read");
        shown += began.elapsed();
    }
    println!(
        "board: {} KiB, {items} items; the list read in {:?}, a thread in {:?}",
        std::fs::metadata(events).expect("events").len() >> 10,
        listed / TIMES,
        shown / TIMES
    );
}
