//! A host that runs one extension's component twice: on the UI thread
//! ([`Ui`]), polled whenever something wakes it, and on a thread of its own
//! ([`Worker`]). The UI side's import of an interface is joined to the
//! worker's export of it by forwarding each call, whatever its types, and
//! each resource, by a handle of the host's that stands for the worker's.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant};

use futures::channel::{mpsc, oneshot};
use futures::stream::{FuturesUnordered, StreamExt};
use wasmtime::component::types::ComponentItem;
use wasmtime::component::{
    Accessor, Component, Linker, ResourceAny, ResourceDynamic, ResourceTable,
    ResourceType, Val,
};
use wasmtime::{AsContextMut, Config, Engine, ResourceLimiter, Store, format_err};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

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

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    /// The linear memory grown to, in bytes.
    memory: Arc<AtomicUsize>,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl ResourceLimiter for State {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.memory.fetch_add(desired - current, Ordering::Relaxed);
        Ok(true)
    }

    fn table_growing(&mut self, _: usize, _: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        Ok(true)
    }
}

fn store(compiled: &Compiled) -> (Store<State>, Arc<AtomicUsize>) {
    let memory = Arc::new(AtomicUsize::new(0));
    let mut store = Store::new(
        &compiled.engine,
        State {
            wasi: WasiCtx::builder().build(),
            table: ResourceTable::new(),
            memory: memory.clone(),
        },
    );
    store.limiter(|state| state);
    (store, memory)
}

/// An item of an interface.
#[derive(Clone, Copy, PartialEq)]
enum Item {
    /// A function, `async` or not.
    Func(bool),
    Resource,
}

/// The items of `interface` as the component imports or exports it, by
/// name.
fn items(compiled: &Compiled, interface: &str, imported: bool) -> wasmtime::Result<Vec<(String, Item)>> {
    let ty = compiled.component.component_type();
    let item = if imported {
        ty.get_import(&compiled.engine, interface)
    } else {
        ty.get_export(&compiled.engine, interface)
    };
    let Some(ComponentItem::ComponentInstance(instance)) = item.map(|item| item.ty) else {
        return Err(format_err!("no interface {interface}"));
    };
    Ok((instance.exports(&compiled.engine))
        .filter_map(|(name, item)| match item.ty {
            ComponentItem::ComponentFunc(func) => Some((name.to_string(), Item::Func(func.async_()))),
            ComponentItem::Resource(_) => Some((name.to_string(), Item::Resource)),
            _ => None,
        })
        .collect())
}

/// Each resource found in `value`, made what `each` makes of it.
fn each_resource(
    value: Val,
    each: &mut impl FnMut(ResourceAny) -> wasmtime::Result<Val>,
) -> wasmtime::Result<Val> {
    let boxed = |value: Box<Val>, each: &mut _| each_resource(*value, each).map(Box::new);
    Ok(match value {
        Val::Resource(resource) => each(resource)?,
        Val::List(values) => Val::List(values.into_iter().map(|v| each_resource(v, each)).collect::<Result<_, _>>()?),
        Val::Tuple(values) => Val::Tuple(values.into_iter().map(|v| each_resource(v, each)).collect::<Result<_, _>>()?),
        Val::Record(fields) => Val::Record(
            (fields.into_iter())
                .map(|(name, v)| Ok((name, each_resource(v, each)?)))
                .collect::<wasmtime::Result<_>>()?,
        ),
        Val::Map(pairs) => Val::Map(
            (pairs.into_iter())
                .map(|(k, v)| Ok((each_resource(k, each)?, each_resource(v, each)?)))
                .collect::<wasmtime::Result<_>>()?,
        ),
        Val::Variant(case, Some(v)) => Val::Variant(case, Some(boxed(v, each)?)),
        Val::Option(Some(v)) => Val::Option(Some(boxed(v, each)?)),
        Val::Result(Ok(Some(v))) => Val::Result(Ok(Some(boxed(v, each)?))),
        Val::Result(Err(Some(v))) => Val::Result(Err(Some(boxed(v, each)?))),
        other => other,
    })
}

/// The bytes of the strings and lists in `value`: what crossing copies.
fn bytes(value: &Val) -> u64 {
    match value {
        Val::String(s) => s.len() as u64,
        Val::List(values) | Val::Tuple(values) => values.iter().map(bytes).sum::<u64>() + values.len() as u64,
        Val::Record(fields) => fields.iter().map(|(_, v)| bytes(v)).sum(),
        Val::Variant(_, Some(v)) | Val::Option(Some(v)) => bytes(v),
        Val::Result(Ok(Some(v)) | Err(Some(v))) => bytes(v),
        _ => 8,
    }
}

enum Request {
    Call {
        name: String,
        params: Vec<Val>,
        answer: oneshot::Sender<wasmtime::Result<Vec<Val>>>,
    },
    Drop(ResourceAny),
}

/// The worker's resources the UI side holds, by the number its handles
/// carry.
#[derive(Default)]
struct Held {
    next: u32,
    by: HashMap<u32, ResourceAny>,
}

/// The component instantiated on a thread of its own, called through one
/// interface it exports.
pub struct Worker {
    interface: String,
    requests: mpsc::UnboundedSender<Request>,
    held: Mutex<Held>,
    /// The resource types of the interface, in the order of its items.
    types: Vec<(String, ResourceType)>,
    /// How long instantiating it took.
    pub instantiated: Duration,
    /// Its linear memory, in bytes.
    pub memory: Arc<AtomicUsize>,
    /// The bytes copied to it and back.
    pub crossed: AtomicU64,
    /// Resources it let go of as the UI side dropped its handles.
    pub dropped: Arc<AtomicUsize>,
}

impl Worker {
    pub fn start(compiled: &Arc<Compiled>, interface: &str) -> wasmtime::Result<Arc<Worker>> {
        let (requests, mut asked) = mpsc::unbounded::<Request>();
        let (ready, readied) = std::sync::mpsc::channel();
        let compiled = compiled.clone();
        let name = interface.to_string();
        let dropped = Arc::new(AtomicUsize::new(0));
        let dropping = dropped.clone();
        std::thread::spawn(move || {
            let runtime = (tokio::runtime::Builder::new_current_thread()).enable_all().build()?;
            runtime.block_on(async move {
                let began = Instant::now();
                let (mut store, memory) = store(&compiled);
                let mut linker = Linker::new(&compiled.engine);
                wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
                linker.define_unknown_imports_as_traps(&compiled.component)?;
                let instance = linker.instantiate_async(&mut store, &compiled.component).await?;
                let index = (instance.get_export_index(&mut store, None, &name))
                    .ok_or_else(|| format_err!("no export {name}"))?;
                let mut funcs = HashMap::new();
                let mut types = Vec::new();
                for (item, kind) in items(&compiled, &name, false)? {
                    let at = (instance.get_export_index(&mut store, Some(&index), &item))
                        .ok_or_else(|| format_err!("no export {item}"))?;
                    if kind != Item::Resource {
                        let func = instance.get_func(&mut store, &at).expect("a function");
                        let results = func.ty(&store).results().len();
                        funcs.insert(item, (func, results));
                    } else {
                        let ty = instance.get_resource(&mut store, &at).expect("a resource");
                        types.push((item, ty));
                    }
                }
                let _ = ready.send((types, began.elapsed(), memory));
                store
                    .run_concurrent(async |accessor| {
                        let mut calls = FuturesUnordered::<Pin<Box<dyn Future<Output = ()> + Send + '_>>>::new();
                        loop {
                            futures::select! {
                                request = asked.next() => match request {
                                    Some(Request::Call { name, params, answer }) => {
                                        let (func, results) = funcs[&name];
                                        calls.push(Box::pin(async move {
                                            let mut given = vec![Val::Bool(false); results];
                                            let called = func.call_concurrent(accessor, &params, &mut given).await;
                                            let _ = answer.send(called.map(|()| given));
                                        }));
                                    }
                                    Some(Request::Drop(resource)) => {
                                        let dropping = dropping.clone();
                                        calls.push(Box::pin(async move {
                                            if resource.resource_drop_concurrent(accessor).await.is_ok() {
                                                dropping.fetch_add(1, Ordering::Relaxed);
                                            }
                                        }));
                                    }
                                    None => break,
                                },
                                () = calls.select_next_some() => {}
                            }
                        }
                    })
                    .await?;
                wasmtime::Result::<()>::Ok(())
            })
        });
        let (types, instantiated, memory) = (readied.recv()).map_err(|_| format_err!("the worker did not start"))?;
        Ok(Arc::new(Worker {
            interface: interface.to_string(),
            requests,
            held: Mutex::default(),
            types,
            instantiated,
            memory,
            crossed: AtomicU64::new(0),
            dropped,
        }))
    }

    /// The worker's resources the UI side holds handles to.
    pub fn held(&self) -> usize {
        self.held.lock().unwrap().by.len()
    }

    /// `value` as the worker takes it: each handle of the host's given as
    /// the worker's resource it stands for.
    fn outward(&self, value: Val, store: impl AsContextMut) -> wasmtime::Result<Val> {
        let mut store = store;
        each_resource(value, &mut |resource| {
            let handle = ResourceDynamic::try_from_resource_any(resource, &mut store)?;
            let mut held = self.held.lock().unwrap();
            let theirs = if handle.owned() {
                held.by.remove(&handle.rep())
            } else {
                held.by.get(&handle.rep()).copied()
            };
            theirs.map(Val::Resource).ok_or_else(|| format_err!("no resource {}", handle.rep()))
        })
    }

    /// `value` as the worker gave it, each of its resources given to the UI
    /// side as a handle of the host's.
    fn inward(&self, value: Val, store: impl AsContextMut) -> wasmtime::Result<Val> {
        let mut store = store;
        each_resource(value, &mut |theirs| {
            let kind = (self.types.iter().position(|(_, ty)| *ty == theirs.ty()))
                .ok_or_else(|| format_err!("a resource of another interface"))?;
            let mut held = self.held.lock().unwrap();
            let rep = held.next;
            held.next += 1;
            held.by.insert(rep, theirs);
            let handle = ResourceDynamic::new_own(rep, kind as u32);
            Ok(Val::Resource(handle.try_into_resource_any(&mut store)?))
        })
    }

    fn release(&self, rep: u32) {
        if let Some(theirs) = self.held.lock().unwrap().by.remove(&rep) {
            let _ = self.requests.unbounded_send(Request::Drop(theirs));
        }
    }

    async fn call(&self, name: String, params: Vec<Val>) -> wasmtime::Result<Vec<Val>> {
        let (answer, answered) = oneshot::channel();
        (self.requests.unbounded_send(Request::Call { name, params, answer }))
            .map_err(|_| format_err!("the worker is gone"))?;
        answered.await.map_err(|_| format_err!("the worker is gone"))?
    }

    /// Joins the UI side's import of the worker's interface to the worker:
    /// each function forwarded, each resource a handle of the host's.
    fn forward(self: &Arc<Self>, linker: &mut Linker<State>, compiled: &Compiled) -> wasmtime::Result<()> {
        let mut instance = linker.instance(&self.interface)?;
        for (name, kind) in items(compiled, &self.interface, true)? {
            if kind == Item::Func(false) {
                return Err(format_err!(
                    "{name} is not async: the UI thread would wait for the worker to answer it"
                ));
            }
            if kind == Item::Resource {
                let kind = (self.types.iter().position(|(theirs, _)| *theirs == name))
                    .ok_or_else(|| format_err!("the worker has no resource {name}"))?;
                let worker = self.clone();
                instance.resource(&name, ResourceType::host_dynamic(kind as u32), move |_, rep| {
                    worker.release(rep);
                    Ok(())
                })?;
                continue;
            }
            let worker = self.clone();
            let called = name.clone();
            instance.func_new_concurrent(&name, move |accessor: &Accessor<State>, _, params, results| {
                let worker = worker.clone();
                let called = called.clone();
                Box::pin(async move {
                    let params = accessor.with(|mut access| {
                        (params.iter().cloned())
                            .map(|param| worker.outward(param, &mut access))
                            .collect::<wasmtime::Result<Vec<_>>>()
                    })?;
                    let sent: u64 = params.iter().map(bytes).sum();
                    let answer = worker.call(called, params).await?;
                    let got: u64 = answer.iter().map(bytes).sum();
                    worker.crossed.fetch_add(sent + got, Ordering::Relaxed);
                    accessor.with(|mut access| {
                        for (result, value) in results.iter_mut().zip(answer) {
                            *result = worker.inward(value, &mut access)?;
                        }
                        wasmtime::Result::<()>::Ok(())
                    })
                })
            })?;
        }
        Ok(())
    }
}

struct Call {
    name: String,
    params: Vec<Val>,
    answer: oneshot::Sender<wasmtime::Result<Vec<Val>>>,
}

/// What the UI side is polled with: something wants it polled.
struct Woken {
    asked: AtomicBool,
    thread: Thread,
}

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.asked.store(true, Ordering::Release);
        self.thread.unpark();
    }
}

/// What the page was told: the writes the view's effects made, standing in
/// for the document's.
#[derive(Debug, Default)]
pub struct Page {
    /// How many units were written, and their bytes.
    pub writes: u64,
    pub written: u64,
    /// How many times what was shown was drawn, and the units last drawn.
    pub drawn: u32,
    pub units: u32,
}

/// The component instantiated on the thread that makes it, called through
/// `spike:worker/ui`, and polled by that thread only when woken (an
/// answer from the worker, a call).
pub struct Ui {
    driving: Pin<Box<dyn Future<Output = wasmtime::Result<()>>>>,
    calls: mpsc::UnboundedSender<Call>,
    woken: Arc<Woken>,
    /// How long instantiating it took.
    pub instantiated: Duration,
    /// Its linear memory, in bytes.
    pub memory: Arc<AtomicUsize>,
    pub page: Arc<Mutex<Page>>,
    /// How many times it was polled, how long all its polls took, and the
    /// longest.
    pub polled: u32,
    pub busy: Duration,
    pub longest: Duration,
}

const UI: &str = "spike:worker/ui";

impl Ui {
    /// With `worker`, its import of the worker's interface is joined to the
    /// worker; without, the import traps.
    pub fn new(compiled: &Compiled, worker: Option<&Arc<Worker>>) -> wasmtime::Result<Ui> {
        let began = Instant::now();
        let (mut store, memory) = store(compiled);
        let mut linker = Linker::new(&compiled.engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
        if let Some(worker) = worker {
            worker.forward(&mut linker, compiled)?;
        }
        let page = Arc::new(Mutex::new(Page::default()));
        let mut told = linker.instance("spike:worker/page")?;
        let writing = page.clone();
        told.func_wrap("write", move |_, (_, wording): (u32, String)| {
            let mut page = writing.lock().unwrap();
            page.writes += 1;
            page.written += wording.len() as u64;
            Ok(())
        })?;
        let drawing = page.clone();
        told.func_wrap("drawn", move |_, (units,): (u32,)| {
            let mut page = drawing.lock().unwrap();
            page.drawn += 1;
            page.units = units;
            Ok(())
        })?;
        linker.define_unknown_imports_as_traps(&compiled.component)?;
        let instance = futures::executor::block_on(linker.instantiate_async(&mut store, &compiled.component))?;
        let index = (instance.get_export_index(&mut store, None, UI)).ok_or_else(|| format_err!("no export {UI}"))?;
        let mut funcs = HashMap::new();
        for (item, kind) in items(compiled, UI, false)? {
            if kind != Item::Resource {
                let at = instance.get_export_index(&mut store, Some(&index), &item).expect("listed");
                let func = instance.get_func(&mut store, &at).expect("a function");
                let results = func.ty(&store).results().len();
                funcs.insert(item, (func, results));
            }
        }
        let instantiated = began.elapsed();
        let (calls, mut called) = mpsc::unbounded::<Call>();
        let driving = Box::pin(async move {
            store
                .run_concurrent(async |accessor| {
                    let mut running = FuturesUnordered::<Pin<Box<dyn Future<Output = ()> + Send + '_>>>::new();
                    loop {
                        futures::select! {
                            call = called.next() => match call {
                                Some(Call { name, params, answer }) => {
                                    let (func, results) = funcs[&name];
                                    running.push(Box::pin(async move {
                                        let mut given = vec![Val::Bool(false); results];
                                        let ran = func.call_concurrent(accessor, &params, &mut given).await;
                                        let _ = answer.send(ran.map(|()| given));
                                    }));
                                }
                                None => break,
                            },
                            () = running.select_next_some() => {}
                        }
                    }
                })
                .await
        });
        let ui = Ui {
            driving,
            calls,
            woken: Arc::new(Woken {
                asked: AtomicBool::new(true),
                thread: std::thread::current(),
            }),
            instantiated,
            memory,
            page,
            polled: 0,
            busy: Duration::ZERO,
            longest: Duration::ZERO,
        };
        // (Runs for as long as it does: never answered.)
        drop(ui.call("tasks", vec![]));
        Ok(ui)
    }

    /// Calls the export `name` of `spike:worker/ui`; answered as it is
    /// polled.
    pub fn call(&self, name: &str, params: Vec<Val>) -> oneshot::Receiver<wasmtime::Result<Vec<Val>>> {
        let (answer, answered) = oneshot::channel();
        let _ = self.calls.unbounded_send(Call {
            name: name.to_string(),
            params,
            answer,
        });
        answered
    }

    /// Polls it if something woke it; how long the poll took.
    pub fn poll(&mut self) -> wasmtime::Result<Option<Duration>> {
        if !self.woken.asked.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        let began = Instant::now();
        let waker = Waker::from(self.woken.clone());
        if let Poll::Ready(ended) = self.driving.as_mut().poll(&mut Context::from_waker(&waker)) {
            ended?;
            return Err(format_err!("the UI side ended"));
        }
        let took = began.elapsed();
        self.polled += 1;
        self.busy += took;
        self.longest = self.longest.max(took);
        Ok(Some(took))
    }

    /// Polls it as it is woken, a frame at most apart, until `done` says
    /// so; how many frames went by.
    pub fn frames_until(
        &mut self,
        frame: Duration,
        mut done: impl FnMut(&mut Ui) -> wasmtime::Result<bool>,
        mut each_frame: impl FnMut(&mut Ui) -> wasmtime::Result<()>,
    ) -> wasmtime::Result<u32> {
        let mut frames = 0;
        let mut next = Instant::now() + frame;
        loop {
            self.poll()?;
            if done(self)? {
                return Ok(frames);
            }
            let now = Instant::now();
            if now >= next {
                frames += 1;
                next = now + frame;
                each_frame(self)?;
            } else {
                std::thread::park_timeout(next - now);
            }
        }
    }

    /// Calls `name` and polls until it is answered.
    pub fn run(&mut self, name: &str, params: Vec<Val>) -> wasmtime::Result<Vec<Val>> {
        let mut answered = self.call(name, params);
        let mut answer = None;
        self.frames_until(
            Duration::from_millis(16),
            |_| {
                answer = answered.try_recv().map_err(|_| format_err!("dropped"))?;
                Ok(answer.is_some())
            },
            |_| Ok(()),
        )?;
        answer.expect("answered")
    }

    /// Calls `name`, and polls until what is shown has been drawn once more,
    /// calling `each_frame` as each frame goes by; how many went by.
    pub fn run_until_drawn(
        &mut self,
        name: &str,
        params: Vec<Val>,
        each_frame: impl FnMut(&mut Ui) -> wasmtime::Result<()>,
    ) -> wasmtime::Result<u32> {
        let before = self.page.lock().unwrap().drawn;
        drop(self.call(name, params));
        let page = self.page.clone();
        self.frames_until(Duration::from_millis(16), |_| Ok(page.lock().unwrap().drawn > before), each_frame)
    }
}
