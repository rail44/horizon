//! The shell around the views: the tab strip, the active tab's panes in
//! their splits, workspace mode, and the palette of commands.
//!
//! The model is `horizon-workspace`'s:
//! every operation here is one of its operations, and what is on screen
//! follows it. A pane's element is made once, when the model first has the
//! pane, and lives until the model lets the pane go. Splitting, closing,
//! resizing and changing tab change only the boxes around it.
//!
//! A pane shows a terminal, a preview, the list of extensions, or a view
//! of an extension's (an agent's session, a Markdown file, a page of the
//! project wiki, the board's task list or one task's thread, ...). Creating one asks which;
//! a Markdown file is opened by naming it (`horizon new markdown <path>`),
//! and a thread from the list.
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
use horizon_ui::blitz_traits::events::{DomEventData, MouseEventButton};
use horizon_ui::{El, each_layout, el, prevent_default, relayout};
use horizon_ui::{Owner, Setter, Stored, effect, memo, signal};
use horizon_workspace::title::derive_session_title;
use horizon_workspace::types::{Doing, TabGroupId};
use horizon_workspace::{PaneId, SessionId, SessionKind, Side, SplitAxis, Workspace};

use crate::plugin_host::OpenUrl;
use crate::terminal::plugin::TerminalPlugin;
use crate::terminal::{Session, Terminal};
use crate::wake::Wake;
use held::Held;

mod activity;
mod arrangement;
mod chooser;
mod commands;
mod context_menu;
mod control;
mod extension_calls;
mod extensions;
mod finder;
mod finder_listing;
pub(crate) mod held;
mod hints;
mod hosted;
mod instances;
mod keymap;
mod keys;
mod layouts;
mod lent_cursor;
mod links;
mod manage_extensions;
mod move_to;
mod moving;
mod naming;
mod over;
mod palette;
mod permit;
mod picker;
mod plugins;
mod reload;
mod session_feed;
mod tab_panes;
mod terminate;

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
        /* (The grounds of its buttons as far in from its frame above and
           below as from its end.) */
        .tab-label { position: relative; flex: 1; min-width: 0; display: flex;
                     padding: var(--u2) var(--u2) var(--u2) var(--u8);
                     border: var(--line) solid transparent; border-radius: var(--radius);
                     font-size: var(--body-size); line-height: calc(var(--u4) * 6);
                     color: var(--text-muted); cursor: pointer; }
        .tab-label:not(.active) + .tab-label:not(.active) {
            border-left-color: var(--border-subtle); border-radius: 0; }
        .tab-label.active { border-color: var(--border); color: var(--text); }
        .tab-label.active.focused { border-color: var(--accent); }
        .tab-label .title { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap;
                            text-overflow: ellipsis; }
        /* Its panes, each by its icon, the one it is titled after before
           the title and the others after it; a badge on an icon's corner
           where its session is doing something. */
        .tab-label .pane-icon { flex: none; align-self: center; display: flex;
                           margin-right: var(--u8); }
        /* The others, over the close button's place while the label is not
           hovered: a dot for each, in the tone of what its session is doing
           and the muted one where it is at rest; the row of their icons, as
           far apart as they are without a ground, while it is. The one not
           shown is out of the flow and hidden by visibility rather than
           display, so a ring turning in it keeps its phase to come back
           with. */
        .tab-label .pane-icons { flex: none; display: flex; align-items: center;
                                 position: absolute; visibility: hidden;
                                 margin-right: calc(var(--u4) * -6 - var(--u8)); }
        .tab-label .title + .pane-icons { margin-left: calc(var(--u8) - var(--u2)); }
        .tab-label .pane-fold { flex: none; display: flex; align-self: center;
                                align-items: center; gap: var(--u4);
                                margin-left: var(--u4);
                                margin-right: calc(var(--u4) * -6 - var(--u8) + var(--u4)); }
        .tab-label .pane-fold:empty { margin-left: 0; margin-right: 0; }
        /* One after the title is pressed to go to its pane: a button's
           ground under the pointer, a little out from the icon, the icons
           as far apart as they are without it. */
        .tab-label .pane-icons > .pane-icon { margin-right: 0; padding: var(--u2);
                                              box-sizing: border-box;
                                              border-radius: var(--radius); }
        .tab-label .pane-icons > .pane-icon:hover { background: var(--hover); }
        .tab-label .more-panes { flex: none; font-size: var(--meta-size); }
        .tab-label:hover .pane-icons { position: static; visibility: visible;
                                       margin-right: 0; }
        .tab-label .pane-icons:empty { display: none; }
        .tab-label:hover .pane-icons > .pane-icon + .pane-icon { margin-left: var(--u4); }
        .tab-label:hover .pane-icons > .more-panes { margin-left: calc(var(--u8) - var(--u2)); }
        .tab-label:hover .pane-fold { position: absolute; visibility: hidden; }
        /* Square, as tall as the line, as the icons' grounds are. */
        .tab-label .close { flex: none; width: calc(var(--u4) * 6); text-align: center;
                            border-radius: var(--radius);
                            opacity: 0; }
        /* Apart from the icons before it, as they are from each other. */
        .tab-label .pane-fold + .close { margin-left: var(--u8); }
        .tab-label .pane-fold:empty + .close { margin-left: 0; }
        .tab-label:hover .close { opacity: 1; }
        .tab-label .close:hover { background: var(--hover); }
        .tabs > .new-tab { width: var(--u28); margin-left: auto; padding: 0;
                          min-height: calc(var(--u4) * 6 + var(--u2) * 2 + var(--line) * 2); }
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
           pane. The focus is its line in the accent with a glow out from
           it; in workspace mode every pane is veiled, the cursor's in the
           accent. What it shows is kept in from its rounded corners. */
        .pane { position: relative; flex: 1; min-width: 0; min-height: 0;
                box-sizing: border-box; display: flex; flex-direction: column;
                overflow: hidden; padding: var(--u4); border: var(--line) solid var(--border);
                border-radius: var(--radius-large); background: var(--background); }
        .pane.focused { border-color: var(--accent); box-shadow: var(--focus-glow); }
        /* A pane alone is its tab's card, and the glow round it shows beyond
           the card, as a split's does. */
        .shown-tab.alone { padding: 0; border: none; border-radius: 0; background: transparent;
                           overflow: visible; }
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
        .pane:hover > .tag, &.in-mode .pane > .tag { opacity: 1; }
        &.moving .pane > .tag { opacity: 0; pointer-events: none; }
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
           search and pick from, framed as a card is, as large as the list
           is over the workspace (`.picker`). */
        .choices { display: flex; overflow: hidden;
                   border: var(--line) solid var(--border); border-radius: var(--radius-large);
                   background: var(--background); color: var(--text); }

        /* What is over the workspace: a dialog, over all of it. */
        .over-workspace { z-index: 100; }
        .sheet { display: flex; }
        /* The shell's lists to pick from (`horizon_components::Picker`,
           whose own class is its sheet's): this class is put on each, and
           sizes it, whatever its rows say. What else is over the workspace
           (the finder, the list of sessions, the agent's model picker) is
           this size too. */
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
    /// What starts the processes an extension asks for.
    pub starter: Option<Arc<crate::process::Starter>>,
    /// What each extension is permitted to reach outside the page, and
    /// the file what is permitted later is written to. None: what
    /// `config` permits, with what is permitted later kept nowhere.
    pub permits: Option<Arc<crate::permits::Permits>>,
    /// What makes the requests extensions fetch with, in place of the
    /// network: a test's.
    pub fetcher: Option<crate::fetch::Fetcher>,
    pub reload_terminals: Option<ReloadTerminals>,
    /// Writes a theme's seed to the config file, in place of
    /// `horizon-theme`'s own writing of it: a test's.
    pub save_theme: Option<SaveTheme>,
    /// The configuration's file, which what an extension puts in its own
    /// settings is written to; with none, the shell alone keeps it.
    pub settings_file: Option<PathBuf>,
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
            starter: None,
            permits: None,
            fetcher: None,
            reload_terminals: None,
            save_theme: None,
            settings_file: None,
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
    /// What it is first told.
    prompt: Option<String>,
    /// Which of its kind's own it is of (an agent session's agent).
    variant: Option<String>,
    /// What else it was given by name, for its extension to take.
    named: std::collections::BTreeMap<String, String>,
}

impl Start {
    fn within(directory: PathBuf) -> Self {
        Self {
            directory: Some(directory),
            ..Self::default()
        }
    }
}

/// What `shown_already` does with the pane it finds: the command line
/// makes its view again; the view chooser and the file finder leave it as
/// it is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// Make the view again (`remake_pane`).
    Remake,
    /// Leave the view as it is.
    Keep,
}

/// What `shown_already` does with the pane it finds besides what `Shown`
/// says of its view: leaves it where it is, or reveals it with the keys,
/// out of workspace mode where it is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reveal {
    /// Leave it where it is, without the keys.
    Stay,
    /// Reveal it with the keys.
    WithKeys,
    /// Reveal it with the keys, out of workspace mode.
    OutOfWorkspaceMode,
}

/// Where a new pane goes: a new tab, or beside what the cursor is on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Placement {
    NewTab,
    NewTabIn(TabGroupId),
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
    /// Whether to end this session, asked from a pane's context menu.
    Terminate(SessionId),
    /// Whether an extension may reach outside the page: this one of the
    /// questions asked (`permit`).
    Permit(u64),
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
    held: Option<instances::Hold>,
    view: El,
    /// The sheet made around it.
    sheet: El,
    /// Told once the view is there no longer.
    there: std::sync::Arc<crate::plugin_host::ModalThere>,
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

/// What a pane shows: its view, and what the shell keeps of it.
struct Content {
    root: El,
    /// The terminal, and the session it is of, where the pane shows one.
    terminal: Option<(SessionId, Terminal)>,
    /// The plugin the view shows.
    plugin: Option<plugins::Shown>,
}

impl Content {
    /// A pane with nothing to show, saying `why`.
    fn unshown(why: &str) -> Self {
        Self {
            root: el("div")
                .class(styles::EMPTY)
                .attr("tabindex", "0")
                .text(why),
            terminal: None,
            plugin: None,
        }
    }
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
    starter: Option<Arc<crate::process::Starter>>,
    reload_terminals: Option<ReloadTerminals>,
    reloading: Cell<Option<Reloading>>,
    /// The agent sessions this shell started that the agent has not named
    /// yet, with the control plane's answers waiting for the name.
    unnamed: RefCell<HashMap<SessionId, Vec<naming::Awaiting>>>,
    /// The extensions loaded, and what reads them (`extensions`).
    extensions: extensions::Extensions,
    /// What plugins are told the workspace -- its sessions, the focus and
    /// the cursor -- is.
    workspace_feed: Arc<crate::plugin_host::WorkspaceFeed>,
    /// What plugins are told the configuration's theme's seed is.
    theme_feed: Arc<crate::plugin_host::ThemeFeed>,
    /// Where the status bar is shown, and what shows it (`hints`).
    status_place: Cell<Option<El>>,
    status_bar: RefCell<Option<hints::Shown>>,
    /// What each extension is permitted to reach outside the page, the
    /// questions its person has not answered, and how many were asked.
    permits: Arc<crate::permits::Permits>,
    permit_asking: RefCell<std::collections::VecDeque<permit::Asking>>,
    permit_asked: Cell<u64>,
    fetcher: crate::fetch::Fetcher,
    /// The view an extension has over the workspace, and how many were
    /// asked for.
    over: RefCell<Option<Over>>,
    over_asked: Cell<u64>,
    /// How many context menus were opened.
    context_menu_asked: Cell<u64>,
    /// The list a workspace with no tab shows, while it has none.
    choices: Cell<Option<El>>,
    /// The extensions carrying out commands of their own.
    /// The names of commands the configuration binds that were said to
    /// name none, once each.
    said_unknown: RefCell<HashSet<String>>,
    /// Each extension's instance, by its name (`instances`).
    instances: instances::Instances,
    /// The instances of the extensions that provide interfaces to others
    /// (`extension_calls`).
    providers: extension_calls::Providers,
    /// The sessions extensions host, as the workspace keeps them
    /// (`hosted`).
    hosting: hosted::Hosting,
    /// How many listings of extensions' are under way (`finder_listing`).
    finder_walks: Arc<std::sync::atomic::AtomicUsize>,
    /// The configuration in use: what a theme's seed is read from, and
    /// what one being edited replaces the theme of.
    config: RefCell<RawConfig>,
    /// Whether `startup_layout` has been put in, once the extensions were
    /// read.
    startup_layout_applied: Cell<bool>,
    save_theme: Option<SaveTheme>,
    settings_file: Option<PathBuf>,
    /// Each extension's own settings, as its instances are given them, by
    /// its name.
    settings: RefCell<HashMap<String, Arc<crate::plugin_host::SettingsFeed>>>,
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
    /// The context menu of a pane, where the pointer was.
    context_menu: Accessor<Option<context_menu::State>>,
    set_context_menu: Setter<Option<context_menu::State>>,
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
    /// How many times extensions were taken in: what is drawn of them
    /// beside their panes (a view's icon) follows it.
    extensions_taken: Accessor<u32>,
    set_extensions_taken: Setter<u32>,
    /// How many times what extensions are permitted changed.
    permits_changed: Accessor<u32>,
    set_permits_changed: Setter<u32>,
    kept: Stored<Rc<Kept>>,
    root: El,
}

/// What the sessions reported since the last layout (`take_in_sessions`).
#[derive(Default)]
struct Reports {
    titles: Vec<(SessionId, Option<String>)>,
    directories: Vec<(SessionId, PathBuf)>,
    exited: Vec<SessionId>,
    activities: Vec<(SessionId, Option<Doing>, Option<String>)>,
    notifications: Vec<(SessionId, TerminalNotification)>,
}

impl Reports {
    /// Whether nothing of a session is to be taken in.
    fn is_empty(&self) -> bool {
        self.titles.is_empty()
            && self.directories.is_empty()
            && self.exited.is_empty()
            && self.activities.is_empty()
    }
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

    /// Makes the views of the model's panes `of` holds again.
    fn remake_panes_where(&self, of: impl Fn(&Workspace, PaneId) -> bool) {
        let panes: Vec<PaneId> = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter(|pane| of(model, *pane))
                .collect()
        });
        // (With none, nothing is arranged again.)
        if !panes.is_empty() {
            self.remake(&panes);
        }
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
        let (place, set_place) = signal(None::<arrangement::Edges>);
        // (Made under what `map_keyed` made it under, and not followed.)
        let (element, content) = horizon_ui::untrack(|| {
            let content = match session {
                Some((SessionKind::Terminal, session)) => self.terminal_view(session, &kept),
                Some((kind @ SessionKind::Hosted(_), session)) => {
                    self.hosted_view(id, kind, session, &kept)
                }
                None => self.plugin_view(id),
            };
            let element = el("div")
                // The focused pane's border is the theme's quiet line; in
                // workspace mode the cursor's is the accent, and every
                // pane is veiled.
                .class(styles::PANE)
                .class(move || place.get().map(|_| styles::PART))
                .class(move || place.get().filter(|at| at.top).map(|_| styles::EDGE_TOP))
                .class(move || (place.get().filter(|at| at.right)).map(|_| styles::EDGE_RIGHT))
                .class(move || (place.get().filter(|at| at.bottom)).map(|_| styles::EDGE_BOTTOM))
                .class(move || place.get().filter(|at| at.left).map(|_| styles::EDGE_LEFT))
                .class(move || shell.pane_focus(id))
                .on("pointerdown", move |event| {
                    let DomEventData::PointerDown(pointer) = &event.data else {
                        return;
                    };
                    match pointer.button {
                        MouseEventButton::Main => shell.pane_pressed(id),
                        // (A right-click offers the pane's commands, and
                        // takes neither the focus nor the keys.)
                        _ => prevent_default(),
                    }
                })
                // (A right-click opens the pane's menu where the pointer
                // is. It is the pointer's release that says so: a view
                // drawn by a widget of its own -- a terminal's screen --
                // gets no context menu event.)
                .on("pointerup", move |event| {
                    let DomEventData::PointerUp(pointer) = &event.data else {
                        return;
                    };
                    if pointer.button == MouseEventButton::Secondary {
                        shell.open_context_menu(id, pointer.page_x(), pointer.page_y());
                        prevent_default();
                    }
                })
                .child(content.root)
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
                .child(moving::tag(shell, id));
            (element, content)
        });
        // (Placed where the panes are arranged, it is taken out with it.)
        horizon_ui::on_cleanup(move || element.remove());
        PaneView {
            id,
            element,
            terminal: content.terminal,
            plugin: content.plugin,
            set_place,
        }
    }

    /// The view of the terminal session `session_id`, which is started
    /// where it is not running.
    fn terminal_view(&self, session_id: SessionId, kept: &Kept) -> Content {
        let shell = *self;
        let running = kept.sessions.borrow().get(&session_id).cloned();
        let session = running.unwrap_or_else(|| {
            let start = kept
                .starting
                .borrow_mut()
                .remove(&session_id)
                .unwrap_or_default();
            // The terminal runtime knows its own sessions only.
            let from = (start.from).filter(|from| kept.sessions.borrow().contains_key(from));
            let session = Rc::new((kept.spawn)(Starting {
                session: session_id,
                from,
                directory: start.directory,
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
        let (plugin, _) = plugins::Shown::built_in(root);
        Content {
            root,
            terminal: Some((session_id, view)),
            plugin: Some(plugin),
        }
    }

    /// The view of the session `session` of `kind`, which an extension
    /// hosts: none until it has the id its extension names it with.
    fn hosted_view(
        &self,
        id: PaneId,
        kind: SessionKind,
        session: SessionId,
        kept: &Kept,
    ) -> Content {
        let begins = kept.starting.borrow_mut().remove(&session);
        match self.hosted_pane(id, kind, session, begins) {
            Some((root, plugin)) => Content {
                root,
                terminal: None,
                plugin: Some(plugin),
            },
            None => {
                let disabled = match kind {
                    SessionKind::Hosted(name) => self.said_disabled(name),
                    SessionKind::Terminal => None,
                };
                Content::unshown(disabled.as_deref().unwrap_or(match self.extensions_read() {
                    true => "Starting the session.",
                    false => "Reading the agent's extension.",
                }))
            }
        }
    }

    /// The view of the plugin the model has for `id`.
    fn plugin_view(&self, id: PaneId) -> Content {
        let shown = (self.model).with_untracked(|model| model.pane_plugin(id).cloned());
        let mounted = (shown.as_ref()).and_then(|shown| self.mount_plugin(id, shown));
        match mounted {
            Some((root, plugin)) => Content {
                root,
                terminal: None,
                plugin: Some(plugin),
            },
            // (An extension's pane kept from the last run is made again
            // when the extensions have been read.)
            None => {
                let disabled = shown.and_then(|shown| self.said_disabled(&shown.name));
                Content::unshown(disabled.as_deref().unwrap_or(match self.extensions_read() {
                    true => "This view's plugin is not here.",
                    false => "Reading this view's plugin.",
                }))
            }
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
    /// pane, they go to the shell itself. While an extension's view is
    /// over the workspace, that view keeps them: a pane made under it (the
    /// pane of the session it asks about) takes them as it leaves.
    fn focus_active(&self) {
        if let Some(Modal::Extension(asked)) = self.modal.get_untracked() {
            let over = (self.kept().over.borrow().as_ref())
                .filter(|over| over.asked == asked)
                .map(|over| over.view);
            if let Some(view) = over {
                view.focus_within();
                return;
            }
        }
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
        let kept = self.kept();
        let mut reports = self.reports();
        // The session the owner is looking at: the active pane's, and
        // none while the window is away.
        let looked_at = (self.model)
            .with_untracked(Workspace::active_session_id)
            .filter(|_| crate::window::active());
        // A notification is for a session the owner is not looking at.
        if let Some(notify) = kept.notify.as_ref() {
            for (session, notification) in std::mem::take(&mut reports.notifications) {
                if looked_at != Some(session) {
                    notify(session, notification);
                }
            }
        }
        // What a session came to be doing is news until the session is
        // looked at, which may be now, or at a layout long after.
        let news = looked_at.filter(|looked_at| {
            (reports.activities.iter()).any(|(session, ..)| session == looked_at)
                || self.model.with_untracked(|model| {
                    (model.session_activity(*looked_at)).is_some_and(|activity| !activity.seen)
                })
        });
        if reports.is_empty() && news.is_none() {
            return;
        }
        let ended = !reports.exited.is_empty();
        let now_ms = horizon_components::now_ms();
        self.set_model.update(|model| {
            for (session, title) in reports.titles {
                model.set_session_derived_title(session, title.as_deref());
            }
            for (session, directory) in reports.directories {
                model.set_session_directory(session, directory);
            }
            for (session, doing, detail) in reports.activities {
                model.set_session_activity(session, doing, detail, now_ms);
            }
            if let Some(session) = news {
                model.mark_session_seen(session);
            }
            for session in reports.exited {
                model.terminate_session(session);
            }
        });
        if ended && self.modal.get_untracked().is_none() {
            self.focus_active();
        }
        // What follows the model is on the page before it is painted.
        relayout();
    }

    /// What the sessions reported since the last layout.
    fn reports(&self) -> Reports {
        let mut reports = Reports::default();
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
                    TerminalUpdate::Exited => reports.exited.push(*id),
                    TerminalUpdate::Notification(notification) => {
                        reports.notifications.push((*id, notification));
                    }
                    // A program's title is shaped as any title is; one
                    // that shapes to nothing is no title.
                    TerminalUpdate::Title(title) => {
                        reports
                            .titles
                            .push((*id, title.as_deref().and_then(derive_session_title)));
                    }
                    TerminalUpdate::WorkingDirectory(directory) => {
                        reports.directories.push((*id, directory));
                    }
                    TerminalUpdate::ProgramStatus(status) => {
                        let (doing, detail) = status.map(activity::reported).unzip();
                        reports.activities.push((*id, doing, detail.flatten()));
                    }
                    _ => {}
                }
            }
            // What is for a view has nowhere to go without one.
            if !shown.contains(id) {
                session.take_updates();
            }
        }
        reports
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
            let made = match placement {
                Placement::NewTab => Some(model.new_tab_at_cursor_with_new_session(kind)),
                Placement::NewTabIn(group) => model.new_tab_in_group_with_new_session(group, kind),
                Placement::Split(side) => {
                    Some(model.split_cursor_with_new_session(kind, side, true))
                }
            };
            if let Some(made) = made {
                model.exit_workspace_mode();
                // A session an extension hosts is not started until its
                // person asks something of it in its pane.
                if matches!(kind, SessionKind::Hosted(_)) {
                    model.mark_session_unstarted(made);
                }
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
        if !self.installed_extensions().is_empty() {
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
    /// view shown takes the focus, but for one shown aside: that is beside
    /// a pane shown now, or not at all.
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
            // (A view whose panes keep nothing is shown on nothing.)
            state: match view.keeps_state() {
                true => serde_json::Value::String(show.state),
                false => serde_json::Value::Null,
            },
        };
        if show.place == Place::Aside {
            if let Some(from) = from {
                self.show_aside(from, made);
            }
            return;
        }
        let from = from.or_else(|| self.model.with_untracked(Workspace::cursor_pane_id));
        // The pane made again on the state, if one is. (One that shows
        // that already is only given the keys.)
        let again = match (show.place, from) {
            (Place::Here, Some(from)) => Some(from),
            (Place::Beside, Some(from)) => self.tab_plugin_pane(from, view.named),
            _ => None,
        };
        let same = again.is_some_and(|again| {
            (self.model).with_untracked(|model| model.pane_plugin(again) == Some(&made))
        });
        self.change(|model| {
            model.exit_workspace_mode();
            match (again, from) {
                (Some(again), _) => {
                    if !same {
                        model.set_pane_plugin(again, made);
                    }
                    model.activate_pane(again);
                }
                (None, Some(from)) if show.place == Place::Beside => {
                    model.activate_pane(from);
                    model.split_active_tab_with_view(made, SplitAxis::Horizontal);
                }
                _ => _ = model.open_tab_with_view_activated(made, true),
            }
        });
        if let Some(again) = again.filter(|_| !same) {
            self.remake_pane(again);
        }
        self.focus_active();
    }

    /// Shows `made` beside `from`, where that is a pane shown now, and
    /// leaves the focus where it is: in the pane its tab has of that view,
    /// made again, else in a split of it.
    fn show_aside(&self, from: PaneId, made: horizon_workspace::PluginPane) {
        let is_shown = (self.model)
            .with_untracked(|model| (model.visible_panes().iter()).any(|pane| pane.id == from));
        if !is_shown {
            return;
        }
        let Some(again) = self.tab_plugin_pane(from, &made.name) else {
            self.model_changed(|model| _ = model.put_view_aside(from, made));
            return;
        };
        let (same, has_keys) = (self.model).with_untracked(|model| {
            (
                model.pane_plugin(again) == Some(&made),
                model.is_active_pane(again),
            )
        });
        if same {
            return;
        }
        self.model_changed(|model| _ = model.set_pane_plugin(again, made));
        self.remake_pane(again);
        // (The view that had the keys is gone: the one in its place has
        // them.)
        if has_keys {
            self.focus_active();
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

    /// The pane that shows `plugin` already, anywhere in the workspace, if
    /// there is one: `what` makes its view again or leaves it as it is,
    /// and `reveal` says whether it is revealed with the keys. `true` when
    /// there was one.
    fn shown_already(
        &self,
        plugin: &horizon_workspace::PluginPane,
        reveal: Reveal,
        what: Shown,
    ) -> bool {
        let found = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter()).find(|pane| {
                (model.pane_plugin(*pane))
                    .is_some_and(|shown| shown.name == plugin.name && shown.state == plugin.state)
            })
        });
        let Some(pane) = found else {
            return false;
        };
        if what == Shown::Remake {
            self.remake_pane(pane);
        }
        if reveal != Reveal::Stay {
            self.change(|model| {
                if reveal == Reveal::OutOfWorkspaceMode {
                    model.exit_workspace_mode();
                }
                _ = model.reveal_pane(pane);
            });
        }
        true
    }

    /// A new pane at `placement` showing the plugin `plugin`, or the pane
    /// that shows it already: revealed with the keys, out of workspace
    /// mode, leaving its view as it is.
    pub fn create_plugin(&self, plugin: horizon_workspace::PluginPane, placement: Placement) {
        if self.shown_already(&plugin, Reveal::OutOfWorkspaceMode, Shown::Keep) {
            return;
        }
        self.change(|model| {
            let made = match placement {
                Placement::NewTab => Some(model.new_tab_at_cursor_with_view(plugin)),
                Placement::NewTabIn(group) => model.new_tab_in_group_with_view(group, plugin),
                Placement::Split(side) => Some(model.split_cursor_with_view(plugin, side)),
            };
            if made.is_some() {
                model.exit_workspace_mode();
            }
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
        self.disable_extensions(config.disabled_extensions.clone());
        *kept.config.borrow_mut() = config.clone();
        kept.configured_size.set(theme.font_size);
        *kept.keymap.borrow_mut() = Keymap::from_config(config);
        kept.permits.set(&config.grants.extension);
        self.set_permits_changed.update(|changed| *changed += 1);
        for (extension, feed) in kept.settings.borrow().iter() {
            feed.set(crate::extension_settings::json_of(
                config.extension.get(extension),
            ));
        }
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
    let mut opening = opening;
    // (The extensions are read once the shell is drawn, off the UI
    // thread: reading one is compiling it.)
    let configured = opening.config.extensions.clone();
    let save = opening.save.take();
    let shell = open(spawn, opening);
    let root = shell.root;

    // A change of the model that no handler made (a shell that has gone)
    // reaches the panes and the sessions too.
    effect(move |_| {
        shell.model.track();
        shell.reconcile();
    });
    each_layout(move |_| shell.take_in_sessions());
    shell.feed_workspace();
    shell.feed_theme();
    shell.follow_status_bar();
    // The model is kept as it changes, though not at every step of a
    // boundary being dragged.
    if let Some(mut save) = save {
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
                shell.mode.get().then_some(styles::IN_MODE),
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
            Accessor::from(move || shell.context_menu.get().into_iter().collect::<Vec<_>>())
                .map_keyed(move |state| context_menu::view(shell, state.get())),
        )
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
                if let Modal::Terminate(session) = modal {
                    return terminate::view(shell, *session);
                }
                if let Modal::Permit(asked) = modal {
                    return permit::view(shell, *asked);
                }
                let inside = match modal {
                    Modal::Palette => palette::view(shell),
                    Modal::Chooser(placement) => chooser::view(shell, *placement),
                    Modal::Finder(extension, view, placement) => {
                        finder::view(shell, extension, view, *placement)
                    }
                    Modal::Extension(_) => el("div"),
                    Modal::Layouts => layouts::view(shell),
                    Modal::MoveTo => move_to::view(shell),
                    Modal::Terminate(_) | Modal::Permit(_) => el("div"),
                };
                over::view(shell, inside)
            }),
        );
    over::follow_extensions(shell);
    shell.follow_permits();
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

/// The shell `opening` describes, with a view made of each pane its model
/// has.
fn open(spawn: Spawn, opening: Opening) -> Shell {
    let (model, set_model) = signal(opening.model);
    let theme = Theme::from_config(&opening.config);
    crate::window::set_animation_every_nth_refresh(opening.config.ui.animation_every_nth_refresh);
    let configured_size = Cell::new(theme.font_size);
    let sessions = Held::default();
    (sessions.borrow_mut())
        .extend((opening.sessions.into_iter()).map(|(id, session)| (id, Rc::new(session))));
    let (theme, set_theme) = signal(theme);
    let (modal, set_modal) = signal(None);
    let (context_menu, set_context_menu) = signal(None);
    let (held, set_held) = signal(Vec::new());
    let (lent, set_lent) = signal(None);
    let (resizing, set_resizing) = signal(None);
    let (moving, set_moving) = signal(None);
    let (remade, set_remade) = signal(HashMap::new());
    let (status_asked, set_status_asked) = signal(0);
    let (extensions_taken, set_extensions_taken) = signal(0);
    let (permits_changed, set_permits_changed) = signal(0);
    let shell = Shell {
        model,
        set_model,
        theme,
        set_theme,
        mode: memo(move |_| model.with(Workspace::is_workspace_mode_active)),
        cursor: memo(move |_| model.with(Workspace::cursor_pane_id)),
        modal,
        set_modal,
        context_menu,
        set_context_menu,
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
        extensions_taken,
        set_extensions_taken,
        permits_changed,
        set_permits_changed,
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
            starter: opening.starter,
            reload_terminals: opening.reload_terminals,
            reloading: Cell::new(None),
            unnamed: RefCell::default(),
            extensions: extensions::Extensions::new(
                opening.extensions,
                (opening.read_extensions).unwrap_or_else(|| Arc::new(crate::extension::load_all)),
            ),
            workspace_feed: Arc::default(),
            theme_feed: Arc::default(),
            status_place: Cell::new(None),
            status_bar: RefCell::new(None),
            permits: opening.permits.unwrap_or_else(|| {
                let granted = &opening.config.grants.extension;
                Arc::new(crate::permits::Permits::new(granted, None))
            }),
            permit_asking: RefCell::default(),
            permit_asked: Cell::new(0),
            fetcher: opening.fetcher.unwrap_or_else(crate::fetch::fetcher),
            over: RefCell::default(),
            over_asked: Cell::new(0),
            context_menu_asked: Cell::new(0),
            choices: Cell::new(None),
            instances: instances::Instances::default(),
            said_unknown: RefCell::default(),
            providers: extension_calls::Providers::default(),
            hosting: hosted::Hosting::default(),
            finder_walks: Arc::default(),
            config: RefCell::new(opening.config.clone()),
            startup_layout_applied: Cell::new(false),
            save_theme: opening.save_theme,
            settings_file: opening.settings_file,
            settings: RefCell::default(),
            arrived: Arc::default(),
            owner: Owner::current().expect("an owner"),
        })),
        root: el("div"),
    };
    // The panes' views: one for each pane, made as the model first has it
    // (and again as it is asked to be), let go of as it lets it go.
    // (A set: the order the model has the panes in says nothing of their
    // views.)
    let entries = memo(move |_| {
        let panes = shell.model.with(Workspace::all_pane_ids);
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
    shell
}
