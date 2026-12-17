//! The flows being carried out, each kept for as long as the workspace
//! holds its session, and their logs: a flow's records, a line of JSON
//! each, in `flows/<id>.jsonl` of Horizon's data. A flow is read again
//! from its log when it is resumed.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::task::Waker;

use horizon_flow::{Flow, Place, Record, Why};
use horizon_ui::{Accessor, Owner, Setter};

use crate::flows::horizon_ext::agent::sessions::Session;

thread_local! {
    /// The flows being carried out, by their ids.
    static FLOWS: RefCell<HashMap<String, Rc<Running>>> = RefCell::new(HashMap::new());
    /// How many times anything of any flow has changed, a signal: what
    /// shows a flow follows it.
    static CHANGED: (Accessor<u64>, Setter<u64>) = horizon_ui::signal(0);
}

/// Follows the flows: what reads this is run again when one changes.
pub fn follow() {
    CHANGED.with(|(changed, _)| _ = changed.get());
}

fn changed() {
    CHANGED.with(|(changed, set)| set.set(changed.get_untracked() + 1));
}

/// A flow being carried out.
pub struct Running {
    pub flow: RefCell<Flow>,
    /// What happened to it, in order.
    pub records: RefCell<Vec<Record>>,
    /// Its sessions that are held, by their names in the definition:
    /// each from when a step first asks it, for as long as the flow is
    /// kept, stopped or not.
    pub sessions: RefCell<HashMap<String, Rc<Session>>>,
    /// The steps it is at whose sessions wait for an approval (a
    /// `session/request_permission` not answered).
    approving: RefCell<BTreeSet<String>>,
    /// The steps it is at that wait their turn at a session kept across
    /// flows, each with the session's name.
    waiting: RefCell<BTreeMap<String, String>>,
    /// What is woken by the next record.
    wakers: RefCell<Vec<Waker>>,
    /// How many of the workspace's sessions of it are held.
    holders: Cell<usize>,
    /// What carries it out is started under: it stops when this goes.
    owner: RefCell<Option<Owner>>,
}

impl Running {
    /// Keeps `record` in the flow's log and takes it in. One that cannot
    /// be kept stops the flow at every step it is at, here if not in its
    /// log.
    pub fn note(&self, record: Record) {
        let id = self.flow.borrow().id().to_string();
        let records = match append(&id, &record) {
            Ok(()) => vec![record],
            Err(error) => {
                eprintln!("flows: the flow {id}: {error}");
                let failed = |place: &Place| Record::Stopped {
                    step: place.step().to_string(),
                    why: Why::Failed {
                        error: error.clone(),
                    },
                };
                self.flow.borrow().places().iter().map(failed).collect()
            }
        };
        for record in records {
            self.flow.borrow_mut().take_in(&record);
            self.records.borrow_mut().push(record);
        }
        crate::kept::release_unneeded(self);
        for waker in self.wakers.take() {
            waker.wake();
        }
        changed();
    }

    /// Wakes `waker` at the next record.
    pub fn wake_when_noted(&self, waker: &Waker) {
        let mut wakers = self.wakers.borrow_mut();
        if !wakers.iter().any(|known| known.will_wake(waker)) {
            wakers.push(waker.clone());
        }
    }

    /// The session kept across flows that `step`, which the flow is at,
    /// waits its turn at, where it does.
    pub fn waiting(&self, step: &str) -> Option<String> {
        self.waiting.borrow().get(step).cloned()
    }

    pub fn set_waiting(&self, step: &str, at: Option<&str>) {
        let was = match at {
            Some(at) => (self.waiting.borrow_mut()).insert(step.to_string(), at.to_string()),
            None => self.waiting.borrow_mut().remove(step),
        };
        if was.as_deref() != at {
            changed();
        }
    }

    /// Whether the session of `step`, which the flow is at, waits for an
    /// approval.
    pub fn approving(&self, step: &str) -> bool {
        self.approving.borrow().contains(step)
    }

    pub fn set_approving(&self, step: &str, approving: bool) {
        let was = match approving {
            true => !self.approving.borrow_mut().insert(step.to_string()),
            false => self.approving.borrow_mut().remove(step),
        };
        if was != approving {
            changed();
        }
    }

    /// Stops what carries it out.
    pub fn stop(&self) {
        drop(self.owner.borrow_mut().take());
    }
}

/// The flow `id` as it is being carried out, if it is.
pub fn running(id: &str) -> Option<Rc<Running>> {
    FLOWS.with_borrow(|flows| flows.get(id).cloned())
}

/// Holds the flow `id` once more, where it is being carried out.
pub fn hold(id: &str) -> Option<Rc<Running>> {
    let running = running(id)?;
    running.holders.set(running.holders.get() + 1);
    Some(running)
}

/// Lets go of a hold on the flow `id`: with none left, it is carried out
/// no more, until it is resumed.
pub fn let_go(id: &str) {
    let Some(running) = running(id) else {
        return;
    };
    running.holders.set(running.holders.get().saturating_sub(1));
    if running.holders.get() == 0 {
        FLOWS.with_borrow_mut(|flows| flows.remove(id));
        running.stop();
        changed();
    }
}

/// Carries out the flow that `records` tell of, held once: `carry` is
/// what does, run for as long as the flow is held, and beside it the
/// session that started the flow is told of it (`told`).
pub fn begin<F>(
    id: &str,
    records: Vec<Record>,
    carry: impl FnOnce(Rc<Running>) -> F,
) -> Result<Rc<Running>, String>
where
    F: Future<Output = ()> + 'static,
{
    let flow = Flow::read(id, records.iter().cloned())?;
    let running = Rc::new(Running {
        flow: RefCell::new(flow),
        records: RefCell::new(records),
        sessions: RefCell::new(HashMap::new()),
        approving: RefCell::default(),
        waiting: RefCell::default(),
        wakers: RefCell::default(),
        holders: Cell::new(1),
        owner: RefCell::new(None),
    });
    FLOWS.with_borrow_mut(|flows| flows.insert(id.to_string(), running.clone()));
    let owner = Owner::new();
    let carried = carry(running.clone());
    let told = crate::told::tell(running.clone());
    owner.with(|| {
        horizon_ui::guest::spawn(carried);
        horizon_ui::guest::spawn(told);
    });
    *running.owner.borrow_mut() = Some(owner);
    changed();
    Ok(running)
}

/// Where the flow `id`'s log is.
fn log(id: &str) -> Result<PathBuf, String> {
    let home = horizon_project::data_home().ok_or("no data home to keep flows in")?;
    Ok(home
        .join("horizon")
        .join("flows")
        .join(format!("{id}.jsonl")))
}

/// Begins the log of the flow `id` with `started`.
pub fn create(id: &str, started: &Record) -> Result<(), String> {
    let path = log(id)?;
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
    }
    append(id, started)
}

fn append(id: &str, record: &Record) -> Result<(), String> {
    let path = log(id)?;
    let said = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut line = serde_json::to_string(record).map_err(|error| error.to_string())?;
    line.push('\n');
    let mut file = (std::fs::OpenOptions::new().create(true).append(true))
        .open(&path)
        .map_err(said)?;
    file.write_all(line.as_bytes()).map_err(said)
}

/// The records the flow `id`'s log keeps, in order. One cut short as it
/// was written, which ends the log, is taken out of it: the next is a line
/// of its own.
pub fn kept(id: &str) -> Result<Vec<Record>, String> {
    let path = log(id)?;
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let mut log = std::fs::read(&path).map_err(|error| said(&error))?;
    let (mut records, mut whole) = (Vec::new(), 0);
    for line in log.split_inclusive(|byte| *byte == b'\n') {
        match serde_json::from_slice(line) {
            Ok(record) => records.push(record),
            Err(_) if !line.ends_with(b"\n") => break,
            Err(error) => {
                return Err(said(&format!("line {}: {error}", records.len() + 1)));
            }
        }
        whole += line.len();
    }
    if whole < log.len() || !log.ends_with(b"\n") {
        log.truncate(whole);
        if !log.ends_with(b"\n") {
            log.push(b'\n');
        }
        replace(&path, &log)?;
    }
    Ok(records)
}

/// Has the file at `path` hold `contents`: all of it, or what it held
/// before, whenever Horizon ends.
pub fn replace(path: &Path, contents: &[u8]) -> Result<(), String> {
    let said = |error: std::io::Error| format!("{}: {error}", path.display());
    let written = path.with_extension("written");
    let mut file = std::fs::File::create(&written).map_err(said)?;
    file.write_all(contents).map_err(said)?;
    file.sync_all().map_err(said)?;
    std::fs::rename(&written, path).map_err(said)
}
