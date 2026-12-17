//! The sessions kept across flows (`docs/task-workflow-design.md`,
//! "セッションの寿命"): each declared apart from any flow
//! (`sessions.toml`, [`crate::found::declared`]), started the first time
//! a flow's step asks it, and asked by every flow after as the same
//! session. No flow ends one: its person does.
//!
//! One is a declaration's name in a repository
//! ([`crate::found::repository`]): the agent's session it is, and the
//! flow that asks it now, are kept in `flows/kept.json` of Horizon's
//! data, so that they are the same after a restart.
//!
//! It is asked by one flow at a time. A step asks it from its prompt
//! until the flow has gone on from the step, a stop the session can be
//! answered at included; steps of other flows wait their turn meanwhile,
//! in the order they came in.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::task::{Poll, Waker};

use horizon_flow::Why;
use serde::{Deserialize, Serialize};

use crate::flows::horizon_ext::agent::sessions::{self, Session};
use crate::running::Running;

/// A session kept across flows.
pub struct Kept {
    /// The repository it is of, and its name there.
    directory: String,
    name: String,
    /// The agent's session it is, once started: its id, and the session
    /// held, from when a step first asks it here.
    id: RefCell<Option<String>>,
    held: RefCell<Option<Rc<Session>>>,
    /// The flow that asks it, by its id.
    asking: RefCell<Option<String>>,
    /// The steps that wait their turn, the first to come in first.
    waiting: RefCell<VecDeque<u64>>,
    /// What wakes those that wait.
    wakers: RefCell<Vec<Waker>>,
}

/// One as the file keeps it.
#[derive(Serialize, Deserialize)]
struct Entry {
    directory: String,
    name: String,
    session: Option<String>,
    asking: Option<String>,
}

thread_local! {
    /// Every one the file keeps, and those asked for since; none before
    /// the file is read.
    static ALL: RefCell<Option<Vec<Rc<Kept>>>> = const { RefCell::new(None) };
    /// The next step to wait its turn.
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

fn file() -> Option<PathBuf> {
    let home = horizon_project::data_home()?;
    Some(home.join("horizon").join("flows").join("kept.json"))
}

/// Those the file keeps: none where there is no file yet. One that cannot
/// be read is not taken for none, which would be written over it.
fn read() -> Result<Vec<Rc<Kept>>, String> {
    let file = file().ok_or("no data home to keep sessions in")?;
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", file.display());
    let entries: Vec<Entry> = match std::fs::read(&file) {
        Ok(text) => serde_json::from_slice(&text).map_err(|error| said(&error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(said(&error)),
    };
    let kept = |entry: Entry| Kept {
        directory: entry.directory,
        name: entry.name,
        id: RefCell::new(entry.session),
        held: RefCell::new(None),
        asking: RefCell::new(entry.asking),
        waiting: RefCell::default(),
        wakers: RefCell::default(),
    };
    Ok(entries.into_iter().map(kept).map(Rc::new).collect())
}

/// Runs `with` over all of them, read from the file the first time, or
/// says why they cannot be read.
fn all<T>(with: impl FnOnce(&mut Vec<Rc<Kept>>) -> T) -> Result<T, String> {
    ALL.with_borrow_mut(|all| {
        let all = match all {
            Some(all) => all,
            None => all.insert(read()?),
        };
        Ok(with(all))
    })
}

/// Keeps them all in the file.
fn save() {
    let entries = all(|all| {
        (all.iter())
            .map(|kept| Entry {
                directory: kept.directory.clone(),
                name: kept.name.clone(),
                session: kept.id.borrow().clone(),
                asking: kept.asking.borrow().clone(),
            })
            .collect::<Vec<Entry>>()
    });
    let written = entries.and_then(|entries| {
        let file = file().ok_or("no data home to keep sessions in")?;
        let text = serde_json::to_vec_pretty(&entries).map_err(|error| error.to_string())?;
        if let Some(directory) = file.parent() {
            std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        }
        crate::running::replace(&file, &text)
    });
    if let Err(error) = written {
        eprintln!("flows: the sessions kept across flows: {error}");
    }
}

/// The one named `name` in the repository `directory`.
pub fn of(directory: &str, name: &str) -> Result<Rc<Kept>, String> {
    all(|all| {
        let found = (all.iter()).find(|kept| kept.directory == directory && kept.name == name);
        if let Some(kept) = found {
            return kept.clone();
        }
        let kept = Rc::new(Kept {
            directory: directory.to_string(),
            name: name.to_string(),
            id: RefCell::new(None),
            held: RefCell::new(None),
            asking: RefCell::new(None),
            waiting: RefCell::default(),
            wakers: RefCell::default(),
        });
        all.push(kept.clone());
        kept
    })
}

impl Kept {
    /// The repository it works in.
    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// No flow asks it any more: the next that waits is woken.
    fn release(&self) {
        *self.asking.borrow_mut() = None;
        for waker in self.wakers.take() {
            waker.wake();
        }
    }
}

/// A step that waits its turn at `kept`: gone, it waits no more, and the
/// flow says so.
struct Waiting<'a> {
    kept: &'a Kept,
    running: &'a Running,
    step: &'a str,
    turn: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        (self.kept.waiting.borrow_mut()).retain(|turn| *turn != self.turn);
        self.running.set_waiting(self.step, None);
        // (Whoever came in after it may be the first now.)
        for waker in self.kept.wakers.take() {
            waker.wake();
        }
    }
}

/// Comes back once `kept` is the flow's to ask at `step`: at once where
/// it asks it already, else when no flow does and no step came in before
/// this one. The flow says it waits meanwhile.
pub async fn turn(running: &Running, step: &str, kept: &Kept) {
    let flow = running.flow.borrow().id().to_string();
    let turn = NEXT.with(|next| next.replace(next.get() + 1));
    let waiting = Waiting {
        kept,
        running,
        step,
        turn,
    };
    std::future::poll_fn(|context| {
        let asking = kept.asking.borrow().clone();
        let first = (kept.waiting.borrow().front()).is_none_or(|first| *first == turn);
        match asking {
            Some(asking) if asking == flow => Poll::Ready(()),
            None if first => {
                *kept.asking.borrow_mut() = Some(flow.clone());
                Poll::Ready(())
            }
            _ => {
                if !kept.waiting.borrow().contains(&turn) {
                    kept.waiting.borrow_mut().push_back(turn);
                }
                kept.wakers.borrow_mut().push(context.waker().clone());
                running.set_waiting(step, Some(&kept.name));
                Poll::Pending
            }
        }
    })
    .await;
    drop(waiting);
    save();
}

/// Whether `session` has ended, as what it has sent says.
pub fn over(session: &Session) -> bool {
    let (past, _) = session.messages();
    (past.iter())
        .filter(|message| message.contains("horizon/ended"))
        .filter_map(|message| serde_json::from_str::<serde_json::Value>(message).ok())
        .any(|message| message["method"] == "horizon/ended")
}

/// The agent's session `kept` is, where it has one: the one held, else
/// the one the file names, held from here. One that was held and has
/// ended is it no more: its person ended it, and the agent is not asked
/// for it again, which some agents would answer by taking it up. An error
/// is of one that may be there still.
pub async fn session(kept: &Kept) -> Result<Option<Rc<Session>>, String> {
    let held = kept.held.borrow().clone();
    if let Some(held) = held {
        if !over(&held) {
            return Ok(Some(held));
        }
        *kept.held.borrow_mut() = None;
        *kept.id.borrow_mut() = None;
        save();
        return Ok(None);
    }
    let id = kept.id.borrow().clone();
    let Some(id) = id else {
        return Ok(None);
    };
    let Some(session) = (sessions::resume(id).await?).filter(|session| !over(session)) else {
        return Ok(None);
    };
    let session = Rc::new(session);
    *kept.held.borrow_mut() = Some(session.clone());
    Ok(Some(session))
}

/// `session`, just started, is what `kept` is from here.
pub fn started(kept: &Kept, session: Session) -> Rc<Session> {
    let session = Rc::new(session);
    *kept.id.borrow_mut() = Some(session.id());
    *kept.held.borrow_mut() = Some(session.clone());
    save();
    session
}

/// Lets go of those the flow asks and has no more to ask of: none of the
/// steps it is at asks them, or the one that does has failed, and reads
/// its session no more.
pub fn release_unneeded(running: &Running) {
    let flow = running.flow.borrow();
    let asked = |name: &str| {
        flow.places().iter().any(|place| {
            flow.definition().steps[place.step()].session == name
                && !place.joining()
                && !matches!(place.stopped(), Some(Why::Failed { .. }))
        })
    };
    let done: Vec<Rc<Kept>> = all(|all| {
        (all.iter())
            .filter(|kept| kept.asking.borrow().as_deref() == Some(flow.id()))
            .filter(|kept| !(flow.keeps(&kept.name) && asked(&kept.name)))
            .cloned()
            .collect()
    })
    // (Those that cannot be read are asked by none.)
    .unwrap_or_default();
    if done.is_empty() {
        return;
    }
    for kept in done {
        kept.release();
    }
    save();
}

/// Lets go of all the flow `id` asks: it was given up.
pub fn release_all(id: &str) {
    let asked: Vec<Rc<Kept>> = all(|all| {
        (all.iter())
            .filter(|kept| kept.asking.borrow().as_deref() == Some(id))
            .cloned()
            .collect()
    })
    .unwrap_or_default();
    for kept in &asked {
        kept.release();
    }
    if !asked.is_empty() {
        save();
    }
}
