//! The shell around the views: the tab strip, the active tab's panes in
//! their splits, workspace mode, and the palette of commands.
//!
//! The model is `horizon-workspace`'s:
//! every operation here is one of its operations, and what is on screen
//! follows it. A pane's element is made once, when the model first has the
//! pane, and lives until the model lets the pane go. Splitting, closing,
//! resizing and changing tab change only the boxes around it.
//!
//! A pane shows a terminal, an agent, a Markdown file, a page of the
//! project wiki, the theme settings, or a plugin's view (the board's task
//! list, or one task's thread). Creating one asks which,
//! in a shell with an agent runtime; a Markdown file is opened by naming
//! it (`horizon new markdown <path>`), and a thread from the list.
//!
//! Closing a pane lets go of its view and keeps its session, which the
//! session manager lists and puts back in a pane; a session ends when it
//! is terminated, or when the shell in it goes.

use horizon_ui::Accessor;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use horizon_config::RawConfig;
use horizon_terminal_core::{TerminalNotification, TerminalUpdate};
use horizon_theme_css::{Theme, themed};
use horizon_ui::{El, each_layout, el, relayout};
use horizon_ui::{Owner, Setter, Stored, effect, memo, signal};
use horizon_workspace::title::derive_session_title;
use horizon_workspace::{PaneId, SessionId, SessionKind, Side, SplitAxis, Workspace};

use crate::board;
use crate::plugin::Plugin;
use crate::plugin_host::OpenUrl;
use crate::terminal::plugin::TerminalPlugin;
use crate::terminal::{Session, Terminal};
use crate::wake::Wake;
use held::Held;

mod activity;
mod arrangement;
mod chooser;
mod commands;
mod control;
mod extension_calls;
mod extensions;
mod finder;
pub(crate) mod held;
mod hints;
mod hosted;
mod instances;
mod keymap;
mod keys;
mod layouts;
mod lent_cursor;
mod links;
mod move_to;
mod moving;
mod naming;
mod over;
mod palette;
mod plugins;
mod reload;
mod session_feed;

pub(crate) mod styles {
    horizon_ui::css_module! {"
    /* The workspace over the status bar at the bottom of the window. */
    .window { display: flex; flex-direction: column; height: 100%; }
    .status-place { flex: none; }
    .workspace { position: relative; display: flex; flex-direction: column; flex: 1;
                 min-height: 0;
                 box-sizing: border-box; padding: var(--u8);
                 outline: none; background: var(--background); color: var(--text);
                 font-family: var(--font-family); font-size: var(--body-size);
                 line-height: var(--body-line);
        &.resizing { user-select: none; }
        &.moving { user-select: none; cursor: grabbing; }

        /* A tab group: its strip above, with no frame of its own, and the
           tab it shows in a card under it. The tabs share the strip's
           width, a little apart; those not shown are their words, a faint
           line between two of them, and the one shown is outlined. The
           line where a tab or a view moving would go is drawn between
           two of them, clear of the outline. */
        .tabs { flex: none; display: flex; gap: var(--u4); padding: 0 0 var(--u4); }
        .tab-label { position: relative; flex: 1; min-width: 0; display: flex;
                     padding: 0 var(--u4) 0 var(--u8);
                     border: var(--line) solid transparent; border-radius: var(--radius);
                     font-size: var(--body-size); line-height: calc(var(--u4) * 6);
                     color: var(--text-muted); cursor: pointer; }
        .tab-label:not(.active) + .tab-label:not(.active) {
            border-left-color: var(--border-subtle); border-radius: 0; }
        .tab-label.active { border-color: var(--border); color: var(--text); }
        .tab-label.active.focused { border-color: var(--accent); }
        .tab-label .title { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap;
                            text-overflow: ellipsis; }
        .tab-label .close { flex: none; width: var(--u16); text-align: center; border-radius: var(--radius);
                            opacity: 0; }
        .tab-label:hover .close { opacity: 1; }
        .tab-label .close:hover { background: var(--hover); }
        .tabs.cursor .tab-label.active { background: var(--selection); border-color: var(--accent); }
        .tabs.drop { border-radius: var(--radius); background: var(--selected); }
        .tab-label.cursor { background: var(--selection); }
        .tab { flex: 1; min-height: 0; display: flex; }
        .group { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; }
        .shown-tab { flex: 1; min-width: 0; min-height: 0; display: flex; overflow: hidden;
                     box-sizing: border-box; padding: var(--u2);
                     border: var(--line) solid var(--border); border-radius: var(--radius-large);
                     background: var(--background); }

        /* Cards apart by a gap; the panes of a split in a tab by a line: a
           boundary that is its line alone, taken by its grip, as wide to
           take as a gap is and over the panes on either side. */
        .split { flex: 1; min-width: 0; min-height: 0; display: flex; }
        .split.down { flex-direction: column; }
        .cell { flex-shrink: 1; flex-basis: 0; min-width: 0; min-height: 0; display: flex; }
        .divider { flex: none; }
        .split.across > .divider { width: var(--u8); cursor: col-resize; }
        .split.down > .divider { height: var(--u8); cursor: row-resize; }
        .split.in-tab > .divider { position: relative; }
        .split.in-tab.across > .divider { width: 0; border-left: var(--line) solid var(--border); }
        .split.in-tab.down > .divider { height: 0; border-top: var(--line) solid var(--border); }
        .split.in-tab > .divider > .grip { position: absolute; z-index: 2; }
        .split.in-tab.across > .divider > .grip {
            top: 0; bottom: 0; left: calc((var(--u2) + var(--line)) * -1);
            right: calc(var(--u2) * -1); }
        .split.in-tab.down > .divider > .grip {
            left: 0; right: 0; top: calc((var(--u2) + var(--line)) * -1);
            bottom: calc(var(--u2) * -1); }

        /* A pane: a card of its own in no group, and so is a tab that is one
           pane. The focus is its line in the accent; in workspace mode every
           pane is veiled, the cursor's in the accent. What it shows is kept
           in from its rounded corners. */
        .pane { position: relative; flex: 1; min-width: 0; min-height: 0;
                box-sizing: border-box; display: flex; flex-direction: column;
                overflow: hidden; padding: var(--u4); border: var(--line) solid var(--border);
                border-radius: var(--radius-large); background: var(--background); }
        .pane.focused { border-color: var(--accent); }
        .shown-tab.alone { padding: 0; border: none; border-radius: 0; background: transparent; }
        /* The panes of a split in a tab are parts of its card, with no line
           of their own: the card's and the boundaries' are theirs. The
           focus is drawn just outside the pane, over the line there -- the
           card's at its edge, a boundary's beside it -- the same width
           and so on it at any display scale; rounded at the card's
           corners. What a pane shows is kept in from a boundary as a gap
           keeps it. */
        .shown-tab.parted { padding: 0; overflow: visible; }
        .pane.part { border: none; border-radius: 0; background: transparent;
                     padding: calc(var(--u4) + var(--u2) + var(--line)); }
        .pane.part.focused { z-index: 1; outline: var(--line) solid var(--accent); }
        .pane.part.edge-top { padding-top: var(--u4); }
        .pane.part.edge-right { padding-right: var(--u4); }
        .pane.part.edge-bottom { padding-bottom: var(--u4); }
        .pane.part.edge-left { padding-left: var(--u4); }
        .pane.part.edge-top.edge-left {
            border-top-left-radius: calc(var(--radius-large) - var(--line)); }
        .pane.part.edge-top.edge-right {
            border-top-right-radius: calc(var(--radius-large) - var(--line)); }
        .pane.part.edge-bottom.edge-left {
            border-bottom-left-radius: calc(var(--radius-large) - var(--line)); }
        .pane.part.edge-bottom.edge-right {
            border-bottom-right-radius: calc(var(--radius-large) - var(--line)); }
        .pane > * { flex: 1; min-height: 0; }
        .pane > .veil { position: absolute; left: 0; top: 0; right: 0; bottom: 0; z-index: 50;
                        background: var(--background); opacity: 0.5; pointer-events: none; }
        .pane.cursor > .veil { background: var(--accent); opacity: 0.15; }
        .pane > .lifted { position: absolute; left: 0; top: 0; right: 0; bottom: 0; z-index: 55;
                          background: var(--background); opacity: 0.5; pointer-events: none; }
        /* Where a view moving would go: a line on the side of a pane it
           would go beside, or between two tabs' labels. */
        .landing { position: absolute; z-index: 55; background: var(--accent);
                   pointer-events: none; }
        .landing.to-left { left: 0; top: 0; bottom: 0; width: var(--line-strong); }
        .landing.to-right { right: 0; top: 0; bottom: 0; width: var(--line-strong); }
        .landing.to-top { left: 0; right: 0; top: 0; height: var(--line-strong); }
        .landing.to-bottom { left: 0; right: 0; bottom: 0; height: var(--line-strong); }
        .tab-label > .landing.to-left {
            left: calc((var(--u2) + var(--line) + var(--line-strong) / 2) * -1); }
        .tab-label > .landing.to-right {
            right: calc((var(--u2) + var(--line) + var(--line-strong) / 2) * -1); }

        /* A pane's tag: its name between the mark it is taken by and the
           button it is closed with, in its corner, while the pointer is
           over the pane or in workspace mode. */
        .pane > .tag { position: absolute; top: var(--u4); right: var(--u4); z-index: 56;
                       flex: none; display: flex; align-items: center; gap: var(--u4);
                       max-width: 50%; padding: 0 var(--u2) 0 var(--u4);
                       border: var(--line) solid var(--border-subtle); border-radius: var(--radius);
                       background: var(--band); font-size: var(--meta-size);
                       line-height: var(--meta-line); color: var(--text-muted);
                       white-space: nowrap; overflow: hidden; cursor: grab; opacity: 0; }
        /* (It takes a press while it does not show too: the pointer is over
           the pane, and it shows, wherever it can be pressed.) */
        .pane:hover > .tag, .pane > .tag.in-mode { opacity: 1; }
        .pane:hover > .tag.away, .pane > .tag.away { opacity: 0; pointer-events: none; }
        .tag > .tag-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
        .tag:hover { color: var(--text); }
        .tag > .tag-close { flex: none; width: var(--u16); text-align: center;
                            border-radius: var(--radius); cursor: pointer; }
        .tag > .tag-close:hover { background: var(--hover); }

        .carried { position: absolute; z-index: 200; padding: var(--u4) var(--u8);
                   font-size: var(--meta-size); line-height: var(--meta-line);
                   white-space: nowrap; pointer-events: none; }
        .carried.hidden { display: none; }
        .empty { flex: 1; display: flex; align-items: center; justify-content: center;
                 color: var(--text-muted); outline: none; }
        /* What a workspace with no tab shows: the views a tab can show, to
           search and pick from, framed as a card is. */
        .choices { width: 380px; display: flex; overflow: hidden;
                   border: var(--line) solid var(--border); border-radius: var(--radius-large);
                   background: var(--background); color: var(--text); }
        .choices > .picker { width: 100%; max-height: 320px; }

        /* What is over the workspace: a dialog, over all of it. */
        .over-workspace { z-index: 100; }
        .sheet { display: flex; }
        .picker { width: 560px; max-height: 400px; }
    }
"}
}

/// The page's style sheet: the theme's alone. A view's own comes with
/// the view (`horizon_ui::css_module!`).
pub fn css() -> &'static str {
    horizon_theme_css::CSS
}

pub use keymap::Keymap;

/// A session the model has just made, to start. A terminal's shell
/// begins where the terminal it was made from is, or in a directory named
/// for it; an agent works in the directory named.
pub struct Starting {
    pub session: SessionId,
    pub from: Option<SessionId>,
    pub directory: Option<PathBuf>,
    /// What the session's client gives it as instructions (ACP's
    /// `systemPrompt`): an agent session the board starts for a task.
    pub instructions: Option<String>,
    /// Its built-in tools limited to those that change nothing.
    pub read_only_tools: bool,
}

use horizon_theme::spec::{FONT_SIZE_STEP, MAX_FONT_SIZE, MIN_FONT_SIZE};

/// Hands a notification a program in a terminal session asked for to the
/// desktop.
pub type Notify = Rc<dyn Fn(SessionId, TerminalNotification)>;

/// Starts a terminal session.
pub type Spawn = Box<dyn Fn(Starting) -> Session>;

/// What is done on the UI thread with what a thread came back with.
type Arrived = Box<dyn FnOnce(Shell) + Send>;

/// What `Reload Terminal Runtime` does with the runtime: has it hand its
/// terminals to its next image, and attaches to every terminal it then
/// runs. Called off the UI thread.
pub type ReloadTerminals = Arc<
    dyn Fn() -> Result<Vec<(uuid::Uuid, horizon_shell_runtime::TerminalSessionHandle)>, String>
        + Send
        + Sync,
>;

/// The runtime being ended and started again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reloading {
    Terminals,
}

/// Writes a theme's seed where the configuration is kept, and says where.
pub type SaveTheme = Rc<dyn Fn(&horizon_theme::seed::Seed) -> Result<PathBuf, String>>;

/// Keeps the model for the next run.
pub type Save = Box<dyn FnMut(&Workspace)>;

/// Reads the extensions, off the UI thread: the files the configuration
/// names, then the shell's own (`extension::load_all`).
pub type ReadExtensions =
    Arc<dyn Fn(&[String], &[PathBuf]) -> Vec<Arc<crate::extension::Extension>> + Send + Sync>;

/// Reads the configuration again.
pub type Reload = Box<dyn Fn() -> Result<RawConfig, String>>;

/// What the shell opens with.
pub struct Opening {
    /// The configuration: the theme, the font and its size, the chords.
    pub config: RawConfig,
    /// What `Reload Config` reads the configuration with.
    pub reload: Option<Reload>,
    pub model: Workspace,
    /// The sessions of `model` that are running already.
    pub sessions: Vec<(SessionId, Session)>,
    /// Hands a URL to the desktop: a link in a document that is not a
    /// file.
    pub open_url: Option<OpenUrl>,
    /// Posts a desktop notification: without it none is posted.
    pub notify: Option<Notify>,
    /// The agent's program, for the extension that is its client.
    pub agent_program: Option<Arc<crate::agent_program::AgentProgram>>,
    pub reload_terminals: Option<ReloadTerminals>,
    /// The board's store, in place of the one of the project a board pane
    /// is opened in: a test's.
    pub board: Option<board::Source>,
    /// Writes a theme's seed to the config file, in place of
    /// `horizon-theme`'s own writing of it: a test's.
    pub save_theme: Option<SaveTheme>,
    /// Told the model whenever it has changed, to keep it for the next
    /// run.
    pub save: Option<Save>,
    /// The components of the extensions that come with the shell
    /// (`extension::own`), beside the ones the configuration names.
    pub extensions: Vec<PathBuf>,
    /// Reads them, in place of `extension::load_all`: a test's, to hold
    /// the reading until it lets it go.
    pub read_extensions: Option<ReadExtensions>,
}

impl Default for Opening {
    /// One terminal, kept nowhere, with no configuration.
    fn default() -> Self {
        Self {
            config: RawConfig::default(),
            reload: None,
            model: Workspace::mvp(),
            sessions: Vec::new(),
            open_url: None,
            notify: None,
            agent_program: None,
            reload_terminals: None,
            board: None,
            save_theme: None,
            save: None,
            extensions: Vec::new(),
            read_extensions: None,
        }
    }
}

/// How a session not yet started is to begin.
#[derive(Default)]
struct Start {
    /// The session it was made from.
    from: Option<SessionId>,
    directory: Option<PathBuf>,
    /// Instructions its client gives it (ACP's `systemPrompt`).
    instructions: Option<String>,
    /// What it is first told.
    prompt: Option<String>,
}

impl Start {
    fn within(directory: PathBuf) -> Self {
        Self {
            directory: Some(directory),
            ..Self::default()
        }
    }
}

/// Where a new pane goes: a new tab, or beside what the cursor is on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Placement {
    NewTab,
    Split(Side),
}

/// The list over everything, when one is open.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Modal {
    Palette,
    /// Which view the new pane at this place shows.
    Chooser(Placement),
    /// Which file the new pane of this extension at this place is made
    /// on.
    /// The file a new pane of an extension's view is made on: the
    /// extension and the view.
    Finder(&'static str, &'static str, Placement),
    /// A view an extension put there (`horizon:ui/modal`): this one of
    /// those it has been asked for.
    Extension(u64),
    /// Which of the configuration's layouts to put the workspace in.
    Layouts,
    /// Which tab the pane the cursor is on is moved to.
    MoveTo,
}

/// A list over everything is what it is: another is another list.
impl horizon_ui::Keyed for Modal {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

/// A view an extension has over the workspace.
struct Over {
    /// Which of those asked for it is.
    asked: u64,
    /// What holds the instance of the extension whose view it is, while
    /// it is there.
    _held: Option<instances::Hold>,
    view: El,
    /// The sheet made around it.
    sheet: El,
    /// Told once the view is there no longer.
    closed: crate::plugin_host::ModalClosed,
}

/// A pane on the page, made once for each pane of the model (and again
/// as it is asked to be, `remake_pane`): what it made ends with it.
#[derive(Clone)]
struct PaneView {
    id: PaneId,
    element: El,
    terminal: Option<(SessionId, Terminal)>,
    /// The plugin a plugin view shows.
    plugin: Option<plugins::Shown>,
    /// The edges of its tab's card it is at, where it is a part of a split
    /// tab (`arrangement`): told the pane itself, as what it is drawn by.
    set_place: Setter<Option<arrangement::Edges>>,
}

/// A pane of the model, and how many times its view was made again: what
/// a pane's view is made for (`PaneView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PaneEntry {
    pane: PaneId,
    made: u32,
}

impl horizon_ui::Keyed for PaneEntry {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

/// What the shell keeps beside the model.
struct Kept {
    /// The panes' views, as the model has the panes.
    views: std::cell::OnceCell<Accessor<Vec<PaneView>>>,
    /// The panes' views as made so far (`reconcile`, `arrangement`): what
    /// is read of them, since it may be read while the page is laid out,
    /// when no view can be made.
    made: RefCell<Vec<PaneView>>,
    /// Each tab group's strip, as made: where a view moved with the
    /// pointer would be a new tab.
    strip_elements: RefCell<Vec<(horizon_workspace::types::TabGroupId, El)>>,
    /// The tabs' labels on the page, by their group and place in its
    /// strip: where a view moving can go.
    tab_labels: RefCell<Vec<(El, horizon_workspace::types::TabGroupId, usize)>>,
    /// The sessions of the model, whether a pane shows them or not:
    /// closing a pane lets go of its view and keeps its session.
    sessions: Held<TerminalPlugin>,
    /// How the sessions made and not yet started are to begin.
    starting: RefCell<HashMap<SessionId, Start>>,
    keymap: RefCell<Keymap>,
    spawn: Spawn,
    reload: Option<Reload>,
    /// The font size the configuration gives: what `Reset Font Size`
    /// goes back to.
    configured_size: Cell<f32>,
    waker: RefCell<Option<Waker>>,
    /// The same, for what wakes the page from another thread.
    wake: Wake,
    open_url: OpenUrl,
    notify: Option<Notify>,
    agent_program: Option<Arc<crate::agent_program::AgentProgram>>,
    reload_terminals: Option<ReloadTerminals>,
    reloading: Cell<Option<Reloading>>,
    /// The agent sessions this shell started that the agent has not named
    /// yet, with the control plane's answers waiting for the name.
    unnamed: RefCell<HashMap<SessionId, Vec<naming::Awaiting>>>,
    /// The components of the extensions that come with the shell.
    own_extensions: Vec<PathBuf>,
    /// What reads the extensions.
    read_extensions: ReadExtensions,
    /// The extensions in use for now from files `horizon extension use`
    /// named, by their names: each in place of the one of its name until
    /// it is reset.
    tried_extensions: RefCell<Vec<(&'static str, PathBuf)>>,
    /// The extensions have been read, since the shell was started.
    extensions_read: Cell<bool>,
    /// The extensions whose components are watched.
    watched: RefCell<Vec<extensions::Watched>>,
    /// What plugins are told the workspace's sessions are.
    sessions_feed: Arc<crate::plugin_host::SessionsFeed>,
    /// What plugins are told the workspace's focus and cursor are.
    workspace_feed: Arc<crate::plugin_host::WorkspaceFeed>,
    /// Where the status bar is shown, and what shows it (`hints`).
    status_place: Cell<Option<El>>,
    status_bar: RefCell<Option<hints::Shown>>,
    /// The view an extension has over the workspace, and how many were
    /// asked for.
    over: RefCell<Option<Over>>,
    over_asked: Cell<u64>,
    /// The list a workspace with no tab shows, while it has none.
    choices: Cell<Option<El>>,
    /// The extensions carrying out commands of their own.
    /// The names of commands the configuration binds that were said to
    /// name none, once each.
    said_unknown: RefCell<HashSet<String>>,
    /// Each extension's instance, by its name (`instances`).
    instances: RefCell<HashMap<&'static str, Rc<instances::Instance>>>,
    /// The instances made for extensions' calls, until each is done.
    /// The instances of the extensions that provide interfaces to others,
    /// while something keeps each (`crate::provided`).
    providing: RefCell<Vec<extension_calls::Providing>>,
    /// The sessions extensions host that are being resumed for the
    /// workspace.
    resuming: RefCell<HashSet<SessionId>>,
    /// The sessions extensions host that would not resume: not tried again
    /// until a pane of one is made.
    unreachable: RefCell<HashSet<SessionId>>,
    /// The sessions extensions host that the workspace keeps.
    hosted: RefCell<HashMap<SessionId, hosted::Hosted>>,
    /// The answers awaited from hosting extensions.
    hosting: RefCell<Vec<hosted::Answering>>,
    /// What the sessions the board views name are doing: every board view
    /// is given it.
    board_activity: Accessor<HashMap<SessionId, crate::board::activity::BoardSessionActivity>>,
    set_board_activity: Setter<HashMap<SessionId, crate::board::activity::BoardSessionActivity>>,
    board: Option<board::Source>,
    /// The configuration in use: what a theme's seed is read from, and
    /// what one being edited replaces the theme of.
    config: RefCell<RawConfig>,
    /// Whether `startup_layout` has been put in, once the extensions were
    /// read.
    startup_layout_applied: Cell<bool>,
    save_theme: Option<SaveTheme>,
    /// What threads came back with, to take in on the UI thread.
    arrived: Arc<Mutex<Vec<Arrived>>>,
    owner: Owner,
}

/// The workspace's state and what it does, for the workspace's own parts
/// (the arrangement of the panes, the lists over it, the palette): they
/// are given it whole, as Solid's components are given a context. What a
/// component (`horizon-components`) is given is its props, never this.
#[derive(Clone, Copy)]
pub struct Shell {
    pub model: Accessor<Workspace>,
    pub set_model: Setter<Workspace>,
    /// The colors, the font and its size, for every view.
    pub theme: Accessor<Theme>,
    pub set_theme: Setter<Theme>,
    /// Workspace mode: keys are the shell's, not the focused view's.
    mode: Accessor<bool>,
    /// The pane commands act on: the mode's cursor, and outside the mode
    /// the pane with the focus.
    cursor: Accessor<Option<PaneId>>,
    modal: Accessor<Option<Modal>>,
    set_modal: Setter<Option<Modal>>,
    /// The extensions' views that hold workspace mode's cursor, and the
    /// cursor of the one with the focus, shown (`lent_cursor`).
    held: Accessor<Vec<lent_cursor::Held>>,
    set_held: Setter<Vec<lent_cursor::Held>>,
    lent: Accessor<Option<lent_cursor::Lent>>,
    set_lent: Setter<Option<lent_cursor::Lent>>,
    /// The boundary being dragged.
    resizing: Accessor<Option<arrangement::Resize>>,
    set_resizing: Setter<Option<arrangement::Resize>>,
    /// The view being moved with the pointer.
    moving: Accessor<Option<moving::Moving>>,
    set_moving: Setter<Option<moving::Moving>>,
    /// How many times each pane's view was made again (`remake`).
    set_remade: Setter<HashMap<PaneId, u32>>,
    /// How many times the status bar was asked to be shown again
    /// (`hints`).
    status_asked: Accessor<u32>,
    set_status_asked: Setter<u32>,
    kept: Stored<Rc<Kept>>,
    root: El,
}

impl Shell {
    fn kept(&self) -> Rc<Kept> {
        self.kept.with(Rc::clone)
    }

    /// Changes the model, then brings the panes, the sessions and the
    /// focus to it.
    fn change(&self, change: impl FnOnce(&mut Workspace)) {
        self.set_model.update(change);
        self.reconcile();
        self.focus_active();
    }

    /// [`change`](Self::change) that leaves the focus where it is: under
    /// an open list.
    fn model_changed(&self, change: impl FnOnce(&mut Workspace)) {
        self.set_model.update(change);
        self.reconcile();
    }

    /// Opens a list over everything, empty of what was typed before.
    fn open(&self, modal: Modal) {
        self.set_modal.set(Some(modal));
    }

    /// Makes the views of the panes the model has and has not had views
    /// made for, lets go of those of the panes it no longer has, and ends
    /// the sessions it no longer has. Doing it again changes nothing.
    fn reconcile(&self) {
        let kept = self.kept();
        *kept.made.borrow_mut() = self.views().get_untracked();
        let sessions: HashSet<SessionId> = self.model.with_untracked(|model| {
            (model.session_summaries().iter())
                .map(|session| session.id)
                .collect()
        });
        kept.sessions.keep_only(&sessions);
        self.keep_hosted_sessions(&sessions);
        self.forget_unnamed(&sessions);
    }

    /// The panes' views, as the model has the panes.
    fn views(&self) -> Accessor<Vec<PaneView>> {
        *self.kept().views.get().expect("the panes' views")
    }

    /// The view of `pane`, where it has been made.
    fn view_of(&self, pane: PaneId) -> Option<PaneView> {
        (self.kept().made.borrow().iter())
            .find(|view| view.id == pane)
            .cloned()
    }

    /// Makes the views of `panes` again, as the model has them now.
    fn remake(&self, panes: &[PaneId]) {
        self.set_remade.update(|remade| {
            for pane in panes {
                *remade.entry(*pane).or_default() += 1;
            }
        });
    }

    /// The view of `id`, made for the session the model has it show.
    fn pane(&self, id: PaneId) -> PaneView {
        let session = self.model.with_untracked(|model| {
            (model.pane_session_id(id))
                .and_then(|session| Some((model.session_kind(session)?, session)))
        });
        self.pane_for(id, session)
    }

    fn pane_for(&self, id: PaneId, session: Option<(SessionKind, SessionId)>) -> PaneView {
        let (shell, kept) = (*self, self.kept());
        let mut terminal = None;
        let mut shown_plugin = None;
        let (place, set_place) = signal(None::<arrangement::Edges>);
        let start = |session| {
            kept.starting
                .borrow_mut()
                .remove(&session)
                .unwrap_or_default()
        };
        // (Made under what `map_keyed` made it under, and not followed.)
        let element = horizon_ui::untrack(|| {
            let content = match session {
                Some((SessionKind::Terminal, session_id)) => {
                    let running = kept.sessions.borrow().get(&session_id).cloned();
                    let session = running.unwrap_or_else(|| {
                        let start = start(session_id);
                        // The terminal runtime knows its own sessions only.
                        let from =
                            (start.from).filter(|from| kept.sessions.borrow().contains_key(from));
                        let session = Rc::new((kept.spawn)(Starting {
                            session: session_id,
                            from,
                            directory: start.directory,
                            instructions: None,
                            read_only_tools: false,
                        }));
                        (kept.sessions.borrow_mut()).insert(session_id, session.clone());
                        session
                    });
                    if let Some(waker) = kept.waker.borrow().clone() {
                        session.set_waker(waker);
                    }
                    let (root, view) = TerminalPlugin {
                        session,
                        look: Accessor::from(move || shell.theme.with(Theme::terminal)),
                        open_link: Some(Rc::new(move |link: &str| shell.follow_link(link))),
                    }
                    .view_keeping();
                    terminal = Some((session_id, view));
                    let (plugin, _) = plugins::Shown::built_in(TerminalPlugin::NAME, root);
                    shown_plugin = Some(plugin);
                    root
                }
                Some((kind @ SessionKind::Hosted(_), session_id)) => {
                    let begins = kept.starting.borrow_mut().remove(&session_id);
                    match self.hosted_pane(id, kind, session_id, begins) {
                        Some((root, plugin)) => {
                            shown_plugin = Some(plugin);
                            root
                        }
                        None => el("div").class(styles::EMPTY).attr("tabindex", "0").text(
                            match self.extensions_read() {
                                true => "Starting the session.",
                                false => "Reading the agent's extension.",
                            },
                        ),
                    }
                }
                None => {
                    let shown = (self.model).with_untracked(|model| model.pane_plugin(id).cloned());
                    let (_, named) = signal(Vec::new());
                    let mounted = shown.and_then(|shown| self.mount_plugin(id, &shown, named));
                    match mounted {
                        Some((root, plugin)) => {
                            shown_plugin = Some(plugin);
                            root
                        }
                        // (An extension's pane kept from the last run is
                        // made again when the extensions have been read.)
                        None => el("div").class(styles::EMPTY).attr("tabindex", "0").text(
                            match self.extensions_read() {
                                true => "This view's plugin is not here.",
                                false => "Reading this view's plugin.",
                            },
                        ),
                    }
                }
            };
            el("div")
                // The focused pane's border is the theme's quiet line; in
                // workspace mode the cursor's is the accent, and every
                // pane is veiled.
                .class(styles::PANE)
                .class(move || place.get().map(|_| styles::PART))
                .class(move || place.get().filter(|at| at.top).map(|_| styles::EDGE_TOP))
                .class(move || (place.get().filter(|at| at.right)).map(|_| styles::EDGE_RIGHT))
                .class(move || (place.get().filter(|at| at.bottom)).map(|_| styles::EDGE_BOTTOM))
                .class(move || place.get().filter(|at| at.left).map(|_| styles::EDGE_LEFT))
                .class(move || {
                    // (While a view's cursor is shown, the pane the view
                    // is in keeps the focus's line: the keys are its.)
                    if shell.lent_shown() {
                        return match shell.lent_cursor_on(id) {
                            true => Some(styles::CURSOR),
                            false => shell.lent_from(id).then_some(styles::FOCUSED),
                        };
                    }
                    match (shell.cursor.get() == Some(id), shell.mode.get()) {
                        (true, true) => Some(styles::CURSOR),
                        (true, false) => Some(styles::FOCUSED),
                        (false, _) => None,
                    }
                })
                .on("pointerdown", move |_| shell.pane_pressed(id))
                .child(content)
                .when(move || shell.veiled(id), || el("div").class(styles::VEIL))
                // Where a view moving would go beside it: a line on that side.
                .when(
                    move || shell.drop_side(id).is_some(),
                    move || {
                        el("div").class(styles::LANDING).class(move || {
                            shell.drop_side(id).map(|side| match side {
                                Side::Left => styles::TO_LEFT,
                                Side::Right => styles::TO_RIGHT,
                                Side::Up => styles::TO_TOP,
                                Side::Down => styles::TO_BOTTOM,
                            })
                        })
                    },
                )
                // (Faded by what is over it, not by its own opacity: a pane
                // made a stacking context and back is not hit as it was.)
                .when(
                    move || shell.is_moving(id),
                    || el("div").class(styles::LIFTED),
                )
                .child(moving::tag(shell, id))
        });
        // (Placed where the panes are arranged, it is taken out with it.)
        horizon_ui::on_cleanup(move || element.remove());
        PaneView {
            id,
            element,
            terminal,
            plugin: shown_plugin,
            set_place,
        }
    }

    /// A press in a pane takes the focus there, out of workspace mode if
    /// it is on.
    fn pane_pressed(&self, id: PaneId) {
        let (mode, active) = self
            .model
            .with_untracked(|model| (model.is_workspace_mode_active(), model.is_active_pane(id)));
        if mode {
            self.set_model.update(|model| {
                model.commit_workspace_mode_to(id);
                model.activate_pane(id);
            });
        } else if !active {
            self.set_model.update(|model| {
                model.activate_pane(id);
            });
        }
    }

    /// Gives the keys to the view of the pane the model has active: the
    /// first thing in it that takes focus. In workspace mode, and with no
    /// pane, they go to the shell itself.
    fn focus_active(&self) {
        let pane = self.model.with_untracked(|model| {
            (!model.is_workspace_mode_active())
                .then(|| model.cursor_pane_id())
                .flatten()
        });
        let element = pane
            .and_then(|id| self.view_of(id))
            .map(|view| view.element);
        // (With no pane, the list the workspace shows has the keys.)
        let choices = (self.model)
            .with_untracked(Workspace::is_empty)
            .then(|| self.kept().choices.get())
            .flatten();
        match (element, choices) {
            (Some(element), _) => element.focus_within(),
            (None, Some(choices)) => choices.focus_within(),
            (None, None) => self.root.focus(),
        };
    }

    /// Takes in what the sessions reported since the last layout: a
    /// title, a working directory, what a session is doing (for a
    /// terminal, what the program in it says of its own state), and that
    /// the shell in a terminal has gone, which ends its session.
    fn take_in_sessions(&self) {
        let arrived = std::mem::take(&mut *self.kept().arrived.lock().unwrap());
        if !arrived.is_empty() {
            for arrived in arrived {
                arrived(*self);
            }
            relayout();
        }
        let (mut titles, mut directories, mut exited) = (Vec::new(), Vec::new(), Vec::new());
        let (mut notifications, mut activities) = (Vec::new(), Vec::new());
        // What a session says of itself is read from the session, whether a
        // pane shows it or not.
        let kept = self.kept();
        let shown: HashSet<SessionId> = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter_map(|pane| model.pane_session_id(pane))
                .filter(|session| model.session_kind(*session) == Some(SessionKind::Terminal))
                .collect()
        });
        for (id, session) in kept.sessions.borrow().iter() {
            for report in session.take_reports() {
                match report {
                    TerminalUpdate::Exited => exited.push(*id),
                    TerminalUpdate::Notification(notification) => {
                        notifications.push((*id, notification));
                    }
                    // A program's title is shaped as any title is; one
                    // that shapes to nothing is no title.
                    TerminalUpdate::Title(title) => {
                        titles.push((*id, title.as_deref().and_then(derive_session_title)));
                    }
                    TerminalUpdate::WorkingDirectory(directory) => {
                        directories.push((*id, directory));
                    }
                    TerminalUpdate::ProgramStatus(status) => {
                        let (doing, detail) = status.map(activity::reported).unzip();
                        activities.push((*id, doing, detail.flatten()));
                    }
                    _ => {}
                }
            }
            // What is for a view has nowhere to go without one.
            if !shown.contains(id) {
                session.take_updates();
            }
        }
        // The session the owner is looking at: the active pane's, and
        // none while the window is away.
        let looked_at = (self.model)
            .with_untracked(Workspace::active_session_id)
            .filter(|_| crate::window::active());
        // A notification is for a session the owner is not looking at.
        if let Some(notify) = kept.notify.as_ref() {
            for (session, notification) in notifications {
                if looked_at != Some(session) {
                    notify(session, notification);
                }
            }
        }
        // What a session came to be doing is news until the session is
        // looked at, which may be now, or at a layout long after.
        let news = looked_at.filter(|looked_at| {
            activities.iter().any(|(session, ..)| session == looked_at)
                || self.model.with_untracked(|model| {
                    (model.session_activity(*looked_at)).is_some_and(|activity| !activity.seen)
                })
        });
        if titles.is_empty()
            && directories.is_empty()
            && exited.is_empty()
            && activities.is_empty()
            && news.is_none()
        {
            return;
        }
        let ended = !exited.is_empty();
        let now_ms = (std::time::SystemTime::now())
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        self.set_model.update(|model| {
            for (session, title) in titles {
                model.set_session_derived_title(session, title.as_deref());
            }
            for (session, directory) in directories {
                model.set_session_directory(session, directory);
            }
            for (session, doing, detail) in activities {
                model.set_session_activity(session, doing, detail, now_ms);
            }
            if let Some(session) = news {
                model.mark_session_seen(session);
            }
            for session in exited {
                model.terminate_session(session);
            }
        });
        if ended && self.modal.get_untracked().is_none() {
            self.focus_active();
        }
        // What follows the model is on the page before it is painted.
        relayout();
    }

    /// Brings the pane a session is in to the front: the answer to a
    /// click on its notification. A session no pane shows is left where
    /// it is.
    pub fn reveal_session(&self, session: SessionId) {
        let shown =
            (self.model).with_untracked(|model| model.pane_location_for_session(session).is_some());
        if shown {
            self.show_session(session);
        }
    }

    /// Who the sessions wake when they have something to draw.
    pub fn set_waker(&self, waker: Waker) {
        let kept = self.kept();
        for session in kept.sessions.borrow().values() {
            session.set_waker(waker.clone());
        }
        kept.wake.set(waker.clone());
        *kept.waker.borrow_mut() = Some(waker);
    }

    /// A new pane at `placement` over a new session of `kind`, with the
    /// focus. A split goes beside what the cursor is on.
    fn create(&self, kind: SessionKind, placement: Placement) {
        let kept = self.kept();
        self.change(|model| {
            let from = model.active_session_id();
            let made = Some(match placement {
                Placement::NewTab => model.new_tab_at_cursor_with_new_session(kind),
                Placement::Split(side) => model.split_cursor_with_new_session(kind, side, true),
            });
            model.exit_workspace_mode();
            if let Some(made) = made {
                let start = Start {
                    from,
                    ..Start::default()
                };
                kept.starting.borrow_mut().insert(made, start);
            }
        });
    }

    /// A new pane at `placement`: of the view chosen, when there is more
    /// than terminals to choose from.
    fn place(&self, placement: Placement) {
        if !plugins::extensions().is_empty() {
            self.open(Modal::Chooser(placement));
        } else {
            self.create(SessionKind::Terminal, placement);
        }
    }

    /// Runs `work` on a thread of its own, and `then` on the UI thread
    /// with what it came back with.
    fn in_background<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(Shell, T) + Send + 'static,
    ) {
        let kept = self.kept();
        let (arrived, wake) = (kept.arrived.clone(), kept.wake.clone());
        std::thread::spawn(move || {
            let came = work();
            (arrived.lock().unwrap()).push(Box::new(move |shell| then(shell, came)));
            wake.wake();
        });
    }

    /// The store a board pane made now reads: the one handed in, else
    /// that of the project the active session works in, else the one
    /// this shell was started in.
    fn board_source(&self) -> board::Source {
        if let Some(source) = self.kept().board.clone() {
            return source;
        }
        let directory = self.model.with_untracked(|model| {
            let session = model.active_session_id()?;
            model.session_directory(session).map(PathBuf::from)
        });
        match directory.or_else(|| std::env::current_dir().ok()) {
            Some(directory) => board::Source::Root(directory),
            None => board::Source::Ready(horizon_board::Store::in_memory(Vec::new())),
        }
    }

    /// Whether the extensions have been read since the shell was
    /// started: they are read once it is drawn, and a pane of one is
    /// there to make from then.
    pub fn extensions_read(&self) -> bool {
        self.kept().extensions_read.get()
    }

    /// The name of the plugin a pane shows.
    pub fn plugin(&self, pane: PaneId) -> Option<&'static str> {
        Some(self.view_of(pane)?.plugin?.plugin)
    }

    /// Carries out the command `name` of the plugin the cursor's pane
    /// shows; `false` when it has none of that name.
    pub fn execute_plugin(&self, name: &str) -> bool {
        let Some(pane) = self.model.with_untracked(Workspace::cursor_pane_id) else {
            return false;
        };
        let Some(shown) = self.view_of(pane).and_then(|view| view.plugin) else {
            return false;
        };
        shown.run(name)
    }

    /// The pane of `pane`'s tab that shows the plugin `name`.
    fn tab_plugin_pane(&self, pane: PaneId, name: &str) -> Option<PaneId> {
        self.model.with_untracked(|model| {
            (model.tab_panes(pane).into_iter()).find(|pane| {
                model
                    .pane_plugin(*pane)
                    .is_some_and(|plugin| plugin.name == name)
            })
        })
    }

    /// Shows `extension`'s view of a pane that `show` asks for, on its
    /// state, where it says of the pane `from` (else of the cursor's):
    /// beside it, in the pane its tab has of that view, made again on the
    /// state, else in a split of it; in its place; or in a new tab. The
    /// view shown takes the focus.
    pub(super) fn show_view(
        &self,
        extension: &Arc<crate::extension::Extension>,
        show: crate::plugin_host::Show,
        from: Option<PaneId>,
    ) {
        use crate::plugin_host::Place;
        let Some(view) = extension.view(Some(&show.view)) else {
            eprintln!(
                "horizon: `{}` asked to show a view it has not: `{}`",
                extension.name, show.view
            );
            return;
        };
        let made = horizon_workspace::PluginPane {
            name: view.named.to_string(),
            title: view.title.clone(),
            state: serde_json::Value::String(show.state),
        };
        let from = from.or_else(|| self.model.with_untracked(Workspace::cursor_pane_id));
        // The pane made again on the state, if one is.
        let again = match (show.place, from) {
            (Place::Here, Some(from)) => Some(from),
            (Place::Beside, Some(from)) => self.tab_plugin_pane(from, view.named),
            _ => None,
        };
        self.change(|model| {
            model.exit_workspace_mode();
            match (again, from) {
                (Some(again), _) => {
                    model.set_pane_plugin(again, made);
                    model.activate_pane(again);
                }
                (None, Some(from)) if show.place == Place::Beside => {
                    model.activate_pane(from);
                    model.split_active_tab_with_view(made, SplitAxis::Horizontal);
                }
                _ => _ = model.open_tab_with_view_activated(made, true),
            }
        });
        if let Some(again) = again {
            self.remake_pane(again);
        }
        self.focus_active();
    }

    /// Shows `task`'s thread beside the list in `list`'s tab: in the
    /// tab's thread pane if it has one, made again on the task, else in a
    /// split of the list's. The thread takes the focus.
    fn open_thread(&self, list: PaneId, task: u64) {
        let thread = self.tab_plugin_pane(list, plugins::THREAD);
        self.change(|model| {
            model.exit_workspace_mode();
            model.activate_pane(list);
            match thread {
                Some(thread) => {
                    model.set_pane_plugin(thread, plugins::thread_on(task));
                    model.activate_pane(thread);
                }
                None => {
                    model.split_active_tab_with_view(
                        plugins::thread_on(task),
                        SplitAxis::Horizontal,
                    );
                }
            }
        });
        if let Some(thread) = thread {
            self.remake_pane(thread);
        }
    }

    /// From the thread in `thread`, back to the list in its tab.
    fn back_to_board_list(&self, thread: PaneId) {
        if let Some(list) = self.tab_plugin_pane(thread, plugins::LIST) {
            self.change(|model| {
                model.exit_workspace_mode();
                model.activate_pane(list);
            });
        }
    }

    /// Goes to a session's pane, or puts a session no pane shows in one
    /// beside the active pane. A session this workspace does not have is
    /// left alone.
    /// Brings a session in front of its owner, with the keys: its pane,
    /// or a pane of it beside the active one.
    pub(super) fn show_session(&self, session: SessionId) {
        self.change(|model| {
            model.show_session(session);
        });
    }

    /// Ends a session; `false` for one the workspace does not have. The
    /// focus stays where it is, which may be under an open list.
    pub(super) fn terminate_session(&self, session: SessionId) -> bool {
        let mut ended = false;
        self.model_changed(|model| ended = model.terminate_session(session));
        ended
    }

    /// Ends a session and every session derived from it.
    pub(super) fn terminate_session_with_derived(&self, session: SessionId) {
        self.model_changed(|model| {
            model.terminate_session_with_derived(session);
        });
    }

    /// A new pane at `placement` showing the plugin `plugin`.
    pub fn create_plugin(&self, plugin: horizon_workspace::PluginPane, placement: Placement) {
        self.change(|model| {
            match placement {
                Placement::NewTab => _ = model.new_tab_at_cursor_with_view(plugin),
                Placement::Split(side) => _ = model.split_cursor_with_view(plugin, side),
            }
            model.exit_workspace_mode();
        });
    }

    /// The node a pane is drawn in, while it is drawn.
    pub fn pane_element(&self, pane: PaneId) -> Option<horizon_ui::blitz_dom::NodeId> {
        Some(self.view_of(pane)?.element.0)
    }

    /// The terminal a pane shows.
    /// A runtime is being reloaded: asked for, and not yet back with its
    /// sessions attached again.
    pub fn reloading_a_runtime(&self) -> bool {
        self.kept().reloading.get().is_some()
    }

    pub fn terminal(&self, pane: PaneId) -> Option<Terminal> {
        let (_, terminal) = self.view_of(pane)?.terminal?;
        Some(terminal)
    }

    /// Takes a configuration in: its theme, its font and size, its
    /// chords, in place of the ones in use.
    pub fn apply_config(&self, config: &RawConfig) {
        crate::window::set_animation_every_nth_refresh(config.ui.animation_every_nth_refresh);
        let theme = Theme::from_config(config);
        let kept = self.kept();
        *kept.config.borrow_mut() = config.clone();
        kept.configured_size.set(theme.font_size);
        *kept.keymap.borrow_mut() = Keymap::from_config(config);
        self.set_theme.set(theme);
        self.reload_extensions(config.extensions.clone());
    }

    /// The font size, `steps` away from what it is: every view's text and
    /// spacing scale with it.
    fn step_font_size(&self, steps: f32) {
        self.set_theme.update(|theme| {
            theme.font_size =
                (theme.font_size + steps * FONT_SIZE_STEP).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        });
    }

    /// The list open over everything.
    pub fn modal(&self) -> Option<Modal> {
        self.modal.get_untracked()
    }
}

/// Builds the shell over `opening`, in its configuration's theme; `spawn`
/// starts the session of each terminal pane that has none running.
pub fn view(spawn: Spawn, opening: Opening) -> (El, Shell) {
    // (The extensions are read once the shell is drawn, off the UI
    // thread: reading one is compiling it.)
    plugins::take_in(Vec::new());
    let configured = opening.config.extensions.clone();
    let (model, set_model) = signal(opening.model);
    let theme = Theme::from_config(&opening.config);
    crate::window::set_animation_every_nth_refresh(opening.config.ui.animation_every_nth_refresh);
    let configured_size = Cell::new(theme.font_size);
    let sessions = Held::default();
    (sessions.borrow_mut())
        .extend((opening.sessions.into_iter()).map(|(id, session)| (id, Rc::new(session))));
    let (theme, set_theme) = signal(theme);
    let (modal, set_modal) = signal(None);
    let (held, set_held) = signal(Vec::new());
    let (lent, set_lent) = signal(None);
    let (resizing, set_resizing) = signal(None);
    let (moving, set_moving) = signal(None);
    let (remade, set_remade) = signal(HashMap::new());
    let (status_asked, set_status_asked) = signal(0);
    let (board_activity, set_board_activity) = signal(HashMap::new());
    let shell = Shell {
        model,
        set_model,
        theme,
        set_theme,
        mode: memo(move |_| model.with(Workspace::is_workspace_mode_active)),
        cursor: memo(move |_| model.with(Workspace::cursor_pane_id)),
        modal,
        set_modal,
        held,
        set_held,
        lent,
        set_lent,
        resizing,
        set_resizing,
        moving,
        set_moving,
        set_remade,
        status_asked,
        set_status_asked,
        kept: Stored::new(Rc::new(Kept {
            views: std::cell::OnceCell::new(),
            made: RefCell::default(),
            strip_elements: RefCell::default(),
            tab_labels: RefCell::default(),
            sessions,
            starting: RefCell::default(),
            keymap: RefCell::new(Keymap::from_config(&opening.config)),
            spawn,
            reload: opening.reload,
            configured_size,
            waker: RefCell::default(),
            wake: Wake::default(),
            open_url: opening.open_url.unwrap_or_else(|| Rc::new(|_| {})),
            notify: opening.notify,
            agent_program: opening.agent_program,
            reload_terminals: opening.reload_terminals,
            reloading: Cell::new(None),
            unnamed: RefCell::default(),
            own_extensions: opening.extensions,
            read_extensions: (opening.read_extensions)
                .unwrap_or_else(|| Arc::new(crate::extension::load_all)),
            tried_extensions: RefCell::default(),
            extensions_read: Cell::new(false),
            watched: RefCell::default(),
            sessions_feed: Arc::default(),
            workspace_feed: Arc::default(),
            status_place: Cell::new(None),
            status_bar: RefCell::new(None),
            over: RefCell::default(),
            over_asked: Cell::new(0),
            choices: Cell::new(None),
            instances: RefCell::default(),
            said_unknown: RefCell::default(),
            providing: RefCell::default(),
            resuming: RefCell::default(),
            unreachable: RefCell::default(),
            hosted: RefCell::default(),
            hosting: RefCell::default(),
            board_activity,
            set_board_activity,
            board: opening.board,
            config: RefCell::new(opening.config.clone()),
            startup_layout_applied: Cell::new(false),
            save_theme: opening.save_theme,
            arrived: Arc::default(),
            owner: Owner::current().expect("an owner"),
        })),
        root: el("div"),
    };
    let root = shell.root;
    // The panes' views: one for each pane, made as the model first has it
    // (and again as it is asked to be), let go of as it lets it go.
    // (A set: the order the model has the panes in says nothing of their
    // views.)
    let entries = memo(move |_| {
        let panes = model.with(Workspace::all_pane_ids);
        remade.with(|remade| {
            (panes.into_iter())
                .map(|pane| PaneEntry {
                    pane,
                    made: remade.get(&pane).copied().unwrap_or_default(),
                })
                .collect::<HashSet<_>>()
        })
    });
    let entries = Accessor::from(move || entries.with(|entries| entries.iter().copied().collect()));
    let views = entries.map_keyed(move |entry| {
        let PaneEntry { pane, .. } = entry.get_untracked();
        shell.pane(pane)
    });
    _ = shell.kept().views.set(views);
    shell.reconcile();

    // A change of the model that no handler made (a shell that has gone)
    // reaches the panes and the sessions too.
    effect(move |_| {
        shell.model.track();
        shell.reconcile();
    });
    each_layout(move |_| shell.take_in_sessions());
    shell.feed_sessions();
    shell.feed_workspace();
    shell.follow_status_bar();
    // The model is kept as it changes, though not at every step of a
    // boundary being dragged.
    if let Some(mut save) = opening.save {
        effect(move |_| {
            let dragging = shell.resizing.with(Option::is_some);
            shell.model.with(|model| {
                if !dragging {
                    save(model);
                }
            });
        });
    }

    root.attr("tabindex", "0")
        .class(styles::WORKSPACE)
        .class(move || {
            (
                shell
                    .resizing
                    .with(Option::is_some)
                    .then_some(styles::RESIZING),
                shell.moving_any().then_some(styles::MOVING),
            )
        })
        // On the keys' way in: a view with the focus, a terminal above
        // all, would otherwise have the shell's chords before the shell.
        .on_capture("keydown", move |event| keys::pressed(shell, event))
        .on("pointermove", move |event| {
            arrangement::dragged(shell, event);
            moving::moved(shell, event);
        })
        .on("pointerup", move |_| {
            if shell.resizing.with_untracked(Option::is_some) {
                shell.set_resizing.update(|resizing| *resizing = None);
            }
            moving::released(shell);
        })
        .child(arrangement::view(shell))
        .child(moving::carried(shell))
        .children(
            Accessor::from(
                // (An extension's view is put in a sheet made around it when it
                // is asked for: the view is the extension's to remove.)
                move || {
                    let own = |modal: &Modal| !matches!(modal, Modal::Extension(_));
                    shell
                        .modal
                        .get()
                        .into_iter()
                        .filter(own)
                        .collect::<Vec<_>>()
                },
            )
            .map_keyed(move |item| {
                let modal = &item.get();
                let inside = match modal {
                    Modal::Palette => palette::view(shell),
                    Modal::Chooser(placement) => chooser::view(shell, *placement),
                    Modal::Finder(extension, view, placement) => {
                        finder::view(shell, extension, view, *placement)
                    }
                    Modal::Extension(_) => el("div"),
                    Modal::Layouts => layouts::view(shell),
                    Modal::MoveTo => move_to::view(shell),
                };
                over::view(shell, inside)
            }),
        );
    over::follow_extensions(shell);
    shell.follow_lent_cursor();
    shell.focus_active();
    shell.reload_extensions(configured);
    horizon_ui::each_effects(move || shell.follow_extensions());
    horizon_ui::each_effects(move || {
        shell.take_hosting_answers();
        shell.let_go_of_idle_providers();
    });
    let place = el("div").class(styles::STATUS_PLACE);
    shell.kept().status_place.set(Some(place));
    let window = el("div")
        .class(styles::WINDOW)
        .child(shell.say_own_keys(root))
        .child(place);
    (themed(move || shell.theme.get(), window), shell)
}
