//! The board: the task list and one task's thread, as two views over
//! `horizon-board`'s store. Neither holds the other: a pane split puts
//! them side by side.
//!
//! What the views decide from has no UI in it (`model`, `activity`,
//! `chrome`, `measure`): the tree order, folding, the selection, where a
//! dragged row lands, the key maps and the fixed labels. A view reads and writes the store off the UI thread
//! and takes the answers in at the page's next poll, and reads again when
//! the store's log says something was written.

use horizon_ui::Accessor;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use activity::BoardSessionActivity;
use horizon_board::{Item, Store, StoreError};
use horizon_ui::{Callback, signal};
use horizon_ui::{Component, El};
use horizon_workspace::SessionId;

use crate::background::{Background, Coming};
use horizon_components::{Chip, Tone};

pub mod activity;
pub mod chrome;
pub mod list;
pub mod measure;
pub mod model;
pub mod plugin;
pub mod thread;

pub use list::{BoardList, BoardListView};
pub use thread::{BoardThread, BoardThreadView};

/// Where a view's store is: a project's, by a directory in it, or one
/// handed in whole (a test's, which refuses writes).
#[derive(Clone)]
pub enum Source {
    Root(PathBuf),
    Ready(Store),
}

impl Source {
    /// The directory the store is a project's by, if it is one's.
    pub fn root(&self) -> Option<PathBuf> {
        match self {
            Self::Root(root) => Some(root.clone()),
            Self::Ready(_) => None,
        }
    }

    fn open(&self) -> Result<Store, StoreError> {
        match self {
            Self::Root(root) => Store::from_dir(root),
            Self::Ready(store) => Ok(store.clone()),
        }
    }
}

/// A read or a write of the store.
type Job<T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send>>;

/// Runs `job` over `source`'s store on a thread of its own: its answer,
/// for the UI thread to wait on.
fn run<T: Send + 'static>(
    background: &Background,
    source: Source,
    job: impl FnOnce(Store) -> Job<T> + Send + 'static,
) -> Coming<Result<T, StoreError>> {
    background.run(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(StoreError::Io)?;
        runtime.block_on(job(source.open()?))
    })
}

/// Calls `written` on the UI thread whenever the log of the store at
/// `root` takes a write, from this process or another, until what is
/// returned is dropped.
fn follow(
    root: PathBuf,
    background: Background,
    written: impl Fn() + 'static,
) -> tokio::sync::oneshot::Sender<()> {
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let written = background.listen(move |()| written());
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        runtime.block_on(async move {
            let Ok(store) = Store::from_dir(&root) else {
                return;
            };
            let mut lines = tokio::select! {
                biased;
                _ = &mut stopped => return,
                lines = store.subscribe(None) => match lines {
                    Ok(lines) => lines,
                    Err(_) => return,
                },
            };
            // The first line is the log as it stands. The view read the
            // log before this was listening, and a write between the two
            // comes with no line of its own: it is read again once.
            if !matches!(lines.next_line().await, Ok(Some(_))) {
                return;
            }
            written.tell(());
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stopped => return,
                    line = lines.next_line() => match line {
                        Ok(Some(_)) => written.tell(()),
                        _ => return,
                    },
                }
            }
        });
    });
    stop
}

/// The tone a task's status is drawn in, as a chip or a dot.
fn tone(item: &Item) -> Tone {
    if item.is_closed {
        return Tone::Muted;
    }
    match item.status.trim() {
        "done" => Tone::Success,
        "review" => Tone::Info,
        "blocked" | "見送り" => Tone::Warning,
        "進行中" | "doing" | "設計中" => Tone::Accent,
        _ => Tone::Muted,
    }
}

/// What the sessions a board's tasks are bound to are doing, as whoever
/// placed the view says: a view draws it and does not find it out.
pub type Activity = Accessor<std::collections::HashMap<SessionId, BoardSessionActivity>>;

/// What a board view and whoever placed it say to each other of the
/// sessions its tasks are bound to.
#[derive(Clone, Copy)]
pub struct Sessions {
    pub activity: Activity,
    /// Told the sessions the view's tasks are bound to, each once, as
    /// they change: for whoever placed it to find out what they are doing.
    pub on_bound: Callback<Vec<SessionId>>,
}

impl Sessions {
    /// For a view nobody tells anything: no session is doing anything
    /// that is known.
    pub fn untold() -> Self {
        Self {
            activity: signal(std::collections::HashMap::new()).0,
            on_bound: Callback::new(|_| {}),
        }
    }
}

/// A chip in `into` for what the session a task is bound to is doing
/// (`activity`), there while the task is bound to one.
fn activity_chip(into: El, activity: impl Fn() -> Option<BoardSessionActivity> + Clone + 'static) {
    let shown = activity.clone();
    let (toned, said) = (activity.clone(), activity);
    into.when(
        move || shown().is_some(),
        move || {
            let (toned, said) = (toned.clone(), said.clone());
            // (Named for whoever looks for it; no rule is about it.)
            Chip {
                tone: (move || match toned() {
                    Some(BoardSessionActivity::Failed) => Tone::Danger,
                    Some(
                        BoardSessionActivity::Running
                        | BoardSessionActivity::ToolRunning
                        | BoardSessionActivity::WaitingForApproval,
                    ) => Tone::Accent,
                    _ => Tone::Muted,
                })
                .into(),
                text: (move || {
                    said()
                        .map(|state| state.label().to_string())
                        .unwrap_or_default()
                })
                .into(),
            }
            .class("activity")
        },
    );
}

/// A refused write, as the notice line says it.
fn write_refusal(error: &StoreError) -> String {
    match error {
        StoreError::ReadOnly => chrome::READ_ONLY_REFUSAL.to_string(),
        other => other.to_string(),
    }
}
