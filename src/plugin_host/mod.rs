//! What runs a plugin built as a wasm component, for whatever shows one:
//! a preview (`preview.rs`) and an extension. The plugin has the view's
//! signals, effects and handlers; the document is this shell's. What the
//! plugin's `El` and `Page` do arrives here as calls (`horizon-ui`'s
//! `plugin.wit`) and is done in this document, on nodes the plugin made
//! and no others. An event that reaches one of those nodes is told to the
//! plugin.
//!
//! A plugin is driven by one future that goes on for as long as it does
//! ([`Loaded`]): the store's `run_concurrent`, around a loop that takes
//! this shell's calls into the plugin from a queue and makes them. The
//! plugin's own tasks (a file's changes waited on) go on whenever that
//! future is polled. A wake means one thing, that the future is to be
//! polled: the page is woken, and its effects poll it. A call's answer is
//! wanted where the call is made, so the call polls the future until it
//! has it.
//!
//! An interface another extension provides is imported as this host's
//! functions and resources, which carry each call to that extension's
//! instance (`crate::provided`). The calls into one plugin go on side by
//! side: a call into a provider that waits does not hold up the next.
//!
//! An interface a plugin's manifest names in `background` is answered by
//! a second instance of the plugin, with no views, driven on a thread of
//! its own (`background.rs`).
//!
//! A plugin that traps is let go of. It traps when it takes more memory
//! than [`MEMORY_LIMIT`], or one poll of its future goes on for longer
//! than [`CALL_LIMIT`].

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant};

use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{DomEvent, DomEventData};
use horizon_ui::{
    El, capture_pointer, dispatched, el, host, prevent_default, relayout, stop_propagation,
};
use horizon_ui::{Setter, signal};
use keyboard_types::Key;
use wasmtime::component::{
    Accessor, Component, HasSelf, Instance, Linker, Resource, ResourceDynamic, ResourceTable,
    ResourceType, StreamReader, Val,
};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, UpdateDeadline};

use crate::provided::{Carried, PROVIDED, ProvidedCall};
use crate::wake::Wake;
use horizon_theme::seed::{AccentValue, HueSlot, Seed};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "crates/horizon-ui/wit",
    world: "view",
    imports: {
        "horizon:ui/files.changes": store | trappable,
        "horizon:ui/theme.theme": store | trappable,
        "horizon:ui/theme.save": async | store | trappable,
        "horizon:ui/settings.settings": store | trappable,
        "horizon:ui/settings.set": async | store | trappable,
        "horizon:ui/settings.remove": async | store | trappable,
        "horizon:ui/workspace.workspace": store | trappable,
        "horizon:ui/document.size": store | trappable,
        "horizon:ui/document.scrolled": store | trappable,
        "horizon:ui/document.lines": store | trappable,
        "horizon:ui/document.selection": store | trappable,
        "horizon:ui/keys.focused": store | trappable,
        "horizon:ui/modal.[method]modal.shown": store | trappable,
        "horizon:ui/process.start": async | store | trappable,
        "horizon:ui/process.[method]process.read": store | trappable,
        "horizon:ui/process.[method]process.write": store | trappable,
        "horizon:ui/process.[method]process.superseded": async | store | trappable,
        default: trappable,
    },
    // Every call is made through the accessor, beside the plugin's tasks.
    exports: { default: async | store },
    // (What a plugin is told of the sessions is compared with what it was
    // told before.)
    additional_derives: [PartialEq],
    with: {
        "horizon:ui/files.file": File,
        "horizon:ui/files.working-directory": WorkingDirectory,
        "horizon:ui/modal.modal": ModalShown,
        "horizon:ui/jobs.job": JobHeld,
        "horizon:ui/process.process": crate::agent_program::AgentProcess,
    },
});

use self::exports::horizon::ui::events as dispatched;
use self::exports::horizon::ui::events::EventData;
use self::horizon::ui::document::{Bounds, Host, Selected};
use self::horizon::ui::keys::Focus;
use wasmtime::component::{Lift, Lower};

/// The host's `finder` import, typed: its listing holds a stream, which no
/// record of the `view` world's may (those derive `PartialEq`), so the
/// interface is a world of its own (`horizon:ui/finder-imports`).
mod finder_imports {
    wasmtime::component::bindgen!({
        path: "crates/horizon-ui/wit",
        world: "finder-imports",
        imports: {
            "horizon:ui/finder.list-files": async | store | trappable,
            "horizon:ui/finder.read-file": async | store | trappable,
        },
    });
}

/// What an extension's run has failed of, if it has: written where it
/// fails, read by whoever shows the extension and whoever lets it go.
#[derive(Clone, Copy)]
pub struct Failure {
    pub said: horizon_ui::Accessor<Option<String>>,
    pub set: Setter<Option<String>>,
}

impl Failure {
    pub fn new() -> Self {
        let (said, set) = signal(None);
        Self { said, set }
    }
}

impl Default for Failure {
    fn default() -> Self {
        Self::new()
    }
}

/// A file the person chose, or the command line named, as a plugin holds
/// it.
pub struct File(pub PathBuf);

/// Where a pane was asked for, as a plugin holds it.
pub struct WorkingDirectory(pub PathBuf);

mod asks;
mod background;
mod document;
mod driving;
mod finder;
mod hosts;
mod link;
mod outbound;
mod process_streams;
#[cfg(test)]
mod tests;

pub use self::asks::*;
use self::background::*;
use self::document::*;
pub use self::driving::*;
use self::hosts::*;
use self::link::*;

/// How far a plugin may go before it is ended: how much memory it may
/// take, and how long one poll of its future may go on.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub memory: usize,
    pub call: Duration,
}

impl Default for Limits {
    /// [`MEMORY_LIMIT`] and [`CALL_LIMIT`].
    fn default() -> Self {
        Self {
            memory: MEMORY_LIMIT,
            call: CALL_LIMIT,
        }
    }
}

/// What of the host's beyond the document a plugin may use, as its
/// manifest's `uses` names it: an interface, all of it (`sessions`), or one
/// function or resource of one (`session-control.terminate`,
/// `workspace.set-cursor`). The rest of the host's -- the document, its
/// events, the pane, the desktop, the files it is lent -- every plugin
/// uses. It names, too, an interface another extension provides, whole
/// (`horizon-ext:agent/sessions`): the host links no other, but those of
/// its own its manifest's `background` names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    names: Vec<String>,
    /// The interfaces of its own its second instance answers
    /// (`background`), by their whole names.
    background: Vec<String>,
}

/// The interfaces held to `uses`, and what is in each.
const USED: &[(&str, &[&str])] = &[
    ("theme", &["theme", "path", "apply", "save"]),
    (
        "session-control",
        &[
            "show",
            "terminate",
            "terminate-with-derived",
            "open-terminal",
            "begin",
            "open",
        ],
    ),
    ("modal", &["modal"]),
    ("workspace", &["workspace", "set-cursor"]),
    ("keys", &["focused"]),
    ("agent-program", &["own-agent", "mcp-servers", "platform"]),
    ("settings", &["settings", "set", "remove"]),
    ("process", &["start", "process"]),
    ("finder", &["list-files", "read-file"]),
];

impl Uses {
    /// The interface a manifest's `name` is of, and the one thing of it
    /// where the name is one (`workspace`, `workspace.set-cursor`).
    fn split(name: &str) -> (&str, Option<&str>) {
        match name.split_once('.') {
            Some((interface, item)) => (interface, Some(item)),
            None => (name, None),
        }
    }

    /// The names a manifest says, each one of the host's.
    pub fn new(names: Vec<String>) -> Result<Self, String> {
        for name in &names {
            if name.starts_with(PROVIDED) {
                continue;
            }
            let (interface, item) = Self::split(name);
            let known = (USED.iter())
                .find(|(of, _)| *of == interface)
                .is_some_and(|(_, items)| item.is_none_or(|item| items.contains(&item)));
            if !known {
                return Err(format!("`uses` names {name:?}, which the host has not"));
            }
        }
        Ok(Self {
            names,
            background: Vec::new(),
        })
    }

    /// The same, with the interfaces of its own its second instance
    /// answers.
    pub fn with_background(mut self, background: Vec<String>) -> Self {
        self.background = background;
        self
    }

    /// Whether the interface another extension provides, `interface`, is
    /// used, or its second instance answers it.
    pub fn provided(&self, interface: &str) -> bool {
        self.names.iter().any(|name| name == interface) || self.background(interface)
    }

    /// Whether its second instance answers `interface`.
    pub fn background(&self, interface: &str) -> bool {
        self.background.iter().any(|name| name == interface)
    }

    /// The interfaces its second instance answers.
    pub fn backgrounds(&self) -> &[String] {
        &self.background
    }

    /// Whether `item` of `interface` is used: the interface is named, or
    /// it is.
    fn allows(&self, interface: &str, item: &str) -> bool {
        (self.names.iter()).any(|name| {
            let (of, named) = Self::split(name);
            of == interface && named.is_none_or(|named| named == item)
        })
    }
}

/// The most memory a plugin may take.
pub const MEMORY_LIMIT: usize = 512 << 20;
/// The longest one poll of a plugin's future may take: a call into it, or
/// what its tasks do when they are woken.
pub const CALL_LIMIT: Duration = Duration::from_secs(5);

/// What a plugin's store keeps.
pub struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    /// What the plugin leaves for this shell to do.
    left: Arc<Mutex<Left>>,
    /// The nodes the plugin made: the only ones it may name.
    owned: Owned,
    /// The theme's seed and the file one is saved to, if whoever shows it
    /// gives it the theme.
    theme: Option<(Arc<ThemeFeed>, Option<PathBuf>)>,
    /// Its own settings, if whoever shows it gives it them.
    settings: Option<Arc<SettingsFeed>>,
    /// Whether whoever shows it does to the workspace's sessions what
    /// the plugin asks.
    sessions: bool,
    /// Whether whoever shows it lets it put a view over the workspace.
    modal: bool,
    /// The workspace, if whoever shows it gives it.
    workspace: Option<Arc<WorkspaceFeed>>,
    /// The views it moved the cursor from, which take it back as they go.
    cursored: HashSet<NodeId>,
    /// The number the next job it begins is told by.
    jobs: u64,
    /// What of the above its manifest says it uses.
    uses: Uses,
    /// The resources of other extensions' it holds, by their interfaces
    /// and the numbers they are held under: those it has not let go of are
    /// as it goes.
    held: Arc<Mutex<HashSet<(String, u32)>>>,
    /// What it follows of its nodes as laid out (`document.size`,
    /// `document.scrolled`).
    laid_out: LaidOut,
    /// The agent's program, if whoever shows it gives it.
    agent_program: Option<Arc<crate::agent_program::AgentProgram>>,
    /// The directories it is lent to write in.
    writable: Vec<std::path::PathBuf>,
    /// What the plugin may reach outside the page; none where whoever
    /// shows it has nobody to ask.
    permits: Option<Reaching>,
    /// Wakes the thread that does what is left, where this is the
    /// extension's second instance (`background`): one with no views,
    /// on a thread of its own.
    background: Option<Waker>,
    /// What its second instance said as it ended, if it trapped: none
    /// while it runs, and closed once it has gone.
    background_ended: Ended,
    /// Its requests to the network (`wasi:http`).
    http: wasmtime_wasi_http::WasiHttpCtx,
    /// What permits and sends each of them.
    outbound: outbound::Outbound,
}

/// What an extension's second instance said as it ended, as its first
/// hears it.
type Ended = tokio::sync::watch::Receiver<Option<String>>;

/// What a plugin may reach outside the page (`crate::permits`): what its
/// manifest says, and what its person has permitted.
#[derive(Clone)]
struct Reaching {
    extension: String,
    declared: crate::permits::Declared,
    permits: Arc<crate::permits::Permits>,
    /// What sends a request.
    sender: crate::outbound::Sender,
}

/// What a plugin leaves for this shell to do once the poll it was left in
/// is over: the store is the future's, and this is what the two share.
#[derive(Default)]
struct Left {
    /// What the plugin asked of the host beyond the document.
    asked: Vec<Asked>,
    /// Where the plugin asked to hear an event.
    listens: Vec<(NodeId, &'static str, bool)>,
    /// Effects of the plugin's wait to be run.
    effects_wait: bool,
    /// Whether the plugin has work for after a layout, if it said.
    layout_work: Option<bool>,
    /// Whether what an instance made for a call ran is done.
    done: bool,
}

/// Leaves `asked` in `left` for this shell to do once the poll it was made
/// in is over; `background` wakes the thread that does it, where the
/// plugin is an extension's second instance.
fn leave(left: &Mutex<Left>, background: Option<&Waker>, asked: Asked) {
    (left.lock().unwrap().asked).push(asked);
    // (No poll on the thread that does it is under way to end.)
    if let Some(wake) = background {
        wake.wake_by_ref();
    }
}

const BUSY: &str = "the document cannot be changed from work after a layout or an event";

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl wasmtime_wasi_http::WasiHttpView for State {
    fn http(&mut self) -> wasmtime_wasi_http::WasiHttpCtxView<'_> {
        wasmtime_wasi_http::WasiHttpCtxView {
            ctx: &mut self.http,
            table: &mut self.table,
            hooks: &mut self.outbound,
        }
    }
}

/// The nodes a plugin made, which what it follows after each layout
/// reads too.
#[derive(Clone, Default)]
struct Owned(Arc<Mutex<HashSet<NodeId>>>);

impl Owned {
    fn contains(&self, node: &NodeId) -> bool {
        self.0.lock().unwrap().contains(node)
    }

    fn insert(&self, node: NodeId) {
        self.0.lock().unwrap().insert(node);
    }

    fn remove(&self, node: &NodeId) {
        self.0.lock().unwrap().remove(node);
    }
}

impl State {
    /// Leaves `asked` for this shell to do once the poll it was made in is
    /// over.
    fn ask(&self, asked: Asked) {
        leave(&self.left, self.background.as_ref(), asked);
    }

    /// Nothing, but for an instance with no views: the page is not its
    /// to read or change.
    fn viewed(&self) -> wasmtime::Result<()> {
        match self.background {
            None => Ok(()),
            Some(_) => Err(wasmtime::Error::msg(
                "an instance in the background has no page",
            )),
        }
    }

    /// A node the plugin names, if it is one of its own.
    fn own(&self, node: u64) -> wasmtime::Result<NodeId> {
        let node = NodeId::from_u64(node);
        if self.owned.contains(&node) {
            Ok(node)
        } else {
            Err(wasmtime::Error::msg("not a node of this plugin"))
        }
    }

    /// The same, for a change that the document has to be free for.
    fn change(&self, node: u64) -> wasmtime::Result<NodeId> {
        self.viewed()?;
        if !host::free() {
            return Err(wasmtime::Error::msg(BUSY));
        }
        self.own(node)
    }

    /// `item` of `interface`, if the plugin's manifest says it uses it.
    fn may(&self, interface: &str, item: &str) -> wasmtime::Result<()> {
        match self.uses.allows(interface, item) {
            true => Ok(()),
            false => Err(wasmtime::Error::msg(format!(
                "{interface}.{item} is not in this plugin's uses"
            ))),
        }
    }

    fn made(&mut self, make: impl FnOnce() -> NodeId) -> wasmtime::Result<u64> {
        self.viewed()?;
        if !host::free() {
            return Err(wasmtime::Error::msg(BUSY));
        }
        let node = make();
        self.owned.insert(node);
        Ok(node.as_u64())
    }
}

/// A call into a plugin, made through the accessor.
pub type Calling<'a, R> = Pin<Box<dyn Future<Output = wasmtime::Result<R>> + 'a>>;

/// A plugin as a call is made into it.
pub struct Plugin {
    pub instance: Instance,
    events: View,
}

impl Plugin {
    /// The plugin's exports every plugin has.
    fn events(&self) -> &exports::horizon::ui::events::Guest {
        self.events.horizon_ui_events()
    }
}

type Job = Box<dyn for<'a> FnOnce(&'a Plugin, &'a Accessor<State>) -> Calling<'a, ()>>;

/// The calls asked for and not yet taken, and who waits for the next.
#[derive(Default)]
struct Jobs {
    asked: VecDeque<Job>,
    waiting: Option<Waker>,
}

/// Comes back with the next call asked for.
struct Next(Rc<RefCell<Jobs>>);

impl Future for Next {
    type Output = Job;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Job> {
        let mut jobs = self.0.borrow_mut();
        match jobs.asked.pop_front() {
            Some(job) => Poll::Ready(job),
            None => {
                jobs.waiting = Some(context.waker().clone());
                Poll::Pending
            }
        }
    }
}

type Driving = Pin<Box<dyn Future<Output = wasmtime::Result<()>>>>;

/// A plugin in use.
pub struct Loaded {
    /// The plugin's whole life, its store with it: gone once it has ended.
    driving: RefCell<Option<Driving>>,
    jobs: Rc<RefCell<Jobs>>,
    left: Arc<Mutex<Left>>,
    asks: Asks,
    watchdog: Watchdog,
    woken: Arc<Woken>,
    /// When the poll under way began, for the store's epoch callback.
    began: Arc<Mutex<Option<Instant>>>,
    /// What the plugin said when it trapped; nothing is asked of it after.
    failed: Failure,
    /// Whether the future is being polled: it is not polled, and the
    /// plugin not called, from inside that.
    polling: Cell<bool>,
    /// Effects of the plugin's wait to be run, at the page's next.
    effects_wait: Cell<bool>,
    /// Whether the plugin has work for after a layout.
    layout_work: Cell<bool>,
    /// The views it has put over the workspace: one still there is taken
    /// away when the plugin goes, and each goes with it.
    over: RefCell<Vec<NodeId>>,
    /// The views it moved the cursor from: each takes it back when the
    /// plugin goes.
    cursored: RefCell<HashSet<NodeId>>,
    /// Whether, made for a call, what it ran is done.
    done: Cell<bool>,
    /// The resources of other extensions' it holds (`State::held`).
    held: Arc<Mutex<HashSet<(String, u32)>>>,
    /// What it follows of its nodes as laid out (`State::laid_out`).
    laid_out: LaidOut,
    /// Its second instance, which answers the interfaces its manifest's
    /// `background` names.
    background: Background,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        // What it held of other extensions' is let go of with it. (What
        // its own second instance handed out goes with that instance.)
        if let Some(provided) = &self.asks.provided {
            for (interface, id) in std::mem::take(&mut *self.held.lock().unwrap()) {
                if !self.background.answers(&interface) {
                    (provided.release)(interface, id);
                }
            }
        }
        if !host::there() {
            return;
        }
        for node in self.over.take() {
            if let Some(modal) = &self.asks.modal {
                (modal.close)(node);
            }
            host::remove(node);
        }
        if let Some(workspace) = &self.asks.workspace {
            for node in self.cursored.take() {
                (workspace.set_cursor)(node, None);
            }
        }
    }
}
