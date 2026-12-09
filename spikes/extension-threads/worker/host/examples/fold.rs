//! Real logs folded on the UI thread and by the worker, timed: how long
//! the UI thread is held, what crosses, and what the worker costs. Each
//! argument is a log, one `session/update` message a line.
//!
//!   cargo run --release -p spike-worker-host --example fold -- <log>...

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use spike_worker_host::{Ui, Worker, compile};
use wasmtime::component::Val;

const UPDATES: u32 = 10;

fn main() -> wasmtime::Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/wasm32-wasip2/release/spike_worker_guest.wasm");
    let compiled = Arc::new(compile(&path)?);
    for log in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&log)?;
        let messages: Vec<String> = text.lines().map(str::to_string).collect();
        let last = messages.last().cloned().unwrap_or_default();
        let list = || Val::List(messages.iter().cloned().map(Val::String).collect());
        let name = Path::new(&log).file_stem().unwrap().to_string_lossy()[..8].to_string();

        let mut here = Ui::new(&compiled, None)?;
        here.run("open-here", vec![list()])?;
        let here_memory = here.memory.load(Ordering::Relaxed);

        let worker = Worker::start(&compiled, "spike:worker/fold")?;
        let mut ui = Ui::new(&compiled, Some(&worker))?;
        let began = Instant::now();
        ui.run_until_drawn("open", vec![list()], |_| Ok(()))?;
        let opened = began.elapsed();
        let (polled, busy, longest) = (ui.polled, ui.busy, ui.longest);
        let crossed = worker.crossed.load(Ordering::Relaxed);

        let mut updated = Duration::ZERO;
        let before = ui.busy;
        let writes = ui.page.lock().unwrap().writes;
        for _ in 0..UPDATES {
            let began = Instant::now();
            ui.run_until_drawn("update", vec![Val::String(last.clone())], |_| Ok(()))?;
            updated += began.elapsed();
        }
        let update_writes = (ui.page.lock().unwrap().writes - writes) / u64::from(UPDATES);
        let update_busy = (ui.busy - before) / UPDATES;
        let update_crossed = (worker.crossed.load(Ordering::Relaxed) - crossed) / u64::from(UPDATES);

        println!(
            "{name}: {} messages, {} KiB\n  \
             on the UI thread: held {:?} at once; linear memory {} KiB\n  \
             by the worker: {opened:?}; the UI thread held {busy:?} over {polled} polls, longest {longest:?}; \
             {} KiB crossed\n  \
             an update: {:?}, the UI thread held {update_busy:?}; {} KiB crossed, {update_writes} units written\n  \
             the worker: instantiated in {:?}, linear memory {} KiB; the UI side's then {} KiB (instantiated in {:?})",
            messages.len(),
            text.len() >> 10,
            here.longest,
            here_memory >> 10,
            crossed >> 10,
            updated / UPDATES,
            update_crossed >> 10,
            worker.instantiated,
            worker.memory.load(Ordering::Relaxed) >> 10,
            ui.memory.load(Ordering::Relaxed) >> 10,
            ui.instantiated,
        );
    }
    Ok(())
}
