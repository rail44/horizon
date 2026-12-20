//! What drives a plugin: its compiled component made an instance, the
//! future that runs it polled, and the calls into it.

use super::*;

/// Ends wasm that goes on for longer than [`CALL_LIMIT`]: the engine's
/// epoch is moved on while a poll of a plugin's future outlasts it, and
/// the store, whose deadline is the next epoch, traps. The thread sleeps
/// between polls.
pub(super) struct Watchdog {
    /// Told `true` as a poll begins and `false` as it ends.
    polls: mpsc::Sender<bool>,
}

impl Watchdog {
    pub(super) fn over(engine: Engine, limit: Duration) -> Self {
        let (polls, told) = mpsc::channel::<bool>();
        std::thread::spawn(move || {
            // Until the plugin is let go of, and the sender with it.
            while let Ok(began) = told.recv() {
                if !began {
                    continue;
                }
                match told.recv_timeout(limit) {
                    Ok(_) => {}
                    Err(RecvTimeoutError::Timeout) => engine.increment_epoch(),
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self { polls }
    }
}

/// What a plugin's future is polled with: something wants it polled.
pub(super) struct Woken {
    asked: AtomicBool,
    /// Whether its future is being polled, or it is in a call that will
    /// poll it again before it is left. (Another plugin's poll is not
    /// this one's: a call into a provider wakes the plugin that waits.)
    polled: AtomicBool,
    pub(super) page: Wake,
    /// The UI thread, which may be waiting for a call's answer.
    thread: Thread,
}

impl std::task::Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.asked.store(true, Ordering::Release);
        // The thread that is polling polls again before it leaves, so the
        // page has nothing to be woken for; from anywhere else, the page's
        // effects are what polls.
        if self.polled.load(Ordering::Acquire) {
            return;
        }
        self.thread.unpark();
        self.page.wake();
    }
}

/// The events a person's own doing is handed to a plugin in: a press,
/// a release, a key.
const PERSONS: [&str; 10] = [
    "click",
    "auxclick",
    "dblclick",
    "pointerdown",
    "pointerup",
    "mousedown",
    "mouseup",
    "keydown",
    "keyup",
    "keypress",
];

thread_local! {
    /// Whether the call into a plugin under way hands it what its person
    /// did.
    static BY_PERSON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `call`, with what it asks taken as its person's where `by_person`.
fn as_person<R>(by_person: bool, call: impl FnOnce() -> R) -> R {
    let before = BY_PERSON.replace(by_person);
    let made = call();
    BY_PERSON.set(before);
    made
}

/// Whether what a plugin asks now is asked as its person did.
pub(super) fn by_person() -> bool {
    BY_PERSON.get()
}

impl Loaded {
    /// Whether the plugin has trapped, or ended, or is an instance made
    /// for a call that said it is done.
    pub fn gone(&self) -> bool {
        // (The signal goes with the pane; a handler may outlast it a moment.)
        self.failed.said.try_get_untracked().flatten().is_some()
            || self.driving.borrow().is_none()
            || self.done.get()
    }

    /// Polls the future once, under the limit.
    pub(super) fn poll(&self) {
        let mut driving = self.driving.borrow_mut();
        let Some(future) = driving.as_mut() else {
            return;
        };
        *self.began.lock().unwrap() = Some(Instant::now());
        let _ = self.watchdog.polls.send(true);
        let waker = Waker::from(self.woken.clone());
        let now = (self.asks.provided.as_ref()).map(|provided| provided.now.clone());
        let before = crate::provided::POLLED.replace(now);
        // (In a tokio runtime: what WASI 0.3 does with a file it does there.)
        let polled = wasmtime_wasi::runtime::with_ambient_tokio_runtime(|| {
            future.as_mut().poll(&mut Context::from_waker(&waker))
        });
        crate::provided::POLLED.set(before);
        let _ = self.watchdog.polls.send(false);
        *self.began.lock().unwrap() = None;
        if let Poll::Ready(ended) = polled {
            *driving = None;
            let said = match ended {
                Ok(()) => "the plugin ended".to_string(),
                Err(error) => format!("{error:#}"),
            };
            self.failed.set.try_set(Some(said));
        }
    }

    /// Polls the future for as long as something asks for it.
    fn settle(&self) {
        while self.driving.borrow().is_some() && self.woken.asked.swap(false, Ordering::AcqRel) {
            self.poll();
        }
    }
}

impl Loaded {
    /// Marks this thread as polling for as long as `work` runs, and does
    /// what the plugin left afterwards; `None` from inside a poll.
    pub(super) fn polled<R>(self: &Rc<Self>, work: impl FnOnce() -> R) -> Option<R> {
        if self.polling.replace(true) {
            return None;
        }
        let before = self.woken.polled.swap(true, Ordering::AcqRel);
        let answer = work();
        self.woken.polled.store(before, Ordering::Release);
        self.polling.set(false);
        self.take_left();
        Some(answer)
    }

    /// Calls into the plugin and waits here for the answer; `None` if the
    /// plugin has trapped, traps, or is being polled.
    pub fn call<R: 'static>(
        self: &Rc<Self>,
        call: impl for<'a> FnOnce(&'a Plugin, &'a Accessor<State>) -> Calling<'a, R> + 'static,
    ) -> Option<R> {
        if self.gone() {
            return None;
        }
        let answer = Rc::new(RefCell::new(None::<R>));
        let told = answer.clone();
        let job: Job = Box::new(move |plugin, accessor| {
            Box::pin(async move {
                *told.borrow_mut() = Some(call(plugin, accessor).await?);
                Ok(())
            })
        });
        self.polled(|| {
            let waiting = {
                let mut jobs = self.jobs.borrow_mut();
                jobs.asked.push_back(job);
                jobs.waiting.take()
            };
            if let Some(waiting) = waiting {
                waiting.wake();
            }
            self.woken.asked.store(true, Ordering::Release);
            let answered = loop {
                if self.driving.borrow().is_none() {
                    break None;
                }
                if self.woken.asked.swap(false, Ordering::AcqRel) {
                    self.poll();
                } else {
                    // The answer waits on something outside this thread
                    // (a file read), which unparks it.
                    self.woken.polled.store(false, Ordering::Release);
                    std::thread::park_timeout(Duration::from_millis(50));
                    self.woken.polled.store(true, Ordering::Release);
                }
                if let Some(answer) = answer.borrow_mut().take() {
                    break Some(answer);
                }
            };
            self.settle();
            answered
        })
        .flatten()
    }

    /// Has the plugin make `call` beside its other work, and comes back at
    /// once: what the call does is done as the future is polled, when the
    /// page's effects drive it.
    pub fn queue(
        &self,
        call: impl for<'a> FnOnce(&'a Plugin, &'a Accessor<State>) -> Calling<'a, ()> + 'static,
    ) {
        if self.gone() {
            return;
        }
        let waiting = {
            let mut jobs = self.jobs.borrow_mut();
            jobs.asked.push_back(Box::new(call));
            jobs.waiting.take()
        };
        if let Some(waiting) = waiting {
            waiting.wake();
        }
        // (What the loop waited with is the store's own: the page is woken
        // to poll the future, as `call` polls it itself.)
        Waker::from(self.woken.clone()).wake();
    }

    /// Polls the future if something asked for it: the plugin's tasks go
    /// on.
    fn drive(self: &Rc<Self>) {
        if self.woken.asked.load(Ordering::Acquire) && !self.gone() {
            self.polled(|| self.settle());
        }
    }

    pub(super) fn handle(
        self: &Rc<Self>,
        node: NodeId,
        event: &str,
        capture: bool,
        happened: &DomEvent,
    ) {
        let Some(data) = payload(happened) else {
            return;
        };
        as_person(PERSONS.contains(&event), || {
            self.dispatch(node, happened.target, event, capture, data)
        });
    }

    /// Hands the plugin an image pasted at `node`, the field the paste was
    /// made in: the host's own event, which is no DOM event's.
    pub fn paste_image(self: &Rc<Self>, node: NodeId, image: &horizon_ui::PastedImage) {
        self.dispatch(
            node,
            node,
            horizon_ui::image_paste::EVENT,
            false,
            EventData::PasteImage(dispatched::PastedImage {
                mime_type: image.mime_type.clone(),
                bytes: image.bytes.clone(),
            }),
        );
    }

    /// Tells the plugin the event `event` at `node`, with `target` as its
    /// target, and does what it asks of this shell.
    fn dispatch(
        self: &Rc<Self>,
        node: NodeId,
        target: NodeId,
        event: &str,
        capture: bool,
        data: EventData,
    ) {
        let target = target.as_u64();
        let event = event.to_string();
        // What only the document's own events have: a default to prevent,
        // and elements around the one it reached to stop it at.
        let dispatched_event = !matches!(&data, EventData::PasteImage(_));
        let handled = self.call(move |plugin, accessor| {
            Box::pin(async move {
                (plugin.events())
                    .call_handle(accessor, node.as_u64(), target, event, capture, data)
                    .await
            })
        });
        let Some(handled) = handled else {
            return;
        };
        if dispatched_event && handled.prevent_default {
            prevent_default();
        }
        if dispatched_event && handled.stop_propagation {
            stop_propagation();
        }
        if handled.asks_page {
            let loaded = self.clone();
            dispatched(move |page| {
                host::lend(page, || loaded.after_dispatch());
            });
        }
    }
}

impl Loaded {
    /// Lets go of the plugin's view whose root is `root`.
    pub fn unmount(self: &Rc<Self>, root: u64) {
        let _ = self.call(move |plugin, accessor| {
            Box::pin(async move { plugin.events().call_unmount(accessor, root).await })
        });
    }

    /// Carries out the command `name` the plugin's element `node` declares:
    /// whether it declares one of that name.
    pub fn command(self: &Rc<Self>, node: NodeId, name: &str) -> bool {
        let name = name.to_string();
        // (A view's command is run by its person's keys or the palette.)
        let ran = as_person(true, || {
            self.call(move |plugin, accessor| {
                Box::pin(async move {
                    (plugin.events())
                        .call_command(accessor, node.as_u64(), name)
                        .await
                })
            })
        });
        ran.unwrap_or(false)
    }

    /// What follows an event: the work that asked the page.
    pub fn after_dispatch(self: &Rc<Self>) -> Option<()> {
        self.call(|plugin, accessor| Box::pin(plugin.events().call_after_dispatch(accessor)))
    }

    /// The work that follows a layout.
    pub fn after_layout(self: &Rc<Self>) -> Option<()> {
        self.call(|plugin, accessor| Box::pin(plugin.events().call_after_layout(accessor)))
    }

    /// Runs the plugin's effects.
    pub fn run_effects(self: &Rc<Self>) -> Option<()> {
        self.call(|plugin, accessor| Box::pin(plugin.events().call_run_effects(accessor)))
    }

    /// Has the plugin follow this page: its work after each layout, and
    /// its tasks and its effects when the page's effects run.
    pub fn follow(self: &Rc<Self>) {
        let (laid_out, effects) = (self.clone(), self.clone());
        horizon_ui::each_layout(move |page| {
            // (What it is given of a size that changed is laid out again
            // before the frame is painted: given as the page's effects run.)
            if laid_out.laid_out.tell(page) {
                relayout();
            }
            if laid_out.layout_work.get() {
                host::lend(page, || laid_out.after_layout());
            }
        });
        // (Its effects are run when it said some wait, and while running
        // them leaves more waiting.)
        horizon_ui::each_effects(move || {
            effects.drive();
            while effects.effects_wait.replace(false) && !effects.gone() {
                effects.run_effects();
            }
        });
    }
}

/// A plugin's file compiled: what takes a while, and can be done off the
/// UI thread.
#[derive(Clone)]
pub struct Compiled {
    pub engine: Engine,
    pub component: Component,
}

/// Compiles the plugin at `path`.
pub fn compile(path: &Path) -> Result<Compiled, String> {
    let said = |error: wasmtime::Error| format!("{error:#}");
    let mut config = Config::new();
    config.wasm_component_model(true);
    config.wasm_component_model_async(true);
    // The wasi-libc the extensions link (wasi-sdk's, `scripts/extensions.sh`)
    // keeps the task it runs in a context slot of its own, which a
    // component may use only with the threading of the component model.
    config.wasm_component_model_threading(true);
    config.epoch_interruption(true);
    config.cache(compiled_cache());
    let engine = Engine::new(&config).map_err(said)?;
    let component = Component::from_file(&engine, path).map_err(said)?;
    Ok(Compiled { engine, component })
}

/// Where a plugin's file compiled is kept, so that the same file is not
/// compiled again by the next process that reads it:
/// `$XDG_CACHE_HOME/horizon/wasm`, else `~/.cache/horizon/wasm`. One per
/// process, as each starts a thread of its own; none if there is no
/// such directory to make.
fn compiled_cache() -> Option<wasmtime::Cache> {
    static CACHE: std::sync::OnceLock<Option<wasmtime::Cache>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
            let home = match named("XDG_CACHE_HOME") {
                Some(value) => PathBuf::from(value),
                None => PathBuf::from(named("HOME")?).join(".cache"),
            };
            let mut config = wasmtime::CacheConfig::new();
            config.with_directory(home.join("horizon").join("wasm"));
            wasmtime::Cache::new(config).ok()
        })
        .clone()
}

/// Holds what `compiled` imports to what the host offers: an import the
/// host does not have, or has with another type, is said. A component
/// that asks for less than is offered is taken.
pub fn offered(compiled: &Compiled, background: &[String]) -> Result<(), String> {
    let said = |error: wasmtime::Error| format!("{error:#}");
    // (An interface another extension provides is linked whatever it is:
    // its provider's is held to it as each call is made.)
    let linker =
        linker(&compiled.engine, &compiled.component, background, |_| true).map_err(said)?;
    (linker.instantiate_pre(&compiled.component))
        .map(drop)
        .map_err(said)
}

/// What of the machine's files a plugin is lent: its WASI context, with
/// the directories it reads and writes in, and those it writes in.
pub struct Lent {
    pub wasi: WasiCtx,
    pub writable: Vec<std::path::PathBuf>,
    /// The same context again, for its second instance, if its manifest
    /// names a `background`.
    pub background: Option<WasiCtx>,
}

/// What a plugin may reach outside the page, as `asks` gives it.
fn reaching(asks: &Asks) -> Option<Reaching> {
    (asks.permits.as_ref()).map(|permits| Reaching {
        extension: permits.extension.clone(),
        declared: permits.declared.clone(),
        permits: permits.permits.clone(),
        fetcher: permits.fetcher.clone(),
    })
}

/// Runs the plugin's own tasks, then each job `next` hands out, beside
/// the others, until `next` says there is no more: `None` from `next` is
/// the end.
pub(super) async fn drive(
    plugin: &Plugin,
    accessor: &Accessor<State>,
    mut next: impl FnMut(&mut Context<'_>) -> Poll<Option<Job>>,
) -> wasmtime::Result<()> {
    plugin.events().call_tasks(accessor).await?;
    let mut under_way = futures::stream::FuturesUnordered::new();
    std::future::poll_fn(|context| {
        loop {
            match next(context) {
                Poll::Ready(Some(job)) => {
                    under_way.push(job(plugin, accessor));
                    continue;
                }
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
}

/// The plugin `compiled` in a store of its own, given `lent` and `asks`,
/// its tasks started; `wake` wakes the page when its future is to be
/// polled, and `failed` is told what it said if it traps.
pub fn instantiate(
    compiled: &Compiled,
    lent: Lent,
    uses: Uses,
    asks: Asks,
    limits: Limits,
    wake: Wake,
    failed: Failure,
) -> wasmtime::Result<Rc<Loaded>> {
    let linker = linker(
        &compiled.engine,
        &compiled.component,
        uses.backgrounds(),
        |interface| uses.provided(interface),
    )?;
    let left = Arc::new(Mutex::new(Left::default()));
    let held = Arc::new(Mutex::new(HashSet::new()));
    let laid_out = LaidOut::default();
    let (says, ended) = tokio::sync::watch::channel(None);
    let mut store = Store::new(
        &compiled.engine,
        State {
            theme: (asks.theme.as_ref()).map(|theme| (theme.feed.clone(), theme.path.clone())),
            settings: (asks.settings.as_ref()).map(|settings| settings.feed.clone()),
            sessions: asks.sessions.is_some(),
            modal: asks.modal.is_some(),
            workspace: (asks.workspace.as_ref()).map(|workspace| workspace.feed.clone()),
            agent_program: asks.agent_program.clone(),
            starter: asks.starter.clone(),
            writable: lent.writable.clone(),
            permits: reaching(&asks),
            background_ended: ended,
            ..State::new(
                lent.wasi,
                super::requests::Requests::new(reaching(&asks), left.clone(), None),
                left.clone(),
                StoreLimitsBuilder::new().memory_size(limits.memory).build(),
                uses.clone(),
                held.clone(),
                laid_out.clone(),
            )
        },
    );
    store.limiter(|state| &mut state.limits);
    // Another store's poll may move the shared engine's epoch on: this
    // store's wasm is ended only once its own poll has gone on too long.
    let began = Arc::new(Mutex::new(None::<Instant>));
    let polled = began.clone();
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |_| match *polled.lock().unwrap() {
        Some(began) if began.elapsed() >= limits.call => {
            Err(wasmtime::Error::msg("the plugin took too long"))
        }
        _ => Ok(UpdateDeadline::Continue(1)),
    });
    let jobs = Rc::new(RefCell::new(Jobs::default()));
    let taken = jobs.clone();
    let component = compiled.component.clone();
    // The store is the future's own: it is borrowed for as long as the
    // plugin lives, by the one thing that drives it.
    let driving: Driving = Box::pin(async move {
        let mut store = store;
        let instance = linker.instantiate_async(&mut store, &component).await?;
        let events = View::new(&mut store, &instance)?;
        let plugin = Plugin { instance, events };
        store
            .run_concurrent(async |accessor| -> wasmtime::Result<()> {
                // What runs the plugin's own tasks: it comes back, they
                // go on. The calls go on side by side, each taken as it is
                // asked.
                drive(&plugin, accessor, |context| {
                    match Pin::new(&mut Next(taken.clone())).poll(context) {
                        Poll::Ready(job) => Poll::Ready(Some(job)),
                        Poll::Pending => Poll::Pending,
                    }
                })
                .await
            })
            .await?
    });
    let woken = Arc::new(Woken {
        asked: AtomicBool::new(false),
        polled: AtomicBool::new(false),
        page: wake,
        thread: std::thread::current(),
    });
    let background = Background::of(
        uses.backgrounds().to_vec(),
        lent.background.map(|wasi| Making {
            compiled: compiled.clone(),
            wasi,
            writable: lent.writable,
            uses,
            memory: limits.memory,
            agent_program: asks.agent_program.clone(),
            starter: asks.starter.clone(),
            permits: reaching(&asks),
            left: left.clone(),
            held: held.clone(),
            woken: woken.clone(),
            says,
        }),
    );
    let loaded = Rc::new(Loaded {
        driving: RefCell::new(Some(driving)),
        jobs,
        left,
        asks,
        watchdog: Watchdog::over(compiled.engine.clone(), limits.call),
        woken,
        background,
        began,
        failed,
        polling: Cell::new(false),
        effects_wait: Cell::new(false),
        layout_work: Cell::new(false),
        over: RefCell::default(),
        cursored: RefCell::default(),
        drawn: RefCell::default(),
        done: Cell::new(false),
        held,
        laid_out,
    });
    // The plugin is made by the future's first polls: a call that asks
    // nothing of it is answered once it is there.
    match loaded.call(|_, _| Box::pin(async { Ok(()) })) {
        Some(()) => Ok(loaded),
        None => {
            let said = failed.said.try_get_untracked().flatten();
            Err(wasmtime::Error::msg(said.unwrap_or_else(|| {
                "the plugin could not be made".to_string()
            })))
        }
    }
}
