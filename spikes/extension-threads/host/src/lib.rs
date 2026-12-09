//! A host for one extension run as two instances of its component: the UI
//! side, in a store the UI thread calls into and that answers at once, and
//! the work side, in a store driven on a thread of its own. They are
//! joined by the `Link`: the values the work side sets, of which the UI
//! side is given the last of each as a frame begins, and the messages the
//! UI side posts, which the work side waits for.

use std::collections::HashMap;
use std::path::Path;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::{Either, select};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wasmtime::component::{Accessor, Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, UpdateDeadline};
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../wit",
    world: "spike",
    imports: {
        "spike:threads/messages.next": async | store | trappable,
        default: trappable,
    },
    exports: { default: async | store },
});

/// How often the engine's epoch moves on: how long wasm that does not stop
/// to wait goes before the work side's store yields.
const TICK: Duration = Duration::from_millis(1);

/// The extension's component, compiled, and the engine's epoch moved on
/// every `TICK` while it is held.
pub struct Compiled {
    engine: Engine,
    component: Component,
    ticking: Arc<AtomicBool>,
}

impl Drop for Compiled {
    fn drop(&mut self) {
        self.ticking.store(false, Ordering::Relaxed);
    }
}

pub fn compile(path: &Path) -> wasmtime::Result<Compiled> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    config.wasm_component_model_async(true);
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, path)?;
    let ticking = Arc::new(AtomicBool::new(true));
    std::thread::spawn({
        let engine = engine.clone();
        let ticking = ticking.clone();
        move || {
            while ticking.load(Ordering::Relaxed) {
                std::thread::sleep(TICK);
                engine.increment_epoch();
            }
        }
    });
    Ok(Compiled {
        engine,
        component,
        ticking,
    })
}

/// What joins the two sides.
pub struct Link {
    /// The values set since the UI side was last given them, the last of
    /// each.
    pending: Mutex<HashMap<String, Vec<u8>>>,
    /// The values as last set, for the host to look at.
    latest: Mutex<HashMap<String, Vec<u8>>>,
    /// How many times values were sent, and how many values.
    sent: Mutex<(u64, u64)>,
    posted: UnboundedSender<Vec<u8>>,
    received: tokio::sync::Mutex<UnboundedReceiver<Vec<u8>>>,
    /// When each ping was asked for.
    pinging: UnboundedSender<Instant>,
    pinged: tokio::sync::Mutex<UnboundedReceiver<Instant>>,
    /// How long each ping took to be answered.
    pub pongs: Mutex<Vec<Duration>>,
    /// Whether the work side is to be ended, whatever it is doing.
    halt: AtomicBool,
}

impl Link {
    pub fn new() -> Arc<Self> {
        let (posted, received) = unbounded_channel();
        let (pinging, pinged) = unbounded_channel();
        Arc::new(Link {
            pending: Mutex::default(),
            latest: Mutex::default(),
            sent: Mutex::default(),
            posted,
            received: tokio::sync::Mutex::new(received),
            pinging,
            pinged: tokio::sync::Mutex::new(pinged),
            pongs: Mutex::default(),
            halt: AtomicBool::new(false),
        })
    }

    /// The value named `name` as the work side last set it.
    pub fn latest(&self, name: &str) -> Option<Vec<u8>> {
        self.latest.lock().unwrap().get(name).cloned()
    }

    /// How many times values were sent, and how many values.
    pub fn sent(&self) -> (u64, u64) {
        *self.sent.lock().unwrap()
    }

    /// Asks the work side for a ping, through an export of its own.
    pub fn ping(&self) {
        let _ = self.pinging.send(Instant::now());
    }

    /// Ends the work side at the next tick, whatever it is doing.
    pub fn halt(&self) {
        self.halt.store(true, Ordering::Relaxed);
    }

    fn take(&self, values: Vec<(String, Vec<u8>)>) {
        // One lock over all: a frame gets all of them or none.
        let mut pending = self.pending.lock().unwrap();
        let mut latest = self.latest.lock().unwrap();
        let mut sent = self.sent.lock().unwrap();
        sent.0 += 1;
        sent.1 += values.len() as u64;
        for (name, value) in values {
            latest.insert(name.clone(), value.clone());
            pending.insert(name, value);
        }
    }
}

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    link: Arc<Link>,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl spike::threads::shared::Host for State {
    fn set_all(&mut self, values: Vec<(String, Vec<u8>)>) -> wasmtime::Result<()> {
        self.link.take(values);
        Ok(())
    }

    fn set(&mut self, name: String, value: Vec<u8>) -> wasmtime::Result<()> {
        self.link.take(vec![(name, value)]);
        Ok(())
    }
}

impl spike::threads::messages::Host for State {
    fn post(&mut self, message: Vec<u8>) -> wasmtime::Result<()> {
        let _ = self.link.posted.send(message);
        Ok(())
    }
}

impl<T: Send> spike::threads::messages::HostWithStore<T> for HasSelf<State> {
    async fn next(accessor: &Accessor<T, Self>) -> wasmtime::Result<Vec<u8>> {
        let link = accessor.with(|mut access| access.get().link.clone());
        let next = link.received.lock().await.recv().await;
        Ok(next.unwrap_or_else(|| b"stop".to_vec()))
    }
}

fn store(compiled: &Compiled, link: Arc<Link>, lent: Option<&Path>) -> wasmtime::Result<Store<State>> {
    let mut wasi = WasiCtxBuilder::new();
    wasi.max_io_size(std::num::NonZeroUsize::new(1 << 20).unwrap());
    if let Some(lent) = lent {
        wasi.preopened_dir(lent, "/scratch", FsPerms::ReadWrite)?;
    }
    Ok(Store::new(
        &compiled.engine,
        State {
            wasi: wasi.build(),
            table: ResourceTable::new(),
            link,
        },
    ))
}

fn linker(compiled: &Compiled) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::new(&compiled.engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    Spike::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
    Ok(linker)
}

/// The work side, on a thread of its own: it goes on until it is told to
/// stop, writing in `lent`. Joined, it says how long it ran.
pub fn work(
    compiled: Arc<Compiled>,
    link: Arc<Link>,
    lent: &Path,
) -> std::thread::JoinHandle<wasmtime::Result<Duration>> {
    let lent = lent.to_path_buf();
    std::thread::spawn(move || {
        let runtime = (tokio::runtime::Builder::new_current_thread())
            .enable_all()
            .build()?;
        runtime.block_on(async move {
            let began = Instant::now();
            let mut store = store(&compiled, link.clone(), Some(&lent))?;
            // Wasm that does not stop to wait yields every tick, and is
            // ended at the next once it is to halt.
            store.set_epoch_deadline(1);
            store.epoch_deadline_callback({
                let link = link.clone();
                move |_| {
                    Ok(if link.halt.load(Ordering::Relaxed) {
                        UpdateDeadline::Interrupt
                    } else {
                        UpdateDeadline::Yield(1)
                    })
                }
            });
            let linker = linker(&compiled)?;
            let spike = Spike::instantiate_async(&mut store, &compiled.component, &linker).await?;
            store
                .run_concurrent(async |accessor| {
                    let work = spike.spike_threads_work();
                    let run = pin!(work.call_run(accessor));
                    let pings = pin!(async {
                        let mut pinged = link.pinged.lock().await;
                        while let Some(asked) = pinged.recv().await {
                            work.call_ping(accessor).await?;
                            link.pongs.lock().unwrap().push(asked.elapsed());
                        }
                        wasmtime::Result::<()>::Ok(())
                    });
                    match select(run, pings).await {
                        Either::Left((ran, _)) => ran,
                        Either::Right((pinged, run)) => {
                            pinged?;
                            run.await
                        }
                    }
                })
                .await??;
            Ok(began.elapsed())
        })
    })
}

/// The UI side, called from the thread that makes it.
pub struct Ui {
    store: Store<State>,
    spike: Spike,
    link: Arc<Link>,
    /// The longest any one call into it took.
    pub longest: Duration,
}

impl Ui {
    pub fn new(compiled: &Compiled, link: Arc<Link>) -> wasmtime::Result<Self> {
        let mut store = store(compiled, link.clone(), None)?;
        // Its calls are not timed here.
        store.set_epoch_deadline(u64::MAX / 2);
        let linker = linker(compiled)?;
        let spike = futures::executor::block_on(Spike::instantiate_async(
            &mut store,
            &compiled.component,
            &linker,
        ))?;
        Ok(Ui {
            store,
            spike,
            link,
            longest: Duration::ZERO,
        })
    }

    fn call<R: Send + 'static>(
        &mut self,
        call: impl AsyncFnOnce(&Accessor<State>, &Spike) -> wasmtime::Result<R> + Send,
    ) -> wasmtime::Result<R> {
        let began = Instant::now();
        let spike = &self.spike;
        let answer = futures::executor::block_on(
            self.store
                .run_concurrent(async |accessor| call(accessor, spike).await),
        )??;
        self.longest = self.longest.max(began.elapsed());
        Ok(answer)
    }

    /// A frame begins: the UI side is given the values set since the last,
    /// the last of each. How many it was given.
    pub fn frame(&mut self) -> wasmtime::Result<usize> {
        let pending: Vec<_> = self.link.pending.lock().unwrap().drain().collect();
        let given = pending.len();
        for (name, value) in pending {
            self.call(async |accessor, spike| {
                spike.spike_threads_ui().call_copied(accessor, name, value).await
            })?;
        }
        Ok(given)
    }

    /// The key `key` pressed: whether its default is prevented.
    pub fn key(&mut self, key: &str) -> wasmtime::Result<bool> {
        let key = key.to_string();
        self.call(async |accessor, spike| spike.spike_threads_ui().call_key(accessor, key).await)
    }

    pub fn shown(&mut self) -> wasmtime::Result<String> {
        self.call(async |accessor, spike| spike.spike_threads_ui().call_shown(accessor).await)
    }

    /// The UI side's copy of the number named `name`.
    pub fn number(&mut self, name: &str) -> wasmtime::Result<u64> {
        let name = name.to_string();
        let read = self.call(async |accessor, spike| {
            spike.spike_threads_ui().call_read(accessor, name).await
        })?;
        Ok((read)
            .and_then(|value| <[u8; 8]>::try_from(value).ok())
            .map(u64::from_le_bytes)
            .unwrap_or(0))
    }
}
