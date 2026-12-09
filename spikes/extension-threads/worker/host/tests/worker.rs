//! One component written as an extension is: a handler starts a task, the
//! task awaits a `folder` it imports and sets what is shown, and the view's
//! effect writes to the page what changed. The worker folding behind the
//! import is the same component on a thread of its own.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use spike_worker_host::{Compiled, Ui, Worker, compile};
use wasmtime::component::Val;

const FOLD: &str = "spike:worker/fold";

fn compiled() -> Arc<Compiled> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/wasm32-wasip2/release/spike_worker_guest.wasm");
    Arc::new(compile(&path).expect("built by ./run.sh"))
}

fn update(update: &str) -> String {
    format!(r#"{{"method":"session/update","params":{{"update":{update}}}}}"#)
}

fn message(kind: &str, at: usize) -> String {
    let words = "words ".repeat(40);
    update(&format!(
        r#"{{"sessionUpdate":"{kind}","messageId":"{kind}{at}","content":[{{"type":"text","text":"message {at}: {words}"}}]}}"#
    ))
}

/// `turns` turns, each asked, answered and ended: four messages each.
fn log(turns: usize) -> Val {
    let state = |state: &str| update(&format!(r#"{{"sessionUpdate":"state_update","state":"{state}","background":[]}}"#));
    Val::List(
        (0..turns)
            .flat_map(|at| [state("running"), message("user_message", at), message("agent_message", at), state("idle")])
            .map(Val::String)
            .collect(),
    )
}

#[test]
fn the_ui_thread_goes_on_while_the_worker_folds_and_answers_its_keys_at_once() {
    let compiled = compiled();
    const TURNS: usize = 5_000;

    // Folded on the UI thread: one call, as long as the fold.
    let mut here = Ui::new(&compiled, None).expect("the UI side");
    here.run("open-here", vec![log(TURNS)]).expect("opened here");
    let units = here.page.lock().unwrap().units;
    let folding_here = here.longest;

    // Folded by the worker: the handler starts a task and returns, and the
    // UI side is asked a key each frame until what is shown is drawn.
    let worker = Worker::start(&compiled, FOLD).expect("the worker");
    let mut ui = Ui::new(&compiled, Some(&worker)).expect("the UI side");
    let began = Instant::now();
    let mut keys = Vec::new();
    let frames = ui
        .run_until_drawn("open", vec![log(TURNS)], |ui| {
            let mut asked = ui.call("key", vec![Val::String("esc".into())]);
            ui.poll()?;
            // Answered in the poll it was asked in, or not.
            keys.push(asked.try_recv().ok().flatten().is_some());
            Ok(())
        })
        .expect("opened");
    let opened = began.elapsed();
    let page = ui.page.lock().unwrap();
    assert_eq!(page.units, units, "the same units, folded by the worker");

    let answered_at_once = keys.iter().filter(|key| **key).count();
    println!(
        "{TURNS} turns, {units} units: folded here in one call of {folding_here:?}; \
         by the worker in {opened:?} over {frames} frames, the UI side polled {} times for {:?} \
         (longest {:?}); keys asked {}, answered in the poll asked in {answered_at_once}; \
         {} KiB crossed, {} units written",
        ui.polled,
        ui.busy,
        ui.longest,
        keys.len(),
        worker.crossed.load(Ordering::Relaxed) >> 10,
        page.writes,
    );
    assert!(frames > 0, "the fold outlasted a frame");
    assert_eq!(answered_at_once, keys.len(), "each key answered at once");
    assert!(ui.longest * 4 < folding_here, "no poll of the UI side near as long as the fold");
}

#[test]
fn what_is_shown_crosses_whole_and_only_what_changed_is_written() {
    let compiled = compiled();
    let worker = Worker::start(&compiled, FOLD).expect("the worker");
    let mut ui = Ui::new(&compiled, Some(&worker)).expect("the UI side");

    ui.run_until_drawn("open", vec![log(500)], |_| Ok(())).expect("opened");
    let opened = worker.crossed.load(Ordering::Relaxed);
    let (units, writes) = {
        let page = ui.page.lock().unwrap();
        (page.units, page.writes)
    };
    assert_eq!(writes, u64::from(units), "each unit written once");
    assert_eq!(worker.held(), 1, "the UI side holds the folder");

    let busy = ui.busy;
    ui.run_until_drawn("update", vec![Val::String(message("user_message", 500))], |_| Ok(()))
        .expect("updated");
    let updated = worker.crossed.load(Ordering::Relaxed) - opened;
    let page = ui.page.lock().unwrap();
    println!(
        "{units} units: opening crossed {} KiB; an update crossed {} KiB, wrote {} units, \
         the UI side busy {:?}",
        opened >> 10,
        updated >> 10,
        page.writes - writes,
        ui.busy - busy,
    );
    assert!(page.units > units, "the message folded into what was kept");
    assert!(page.writes - writes <= 2, "only what changed is written");
    drop(page);

    ui.run("close", vec![]).expect("closed");
    let began = Instant::now();
    while worker.dropped.load(Ordering::Relaxed) == 0 {
        assert!(began.elapsed() < Duration::from_secs(5), "the worker lets the folder go");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(worker.held(), 0);
}
