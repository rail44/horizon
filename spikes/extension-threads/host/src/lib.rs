//! A host for one extension run as two instances of its component: the UI
//! side, in a store the UI thread calls into and that answers at once, and
//! the work side, in a store driven on a thread of its own. They are
//! joined by the `Link`: the values the work side sets, of which the UI
//! side is given the last of each as a frame begins, and the messages the
//! UI side posts, which the work side waits for.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wasmtime::component::{Accessor, Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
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

/// The extension's component, compiled.
pub struct Compiled {
    engine: Engine,
    component: Component,
}

pub fn compile(path: &Path) -> wasmtime::Result<Compiled> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    config.wasm_component_model_async(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, path)?;
    Ok(Compiled { engine, component })
}

/// What joins the two sides.
#[derive(Default)]
pub struct Link {
    /// The values set since the UI side was last given them, the last of
    /// each.
    pending: Mutex<HashMap<String, Vec<u8>>>,
    /// The values as last set, for the host to look at.
    latest: Mutex<HashMap<String, Vec<u8>>>,
    /// How many times a value was set.
    sets: Mutex<u64>,
    posted: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
    received: tokio::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>>>,
}

impl Link {
    pub fn new() -> Arc<Self> {
        let (posted, received) = tokio::sync::mpsc::unbounded_channel();
        Arc::new(Link {
            posted: Mutex::new(Some(posted)),
            received: tokio::sync::Mutex::new(Some(received)),
            ..Link::default()
        })
    }

    /// The value named `name` as the work side last set it.
    pub fn latest(&self, name: &str) -> Option<Vec<u8>> {
        self.latest.lock().unwrap().get(name).cloned()
    }

    pub fn sets(&self) -> u64 {
        *self.sets.lock().unwrap()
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
    fn set(&mut self, name: String, value: Vec<u8>) -> wasmtime::Result<()> {
        *self.link.sets.lock().unwrap() += 1;
        (self.link.latest.lock().unwrap()).insert(name.clone(), value.clone());
        self.link.pending.lock().unwrap().insert(name, value);
        Ok(())
    }
}

impl spike::threads::messages::Host for State {
    fn post(&mut self, message: Vec<u8>) -> wasmtime::Result<()> {
        if let Some(posted) = self.link.posted.lock().unwrap().as_ref() {
            let _ = posted.send(message);
        }
        Ok(())
    }
}

impl<T: Send> spike::threads::messages::HostWithStore<T> for HasSelf<State> {
    async fn next(accessor: &Accessor<T, Self>) -> wasmtime::Result<Vec<u8>> {
        let link = accessor.with(|mut access| access.get().link.clone());
        let mut received = link.received.lock().await;
        let next = match received.as_mut() {
            Some(received) => received.recv().await,
            None => None,
        };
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
            let mut store = store(&compiled, link, Some(&lent))?;
            let linker = linker(&compiled)?;
            let spike = Spike::instantiate_async(&mut store, &compiled.component, &linker).await?;
            store
                .run_concurrent(async |accessor| spike.spike_threads_work().call_run(accessor).await)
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
}
