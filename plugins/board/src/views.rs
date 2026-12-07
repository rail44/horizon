//! What the board's two views share -- the store, what reads and writes
//! it, what the sessions its tasks are bound to are doing -- and each view
//! as a pane shows it, with its commands.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;

use horizon_board::{Item, Store, StoreError};
use horizon_components::{Chip, Tone};
use horizon_ui::commands::Command;
use horizon_ui::guest::bindings::horizon::ui::workspace;
use horizon_ui::guest::{self, Place};
use horizon_ui::{Accessor, Callback, Component, El, memo, on_cleanup};

use crate::activity::BoardSessionActivity;
use crate::chrome;
use crate::list::{self, BoardList, BoardListView};
use crate::model::{Keyed, ListCommand, ThreadCommand};
use crate::thread::{self, BoardThread, BoardThreadView};

/// The project `directory` is in, by its main root.
pub fn project_of(directory: &str) -> Result<String, String> {
    horizon_project::project_root(Path::new(directory))
        .map(|root| root.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{directory} is in no repository: a board is a project's"))
}

/// Opens the board of the project the session the keys are in works in,
/// in a new tab.
pub fn open_board() -> Result<(), String> {
    let refused = || "the board is of the project the active session works in; none is active";
    let now = workspace_now();
    let focused = now.focus.ok_or_else(refused)?;
    let directory = (now.sessions.into_iter())
        .find(|session| session.id == focused)
        .and_then(|session| session.directory);
    let project = project_of(&directory.ok_or_else(refused)?)?;
    guest::show(&crate::board::list::State { project }, Place::NewTab);
    Ok(())
}

/// Writes `request` (JSON) to `project`'s board, as its one writer: the
/// reply, as JSON. Its views read again as its file is written.
pub fn write(project: &str, request: &str) -> Result<String, String> {
    let request: horizon_board::write::Request =
        serde_json::from_str(request).map_err(|error| format!("not a board write: {error}"))?;
    let path = horizon_board::events_path(Path::new(project));
    let (reply, _) =
        horizon_board::write::perform(&path, request).map_err(|error| error.to_string())?;
    serde_json::to_string(&reply).map_err(|error| error.to_string())
}

/// The store a view reads and writes: its project's, which this instance
/// is the one writer of.
pub type Source = Store;

fn store_of(project: &str) -> Source {
    Store::own(horizon_board::events_path(Path::new(project)))
}

/// A read or a write of the store.
pub type Job<T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send>>;

/// `job` over `source`'s store.
pub fn run<T>(source: Source, job: impl FnOnce(Store) -> Job<T>) -> Job<T> {
    job(source)
}

/// Calls `written` whenever `source`'s file is written, from this
/// instance or by whoever else writes it, until what is returned is
/// dropped.
pub fn follow(source: &Source, written: impl Fn() + 'static) -> guest::Watch {
    guest::watch(&source.path().to_string_lossy(), written)
}

/// What the sessions a board's tasks are bound to are doing, by their ids.
pub type Activity = Accessor<HashMap<String, BoardSessionActivity>>;

/// The workspace as it is now, read once.
fn workspace_now() -> workspace::State {
    let (now, _) = workspace::workspace();
    now
}

/// What the workspace's sessions are doing, as a board row says it.
fn activity() -> Activity {
    let workspace = guest::state(workspace::workspace());
    memo(move |_| {
        workspace.with(|at| {
            (at.sessions.iter())
                .filter_map(|session| {
                    let doing = session.activity.as_ref()?;
                    Some((session.id.clone(), BoardSessionActivity::of(&doing.state)))
                })
                .collect()
        })
    })
}

/// The tone a task's status is drawn in, as a chip or a dot.
pub fn tone(item: &Item) -> Tone {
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

/// A chip in `into` for what the session a task is bound to is doing
/// (`activity`), there while the task is bound to one.
pub fn activity_chip(
    into: El,
    activity: impl Fn() -> Option<BoardSessionActivity> + Clone + 'static,
) {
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

/// A chip in `into` saying how much of it is unread (`unread`), there while
/// there is any.
pub fn unread_chip(into: El, unread: impl Fn() -> usize + Clone + 'static) {
    let shown = unread.clone();
    into.when(
        move || shown() > 0,
        move || {
            let unread = unread.clone();
            Chip {
                tone: Tone::Accent.into(),
                text: (move || chrome::unread_count(unread())).into(),
            }
        },
    );
}

/// A refused write, as the notice line says it.
pub fn write_refusal(error: &StoreError) -> String {
    match error {
        StoreError::ReadOnly => chrome::READ_ONLY_REFUSAL.to_string(),
        other => other.to_string(),
    }
}

/// A view's key table as the keys its element takes, each telling its
/// command to `run`.
pub fn keyed<C: Clone + 'static>(
    table: &[Keyed<C>],
    run: Callback<C>,
) -> Vec<horizon_ui::keys::Key> {
    (table.iter())
        .map(|keyed| {
            let group = horizon_ui::keys::Key::group(keyed.spelled, keyed.label);
            (keyed.bound.iter()).fold(group, |key, bound| {
                let (name, command) = bound.clone();
                key.bind(name, move || run.run(command.clone()))
            })
        })
        .collect()
}

/// The elements a view has built, by the key of what each shows, as last
/// built: a key built again takes its new element's place, and an element
/// gone from the page is forgotten with it.
pub struct Elements<K>(Rc<RefCell<HashMap<K, El>>>);

impl<K> Clone for Elements<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K> Default for Elements<K> {
    fn default() -> Self {
        Self(Rc::default())
    }
}

impl<K: Clone + Eq + Hash + 'static> Elements<K> {
    /// Keeps `element` as `key`'s until what it was built in goes.
    pub fn keep(&self, key: K, element: El) {
        self.0.borrow_mut().insert(key.clone(), element);
        let kept = self.clone();
        on_cleanup(move || {
            let mut known = kept.0.borrow_mut();
            if known.get(&key) == Some(&element) {
                known.remove(&key);
            }
        });
    }

    /// The element kept as `key`'s, if it is still on the page.
    pub fn get(&self, key: &K) -> Option<El> {
        self.0.borrow().get(key).copied()
    }

    /// Every element kept, with its key.
    pub fn entries(&self) -> Vec<(K, El)> {
        (self.0.borrow().iter())
            .map(|(key, element)| (key.clone(), *element))
            .collect()
    }
}

/// The task list of `project`'s board, with its commands.
pub fn list(project: String) -> El {
    let shown = project.clone();
    let list = BoardList::new(store_of(&project), activity(), move |asked| match asked {
        // (Beside the list: in the tab's thread pane, else a split.)
        list::Asked::OpenThread(task) => {
            let state = crate::board::thread::State {
                project: shown.clone(),
                task,
            };
            guest::show(&state, Place::Beside);
        }
    });
    let view = BoardListView {
        list,
        on_command: Callback::new(move |command| list.execute(command)),
    }
    .view();
    let command = |name: &str, title: &str, description: &str, command: ListCommand| {
        Command::new(name, title, move || list.execute(command.clone())).description(description)
    };
    view.commands(vec![
        Command::new(
            "toggle-board-expansion",
            "Toggle Board Expansion",
            move || {
                if let Some(task) = list.selected.get_untracked() {
                    list.execute(ListCommand::ToggleExpansion(task));
                }
            },
        )
        .description("Fold the selected task's children away, or open them again."),
        command(
            "toggle-board-finished-band",
            "Show or Hide Finished Tasks",
            "Fold the board list's finished band open or shut.",
            ListCommand::ToggleFinished,
        ),
        command(
            "open-board-related-item",
            "Open Board Task",
            "Open the selected task's thread beside the board list.",
            ListCommand::OpenThread,
        ),
        command(
            "add-board-task",
            "Add Board Task",
            "Create a task from the name entered in the board.",
            ListCommand::AddTask,
        ),
        command(
            "move-board-task-up",
            "Move Board Task Up",
            "Move this task before its previous sibling.",
            ListCommand::MoveUp,
        ),
        command(
            "move-board-task-down",
            "Move Board Task Down",
            "Move this task after its next sibling.",
            ListCommand::MoveDown,
        ),
        // (A drop carries its own move out where it lands.)
        command(
            "reorder-board-task",
            "Reorder Board Task",
            "Apply the dragged task position among its siblings.",
            ListCommand::Reorder,
        ),
    ])
}

/// The thread of `project`'s task `task`, with its commands.
pub fn thread(project: String, task: u64) -> El {
    let thread = BoardThread::new(
        store_of(&project),
        Accessor::value(task),
        activity(),
        move |asked| match asked {
            // (A task's session the workspace has is shown.)
            thread::Asked::OpenSession { session, failed } => {
                let known = (workspace_now().sessions.iter()).any(|known| known.id == session);
                match known {
                    true => guest::bindings::horizon::ui::session_control::show(&session),
                    false => failed.run("the workspace has no such session".to_string()),
                }
            }
            // (Sending a task's session what was written is not the
            // board's now: board #114, 2026-11-28.)
            thread::Asked::Consult { failed, .. } => {
                failed.run("the board no longer sends a task's session".to_string());
            }
        },
    );
    let view = BoardThreadView {
        thread,
        on_command: Callback::new(move |command| thread.execute(command)),
    }
    .view();
    let command = |name: &str, title: &str, description: &str, command: ThreadCommand| {
        Command::new(name, title, move || thread.execute(command.clone())).description(description)
    };
    view.commands(vec![
        command(
            "open-board-task-session",
            "Open Task Working History",
            "Open the ordinary agent session associated with this task.",
            ThreadCommand::OpenTaskSession,
        ),
        Command::new("back-board-list", "Back to Task List", move || {
            let state = crate::board::list::State {
                project: project.clone(),
            };
            guest::show(&state, Place::Beside);
        })
        .description("Move focus from this thread back to the board list beside it."),
        command(
            "post-board-message",
            "Send Board Message",
            "Send the consultation input to this task session.",
            ThreadCommand::PostMessage,
        ),
        command(
            "save-board-state",
            "Save Task State",
            "Save the project-defined state entered for this task.",
            ThreadCommand::SaveStatus,
        ),
        command(
            "toggle-board-closed",
            "Close or Reopen Task",
            "Close or reopen the task independently of its project-defined state.",
            ThreadCommand::ToggleClosed,
        ),
    ])
}
