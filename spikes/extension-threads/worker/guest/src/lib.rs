//! One extension written as plain async Rust over its WIT, as an extension
//! is: a handler starts a task (`spawn`, as `horizon_ui::spawn`), the task
//! awaits a `folder` it imports and sets what is shown, and the view's
//! effect writes to the page what changed. The same component's export of
//! `folder`, instantiated on a thread of its own, does the folding.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use horizon_session_model::agent_model::{AgentEvent, AgentModel};
use horizon_session_model::agent_view::adapter::{SettledUnits, adapt, unix_epoch_ms};
use serde_json::Value;

wit_bindgen::generate!({
    path: "../wit",
    world: "extension",
});

use exports::spike::worker::fold::Folder as Made;
use exports::spike::worker::fold::GuestFolder;
use spike::worker::fold::Folder;
use spike::worker::page;

/// As the agent extension's `shown::event_of` reads a `session/update`.
fn event_of(message: &str) -> Option<AgentEvent> {
    let message: Value = serde_json::from_str(message).ok()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let update = serde_json::from_value(params.get("update")?.clone()).ok()?;
    Some(AgentEvent::Update(Box::new(update)))
}

/// A session's log folded.
struct Fold {
    model: AgentModel,
    settled: SettledUnits,
}

impl Fold {
    fn new(session: &str) -> Self {
        Fold {
            model: AgentModel::of_session(session),
            settled: SettledUnits::default(),
        }
    }

    fn push(&mut self, messages: &[String]) -> u32 {
        let mut read = 0;
        for message in messages {
            if let Some(event) = event_of(message) {
                self.model.apply(event);
                read += 1;
            }
        }
        read
    }

    /// What the pane shows: each unit as it is worded. (`Debug` stands in
    /// for a WIT type of the transcript's.)
    fn shown(&mut self) -> Vec<String> {
        let adapted = adapt(&self.model, false, unix_epoch_ms(), &mut self.settled);
        (adapted.transcript.units.iter()).map(|unit| format!("{unit:?}")).collect()
    }
}

/// The export, on whichever instance is called through it.
struct Exported(RefCell<Fold>);

impl GuestFolder for Exported {
    async fn open(session: String) -> Made {
        Made::new(Exported(RefCell::new(Fold::new(&session))))
    }

    async fn push(&self, messages: Vec<String>) -> u32 {
        self.0.borrow_mut().push(&messages)
    }

    async fn shown(&self) -> Vec<String> {
        self.0.borrow_mut().shown()
    }
}

struct Extension;

impl exports::spike::worker::fold::Guest for Extension {
    type Folder = Exported;
}

type Task = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    /// Tasks asked for and not started yet, and what wakes the task that
    /// starts them (as `horizon_ui::guest::tasks`).
    static ASKED: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
    static STARTER: RefCell<Option<std::task::Waker>> = const { RefCell::new(None) };
    /// The folder the UI side holds while a session is open.
    static FOLDER: RefCell<Option<Rc<Folder>>> = const { RefCell::new(None) };
    /// What is shown, as a signal would hold it: each unit's wording.
    static SHOWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// Runs `task` beside the handler that asked for it (`horizon_ui::spawn`).
fn spawn(task: impl Future<Output = ()> + 'static) {
    ASKED.with(|asked| asked.borrow_mut().push(Box::pin(task)));
    if let Some(starter) = STARTER.with(|starter| starter.borrow().clone()) {
        starter.wake();
    }
}

/// What is shown is set, and the view's effect writes what changed: as a
/// keyed list whose items are compared by value, each unit not equal to
/// the one at its place before is written.
fn set_shown(units: Vec<String>) {
    SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        for (at, unit) in units.iter().enumerate() {
            if shown.get(at) != Some(unit) {
                page::write(at as u32, unit);
            }
        }
        *shown = units;
        page::drawn(shown.len() as u32);
    });
}

impl exports::spike::worker::ui::Guest for Extension {
    async fn tasks() {
        std::future::poll_fn(|context| {
            STARTER.with(|starter| *starter.borrow_mut() = Some(context.waker().clone()));
            for task in ASKED.with(|asked| std::mem::take(&mut *asked.borrow_mut())) {
                wit_bindgen::spawn_local(task);
            }
            std::task::Poll::<()>::Pending
        })
        .await
    }

    fn open(log: Vec<String>) {
        spawn(async move {
            let folder = Rc::new(Folder::open("session".to_string()).await);
            FOLDER.with(|held| *held.borrow_mut() = Some(folder.clone()));
            folder.push(log).await;
            set_shown(folder.shown().await);
            OPEN.set(true);
        });
    }

    fn open_here(log: Vec<String>) {
        let mut fold = Fold::new("session");
        fold.push(&log);
        set_shown(fold.shown());
        OPEN.set(true);
    }

    fn update(message: String) {
        let Some(folder) = FOLDER.with(|held| held.borrow().clone()) else {
            return;
        };
        spawn(async move {
            folder.push(vec![message]).await;
            set_shown(folder.shown().await);
        });
    }

    fn key(key: String) -> bool {
        key == "esc" && OPEN.get()
    }

    fn close() {
        FOLDER.with(|held| held.borrow_mut().take());
        OPEN.set(false);
    }
}

export!(Extension);
