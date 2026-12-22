//! What a plugin asks of whatever shows it -- the shell's asks a plugin
//! is given -- and what it asked during a call, done once the call is
//! over ([`Loaded::take_left`]).

use super::*;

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

pub use super::horizon::ui::sessions::{
    Activity as SessionActivity, Attention as SessionAttention, Project as SessionProject, Session,
};

/// What a plugin asks the host to do to a session, named as the host
/// named it to the plugin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionAsk {
    Show(String),
    Terminate(String),
    OpenTerminal(String),
    /// The session not started `was` is the session `is` from here.
    Begin {
        was: String,
        is: String,
    },
    /// The session `id` that `extension` hosts is shown, kept from here
    /// as one that works where `beside` was started.
    Open {
        extension: String,
        id: String,
        beside: String,
    },
}

/// What the host does to the workspace's sessions for a plugin.
#[derive(Clone)]
pub struct SessionAsks {
    /// Does to a session what a plugin asked.
    pub act: Rc<dyn Fn(SessionAsk)>,
}

/// What the host does for a plugin's `finder`: lists the files under the
/// directory the shell started a session the plugin hosts in, and finds
/// that directory, for the plugin to read under.
#[derive(Clone)]
pub struct FinderAsks {
    /// The listing of a session's directory, or why it cannot be given.
    pub list: ListFiles,
    /// A session's directory, or why it is not the plugin's.
    pub directory: SessionDirectory,
}

/// The directory of the session an id names, or why it is not the
/// plugin's.
pub type SessionDirectory = Rc<dyn Fn(&str) -> Result<PathBuf, String>>;

/// The listing of a session's directory, or why it cannot be given.
pub type ListFiles = Rc<dyn Fn(&str) -> Result<FinderListing, String>>;

/// A listing the host began: where it is, and what it gives.
pub struct FinderListing {
    /// The directory listed, absolute.
    pub directory: String,
    /// The files, in batches, then how the listing ended.
    pub items: tokio::sync::mpsc::Receiver<FinderItem>,
    /// Whether the walk is to stop: told as the stream is let go of.
    pub stopped: Arc<AtomicBool>,
}

/// What a listing gives next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinderItem {
    /// Paths from the directory listed, which append to those before.
    Paths(Vec<String>),
    /// The end of the listing.
    Finished(FinderEnd),
}

/// How a listing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinderEnd {
    /// Every entry was looked at.
    Complete,
    /// A limit of the host's stopped the walk.
    Limited,
    /// An entry could not be read, or its name handed on.
    Incomplete,
}

/// A job of a plugin's, held while it runs.
pub struct JobHeld {
    pub(super) id: u64,
}

pub struct ModalShown {
    pub(super) node: NodeId,
    /// Whether the view is there, as whoever put it there says: gone with
    /// them, it is not.
    pub(super) there: std::sync::Weak<ModalThere>,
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

pub use super::horizon::ui::workspace::{CursorTarget, State as WorkspaceState};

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
    /// Opens a file with the plugin that opens files of its media type.
    pub open_file: Option<OpenUrl>,
    /// Told the state of the pane a view (its root) is in, as WAVE text.
    pub set_state: Option<Rc<dyn Fn(u64, String)>>,
    /// Shows a view of the plugin's (`pane.show`).
    pub show: Option<Rc<dyn Fn(Show)>>,
    /// The shell's theme.
    pub theme: Option<ThemeAsks>,
    /// The plugin's own settings.
    pub settings: Option<SettingsAsks>,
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
    /// The files under a session's directory (`finder.list-files`).
    pub finder: Option<FinderAsks>,
    /// The agent's program.
    pub agent_program: Option<Arc<crate::agent_program::AgentProgram>>,
    /// What starts the processes an extension asks for.
    pub starter: Option<Arc<crate::process::Starter>>,
    /// What the plugin may reach outside the page.
    pub permits: Option<PermitAsks>,
}

/// What a plugin may reach outside the page (`crate::permits`), and its
/// person, asked of what they have not permitted.
#[derive(Clone)]
pub struct PermitAsks {
    /// The extension's name, which what it is permitted is kept under.
    pub extension: String,
    /// What its manifest says it reaches.
    pub declared: crate::permits::Declared,
    pub permits: Arc<crate::permits::Permits>,
    /// What makes a request for what a URL names.
    pub fetcher: crate::fetch::Fetcher,
    /// Asks its person whether it may, and answers once they have said.
    pub ask: Rc<dyn Fn(crate::permits::Reach, Permitted)>,
}

/// Where a person's answer goes: that the reach is permitted, or why it
/// is not.
pub type Permitted = tokio::sync::oneshot::Sender<Result<(), String>>;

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
pub type ThemeFeed = crate::host_state::Feed<super::horizon::ui::theme::Seed>;

impl Default for ThemeFeed {
    fn default() -> Self {
        Self::new(super::horizon::ui::theme::Seed {
            surface_base: 0,
            hues: Vec::new(),
            accent: super::horizon::ui::theme::Accent::Hue(0),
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

/// What the host does with a plugin's own settings
/// (`crate::extension_settings`).
#[derive(Clone)]
pub struct SettingsAsks {
    /// The plugin's table of the configuration, as JSON.
    pub feed: Arc<SettingsFeed>,
    /// Puts a value at a path of keys in the table, or with none takes
    /// what is there away, and writes the configuration.
    pub put: PutSetting,
}

/// Puts a value at a path of keys in a plugin's settings, or with none
/// takes what is there away.
pub type PutSetting = Rc<dyn Fn(&[String], Option<toml::Value>) -> Result<(), String>>;

/// A plugin's own settings as it is given them, a state: the shell says
/// what they are whenever they change.
pub type SettingsFeed = crate::host_state::Feed<String>;

/// Writes a seed to the configuration, and says where.
pub type SaveSeed = Rc<dyn Fn(&Seed) -> Result<PathBuf, String>>;

/// Hands a URL to the desktop.
pub type OpenUrl = Rc<dyn Fn(&str)>;

/// What a plugin asks of the host beyond the document.
pub(super) enum Asked {
    /// A URL to hand to the desktop, and whether it was asked while the
    /// plugin was handed what its person did (a press, a key, a command):
    /// one asked otherwise is the plugin's own, and is refused.
    OpenUrl(String, bool),
    /// The path of a file to open with the plugin that opens its type.
    OpenFile(String),
    /// The state of the pane a view (its root) is in, as WAVE text.
    SetState(u64, String),
    Show(Show),
    ApplyTheme(Seed),
    /// The answer goes back to the plugin's task that waits for it.
    SaveTheme(Seed, tokio::sync::oneshot::Sender<Result<String, String>>),
    /// A value put at a path of keys in the plugin's settings, or with
    /// none what is there taken away; the answer goes back to the task
    /// that waits for it.
    PutSetting(
        Vec<String>,
        Option<toml::Value>,
        tokio::sync::oneshot::Sender<Result<(), String>>,
    ),
    /// The listing of a session's directory, its answer going back to the
    /// plugin's task that waits for it.
    ListFiles(
        String,
        tokio::sync::oneshot::Sender<Result<FinderListing, String>>,
    ),
    /// A session's directory, its answer going back to the plugin's task
    /// that waits for it.
    Directory(
        String,
        tokio::sync::oneshot::Sender<Result<PathBuf, String>>,
    ),
    Session(SessionAsk),
    /// Whether its person permits a reach, the answer going back to the
    /// plugin's task that waits for it.
    Permit(crate::permits::Reach, Permitted),
    OpenModal(NodeId, Arc<ModalThere>),
    CloseModal(NodeId),
    SetCursor(NodeId, Option<String>),
    /// A program is to draw one of its elements, by the number it names
    /// the drawing by, or no longer.
    Draw(u64, drawn::ToDraw),
    EndDrawing(u64),
    /// One of its jobs began, or ended.
    JobBegan(u64),
    JobEnded(u64),
    Provided(ProvidedCall),
    /// A resource of an interface's provider, by the number it is held
    /// under, is let go of.
    Released(String, u32),
}

/// Where a view a plugin shows is shown (`pane.show`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Beside the asking view: in the pane its tab has of the view shown,
    /// made again on the state, else in a split of its pane.
    Beside,
    /// As [`Place::Beside`], the keys staying where they are; nowhere,
    /// when the asking view's pane is not one shown now.
    Aside,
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

impl Loaded {
    /// Does what the plugin left for this shell to do.
    pub(super) fn take_left(self: &Rc<Self>) {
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
            self.carry_out(asked);
        }
        self.hear(listens);
    }

    /// Does what the plugin asked of this shell: what `asked` is a handler
    /// for, and nothing where this shell was given none.
    fn carry_out(&self, asked: Asked) {
        match asked {
            Asked::OpenUrl(url, true) => {
                if let Some(open_url) = &self.asks.open_url {
                    open_url(&url);
                }
            }
            Asked::OpenUrl(url, false) => {
                eprintln!(
                    "horizon: a plugin opened {url} by itself, not as its person did: refused"
                );
            }
            Asked::OpenFile(path) => {
                if let Some(open_file) = &self.asks.open_file {
                    open_file(&path);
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
            Asked::PutSetting(key, value, answer) => {
                if let Some(settings) = &self.asks.settings {
                    let _ = answer.send((settings.put)(&key, value));
                }
            }
            // (With no finder given, the answer is dropped, which the
            // plugin's task hears.)
            Asked::ListFiles(session, answer) => {
                let listed = match &self.asks.finder {
                    Some(finder) => (finder.list)(&session),
                    None => Err("the finder is not given to this plugin".to_string()),
                };
                let _ = answer.send(listed);
            }
            Asked::Directory(session, answer) => {
                let found = match &self.asks.finder {
                    Some(finder) => (finder.directory)(&session),
                    None => Err("the finder is not given to this plugin".to_string()),
                };
                let _ = answer.send(found);
            }
            Asked::Session(ask) => {
                if let Some(sessions) = &self.asks.sessions {
                    (sessions.act)(ask);
                }
            }
            // (With nobody to ask, the answer is dropped, which the
            // plugin's task hears.)
            Asked::Permit(reach, answer) => {
                if let Some(permits) = &self.asks.permits {
                    (permits.ask)(reach, answer);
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
            Asked::Draw(id, to_draw) => {
                let drawn = to_draw.draw(self.woken.page.clone());
                self.drawn.borrow_mut().insert(id, drawn);
            }
            Asked::EndDrawing(id) => {
                self.drawn.borrow_mut().remove(&id);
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
                if self.background.answers(&call.interface) {
                    self.background.call(call);
                } else if let Some(provided) = &self.asks.provided {
                    (provided.call)(call);
                }
            }
            Asked::Released(interface, id) => {
                if self.background.answers(&interface) {
                    self.background.release(id);
                } else if let Some(provided) = &self.asks.provided {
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

    /// Has the plugin hear `listens`: where it asked for an event, the
    /// handler that tells it.
    fn hear(self: &Rc<Self>, listens: Vec<(NodeId, &'static str, bool)>) {
        // A handler holds the plugin loosely: the nodes may outlast it.
        for (node, event, capture) in listens {
            let loaded = Rc::downgrade(self);
            if event == horizon_ui::image_paste::EVENT {
                El(node).on_paste_image(move |image| {
                    if let Some(loaded) = loaded.upgrade() {
                        loaded.paste_image(node, image);
                    }
                });
                continue;
            }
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
}
