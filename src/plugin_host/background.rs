//! An extension's second instance (`docs/extension-threads-design.md`):
//! the same component in a store of its own, with no views, driven on a
//! thread of its own. It answers the calls the first instance makes into
//! the interface the manifest's `background` names, as a provider
//! answers another extension's (`crate::provided`), and is made by the
//! first such call.
//!
//! What it asks of the shell beyond the page is left where the first
//! instance's is, and done on that instance's thread. It is not held to
//! [`CALL_LIMIT`]: it ends with the first instance, its wasm stopped at
//! the engine's next epoch.

use super::*;
use crate::provided::Serving;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// What the second instance is made of, once a call asks for it.
pub(super) struct Making {
    pub(super) compiled: Compiled,
    pub(super) wasi: WasiCtx,
    pub(super) writable: Vec<PathBuf>,
    pub(super) uses: Uses,
    /// The most memory it may take.
    pub(super) memory: usize,
    pub(super) agent_program: Option<Arc<crate::agent_program::AgentProgram>>,
    pub(super) starter: Option<Arc<crate::process::Starter>>,
    pub(super) permits: Option<Reaching>,
    /// Where the first instance leaves what it asks, and this one too.
    pub(super) left: Arc<Mutex<Left>>,
    pub(super) held: Arc<Mutex<HashSet<(String, u32)>>>,
    /// What the first instance's future is polled with: woken, its
    /// thread does what was left.
    pub(super) woken: Arc<Woken>,
    /// Told what it said, if it traps: the calls it left unanswered
    /// are answered with it.
    pub(super) says: tokio::sync::watch::Sender<Option<String>>,
}

/// What the second instance is asked to do.
enum Work {
    Call(ProvidedCall),
    /// The resource it handed out, held under a number, is let go of.
    Release(u32),
}

/// The second instance as it runs: gone with this.
struct Running {
    asked: UnboundedSender<Work>,
    stopped: Arc<AtomicBool>,
    engine: Engine,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Its wasm is stopped where it is; what it waits for is let go
        // of as its thread hears that nobody is left to ask.
        self.stopped.store(true, Ordering::Release);
        self.engine.increment_epoch();
    }
}

enum Stage {
    /// No call has asked for it; `None` where whoever shows the plugin
    /// gave nothing to make it of.
    Waiting(Option<Box<Making>>),
    Running(Running),
}

/// An extension's second instance, as its first holds it.
pub(super) struct Background {
    /// The interfaces it answers, by their whole names.
    interfaces: Vec<String>,
    stage: RefCell<Stage>,
}

impl Background {
    pub(super) fn of(interfaces: Vec<String>, making: Option<Making>) -> Self {
        Self {
            interfaces,
            stage: RefCell::new(Stage::Waiting(making.map(Box::new))),
        }
    }

    /// Whether the second instance answers `interface`.
    pub(super) fn answers(&self, interface: &str) -> bool {
        self.interfaces.iter().any(|name| name == interface)
    }

    /// Has the second instance make `call`, and answer it. (With nothing
    /// to make it of, or once it has ended, the answer is dropped, which
    /// the plugin's task hears.)
    pub(super) fn call(&self, call: ProvidedCall) {
        let mut stage = self.stage.borrow_mut();
        if let Stage::Waiting(making) = &mut *stage {
            let Some(making) = making.take() else {
                return;
            };
            *stage = Stage::Running(started(*making, self.interfaces.clone()));
        }
        if let Stage::Running(running) = &*stage {
            let _ = running.asked.send(Work::Call(call));
        }
    }

    /// Has the second instance drop the resource held under `id`.
    pub(super) fn release(&self, id: u32) {
        // (An instance never made handed nothing out.)
        if let Stage::Running(running) = &*self.stage.borrow() {
            let _ = running.asked.send(Work::Release(id));
        }
    }
}

/// Starts the thread that makes the second instance and drives it.
fn started(making: Making, interfaces: Vec<String>) -> Running {
    let (asked, work) = unbounded_channel();
    let stopped = Arc::new(AtomicBool::new(false));
    let engine = making.compiled.engine.clone();
    let stop = stopped.clone();
    let says = making.says.clone();
    std::thread::spawn(move || {
        // (In a tokio runtime: what WASI 0.3 does with a file it does there.)
        let ended = wasmtime_wasi::runtime::with_ambient_tokio_runtime(|| {
            futures::executor::block_on(driven(making, interfaces, work, stop.clone()))
        });
        // (Stopped with the first instance, it has nobody to tell.)
        if let Err(error) = ended
            && !stop.load(Ordering::Acquire)
        {
            let _ = says.send(Some(format!("{error:#}")));
        }
    });
    Running {
        asked,
        stopped,
        engine,
    }
}

/// The second instance's whole life: made, then each thing asked of it
/// done beside the others, until nobody is left to ask.
async fn driven(
    making: Making,
    interfaces: Vec<String>,
    mut work: UnboundedReceiver<Work>,
    stopped: Arc<AtomicBool>,
) -> wasmtime::Result<()> {
    let Making {
        compiled,
        wasi,
        writable,
        uses,
        memory,
        agent_program,
        starter,
        permits,
        left,
        held,
        woken,
        says: _,
    } = making;
    let linker = linker(
        &compiled.engine,
        &compiled.component,
        uses.backgrounds(),
        |interface| uses.provided(interface),
    )?;
    let exported = crate::provided::exported(&compiled.component, &interfaces)
        .map_err(wasmtime::Error::msg)?;
    let page = woken.page.clone();
    let waker = Waker::from(woken);
    let requests =
        super::requests::Requests::new(permits.clone(), left.clone(), Some(waker.clone()));
    let mut store = Store::new(
        &compiled.engine,
        State {
            wasi,
            table: ResourceTable::new(),
            http: wasmtime_wasi_http::WasiHttpCtx::new(),
            requests,
            left,
            limits: StoreLimitsBuilder::new().memory_size(memory).build(),
            owned: Owned::default(),
            theme: None,
            settings: None,
            sessions: false,
            modal: false,
            workspace: None,
            cursored: HashSet::new(),
            drawings: 0,
            drawn: std::collections::HashMap::new(),
            // (Its jobs are told apart from the first instance's.)
            jobs: 1 << 32,
            uses,
            held,
            laid_out: LaidOut::default(),
            agent_program,
            starter,
            writable,
            permits,
            background: Some(waker),
            // (It has no second instance of its own.)
            background_ended: tokio::sync::watch::channel(None).1,
        },
    );
    store.limiter(|state| &mut state.limits);
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |_| match stopped.load(Ordering::Acquire) {
        true => Err(wasmtime::Error::msg("the plugin is let go of")),
        false => Ok(UpdateDeadline::Continue(1)),
    });
    let instance = (linker.instantiate_async(&mut store, &compiled.component)).await?;
    let events = View::new(&mut store, &instance)?;
    let plugin = Plugin { instance, events };
    let serving = Serving::new(exported, page);
    store
        .run_concurrent(async |accessor| -> wasmtime::Result<()> {
            plugin.events().call_tasks(accessor).await?;
            let mut under_way = futures::stream::FuturesUnordered::new();
            std::future::poll_fn(|context| {
                loop {
                    match work.poll_recv(context) {
                        Poll::Ready(Some(Work::Call(call))) => {
                            under_way.push(serving.call(call)(&plugin, accessor));
                            continue;
                        }
                        Poll::Ready(Some(Work::Release(id))) => {
                            under_way.push(serving.release(id)(&plugin, accessor));
                            continue;
                        }
                        // (The first instance has gone.)
                        Poll::Ready(None) => return Poll::Ready(Ok(())),
                        Poll::Pending => {}
                    }
                    match futures::Stream::poll_next(Pin::new(&mut under_way), context) {
                        Poll::Ready(Some(Err(error))) => return Poll::Ready(Err(error)),
                        Poll::Ready(Some(Ok(()))) => continue,
                        Poll::Ready(None) | Poll::Pending => return Poll::Pending,
                    }
                }
            })
            .await
        })
        .await?
}
