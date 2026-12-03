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
        "horizon:ui/workspace.workspace": store | trappable,
        "horizon:ui/document.size": store | trappable,
        "horizon:ui/document.scrolled": store | trappable,
        "horizon:ui/document.lines": store | trappable,
        "horizon:ui/document.selection": store | trappable,
        "horizon:ui/keys.focused": store | trappable,
        "horizon:ui/modal.[method]modal.shown": store | trappable,
        "horizon:ui/agent-program.[method]process.receive": async | store | trappable,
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
        "horizon:ui/agent-program.process": crate::agent_program::AgentProcess,
    },
});

use self::exports::horizon::ui::events as dispatched;
use self::exports::horizon::ui::events::EventData;
use self::horizon::ui::document::{Bounds, Host};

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

/// What the host does with the calls a plugin makes into interfaces other
/// extensions provide.
#[derive(Clone)]
pub struct ProvidedAsks {
    /// Carries a call to the instance of the extension that provides it.
    pub call: Rc<dyn Fn(ProvidedCall)>,
    /// The resource of an interface's provider held under a number is let
    /// go of.
    pub release: Rc<dyn Fn(String, u32)>,
    /// The same, answered while the plugin waits.
    pub now: crate::provided::ProvidedNow,
}

/// What the host does as a plugin's jobs begin and end, each by a number
/// of its own: whoever runs the plugin keeps it while any runs.
#[derive(Clone)]
pub struct JobAsks {
    pub began: Rc<dyn Fn(u64)>,
    pub ended: Rc<dyn Fn(u64)>,
}

pub use self::horizon::ui::sessions::{
    Activity as SessionActivity, Attention as SessionAttention, Project as SessionProject, Session,
};

/// What a plugin asks the host to do to a session, named as the host
/// named it to the plugin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionAsk {
    Show(String),
    Terminate(String),
    TerminateWithDerived(String),
    OpenTerminal(String),
}

/// What the host does to the workspace's sessions for a plugin.
#[derive(Clone)]
pub struct SessionAsks {
    /// Does to a session what a plugin asked.
    pub act: Rc<dyn Fn(SessionAsk)>,
}

/// A view a plugin has over the workspace, for as long as the plugin
/// holds this.
/// A job of a plugin's, held while it runs.
pub struct JobHeld {
    id: u64,
}

pub struct ModalShown {
    node: NodeId,
    /// Whether the view is there, as whoever put it there says: gone with
    /// them, it is not.
    there: std::sync::Weak<ModalThere>,
}

/// Whether a view is over the workspace: whoever put it there says so
/// (`false`) once it is not, and holds this for as long as it is.
pub type ModalThere = crate::host_state::Feed<bool>;

/// What the host does to put a plugin's view over the workspace.
#[derive(Clone)]
pub struct ModalAsks {
    /// Puts a view there; what it is given is told (`false`) once the
    /// view is there no longer.
    pub open: Rc<dyn Fn(NodeId, Arc<ModalThere>)>,
    /// Takes a view away, if it is the one there.
    pub close: Rc<dyn Fn(NodeId)>,
}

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

pub use self::horizon::ui::workspace::{CursorTarget, State as WorkspaceState};

/// The workspace -- its sessions, the focus and the cursor -- as plugins
/// are given it, a state: the shell says what it is whenever it changes.
pub type WorkspaceFeed = crate::host_state::Feed<WorkspaceState>;

impl Default for WorkspaceFeed {
    fn default() -> Self {
        Self::new(WorkspaceState {
            sessions: Vec::new(),
            focus: None,
            cursor: None,
        })
    }
}

/// What the host does with the workspace for a plugin.
#[derive(Clone)]
pub struct WorkspaceAsks {
    /// What the workspace is.
    pub feed: Arc<WorkspaceFeed>,
    /// Moves the cursor from a view of the plugin's to a session, or takes
    /// it back.
    pub set_cursor: Rc<dyn Fn(NodeId, Option<String>)>,
}

/// What the host does for a plugin beyond the document, as whoever shows
/// the plugin does it.
#[derive(Clone, Default)]
pub struct Asks {
    /// Hands a URL to the desktop.
    pub open_url: Option<OpenUrl>,
    /// Told the state of the pane a view (its root) is in, as WAVE text.
    pub set_state: Option<Rc<dyn Fn(u64, String)>>,
    /// Shows a view of the plugin's (`pane.show`).
    pub show: Option<Rc<dyn Fn(Show)>>,
    /// The shell's theme.
    pub theme: Option<ThemeAsks>,
    /// The workspace's sessions.
    pub sessions: Option<SessionAsks>,
    /// A view of the plugin's over the workspace.
    pub modal: Option<ModalAsks>,
    /// The workspace's focus and cursor.
    pub workspace: Option<WorkspaceAsks>,
    /// Its own functions, run apart from the view.
    pub jobs: Option<JobAsks>,
    /// The interfaces other extensions provide.
    pub provided: Option<ProvidedAsks>,
    /// The agent's program.
    pub agent_program: Option<Arc<crate::agent_program::AgentProgram>>,
}

/// What the host does with the shell's theme for a plugin.
#[derive(Clone)]
pub struct ThemeAsks {
    /// The seed of the configuration's theme, as plugins are given it.
    pub feed: Arc<ThemeFeed>,
    /// The file a seed is saved to.
    pub path: Option<PathBuf>,
    /// Draws everything in the theme a seed makes.
    pub apply: Rc<dyn Fn(&Seed)>,
    /// Writes a seed to the configuration, and says where.
    pub save: SaveSeed,
}

/// The seed of the configuration's theme as plugins are given it, a
/// state: the shell says what it is whenever the theme changes.
pub type ThemeFeed = crate::host_state::Feed<self::horizon::ui::theme::Seed>;

impl Default for ThemeFeed {
    fn default() -> Self {
        Self::new(self::horizon::ui::theme::Seed {
            surface_base: 0,
            hues: Vec::new(),
            accent: self::horizon::ui::theme::Accent::Hue(0),
            text_contrast: 0.,
        })
    }
}

impl ThemeFeed {
    /// Says what the seed is.
    pub fn set_seed(&self, seed: &Seed) {
        self.set(carried(seed));
    }
}

/// Writes a seed to the configuration, and says where.
pub type SaveSeed = Rc<dyn Fn(&Seed) -> Result<PathBuf, String>>;

/// Hands a URL to the desktop.
pub type OpenUrl = Rc<dyn Fn(&str)>;

/// What a plugin asks of the host beyond the document.
enum Asked {
    OpenUrl(String),
    /// The state of the pane a view (its root) is in, as WAVE text.
    SetState(u64, String),
    Show(Show),
    ApplyTheme(Seed),
    /// The answer goes back to the plugin's task that waits for it.
    SaveTheme(Seed, tokio::sync::oneshot::Sender<Result<String, String>>),
    Session(SessionAsk),
    OpenModal(NodeId, Arc<ModalThere>),
    CloseModal(NodeId),
    SetCursor(NodeId, Option<String>),
    /// One of its jobs began, or ended.
    JobBegan(u64),
    JobEnded(u64),
    Provided(ProvidedCall),
    /// A resource of an interface's provider, by the number it is held
    /// under, is let go of.
    Released(String, u32),
}

/// What of the host's beyond the document a plugin may use, as its
/// manifest's `uses` names it: an interface, all of it (`sessions`), or one
/// function or resource of one (`session-control.terminate`,
/// `workspace.set-cursor`). The rest of the host's -- the document, its
/// events, the pane, the desktop, the files it is lent -- every plugin
/// uses. It names, too, an interface another extension provides, whole
/// (`horizon-ext:agent/sessions`): the host links no other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Uses(Vec<String>);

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
        ],
    ),
    ("modal", &["modal"]),
    ("workspace", &["workspace", "set-cursor"]),
    ("keys", &["focused"]),
    ("agent-program", &["start", "mcp-servers", "process"]),
];

impl Uses {
    /// The names a manifest says, each one of the host's.
    pub fn new(names: Vec<String>) -> Result<Self, String> {
        for name in &names {
            if name.starts_with(PROVIDED) {
                continue;
            }
            let (interface, item) = match name.split_once('.') {
                Some((interface, item)) => (interface, Some(item)),
                None => (name.as_str(), None),
            };
            let known = (USED.iter())
                .find(|(of, _)| *of == interface)
                .is_some_and(|(_, items)| item.is_none_or(|item| items.contains(&item)));
            if !known {
                return Err(format!("`uses` names {name:?}, which the host has not"));
            }
        }
        Ok(Self(names))
    }

    /// Whether the interface another extension provides, `interface`, is
    /// used.
    pub fn provided(&self, interface: &str) -> bool {
        self.0.iter().any(|name| name == interface)
    }

    /// Whether `item` of `interface` is used: the interface is named, or
    /// it is.
    fn allows(&self, interface: &str, item: &str) -> bool {
        (self.0.iter()).any(|name| match name.split_once('.') {
            Some((of, named)) => of == interface && named == item,
            None => name == interface,
        })
    }
}

/// The most memory a plugin may take.
pub const MEMORY_LIMIT: usize = 512 << 20;
/// The longest one poll of a plugin's future may take: a call into it, or
/// what its tasks do when they are woken.
pub const CALL_LIMIT: Duration = Duration::from_secs(5);

/// The DOM events a plugin may listen for: every one the layer
/// dispatches, by the names it keeps (`composition` an input method's).
const EVENTS: &[&str] = &[
    "pointermove",
    "pointerdown",
    "pointerup",
    "pointercancel",
    "gotpointercapture",
    "lostpointercapture",
    "pointerenter",
    "pointerleave",
    "pointerover",
    "pointerout",
    "mousemove",
    "mousedown",
    "mouseup",
    "mouseenter",
    "mouseleave",
    "mouseover",
    "mouseout",
    "touchstart",
    "touchmove",
    "touchend",
    "touchcancel",
    "scroll",
    "wheel",
    "resize",
    "click",
    "contextmenu",
    "dblclick",
    "keypress",
    "keydown",
    "keyup",
    "input",
    "composition",
    "focus",
    "blur",
    "focusin",
    "focusout",
    "dragenter",
    "dragover",
    "dragleave",
    "drop",
];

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

const BUSY: &str = "the document cannot be changed from work after a layout or an event";

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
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
        if !host::free() {
            return Err(wasmtime::Error::msg(BUSY));
        }
        let node = make();
        self.owned.insert(node);
        Ok(node.as_u64())
    }
}

impl Host for State {
    fn create_element(&mut self, tag: String) -> wasmtime::Result<u64> {
        self.made(|| el(&tag).0)
    }

    fn create_element_ns(
        &mut self,
        namespace: String,
        qualified_name: String,
    ) -> wasmtime::Result<u64> {
        self.made(|| host::create_element_ns(&namespace, &qualified_name))
    }

    fn create_text(&mut self, text: String) -> wasmtime::Result<u64> {
        self.made(|| host::create_text(&text))
    }

    fn create_comment(&mut self, text: String) -> wasmtime::Result<u64> {
        self.made(|| host::create_comment(&text))
    }

    fn set_attribute(&mut self, node: u64, name: String, value: String) -> wasmtime::Result<()> {
        El(self.change(node)?).attr(&name, &value);
        Ok(())
    }

    fn set_style(&mut self, node: u64, property: String, value: String) -> wasmtime::Result<()> {
        host::set_style(self.change(node)?, &property, &value);
        Ok(())
    }

    fn adopt_sheet(&mut self, id: String, css: String) -> wasmtime::Result<()> {
        host::adopt_sheet(&id, &css);
        Ok(())
    }

    fn change_classes(&mut self, node: u64, remove: String, add: String) -> wasmtime::Result<()> {
        host::change_classes(self.change(node)?, &remove, &add);
        Ok(())
    }

    fn set_text(&mut self, node: u64, text: String) -> wasmtime::Result<()> {
        host::set_text(self.change(node)?, &text);
        Ok(())
    }

    fn append(&mut self, parent: u64, child: u64) -> wasmtime::Result<()> {
        host::append(self.change(parent)?, self.own(child)?);
        Ok(())
    }

    fn insert_before(&mut self, marker: u64, nodes: Vec<u64>) -> wasmtime::Result<()> {
        let marker = self.change(marker)?;
        let nodes = (nodes.into_iter())
            .map(|node| self.own(node))
            .collect::<wasmtime::Result<Vec<_>>>()?;
        host::insert_before(marker, &nodes);
        Ok(())
    }

    fn remove(&mut self, node: u64) -> wasmtime::Result<Vec<u64>> {
        let gone = host::remove(self.own(node)?);
        for node in &gone {
            self.owned.remove(node);
            if self.cursored.remove(node) {
                (self.left.lock().unwrap().asked).push(Asked::SetCursor(*node, None));
            }
        }
        Ok(gone.into_iter().map(|node| node.as_u64()).collect())
    }

    fn detach(&mut self, node: u64) -> wasmtime::Result<()> {
        El(self.own(node)?).detach();
        Ok(())
    }

    fn scroll_to(&mut self, node: u64, x: f64, y: f64) -> wasmtime::Result<()> {
        El(self.own(node)?).scroll_to(x, y);
        Ok(())
    }

    fn scroll_by(&mut self, node: u64, x: f64, y: f64) -> wasmtime::Result<()> {
        El(self.own(node)?).scroll_by(x, y);
        Ok(())
    }

    fn scroll_into_view(&mut self, node: u64) -> wasmtime::Result<()> {
        El(self.own(node)?).scroll_into_view();
        Ok(())
    }

    fn set_value(&mut self, node: u64, text: String) -> wasmtime::Result<()> {
        El(self.own(node)?).set_value(&text);
        Ok(())
    }

    fn focus(&mut self, node: u64, within: bool) -> wasmtime::Result<()> {
        let element = El(self.own(node)?);
        if within {
            element.focus_within();
        } else {
            element.focus();
        }
        Ok(())
    }

    fn listen(&mut self, node: u64, event: String, capture: bool) -> wasmtime::Result<()> {
        let element = El(self.own(node)?);
        let Some(event) = EVENTS.iter().find(|known| **known == event).copied() else {
            // (An event that does not cross: the plugin never hears it.)
            return Ok(());
        };
        (self.left.lock().unwrap().listens).push((element.0, event, capture));
        Ok(())
    }

    fn capture_pointer(&mut self, node: u64) -> wasmtime::Result<()> {
        capture_pointer(El(self.own(node)?));
        Ok(())
    }

    fn relayout(&mut self) -> wasmtime::Result<()> {
        relayout();
        Ok(())
    }

    fn effects_wait(&mut self) -> wasmtime::Result<()> {
        self.left.lock().unwrap().effects_wait = true;
        Ok(())
    }

    fn layout_work(&mut self, any: bool) -> wasmtime::Result<()> {
        self.left.lock().unwrap().layout_work = Some(any);
        Ok(())
    }

    fn bounds_of(&mut self, node: u64) -> wasmtime::Result<Option<Bounds>> {
        let element = El(self.own(node)?);
        Ok(host::lent(|page| page.bounds(element))
            .flatten()
            .map(|bounds| Bounds {
                x: bounds.x,
                y: bounds.y,
                width: bounds.width,
                height: bounds.height,
            }))
    }

    fn under(&mut self, x: f32, y: f32) -> wasmtime::Result<Vec<u64>> {
        let under = host::lent(|page| page.under(x, y)).unwrap_or_default();
        Ok((under.into_iter())
            .filter(|element| self.owned.contains(&element.0))
            .map(|element| element.0.as_u64())
            .collect())
    }

    fn has_focus(&mut self, node: u64) -> wasmtime::Result<bool> {
        let element = El(self.own(node)?);
        Ok(host::lent(|page| page.has_focus(element)).unwrap_or(false))
    }

    fn has_focus_within(&mut self, node: u64) -> wasmtime::Result<bool> {
        let element = El(self.own(node)?);
        Ok(host::lent(|page| page.has_focus_within(element)).unwrap_or(false))
    }

    // (A node a state named may be gone by when it is asked about, the
    // page drawn again since: one not the plugin's has no attribute and
    // contains nothing.)
    fn attribute(&mut self, node: u64, name: String) -> wasmtime::Result<Option<String>> {
        let Ok(element) = self.own(node) else {
            return Ok(None);
        };
        Ok(host::lent(|page| page.attribute(El(element), &name)).flatten())
    }

    fn contains(&mut self, ancestor: u64, node: u64) -> wasmtime::Result<bool> {
        let (Ok(ancestor), Ok(element)) = (self.own(ancestor), self.own(node)) else {
            return Ok(false);
        };
        Ok(host::lent(|page| page.contains(El(ancestor), El(element))).unwrap_or(false))
    }
}

impl self::horizon::ui::desktop::Host for State {
    fn open_url(&mut self, url: String) -> wasmtime::Result<()> {
        (self.left.lock().unwrap().asked).push(Asked::OpenUrl(url));
        Ok(())
    }
}

impl self::horizon::ui::pane::Host for State {
    fn set_state(&mut self, view: u64, state: String) -> wasmtime::Result<()> {
        (self.left.lock().unwrap().asked).push(Asked::SetState(view, state));
        Ok(())
    }

    fn show(
        &mut self,
        asking: Option<u64>,
        view: String,
        state: String,
        place: self::horizon::ui::pane::Place,
    ) -> wasmtime::Result<()> {
        use self::horizon::ui::pane::Place as Said;
        let place = match place {
            Said::Beside => Place::Beside,
            Said::Here => Place::Here,
            Said::NewTab => Place::NewTab,
        };
        let shown = Show {
            asking,
            view,
            state,
            place,
        };
        (self.left.lock().unwrap().asked).push(Asked::Show(shown));
        Ok(())
    }
}

/// Where a view a plugin shows is shown (`pane.show`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Beside the asking view: in the pane its tab has of the view shown,
    /// made again on the state, else in a split of its pane.
    Beside,
    /// In the asking view's place.
    Here,
    NewTab,
}

/// A view of a pane a plugin asks to show.
#[derive(Clone, Debug)]
pub struct Show {
    /// The root of the view that asks, if a view does.
    pub asking: Option<u64>,
    /// The view's name among the plugin's.
    pub view: String,
    /// Its state, as WAVE text.
    pub state: String,
    pub place: Place,
}

/// A seed as the boundary carries it.
fn carried(seed: &Seed) -> self::horizon::ui::theme::Seed {
    use self::horizon::ui::theme::Accent;
    self::horizon::ui::theme::Seed {
        surface_base: seed.surface_base,
        hues: seed.hues.to_vec(),
        accent: match seed.accent {
            AccentValue::Slot(slot) => {
                let place = HueSlot::ALL.iter().position(|other| *other == slot);
                Accent::Hue(place.unwrap_or(0) as u8)
            }
            AccentValue::Hex(color) => Accent::Color(color),
        },
        text_contrast: seed.text_contrast,
    }
}

/// The seed a plugin handed over; what is not one is the plugin's fault.
fn seed_of(carried: self::horizon::ui::theme::Seed) -> wasmtime::Result<Seed> {
    use self::horizon::ui::theme::Accent;
    let none = |what: &str| wasmtime::Error::msg(format!("a seed with {what}"));
    let hues: [u32; 6] = (carried.hues.try_into()).map_err(|_| none("other than six hues"))?;
    let accent = match carried.accent {
        Accent::Hue(place) => AccentValue::Slot(
            *(HueSlot::ALL.get(place as usize)).ok_or_else(|| none("an accent that is no hue"))?,
        ),
        Accent::Color(color) => AccentValue::Hex(color),
    };
    Ok(Seed {
        surface_base: carried.surface_base,
        hues,
        accent,
        text_contrast: Seed::clamp_contrast(carried.text_contrast),
    })
}

impl self::horizon::ui::theme::Host for State {
    fn path(&mut self) -> wasmtime::Result<Option<String>> {
        self.may("theme", "path")?;
        let path = (self.theme.as_ref()).and_then(|(_, path)| path.as_ref());
        Ok(path.map(|path| path.to_string_lossy().into_owned()))
    }

    fn apply(&mut self, seed: self::horizon::ui::theme::Seed) -> wasmtime::Result<()> {
        self.may("theme", "apply")?;
        let seed = seed_of(seed)?;
        (self.left.lock().unwrap().asked).push(Asked::ApplyTheme(seed));
        Ok(())
    }
}

impl<T: Send> self::horizon::ui::theme::HostWithStore<T> for HasSelf<State> {
    fn theme(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(
        self::horizon::ui::theme::Seed,
        StreamReader<self::horizon::ui::theme::Seed>,
    )> {
        let state = host.get();
        state.may("theme", "theme")?;
        let (feed, _) = (state.theme.as_ref())
            .ok_or_else(|| wasmtime::Error::msg("the theme is not given to this plugin"))?;
        let feed = feed.clone();
        feed.given(&mut host)
    }

    async fn save(
        accessor: &Accessor<T, Self>,
        seed: self::horizon::ui::theme::Seed,
    ) -> wasmtime::Result<Result<String, String>> {
        let seed = seed_of(seed)?;
        let (answer, answered) = tokio::sync::oneshot::channel();
        accessor.with(|mut access| -> wasmtime::Result<()> {
            let state = access.get();
            state.may("theme", "save")?;
            (state.left.lock().unwrap().asked).push(Asked::SaveTheme(seed, answer));
            Ok(())
        })?;
        // (Whoever shows the plugin answers once the poll this was asked
        // in is over.)
        Ok(answered
            .await
            .unwrap_or_else(|_| Err("the theme is not given to this plugin".to_string())))
    }
}

impl State {
    fn agent_program(
        &self,
        item: &str,
    ) -> wasmtime::Result<&Arc<crate::agent_program::AgentProgram>> {
        self.may("agent-program", item)?;
        (self.agent_program.as_ref())
            .ok_or_else(|| wasmtime::Error::msg("the agent's program is not given to this plugin"))
    }
}

impl self::horizon::ui::agent_program::Host for State {
    fn agents(&mut self) -> wasmtime::Result<Vec<self::horizon::ui::agent_program::Agent>> {
        self.may("agent-program", "agents")?;
        // (None where no program is given: `start` says so.)
        let Some(program) = self.agent_program.as_ref() else {
            return Ok(Vec::new());
        };
        Ok((program.agents.iter())
            .map(|agent| self::horizon::ui::agent_program::Agent {
                name: agent.name.clone(),
                command: std::iter::once(agent.program.to_string_lossy().into_owned())
                    .chain(agent.args.iter().cloned())
                    .collect(),
            })
            .collect())
    }

    fn start(
        &mut self,
        name: String,
    ) -> wasmtime::Result<Result<Resource<crate::agent_program::AgentProcess>, String>> {
        self.may("agent-program", "start")?;
        let Some(program) = self.agent_program.clone() else {
            return Ok(Err("the agent's program is not given here".to_string()));
        };
        match program.start(&name) {
            Ok(process) => Ok(Ok(self.table.push(process)?)),
            Err(error) => Ok(Err(error)),
        }
    }

    fn mcp_servers(
        &mut self,
    ) -> wasmtime::Result<Vec<self::horizon::ui::agent_program::McpServer>> {
        let program = self.agent_program("mcp-servers")?;
        Ok((program.mcp_servers.iter())
            .map(|server| self::horizon::ui::agent_program::McpServer {
                name: server.name.clone(),
                program: server.program.to_string_lossy().into_owned(),
                args: server.args.clone(),
                trusted_descriptions: server.trusted_descriptions,
            })
            .collect())
    }
}

impl self::horizon::ui::agent_program::HostProcess for State {
    fn send(
        &mut self,
        process: Resource<crate::agent_program::AgentProcess>,
        message: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&process)?.send(&message);
        Ok(())
    }

    fn superseded(
        &mut self,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<bool> {
        Ok(self.table.get(&process)?.superseded())
    }

    fn close(
        &mut self,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&process)?.close();
        Ok(())
    }

    fn drop(
        &mut self,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<()> {
        self.table.delete(process)?;
        Ok(())
    }
}

impl<T: Send> self::horizon::ui::agent_program::HostProcessWithStore<T> for HasSelf<State> {
    async fn receive(
        accessor: &Accessor<T, Self>,
        process: Resource<crate::agent_program::AgentProcess>,
    ) -> wasmtime::Result<Option<String>> {
        let lines = accessor.with(|mut access| -> wasmtime::Result<_> {
            Ok(access.get().table.get(&process)?.lines())
        })?;
        Ok(lines.next().await)
    }
}

impl self::horizon::ui::jobs::Host for State {}

impl self::horizon::ui::jobs::HostJob for State {
    fn new(&mut self) -> wasmtime::Result<Resource<JobHeld>> {
        self.jobs += 1;
        let id = self.jobs;
        (self.left.lock().unwrap().asked).push(Asked::JobBegan(id));
        Ok(self.table.push(JobHeld { id })?)
    }

    fn drop(&mut self, job: Resource<JobHeld>) -> wasmtime::Result<()> {
        let held = self.table.delete(job)?;
        (self.left.lock().unwrap().asked).push(Asked::JobEnded(held.id));
        Ok(())
    }
}

impl State {
    fn ask_of_session(&mut self, item: &str, ask: SessionAsk) -> wasmtime::Result<()> {
        self.may("session-control", item)?;
        if !self.sessions {
            return Err(wasmtime::Error::msg(
                "the sessions are not given to this plugin",
            ));
        }
        (self.left.lock().unwrap().asked).push(Asked::Session(ask));
        Ok(())
    }
}

impl self::horizon::ui::sessions::Host for State {}

impl self::horizon::ui::session_control::Host for State {
    fn show(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("show", SessionAsk::Show(id))
    }

    fn terminate(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("terminate", SessionAsk::Terminate(id))
    }

    fn terminate_with_derived(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session(
            "terminate-with-derived",
            SessionAsk::TerminateWithDerived(id),
        )
    }

    fn open_terminal(&mut self, id: String) -> wasmtime::Result<()> {
        self.ask_of_session("open-terminal", SessionAsk::OpenTerminal(id))
    }
}

impl State {
    fn workspace(&self) -> wasmtime::Result<&Arc<WorkspaceFeed>> {
        (self.workspace.as_ref())
            .ok_or_else(|| wasmtime::Error::msg("the workspace is not given to this plugin"))
    }
}

impl self::horizon::ui::keys::Host for State {}

impl<T: Send> self::horizon::ui::keys::HostWithStore<T> for HasSelf<State> {
    fn focused(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(Focus, StreamReader<Focus>)> {
        host.get().may("keys", "focused")?;
        let focus = |page: &horizon_ui::Page| Focus {
            kept: (page.focused_kept().into_iter())
                .map(|(keys, alone)| self::horizon::ui::keys::Kept { keys, alone })
                .collect(),
            typing: page.typing(),
        };
        let none = Focus {
            kept: Vec::new(),
            typing: false,
        };
        follow_laid_out(host, none, focus)
    }
}

impl self::horizon::ui::workspace::Host for State {
    fn set_cursor(&mut self, view: u64, session: Option<String>) -> wasmtime::Result<()> {
        self.may("workspace", "set-cursor")?;
        self.workspace()?;
        let node = self.own(view)?;
        match session.is_some() {
            true => self.cursored.insert(node),
            false => self.cursored.remove(&node),
        };
        (self.left.lock().unwrap().asked).push(Asked::SetCursor(node, session));
        Ok(())
    }
}

impl<T: Send> self::horizon::ui::workspace::HostWithStore<T> for HasSelf<State> {
    fn workspace(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(WorkspaceState, StreamReader<WorkspaceState>)> {
        let state = host.get();
        state.may("workspace", "workspace")?;
        let feed = state.workspace()?.clone();
        feed.given(&mut host)
    }
}

/// What is laid out of a node, two lengths: its size, or how far it is
/// scrolled and can be (`document.size`, `document.scrolled`).
type Measured = Option<(f64, f64)>;

use self::horizon::ui::document::Selected;
use self::horizon::ui::keys::Focus;
use wasmtime::component::{Lift, Lower};

/// What a plugin follows of the page as laid out, each with its feed:
/// told after each layout.
#[derive(Clone, Default)]
struct LaidOut(Arc<Mutex<Vec<Box<dyn Follow>>>>);

/// One state read from the page as laid out.
trait Follow: Send {
    /// Reads it from `page` into its feed: whether it changed.
    fn tell(&self, page: &horizon_ui::Page) -> bool;
    /// Whether a stream of it is still held.
    fn followed(&self) -> bool;
}

struct Followed<T> {
    read: Box<dyn Fn(&horizon_ui::Page) -> T + Send>,
    feed: Arc<crate::host_state::Feed<T>>,
}

impl<T> Follow for Followed<T>
where
    T: Clone + PartialEq + Lower + Lift + Send + Sync + 'static,
{
    fn tell(&self, page: &horizon_ui::Page) -> bool {
        self.feed.set((self.read)(page))
    }

    fn followed(&self) -> bool {
        self.feed.followers() > 0
    }
}

impl LaidOut {
    /// Tells each what `page` has laid out, letting go of those no stream
    /// follows any more: whether one changed.
    fn tell(&self, page: &horizon_ui::Page) -> bool {
        let mut followed = self.0.lock().unwrap();
        followed.retain(|followed| followed.followed());
        let mut changed = false;
        for followed in followed.iter() {
            changed |= followed.tell(page);
        }
        changed
    }
}

/// What `read` reads of the page, a state followed after each layout:
/// `none` until the page is laid out with it followed.
fn follow_laid_out<T, D>(
    mut host: wasmtime::component::Access<'_, D, HasSelf<State>>,
    none: T,
    read: impl Fn(&horizon_ui::Page) -> T + Send + 'static,
) -> wasmtime::Result<(T, StreamReader<T>)>
where
    T: Clone + PartialEq + Lower + Lift + Send + Sync + 'static,
{
    let now = host::lent(&read).unwrap_or(none);
    let feed = Arc::new(crate::host_state::Feed::new(now));
    (host.get().laid_out.0.lock().unwrap()).push(Box::new(Followed {
        read: Box::new(read),
        feed: feed.clone(),
    }));
    feed.given(&mut host)
}

/// `measure` of the plugin's `node`, followed after each layout.
fn follow_node<T, D>(
    mut host: wasmtime::component::Access<'_, D, HasSelf<State>>,
    node: u64,
    measure: fn(&horizon_ui::Page, El) -> Option<T>,
) -> wasmtime::Result<(Option<T>, StreamReader<Option<T>>)>
where
    Option<T>: Clone + PartialEq + Lower + Lift + Send + Sync + 'static,
{
    let node = El(host.get().own(node)?);
    follow_laid_out(host, None, move |page| measure(page, node))
}

impl<T: Send> self::horizon::ui::document::HostWithStore<T> for HasSelf<State> {
    fn size(
        host: wasmtime::component::Access<'_, T, Self>,
        node: u64,
    ) -> wasmtime::Result<(Measured, StreamReader<Measured>)> {
        follow_node(host, node, |page, node| page.size(node))
    }

    fn scrolled(
        host: wasmtime::component::Access<'_, T, Self>,
        node: u64,
    ) -> wasmtime::Result<(Measured, StreamReader<Measured>)> {
        follow_node(host, node, |page, node| page.scrolled(node))
    }

    fn lines(
        host: wasmtime::component::Access<'_, T, Self>,
        node: u64,
    ) -> wasmtime::Result<(Option<u32>, StreamReader<Option<u32>>)> {
        follow_node(host, node, |page, node| {
            (page.lines(node)).map(|lines| u32::try_from(lines).unwrap_or(u32::MAX))
        })
    }

    fn selection(
        mut host: wasmtime::component::Access<'_, T, Self>,
    ) -> wasmtime::Result<(Vec<Selected>, StreamReader<Vec<Selected>>)> {
        // (What is selected in another view's elements is not this
        // plugin's to hear of.)
        let owned = host.get().owned.clone();
        follow_laid_out(host, Vec::new(), move |page| {
            (page.selection().into_iter())
                .filter(|(element, ..)| owned.contains(&element.0))
                .filter_map(|(element, start, end)| {
                    Some(Selected {
                        node: element.0.as_u64(),
                        text: page.inline_text(element)?,
                        start: u32::try_from(start).ok()?,
                        end: u32::try_from(end).ok()?,
                    })
                })
                .collect()
        })
    }
}

impl self::horizon::ui::modal::Host for State {}

impl self::horizon::ui::modal::HostModal for State {
    fn new(&mut self, node: u64) -> wasmtime::Result<Resource<ModalShown>> {
        self.may("modal", "modal")?;
        if !self.modal {
            return Err(wasmtime::Error::msg(
                "a view over the workspace is not given to this plugin",
            ));
        }
        let node = self.own(node)?;
        let there = Arc::new(ModalThere::new(true));
        let shown = ModalShown {
            node,
            there: Arc::downgrade(&there),
        };
        (self.left.lock().unwrap().asked).push(Asked::OpenModal(node, there));
        Ok(self.table.push(shown)?)
    }

    fn drop(&mut self, modal: Resource<ModalShown>) -> wasmtime::Result<()> {
        let shown = self.table.delete(modal)?;
        (self.left.lock().unwrap().asked).push(Asked::CloseModal(shown.node));
        Ok(())
    }
}

impl<T: Send> self::horizon::ui::modal::HostModalWithStore<T> for HasSelf<State> {
    fn shown(
        mut host: wasmtime::component::Access<'_, T, Self>,
        modal: Resource<ModalShown>,
    ) -> wasmtime::Result<(bool, StreamReader<bool>)> {
        let there = host.get().table.get(&modal)?.there.upgrade();
        // (Whoever would say so having gone, it is not there, and its
        // stream ends.)
        let there = there.unwrap_or_else(|| Arc::new(ModalThere::new(false)));
        there.given(&mut host)
    }
}

impl self::horizon::ui::files::Host for State {}

/// How many times a watched file has changed and sat still, or why it
/// cannot be watched: a state of the host's (`files.changes`).
type Changes = Result<u64, String>;

impl<T: Send> self::horizon::ui::files::HostWithStore<T> for HasSelf<State> {
    fn changes(
        mut host: wasmtime::component::Access<'_, T, Self>,
        path: String,
    ) -> wasmtime::Result<(Changes, StreamReader<Changes>)> {
        // (The watch is the stream's, and ends as it is let go of.)
        let feed = Arc::new(crate::host_state::Feed::new(Ok(0)));
        let (told, settled) = (feed.clone(), std::sync::atomic::AtomicU64::new(0));
        let watched = crate::watch::settles(PathBuf::from(path), move || {
            told.set(Ok(settled.fetch_add(1, Ordering::Relaxed) + 1));
        });
        match watched {
            Some(watched) => feed.given_holding(&mut host, watched),
            None => {
                feed.set(Err("the file cannot be watched".to_string()));
                feed.given(&mut host)
            }
        }
    }
}

impl self::horizon::ui::files::HostFile for State {
    fn path(&mut self, file: Resource<File>) -> wasmtime::Result<String> {
        Ok(self.table.get(&file)?.0.to_string_lossy().into_owned())
    }

    fn drop(&mut self, file: Resource<File>) -> wasmtime::Result<()> {
        self.table.delete(file)?;
        Ok(())
    }
}

impl self::horizon::ui::files::HostWorkingDirectory for State {
    fn path(&mut self, directory: Resource<WorkingDirectory>) -> wasmtime::Result<String> {
        Ok(self.table.get(&directory)?.0.to_string_lossy().into_owned())
    }

    fn drop(&mut self, directory: Resource<WorkingDirectory>) -> wasmtime::Result<()> {
        self.table.delete(directory)?;
        Ok(())
    }
}

impl State {
    /// `path`, as a file the plugin may be given.
    pub fn file(&mut self, path: PathBuf) -> wasmtime::Result<Resource<File>> {
        Ok(self.table.push(File(path))?)
    }

    /// `path`, as where a pane was asked for.
    pub fn working_directory(
        &mut self,
        path: PathBuf,
    ) -> wasmtime::Result<Resource<WorkingDirectory>> {
        Ok(self.table.push(WorkingDirectory(path))?)
    }
}

/// What crosses of an event's payload.
fn payload(event: &DomEvent) -> EventData {
    use horizon_ui::blitz_traits::events::{
        BlitzImeEvent, BlitzPointerEvent, BlitzWheelDelta, BlitzWheelPhase, BlitzWheelSource,
        PointerCoords,
    };
    use keyboard_types::Location;
    let coords = |coords: &PointerCoords, element: (f32, f32)| dispatched::Coords {
        page_x: coords.page_x,
        page_y: coords.page_y,
        client_x: coords.client_x,
        client_y: coords.client_y,
        screen_x: coords.screen_x,
        screen_y: coords.screen_y,
        element_x: element.0,
        element_y: element.1,
    };
    let pointer = |pointer: &BlitzPointerEvent| {
        EventData::Pointer(dispatched::PointerEvent {
            id: pointer.id.as_i32(),
            primary: pointer.is_primary,
            at: coords(&pointer.coords, (pointer.element.x, pointer.element.y)),
            button: pointer.button as u8,
            buttons: pointer.buttons.bits(),
            modifiers: pointer.mods.bits(),
            pressure: pointer.details.pressure,
            tangential_pressure: pointer.details.tangential_pressure,
            tilt_x: pointer.details.tilt_x,
            tilt_y: pointer.details.tilt_y,
            twist: pointer.details.twist,
            altitude: pointer.details.altitude,
            azimuth: pointer.details.azimuth,
        })
    };
    let bytes = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    match &event.data {
        DomEventData::KeyDown(key) | DomEventData::KeyUp(key) | DomEventData::KeyPress(key) => {
            let (named, character) = match &key.key {
                Key::Named(named) => (Some(named.to_string()), None),
                Key::Character(character) => (None, Some(character.clone())),
            };
            EventData::Key(dispatched::KeyEvent {
                named,
                character,
                code: key.code.to_string(),
                location: match key.location {
                    Location::Left => dispatched::KeyLocation::Left,
                    Location::Right => dispatched::KeyLocation::Right,
                    Location::Numpad => dispatched::KeyLocation::Numpad,
                    _ => dispatched::KeyLocation::Standard,
                },
                modifiers: key.modifiers.bits(),
                repeat: key.is_auto_repeating,
                composing: key.is_composing,
                text: key.text.as_ref().map(ToString::to_string),
            })
        }
        DomEventData::Input(input) => EventData::Input(input.value.clone()),
        DomEventData::PointerMove(event)
        | DomEventData::PointerDown(event)
        | DomEventData::PointerUp(event)
        | DomEventData::PointerCancel(event)
        | DomEventData::GotPointerCapture(event)
        | DomEventData::LostPointerCapture(event)
        | DomEventData::PointerEnter(event)
        | DomEventData::PointerLeave(event)
        | DomEventData::PointerOver(event)
        | DomEventData::PointerOut(event)
        | DomEventData::MouseMove(event)
        | DomEventData::MouseDown(event)
        | DomEventData::MouseUp(event)
        | DomEventData::MouseEnter(event)
        | DomEventData::MouseLeave(event)
        | DomEventData::MouseOver(event)
        | DomEventData::MouseOut(event)
        | DomEventData::TouchStart(event)
        | DomEventData::TouchMove(event)
        | DomEventData::TouchEnd(event)
        | DomEventData::TouchCancel(event)
        | DomEventData::Click(event)
        | DomEventData::ContextMenu(event)
        | DomEventData::DoubleClick(event) => pointer(event),
        DomEventData::Wheel(wheel) => EventData::Wheel(dispatched::WheelEvent {
            delta: match wheel.delta {
                BlitzWheelDelta::Lines(x, y) => dispatched::WheelDelta::Lines((x, y)),
                BlitzWheelDelta::Pixels(x, y) => dispatched::WheelDelta::Pixels((x, y)),
            },
            phase: match wheel.phase {
                BlitzWheelPhase::Started => dispatched::WheelPhase::Started,
                BlitzWheelPhase::Moved => dispatched::WheelPhase::Moved,
                BlitzWheelPhase::Ended => dispatched::WheelPhase::Ended,
                BlitzWheelPhase::Cancelled => dispatched::WheelPhase::Cancelled,
            },
            source: match wheel.source {
                BlitzWheelSource::Unknown => dispatched::WheelSource::Unknown,
                BlitzWheelSource::Wheel => dispatched::WheelSource::Wheel,
                BlitzWheelSource::Finger => dispatched::WheelSource::Finger,
                BlitzWheelSource::Momentum => dispatched::WheelSource::Momentum,
            },
            at: coords(&wheel.coords, (wheel.element.x, wheel.element.y)),
            buttons: wheel.buttons.bits(),
            modifiers: wheel.mods.bits(),
        }),
        DomEventData::Scroll(scroll) => EventData::Scroll(dispatched::ScrollEvent {
            top: scroll.scroll_top,
            left: scroll.scroll_left,
            width: scroll.scroll_width,
            height: scroll.scroll_height,
            client_width: scroll.client_width,
            client_height: scroll.client_height,
        }),
        DomEventData::Resize(resize) => EventData::Resize(dispatched::ResizeEvent {
            border_width: resize.border_box_width,
            border_height: resize.border_box_height,
            content_width: resize.content_box_width,
            content_height: resize.content_box_height,
        }),
        DomEventData::Ime(ime) => EventData::Ime(match ime {
            BlitzImeEvent::Enabled => dispatched::ImeEvent::Enabled,
            BlitzImeEvent::Preedit(text, cursor) => dispatched::ImeEvent::Preedit((
                text.clone(),
                cursor.map(|(start, end)| (bytes(start), bytes(end))),
            )),
            BlitzImeEvent::Commit(text) => dispatched::ImeEvent::Commit(text.clone()),
            BlitzImeEvent::DeleteSurrounding {
                before_bytes,
                after_bytes,
            } => {
                dispatched::ImeEvent::DeleteSurrounding((bytes(*before_bytes), bytes(*after_bytes)))
            }
            BlitzImeEvent::Disabled => dispatched::ImeEvent::Disabled,
        }),
        DomEventData::DragEnter(drag)
        | DomEventData::DragOver(drag)
        | DomEventData::DragLeave(drag)
        | DomEventData::Drop(drag) => {
            let carried = drag.data_transfer();
            let types = carried.types();
            let strings = (types.iter())
                .filter_map(|format| Some((format.clone(), carried.get_data(format)?)))
                .collect();
            let files = (carried.files())
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
            EventData::Drag(dispatched::DragEvent {
                at: coords(&drag.coords, (drag.element.x, drag.element.y)),
                button: drag.button as u8,
                buttons: drag.buttons.bits(),
                modifiers: drag.mods.bits(),
                types,
                strings,
                files,
            })
        }
        DomEventData::Focus(_)
        | DomEventData::Blur(_)
        | DomEventData::FocusIn(_)
        | DomEventData::FocusOut(_) => EventData::Focus,
        DomEventData::AppleStandardKeybinding(selector) => {
            EventData::Keybinding(selector.to_string())
        }
    }
}

/// Ends wasm that goes on for longer than [`CALL_LIMIT`]: the engine's
/// epoch is moved on while a poll of a plugin's future outlasts it, and
/// the store, whose deadline is the next epoch, traps. The thread sleeps
/// between polls.
struct Watchdog {
    /// Told `true` as a poll begins and `false` as it ends.
    polls: mpsc::Sender<bool>,
}

impl Watchdog {
    fn over(engine: Engine, limit: Duration) -> Self {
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
struct Woken {
    asked: AtomicBool,
    /// Whether its future is being polled, or it is in a call that will
    /// poll it again before it is left. (Another plugin's poll is not
    /// this one's: a call into a provider wakes the plugin that waits.)
    polled: AtomicBool,
    page: Wake,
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
}

impl Drop for Loaded {
    fn drop(&mut self) {
        // What it held of other extensions' is let go of with it.
        if let Some(provided) = &self.asks.provided {
            for (interface, id) in std::mem::take(&mut *self.held.lock().unwrap()) {
                (provided.release)(interface, id);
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
    fn poll(&self) {
        let mut driving = self.driving.borrow_mut();
        let Some(future) = driving.as_mut() else {
            return;
        };
        *self.began.lock().unwrap() = Some(Instant::now());
        let _ = self.watchdog.polls.send(true);
        let waker = Waker::from(self.woken.clone());
        let now = (self.asks.provided.as_ref()).map(|provided| provided.now.clone());
        let before = crate::provided::POLLED.replace(now);
        let polled = future.as_mut().poll(&mut Context::from_waker(&waker));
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

    /// Does what the plugin left for this shell to do.
    fn take_left(self: &Rc<Self>) {
        let Left {
            asked,
            listens,
            effects_wait,
            layout_work,
            done,
        } = std::mem::take(&mut *self.left.lock().unwrap());
        if done {
            self.done.set(true);
        }
        // Its effects are run when the page's are: the page is woken for
        // them.
        if effects_wait && !self.effects_wait.replace(true) {
            self.woken.page.wake();
        }
        if let Some(any) = layout_work {
            self.layout_work.set(any);
        }
        for asked in asked {
            match asked {
                Asked::OpenUrl(url) => {
                    if let Some(open_url) = &self.asks.open_url {
                        open_url(&url);
                    }
                }
                Asked::SetState(view, state) => {
                    if let Some(set_state) = &self.asks.set_state {
                        set_state(view, state);
                    }
                }
                Asked::Show(shown) => {
                    if let Some(show) = &self.asks.show {
                        show(shown);
                    }
                }
                Asked::ApplyTheme(seed) => {
                    if let Some(theme) = &self.asks.theme {
                        (theme.apply)(&seed);
                    }
                }
                // (With no theme given, the answer is dropped, which the
                // plugin's task hears.)
                Asked::SaveTheme(seed, answer) => {
                    if let Some(theme) = &self.asks.theme {
                        let saved = (theme.save)(&seed);
                        let _ = answer.send(saved.map(|path| path.to_string_lossy().into_owned()));
                    }
                }
                Asked::Session(ask) => {
                    if let Some(sessions) = &self.asks.sessions {
                        (sessions.act)(ask);
                    }
                }
                Asked::OpenModal(node, closed) => {
                    if let Some(modal) = &self.asks.modal {
                        self.over.borrow_mut().push(node);
                        (modal.open)(node, closed);
                    }
                }
                Asked::CloseModal(node) => {
                    if let Some(modal) = &self.asks.modal {
                        (modal.close)(node);
                    }
                }
                Asked::JobBegan(id) => {
                    if let Some(jobs) = &self.asks.jobs {
                        (jobs.began)(id);
                    }
                }
                Asked::JobEnded(id) => {
                    if let Some(jobs) = &self.asks.jobs {
                        (jobs.ended)(id);
                    }
                }
                // (With no provided interfaces given, the answer is
                // dropped, which the plugin's task hears.)
                Asked::Provided(call) => {
                    if let Some(provided) = &self.asks.provided {
                        (provided.call)(call);
                    }
                }
                Asked::Released(interface, id) => {
                    if let Some(provided) = &self.asks.provided {
                        (provided.release)(interface, id);
                    }
                }
                Asked::SetCursor(node, session) => {
                    if let Some(workspace) = &self.asks.workspace {
                        match session.is_some() {
                            true => self.cursored.borrow_mut().insert(node),
                            false => self.cursored.borrow_mut().remove(&node),
                        };
                        (workspace.set_cursor)(node, session);
                    }
                }
            }
        }
        // A handler holds the plugin loosely: the nodes may outlast it.
        for (node, event, capture) in listens {
            let loaded = Rc::downgrade(self);
            let handler = move |happened: &DomEvent| {
                if let Some(loaded) = loaded.upgrade() {
                    loaded.handle(node, event, capture, happened);
                }
            };
            if capture {
                El(node).on_capture(event, handler);
            } else {
                El(node).on(event, handler);
            }
        }
    }

    /// Marks this thread as polling for as long as `work` runs, and does
    /// what the plugin left afterwards; `None` from inside a poll.
    fn polled<R>(self: &Rc<Self>, work: impl FnOnce() -> R) -> Option<R> {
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

    fn handle(self: &Rc<Self>, node: NodeId, event: &str, capture: bool, happened: &DomEvent) {
        let data = payload(happened);
        let target = happened.target.as_u64();
        let event = event.to_string();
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
        if handled.prevent_default {
            prevent_default();
        }
        if handled.stop_propagation {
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
        let ran = self.call(move |plugin, accessor| {
            Box::pin(async move {
                (plugin.events())
                    .call_command(accessor, node.as_u64(), name)
                    .await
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

/// What the host offers a plugin: WASI, the interfaces of `horizon:ui`,
/// and those of the interfaces other extensions provide that `component`
/// imports and `provided` lets it have.
fn linker(
    engine: &Engine,
    component: &Component,
    provided: impl Fn(&str) -> bool,
) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::<State>::new(engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    View::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
    for (interface, resources, functions) in crate::provided::imported(component) {
        if provided(&interface) {
            link_provided(&mut linker, &interface, &resources, &functions)?;
        }
    }
    Ok(linker)
}

/// Links `interface`, which another extension provides: its resources are
/// this host's, each carrying the number the provider's is held under,
/// and its functions carry each call to the provider. An `async` function
/// is answered as the provider's instance is driven, beside the plugin's
/// other work; another is answered while the plugin waits, the provider's
/// instance called there and then ([`crate::provided::POLLED`]), as a
/// resource let go of is dropped.
fn link_provided(
    linker: &mut Linker<State>,
    interface: &str,
    resources: &[String],
    functions: &[(String, bool)],
) -> wasmtime::Result<()> {
    let mut instance = linker.instance(interface)?;
    for resource in resources {
        let ty = ResourceType::host_dynamic(crate::provided::resource_type(interface, resource));
        let named = interface.to_string();
        instance.resource(resource, ty, move |mut store, id| {
            let state = store.data_mut();
            if !state.held.lock().unwrap().remove(&(named.clone(), id)) {
                return Ok(());
            }
            let now = crate::provided::POLLED.with_borrow(Clone::clone);
            match now {
                Some(now) => (now.release)(named.clone(), id),
                None => {
                    (state.left.lock().unwrap().asked).push(Asked::Released(named.clone(), id));
                }
            }
            Ok(())
        })?;
    }
    let linked = Arc::new(Linked {
        interface: interface.to_string(),
        resources: resources.to_vec(),
    });
    for (function, asynchronous) in functions {
        let (linked, named) = (linked.clone(), function.clone());
        if *asynchronous {
            instance.func_new_concurrent(function, move |accessor, _, params, results| {
                let (linked, function) = (linked.clone(), named.clone());
                Box::pin(async move {
                    let (answer, answered) = tokio::sync::oneshot::channel();
                    accessor.with(|mut access| -> wasmtime::Result<()> {
                        let call = linked.call(&mut access, &function, params, answer)?;
                        (access.get().left.lock().unwrap().asked).push(Asked::Provided(call));
                        Ok(())
                    })?;
                    // (The provider's instance answers once the poll this
                    // was asked in is over.)
                    let given = answered.await;
                    accessor.with(|mut access| linked.given(&mut access, given, results))
                })
            })?;
        } else {
            instance.func_new(function, move |mut store, _, params, results| {
                let (answer, mut answered) = tokio::sync::oneshot::channel();
                let call = linked.call(&mut store, &named, params, answer)?;
                let now = crate::provided::POLLED.with_borrow(Clone::clone);
                if let Some(now) = now {
                    (now.call)(call);
                }
                linked.given(&mut store, answered.try_recv(), results)
            })?;
        }
    }
    Ok(())
}

/// An interface another extension provides, as a plugin's store links it.
struct Linked {
    interface: String,
    resources: Vec<String>,
}

impl Linked {
    /// The call of `function` with `params`, the provider's resources in
    /// them named by the numbers they are held under. One handed back is
    /// no longer the plugin's.
    fn call(
        &self,
        mut store: impl wasmtime::AsContextMut<Data = State>,
        function: &str,
        params: &[Val],
        answer: crate::provided::ProvidedAnswer,
    ) -> wasmtime::Result<ProvidedCall> {
        let interface = &self.interface;
        let mut handed = Vec::new();
        let mut args = Vec::new();
        for param in params {
            args.push(Carried::of(param.clone(), &mut |named| {
                let crate::provided::Named::Resource(any) = named else {
                    return Err(wasmtime::Error::msg("a stream is not given to a provider"));
                };
                let held = ResourceDynamic::try_from_resource_any(any, &mut store)?;
                let resource = (self.resources.iter())
                    .find(|resource| {
                        crate::provided::resource_type(interface, resource) == held.ty()
                    })
                    .cloned()
                    .ok_or_else(|| {
                        wasmtime::Error::msg(format!("not a resource of `{interface}`"))
                    })?;
                if held.owned() {
                    handed.push(held.rep());
                }
                Ok(Carried::Held {
                    id: held.rep(),
                    resource,
                    owned: held.owned(),
                })
            })?);
        }
        let mut store = store.as_context_mut();
        let state = store.data_mut();
        let mut held = state.held.lock().unwrap();
        for id in handed {
            held.remove(&(interface.clone(), id));
        }
        Ok(ProvidedCall {
            interface: interface.clone(),
            function: function.to_string(),
            args,
            answer,
        })
    }

    /// Puts what the provider gave in `results`, each resource of its as
    /// the plugin's resource that carries its number.
    fn given<E>(
        &self,
        mut store: impl wasmtime::AsContextMut<Data = State>,
        given: Result<Result<Vec<Carried>, String>, E>,
        results: &mut [Val],
    ) -> wasmtime::Result<()> {
        let interface = &self.interface;
        let given = given
            .unwrap_or_else(|_| Err(format!("nothing provides `{interface}` here")))
            .map_err(wasmtime::Error::msg)?;
        let mut taken = Vec::new();
        for (slot, carried) in results.iter_mut().zip(given) {
            *slot = carried.into_val(&mut |made| {
                let (id, resource) = match made {
                    crate::provided::Making::Held { id, resource, .. } => (id, resource),
                    crate::provided::Making::Lines(lines) => return lines.given(&mut store),
                };
                taken.push(id);
                let ty = crate::provided::resource_type(interface, &resource);
                let held = ResourceDynamic::new_own(id, ty);
                Ok(Val::Resource(held.try_into_resource_any(&mut store)?))
            })?;
        }
        let mut store = store.as_context_mut();
        let mut held = store.data_mut().held.lock().unwrap();
        held.extend(taken.into_iter().map(|id| (interface.clone(), id)));
        Ok(())
    }
}

/// Holds what `compiled` imports to what the host offers: an import the
/// host does not have, or has with another type, is said. A component
/// that asks for less than is offered is taken.
pub fn offered(compiled: &Compiled) -> Result<(), String> {
    let said = |error: wasmtime::Error| format!("{error:#}");
    // (An interface another extension provides is linked whatever it is:
    // its provider's is held to it as each call is made.)
    let linker = linker(&compiled.engine, &compiled.component, |_| true).map_err(said)?;
    (linker.instantiate_pre(&compiled.component))
        .map(drop)
        .map_err(said)
}

/// The plugin `compiled` in a store of its own, given `wasi` and `asks`,
/// its tasks started; `wake` wakes the page when its future is to be
/// polled, and `failed` is told what it said if it traps.
pub fn instantiate(
    compiled: &Compiled,
    wasi: WasiCtx,
    uses: Uses,
    asks: Asks,
    limits: Limits,
    wake: Wake,
    failed: Failure,
) -> wasmtime::Result<Rc<Loaded>> {
    let linker = linker(&compiled.engine, &compiled.component, |interface| {
        uses.provided(interface)
    })?;
    let left = Arc::new(Mutex::new(Left::default()));
    let held = Arc::new(Mutex::new(HashSet::new()));
    let laid_out = LaidOut::default();
    let mut store = Store::new(
        &compiled.engine,
        State {
            wasi,
            table: ResourceTable::new(),
            left: left.clone(),
            limits: StoreLimitsBuilder::new().memory_size(limits.memory).build(),
            owned: Owned::default(),
            theme: (asks.theme.as_ref()).map(|theme| (theme.feed.clone(), theme.path.clone())),
            sessions: asks.sessions.is_some(),
            modal: asks.modal.is_some(),
            workspace: (asks.workspace.as_ref()).map(|workspace| workspace.feed.clone()),
            cursored: HashSet::new(),
            jobs: 0,
            uses,
            held: held.clone(),
            laid_out: laid_out.clone(),
            agent_program: asks.agent_program.clone(),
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
                // go on.
                plugin.events().call_tasks(accessor).await?;
                // The calls go on side by side, each taken as it is asked.
                let mut under_way = futures::stream::FuturesUnordered::new();
                std::future::poll_fn(|context| {
                    loop {
                        if let Poll::Ready(job) = Pin::new(&mut Next(taken.clone())).poll(context) {
                            under_way.push(job(&plugin, accessor));
                            continue;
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
    });
    let loaded = Rc::new(Loaded {
        driving: RefCell::new(Some(driving)),
        jobs,
        left,
        asks,
        watchdog: Watchdog::over(compiled.engine.clone(), limits.call),
        woken: Arc::new(Woken {
            asked: AtomicBool::new(false),
            polled: AtomicBool::new(false),
            page: wake,
            thread: std::thread::current(),
        }),
        began,
        failed,
        polling: Cell::new(false),
        effects_wait: Cell::new(false),
        layout_work: Cell::new(false),
        over: RefCell::default(),
        cursored: RefCell::default(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_a_plugin_listens_for_is_one_the_layer_dispatches() {
        use horizon_ui::blitz_traits::events::DomEventKind;
        use std::str::FromStr;
        for name in EVENTS {
            assert!(DomEventKind::from_str(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn uses_names_an_interface_whole_or_one_thing_of_it() {
        let uses = Uses::new(vec![
            "workspace".to_string(),
            "session-control.show".to_string(),
        ])
        .unwrap();
        assert!(uses.allows("workspace", "workspace"));
        assert!(uses.allows("workspace", "set-cursor"));
        assert!(uses.allows("session-control", "show"));
        assert!(!uses.allows("session-control", "terminate"));
        assert!(!uses.allows("theme", "theme"));
        assert!(!Uses::default().allows("modal", "modal"));
        // What the host has not is refused, an interface or a thing of one.
        for name in [
            "clipboard",
            "sessions",
            "workspace.focus",
            "session-control.show.now",
        ] {
            assert!(Uses::new(vec![name.to_string()]).is_err(), "{name}");
        }
    }

    /// What the host says of a component written as text.
    fn offered_to(name: &str, component: &str) -> Result<(), String> {
        let file = std::env::temp_dir().join(format!(
            "horizon-offered-{name}-{}.wasm",
            std::process::id()
        ));
        std::fs::write(&file, wat::parse_str(component).unwrap()).unwrap();
        let compiled = compile(&file);
        let _ = std::fs::remove_file(&file);
        offered(&compiled.unwrap_or_else(|error| panic!("{error}")))
    }

    #[test]
    fn what_a_component_imports_is_held_to_what_the_host_offers() {
        // Less than is offered: one function of one interface.
        let fewer = r#"(component
            (import "horizon:ui/desktop" (instance
                (export "open-url" (func (param "url" string))))))"#;
        assert_eq!(offered_to("fewer", fewer), Ok(()));

        // A function the host has with another type.
        let retyped = r#"(component
            (import "horizon:ui/desktop" (instance
                (export "open-url" (func (param "url" u32))))))"#;
        let said = offered_to("retyped", retyped).unwrap_err();
        assert!(said.contains("`open-url` has the wrong type"), "{said}");
        assert!(said.contains("expected `string` found `u32`"), "{said}");

        // A function the host does not have, and an interface it does not.
        let missing = r#"(component
            (import "horizon:ui/desktop" (instance
                (export "open-elsewhere" (func (param "url" string))))))"#;
        let said = offered_to("missing", missing).unwrap_err();
        assert!(said.contains("open-elsewhere"), "{said}");
        let unknown = r#"(component
            (import "horizon:ui/no-such" (instance
                (export "anything" (func)))))"#;
        let said = offered_to("unknown", unknown).unwrap_err();
        assert!(said.contains("horizon:ui/no-such"), "{said}");
    }
}
