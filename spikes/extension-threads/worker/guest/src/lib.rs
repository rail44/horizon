//! One extension written as plain async Rust over its WIT: the UI side
//! awaits a `folder` it imports, and the same component's export of
//! `folder`, instantiated on a thread of its own, does the folding. The
//! code does not say which thread it runs on.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use horizon_session_model::agent_display::Unit;
use horizon_session_model::agent_model::{AgentEvent, AgentModel};
use horizon_session_model::agent_view::adapter::{SettledUnits, adapt, unix_epoch_ms};
use serde_json::Value;

wit_bindgen::generate!({
    path: "../wit",
    world: "extension",
});

use exports::spike::worker::fold::{GuestFolder, Shown};
use exports::spike::worker::fold::Folder as Made;
use spike::worker::fold::Folder;

/// As the agent extension's `shown::event_of` reads a `session/update`.
fn event_of(message: &str) -> Option<AgentEvent> {
    let message: Value = serde_json::from_str(message).ok()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let update = serde_json::from_value(params.get("update")?.clone()).ok()?;
    Some(AgentEvent::Update(Box::new(update)))
}

/// A session's log folded, and what of it was last shown.
struct Fold {
    model: AgentModel,
    settled: SettledUnits,
    /// The units as last shown: a unit not worded again is the same
    /// allocation, told by its pointer.
    shown: Vec<Rc<Unit>>,
}

impl Fold {
    fn new(session: &str) -> Self {
        Fold {
            model: AgentModel::of_session(session),
            settled: SettledUnits::default(),
            shown: Vec::new(),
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

    fn shown(&mut self) -> Shown {
        let adapted = adapt(&self.model, false, unix_epoch_ms(), &mut self.settled);
        let units = adapted.transcript.units;
        let changed = (units.iter().enumerate())
            .filter(|(at, unit)| !self.shown.get(*at).is_some_and(|was| Rc::ptr_eq(was, unit)))
            .map(|(at, unit)| (at as u32, format!("{unit:?}")))
            .collect();
        let shown = Shown {
            units: units.len() as u32,
            changed,
        };
        self.shown = units;
        shown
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

    async fn shown(&self) -> Shown {
        self.0.borrow_mut().shown()
    }
}

struct Extension;

impl exports::spike::worker::fold::Guest for Extension {
    type Folder = Exported;
}

thread_local! {
    /// The folder the UI side holds while a session is open.
    static FOLDER: RefCell<Option<Rc<Folder>>> = const { RefCell::new(None) };
    /// What the UI side shows: each unit's wording.
    static UNITS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// What the UI side shows takes in what changed: `units` many now, each
/// of `changed` worded anew.
fn take(count: u32, changed: Vec<(u32, String)>) {
    UNITS.with(|units| {
        let mut units = units.borrow_mut();
        units.resize(count as usize, String::new());
        for (at, wording) in changed {
            units[at as usize] = wording;
        }
    });
}

impl exports::spike::worker::ui::Guest for Extension {
    async fn open(log: Vec<String>) {
        let folder = Rc::new(Folder::open("session".to_string()).await);
        FOLDER.with(|held| *held.borrow_mut() = Some(folder.clone()));
        folder.push(log).await;
        let shown = folder.shown().await;
        take(shown.units, shown.changed);
        OPEN.set(true);
    }

    fn open_here(log: Vec<String>) {
        let mut fold = Fold::new("session");
        fold.push(&log);
        let shown = fold.shown();
        take(shown.units, shown.changed);
        OPEN.set(true);
    }

    async fn update(message: String) {
        let Some(folder) = FOLDER.with(|held| held.borrow().clone()) else {
            return;
        };
        folder.push(vec![message]).await;
        let shown = folder.shown().await;
        take(shown.units, shown.changed);
    }

    fn key(key: String) -> bool {
        key == "esc" && OPEN.get()
    }

    fn shown() -> (u32, u64) {
        UNITS.with(|units| {
            let units = units.borrow();
            (units.len() as u32, units.iter().map(|unit| unit.len() as u64).sum())
        })
    }

    fn close() {
        FOLDER.with(|held| held.borrow_mut().take());
        OPEN.set(false);
    }
}

export!(Extension);
