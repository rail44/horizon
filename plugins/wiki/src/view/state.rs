//! What the wiki view keeps, and what is done to it: the thread in focus
//! and those open, what is being written, and the comment sent. Which
//! page is shown, and the way back, is whoever places the view's: the
//! view shows it, and tells of a link followed and the way back taken.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use horizon_ui::Accessor;
use horizon_ui::guest::Selected;
use horizon_ui::{Callback, El, Page, el};
use horizon_ui::{Resource, Setter, Stored, effect, memo, signal, untrack};
use horizon_wiki::Store;

use horizon_components::{Clock, markdown, now_ms};
use horizon_markdown::{LinkTarget, resolve_link};
use horizon_wiki::annotation::{Agent, markdown_body};
use horizon_wiki::view_model::{PlacedThread, WikiPage};

use super::{Wiki, styles};

const NO_SELECTION: &str = "Select text in the page to comment on it";
const UNSUPPORTED_LINK: &str = "Not a wiki page";

/// What the field is for: a new thread on a passage (its logical
/// characters), or a reply in a thread (by its root's id).
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Selection(Range<usize>),
    Thread(String),
}

/// Where an open thread is read: in a margin beside the text (in the page
/// on a narrow pane), or in a dialog over the page, with only each
/// thread's head line in the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentLayout {
    Margin,
    Dialog,
}

/// A comment written to a page's thread log: the store it was written to,
/// the page, the thread the comment is in, and the thread it started where
/// it started one.
struct Written {
    store: Store,
    page: uuid::Uuid,
    thread: String,
    started: Option<String>,
}

/// A comment as it was sent: what it is written to is the page shown
/// then, whatever is shown once it is written.
struct Comment {
    store: Store,
    /// The page's file.
    path: PathBuf,
    /// The page's name.
    name: String,
    text: String,
    on: On,
}

/// What a comment is on.
enum On {
    /// A new thread on the page's logical characters.
    Selection(Range<usize>),
    /// A reply in the thread of `root` on `page`, after its comment
    /// `last`.
    Reply {
        page: uuid::Uuid,
        root: String,
        last: String,
    },
}

impl Comment {
    /// Writes it as the owner's comment, where the wiki has an owner.
    fn write(&self) -> Option<Result<Written, String>> {
        // (The owner is the installation's, kept beside the wiki.)
        let owner = (self.path.parent().and_then(Path::parent))
            .and_then(|root| horizon_wiki::thread::owner_id(root).ok())?;
        let creator = Agent::person(owner, "owner");
        let store = &self.store;
        Some(match &self.on {
            On::Selection(chars) => store
                .ask(
                    &self.name,
                    chars.clone(),
                    creator,
                    markdown_body(&self.text),
                )
                .map(|(page, root)| Written {
                    store: store.clone(),
                    page,
                    thread: root.id.clone(),
                    started: Some(root.id),
                })
                .map_err(|error| error.to_string()),
            On::Reply { page, root, last } => store
                .reply(*page, last, creator, markdown_body(&self.text))
                .map(|_| Written {
                    store: store.clone(),
                    page: *page,
                    thread: root.clone(),
                    started: None,
                })
                .map_err(|error| error.to_string()),
        })
    }
}

/// What the view keeps that is not a signal.
pub(super) struct Held {
    /// The watches on the files drawn from: a change of one reads the
    /// page again.
    pub(super) watches: RefCell<Vec<horizon_ui::guest::Watch>>,
    /// Each block's element.
    pub(super) blocks: RefCell<HashMap<usize, El>>,
    /// What is in the margin, in order: the block each item is beside and
    /// the item's slot. And each slot's element.
    pub(super) beside: RefCell<Vec<(usize, String)>>,
    pub(super) asides: RefCell<HashMap<String, El>>,
    /// Whether a comment sent is being written: another is not sent
    /// until it is.
    pub(super) sending: Cell<bool>,
}

/// What the view keeps.
#[derive(Clone, Copy)]
pub(super) struct State {
    pub(super) path: Accessor<Option<PathBuf>>,
    pub(super) on_follow: Callback<PathBuf>,
    pub(super) on_back: Callback<()>,
    pub(super) open_url: Callback<String>,
    /// The page and its threads as last read.
    pub(super) file: Resource<Option<Result<Arc<WikiPage>, String>>>,
    /// The page as last read: one that could not be read again leaves it
    /// as it was.
    pub(super) page: Accessor<Option<Arc<WikiPage>>>,
    /// The time the posts' ages are told from.
    pub(super) clock: Clock,
    /// Why the page could not be read, when it could not.
    pub(super) error: Accessor<Option<String>>,
    /// The thread in focus, and the threads open, of those the page has.
    pub focused: Accessor<Option<String>>,
    pub(super) set_focused: PageSetter<Option<String>>,
    pub expanded: Accessor<HashSet<String>>,
    pub(super) set_expanded: PageSetter<HashSet<String>>,
    /// What the field is for, while the page has its thread.
    pub target: Accessor<Option<Target>>,
    pub(super) set_target: PageSetter<Option<Target>>,
    /// The logical characters selected in the page.
    pub selection: Accessor<Option<Range<usize>>>,
    pub(super) set_selection: PageSetter<Option<Range<usize>>>,
    pub notice: Accessor<Option<String>>,
    pub(super) set_notice: PageSetter<Option<String>>,
    pub(super) typed: Accessor<String>,
    pub(super) set_typed: Setter<String>,
    pub layout: Accessor<CommentLayout>,
    pub(super) set_layout: Setter<CommentLayout>,
    /// Where each item of the margin is from the margin's top, by slot,
    /// and how far down the items reach.
    pub(super) tops: Accessor<HashMap<String, f64>>,
    pub(super) set_tops: Setter<HashMap<String, f64>>,
    pub(super) reach: Accessor<f64>,
    pub(super) set_reach: Setter<f64>,
    pub(super) held: Stored<Rc<Held>>,
    pub element: El,
    pub(super) scroll: El,
}

/// Writes a value kept for the page shown ([`of_page`]).
pub(super) struct PageSetter<T: 'static> {
    set: Setter<(Option<PathBuf>, T)>,
    path: Accessor<Option<PathBuf>>,
    empty: Stored<T>,
}

impl<T: 'static> Clone for PageSetter<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for PageSetter<T> {}

impl<T: Clone + 'static> PageSetter<T> {
    pub(super) fn set(&self, value: T) {
        self.set.set((self.path.get_untracked(), value));
    }

    /// Changes the value in place: the page's, or as it starts where it
    /// was another page's.
    pub(super) fn update(&self, change: impl FnOnce(&mut T)) {
        let now = self.path.get_untracked();
        let empty = self.empty.with(T::clone);
        self.set.update(|(of, value)| {
            if *of != now {
                *of = now;
                *value = empty;
            }
            change(value);
        });
    }
}

/// A value kept for the page shown: one written while another page was
/// shown reads as it starts (`empty`), so that each page starts afresh.
fn of_page<T: Clone + 'static>(
    path: Accessor<Option<PathBuf>>,
    empty: T,
) -> (Accessor<T>, PageSetter<T>) {
    let (held, set) = signal((path.get_untracked(), empty.clone()));
    let empty = Stored::new(empty);
    let read = Accessor::from(move || {
        let now = path.get();
        held.with(|(of, value)| match *of == now {
            true => value.clone(),
            false => empty.with(T::clone),
        })
    });
    (read, PageSetter { set, path, empty })
}

/// One line of the page: a block of its text, or something set after one.
impl State {
    /// A view of a wiki: its signals, its held handles, and the two
    /// elements the view is built around.
    pub(super) fn new(given: Wiki) -> Self {
        let Wiki {
            path,
            on_follow,
            on_back,
            open_url,
            ..
        } = given;
        // (Read in the task the load runs: a call of the host's that is not
        // `async` may not wait on a file.)
        let file = path.load(|path| async move { path.and_then(|path| Self::read(&path)) });
        let page = memo(move |was: Option<&Option<Arc<WikiPage>>>| {
            file.with(|read| match read.and_then(Option::as_ref) {
                Some(Ok(page)) => Some(page.clone()),
                Some(Err(_)) => was.cloned().flatten(),
                None => None,
            })
        });
        let error = Accessor::from(move || {
            file.with(|read| match read.and_then(Option::as_ref) {
                Some(Err(error)) => Some(error.clone()),
                _ => None,
            })
        });
        let clock = Clock::new(now_ms, move || page.track());
        // The page's threads: what is open or in focus is so while its
        // thread is there.
        let roots = memo(move |_| {
            page.with(|page| {
                (page.iter().flat_map(|page| &page.threads))
                    .map(|placed| placed.thread.root.id.clone())
                    .collect::<HashSet<String>>()
            })
        });
        let (focused_any, set_focused) = of_page(path, None::<String>);
        let focused = Accessor::from(move || {
            (focused_any.get()).filter(|root| roots.with(|roots| roots.contains(root)))
        });
        let (expanded_any, set_expanded) = of_page(path, HashSet::<String>::new());
        let expanded = Accessor::from(move || {
            let roots = roots.get();
            expanded_any.with(|expanded| expanded.intersection(&roots).cloned().collect())
        });
        let (target_any, set_target) = of_page(path, None::<Target>);
        let target = Accessor::from(move || {
            target_any.get().filter(|target| match target {
                Target::Thread(root) => roots.with(|roots| roots.contains(root)),
                Target::Selection(_) => true,
            })
        });
        let (selection, set_selection) = of_page(path, None);
        let (notice, set_notice) = of_page(path, None);
        let (typed, set_typed) = signal(String::new());
        let (layout, set_layout) = signal(CommentLayout::Margin);
        let (tops, set_tops) = signal(HashMap::new());
        let (reach, set_reach) = signal(0.);
        Self {
            path,
            on_follow,
            on_back,
            open_url,
            file,
            page,
            clock,
            error,
            focused,
            set_focused,
            expanded,
            set_expanded,
            target,
            set_target,
            selection,
            set_selection,
            notice,
            set_notice,
            typed,
            set_typed,
            layout,
            set_layout,
            tops,
            set_tops,
            reach,
            set_reach,
            held: Stored::new(Rc::new(Held {
                watches: RefCell::default(),
                blocks: RefCell::default(),
                beside: RefCell::default(),
                asides: RefCell::default(),
                sending: Cell::new(false),
            })),
            element: el("div").class(styles::WIKI).attr("tabindex", "0"),
            scroll: el("div").class(styles::SCROLL),
        }
    }

    pub(super) fn held(&self) -> Rc<Held> {
        self.held.with(Rc::clone)
    }

    pub(super) fn store(&self) -> Option<Store> {
        (self.path.get_untracked().as_deref())
            .and_then(Path::parent)
            .map(Store::at)
    }

    pub(super) fn page_name(path: &Path) -> Option<String> {
        (path.file_stem()).map(|stem| stem.to_string_lossy().into_owned())
    }

    /// A page is the one shown now: what was kept of the one before goes,
    /// and it is watched and read.
    pub(super) fn show(&self) {
        self.scroll.scroll_to(0., 0.);
        self.watch();
    }

    /// Watches the page's file and, once the page has an id, its thread
    /// log and the list of comments being answered.
    pub(super) fn watch(&self) {
        let held = self.held();
        let Some(path) = self.path.get_untracked() else {
            return;
        };
        let id = self.page.get_untracked().and_then(|page| page.id);
        let store = self.store();
        let this = *self;
        // (In a task: the directory of the threads is made first, and an
        // effect, where this is called, may not wait on a file.)
        horizon_ui::guest::spawn(async move {
            let mut files = vec![path];
            if let (Some(store), Some(id)) = (store, id) {
                let _ = std::fs::create_dir_all(store.threads_dir());
                files.push(store.thread_log_path(id));
                files.push(store.replying_path());
            }
            *held.watches.borrow_mut() = (files.into_iter())
                .map(|file| {
                    horizon_ui::guest::watch(&file.to_string_lossy(), move || this.reload())
                })
                .collect();
        });
    }

    /// Reads the page and its threads again.
    pub fn reload(&self) {
        self.file.refetch();
    }

    /// The page at `path` and its threads, as read now; nothing where the
    /// path names no page of a wiki.
    fn read(path: &Path) -> Option<Result<Arc<WikiPage>, String>> {
        let store = path.parent().map(Store::at)?;
        let name = Self::page_name(path)?;
        Some(WikiPage::load(&store, &name).map(Arc::new))
    }

    /// What follows a page read with another id than the one before: its
    /// thread log is watched, and comments nobody is answering are handed
    /// to their threads' sessions (they were left when Horizon last
    /// stopped).
    pub(super) fn follow_reads(&self) {
        let this = *self;
        effect(move |had| {
            let (id, left) = this.page.with(|page| {
                let Some(page) = page else {
                    return (None, false);
                };
                let left = (page.threads.iter()).any(|placed| {
                    !horizon_wiki::agent::unanswered(&placed.thread).is_empty()
                        && !placed.replying(&page.replying)
                });
                (page.id, left)
            });
            if id != had.flatten() {
                untrack(|| this.watch());
                if let (true, Some(id), Some(store)) = (left, id, this.store()) {
                    // (A job: it goes on if the view goes.)
                    horizon_ui::guest::job(crate::answer::settle_threads(
                        store.dir().to_string_lossy().into_owned(),
                        id.to_string(),
                    ));
                }
            }
            id
        });
    }

    pub(super) fn placed(&self, root: &str) -> Option<PlacedThread> {
        let page = self.page.get_untracked()?;
        (page.threads.iter())
            .find(|placed| placed.thread.root.id == root)
            .cloned()
    }

    /// Opens a thread, with the field for a reply in it and its passage
    /// in view.
    pub fn focus_thread(&self, root: String) {
        self.open(root.clone());
        self.set_target.set(Some(Target::Thread(root)));
    }

    /// Opens `root` and puts it in focus.
    fn open(&self, root: String) {
        self.expand(root.clone());
        self.set_focused.set(Some(root));
    }

    /// Opens `root` in the page, without putting it in focus.
    fn expand(&self, root: String) {
        self.set_expanded.update(|expanded| {
            expanded.insert(root);
        });
    }

    /// Goes to the other layout. A thread or form being worked on carries
    /// over: the dialog shows it, or it opens in the margin.
    pub fn switch_layout(&self) {
        self.set_layout.update(|layout| {
            *layout = match layout {
                CommentLayout::Margin => CommentLayout::Dialog,
                CommentLayout::Dialog => CommentLayout::Margin,
            }
        });
        match self.target.get_untracked() {
            Some(Target::Thread(root)) => self.expand(root),
            Some(Target::Selection(_)) => {}
            None => {
                self.element.focus();
            }
        }
    }

    pub(super) fn in_dialog(&self) -> bool {
        self.layout.get_untracked() == CommentLayout::Dialog
    }

    pub(super) fn toggle_thread(&self, root: String) {
        if self.in_dialog() || !self.expanded.with(|expanded| expanded.contains(&root)) {
            self.focus_thread(root);
            return;
        }
        self.set_expanded.update(|expanded| {
            expanded.remove(&root);
        });
        if self.focused.get_untracked().as_ref() == Some(&root) {
            self.set_focused.set(None);
        }
        if self.target.get_untracked() == Some(Target::Thread(root)) {
            self.set_target.set(None);
            self.element.focus();
        }
    }

    /// Starts a comment on what is selected in the page.
    pub fn comment_on_selection(&self) {
        match self.selection.get_untracked() {
            Some(chars) => {
                self.set_target.set(Some(Target::Selection(chars)));
                self.set_notice.set(None);
            }
            None => self.set_notice.set(Some(NO_SELECTION.to_string())),
        }
    }

    pub(super) fn cancel(&self) {
        self.set_target.set(None);
        self.set_typed.set(String::new());
        self.element.focus();
    }

    /// Writes what is typed: a new thread on the passage, or a reply in
    /// the thread.
    pub(super) fn send(&self) {
        let held = self.held();
        if held.sending.get() {
            return;
        }
        let text = self.typed.get_untracked().trim().to_string();
        let Some(comment) = (self.target.get_untracked()).and_then(|on| self.comment(on, text))
        else {
            return;
        };
        held.sending.set(true);
        let this = *self;
        // (Written in a task: the key's handler may not wait on a file.)
        horizon_ui::guest::spawn(async move {
            let written = comment.write();
            held.sending.set(false);
            if let Some(written) = written {
                this.sent(&comment.path, written);
            }
        });
    }

    /// `text` as a comment on `target` of the page shown, where there is
    /// something to write it to.
    fn comment(&self, target: Target, text: String) -> Option<Comment> {
        let (store, path) = (self.store()?, self.path.get_untracked()?);
        let name = Self::page_name(&path).filter(|_| !text.is_empty())?;
        let on = match target {
            Target::Selection(chars) => On::Selection(chars),
            Target::Thread(root) => {
                let page = self.page.get_untracked().and_then(|page| page.id)?;
                let last = self.placed(&root)?.thread.last().id.clone();
                On::Reply { page, root, last }
            }
        };
        Some(Comment {
            store,
            path,
            name,
            text,
            on,
        })
    }

    /// Takes what a comment on the page at `path` wrote: the thread's
    /// session is handed it, and the field and the thread follow where
    /// that page is still the one shown.
    fn sent(&self, path: &Path, written: Result<Written, String>) {
        let shown = (self.path.try_get_untracked()).is_some_and(|now| now.as_deref() == Some(path));
        match written {
            Ok(Written {
                store,
                page,
                thread,
                started,
            }) => {
                // The thread's session is handed the comment apart from the
                // view, which may go before the answer comes.
                horizon_ui::guest::job(crate::answer::answer_thread(
                    store.dir().to_string_lossy().into_owned(),
                    page.to_string(),
                    thread.clone(),
                ));
                if !shown {
                    return;
                }
                self.set_notice.set(None);
                self.set_typed.set(String::new());
                // A new thread is open and in focus; the keys go back to
                // the page. A reply leaves the field where it was.
                if let Some(root) = started {
                    self.open(root.clone());
                    if self.in_dialog() {
                        // The dialog stays open on the thread just made.
                        self.set_target.set(Some(Target::Thread(root)));
                    } else {
                        self.set_target.set(None);
                        self.element.focus();
                    }
                } else {
                    // (The field is built again, empty, with the thread.)
                    self.set_target.update(|_| {});
                }
                self.reload();
            }
            Err(error) if shown => self.set_notice.set(Some(error)),
            Err(_) => {}
        }
    }

    pub(super) fn follow_link(&self, target: &str) {
        let Some(current) = self.path.get_untracked() else {
            return;
        };
        match resolve_link(&current, target) {
            LinkTarget::Document(path) if path.parent() == current.parent() => {
                if path != current {
                    self.on_follow.run(path);
                }
            }
            LinkTarget::External(url) => self.open_url.run(url),
            _ => self
                .set_notice
                .set(Some(format!("{UNSUPPORTED_LINK}: {target}"))),
        }
    }

    pub(super) fn back(&self) {
        self.on_back.run(());
    }

    /// The logical characters `selection` covers. Each element the
    /// selection is in says which bytes of its block's source it was
    /// drawn from; its text is read against those bytes' logical text.
    pub(super) fn selected(&self, page: &Page, selection: &[Selected]) -> Option<Range<usize>> {
        let wiki = self.page.get_untracked()?;
        let held = self.held();
        let blocks = held.blocks.borrow();
        let mut covered: Option<Range<usize>> = None;
        for selected in selection {
            let (root, text) = (selected.element(), &selected.text);
            let (start, end) = (selected.start as usize, selected.end as usize);
            let Some(block) = (blocks.iter())
                .find(|(_, element)| page.contains(**element, root))
                .and_then(|(index, _)| wiki.blocks.get(*index))
            else {
                continue;
            };
            let Some(source) = drawn_from(page, root, block) else {
                continue;
            };
            let Some(logical) = wiki.logical_range(source) else {
                continue;
            };
            let at = logical_offsets(text, &wiki.quote_of(logical.clone()));
            let (low, high) = (logical.start + at(start), logical.start + at(end));
            if low < high {
                covered = Some(match covered {
                    Some(earlier) => earlier.start.min(low)..earlier.end.max(high),
                    None => low..high,
                });
            }
        }
        covered
    }
}

/// The bytes of the page's body `element` was drawn from, where the page
/// says: from `block`'s start, the bytes of it the element was drawn of.
fn drawn_from(page: &Page, element: El, block: &Range<usize>) -> Option<Range<usize>> {
    let bytes = page.attribute(element, markdown::SOURCE)?;
    let (start, end) = bytes.split_once('-')?;
    Some(block.start + start.parse::<usize>().ok()?..block.start + end.parse::<usize>().ok()?)
}

/// For drawn text and the logical text it shows, the logical character a
/// byte of the drawn text is at. Each drawn character is matched to the
/// next equal one of the logical text (any white space to any), within a
/// few; one with none (a task's box, an image's text) is passed over.
fn logical_offsets(drawn: &str, logical: &str) -> impl Fn(usize) -> usize + use<> {
    let logical: Vec<char> = logical.chars().collect();
    let same = |a: char, b: char| a == b || (a.is_whitespace() && b.is_whitespace());
    let mut at = Vec::with_capacity(drawn.len() + 1);
    let mut next = 0;
    for character in drawn.chars() {
        at.extend(std::iter::repeat_n(next, character.len_utf8()));
        let found =
            (next..(next + 3).min(logical.len())).find(|index| same(character, logical[*index]));
        if let Some(found) = found {
            next = found + 1;
        }
    }
    at.push(next);
    move |byte| at.get(byte).copied().unwrap_or(next)
}
