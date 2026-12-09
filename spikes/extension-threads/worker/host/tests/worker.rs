//! One component, the UI side awaiting a `folder` it imports and the
//! worker folding behind it, joined by forwarding whatever crosses.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use spike_worker_host::{Compiled, Ui, Worker, compile};
use wasmtime::component::Val;

const FOLD: &str = "spike:worker/fold";
const FRAME: Duration = Duration::from_millis(16);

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

fn shown(ui: &mut Ui) -> (u32, u64) {
    match ui.run("shown", vec![]).expect("shown").as_slice() {
        [Val::Tuple(pair)] => match pair.as_slice() {
            [Val::U32(units), Val::U64(bytes)] => (*units, *bytes),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

fn taken(answer: &[Val]) -> bool {
    matches!(answer, [Val::Bool(true)])
}

#[test]
fn the_ui_thread_goes_on_while_the_worker_folds_and_answers_its_keys_at_once() {
    let compiled = compiled();
    const TURNS: usize = 5_000;

    // Folded on the UI thread: one call, as long as the fold.
    let mut here = Ui::new(&compiled, None).expect("the UI side");
    here.run("open-here", vec![log(TURNS)]).expect("opened here");
    let (units, _) = shown(&mut here);
    let folding_here = here.longest;

    // Folded by the worker: the UI side awaits it, and is asked a key
    // each frame meanwhile.
    let worker = Worker::start(&compiled, FOLD).expect("the worker");
    let mut ui = Ui::new(&compiled, Some(&worker)).expect("the UI side");
    let began = Instant::now();
    let opening = ui.call("open", vec![log(TURNS)]);
    let mut keys = Vec::new();
    let (_, frames) = ui
        .until(opening, FRAME, |ui| {
            let asked = ui.call("key", vec![Val::String("esc".into())]);
            let mut asked = asked;
            ui.poll()?;
            // Answered in the poll it was asked in, or not.
            keys.push(asked.try_recv().ok().flatten().map(|answer| answer.map(|a| taken(&a))));
            Ok(())
        })
        .expect("opened");
    let opened = began.elapsed();
    assert_eq!(shown(&mut ui).0, units, "the same units, folded by the worker");

    let answered_at_once = keys.iter().filter(|key| matches!(key, Some(Ok(_)))).count();
    println!(
        "{TURNS} turns, {units} units: folded here in one call of {folding_here:?}; \
         by the worker in {opened:?} over {frames} frames, the UI side polled {} times for {:?} \
         (longest {:?}); keys asked {}, answered in the poll asked in {answered_at_once}; \
         {} KiB crossed",
        ui.polled,
        ui.busy,
        ui.longest,
        keys.len(),
        worker.crossed.load(Ordering::Relaxed) >> 10,
    );
    assert!(frames > 0, "the fold outlasted a frame");
    assert_eq!(answered_at_once, keys.len(), "each key answered at once");
    assert!(ui.longest * 4 < folding_here, "no poll of the UI side near as long as the fold");
}

#[test]
fn the_worker_keeps_the_fold_and_sends_what_changed_and_lets_it_go_with_the_handle() {
    let compiled = compiled();
    let worker = Worker::start(&compiled, FOLD).expect("the worker");
    let mut ui = Ui::new(&compiled, Some(&worker)).expect("the UI side");

    ui.run("open", vec![log(500)]).expect("opened");
    let opened = worker.crossed.load(Ordering::Relaxed);
    let (units, bytes) = shown(&mut ui);
    assert_eq!(worker.held(), 1, "the UI side holds the folder");

    ui.run("update", vec![Val::String(message("user_message", 500))]).expect("updated");
    let updated = worker.crossed.load(Ordering::Relaxed) - opened;
    let (more, _) = shown(&mut ui);
    assert!(more > units, "the message folded into what was kept");
    println!(
        "{units} units, {} KiB shown: opening crossed {} KiB, an update {} bytes",
        bytes >> 10,
        opened >> 10,
        updated
    );
    assert!(updated < opened / 100, "an update sends what changed");

    ui.run("close", vec![]).expect("closed");
    let began = Instant::now();
    while worker.dropped.load(Ordering::Relaxed) == 0 {
        assert!(began.elapsed() < Duration::from_secs(5), "the worker lets the folder go");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(worker.held(), 0);
}
