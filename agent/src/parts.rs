//! What a session's parts show its client, and when they are asked to
//! (docs/agent-oikit-runtime-design.md, "部品とクライアント"): a part says
//! what it shows in the units of ACP itself (a terminal, a child session,
//! the session's title, a notice, the background list), and the ACP side
//! sends each as ACP has it without knowing which part it came from.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

/// What a part shows its session's client.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shown {
    /// A terminal the session runs in the background.
    Terminal(Terminal),
    /// A child session the session started: its id, its title when it is
    /// first shown, and whether it runs (and can be stopped).
    Subagent {
        id: String,
        title: Option<String>,
        running: bool,
    },
    /// The session's title.
    Title(String),
    /// Where the session works changed: the client reads it again.
    Moved,
    /// Something the person is told.
    Notice {
        severity: Severity,
        title: String,
        description: String,
    },
    /// What runs in the background changed: the client is told the list
    /// again ([`Part::background`]).
    Background,
}

/// A background terminal, started or ended.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Terminal {
    /// Started: its id, its command and where it runs; it can be stopped.
    Started {
        id: String,
        command: String,
        cwd: PathBuf,
    },
    /// Ended, with its exit code or the signal that ended it.
    Ended {
        id: String,
        exit_code: Option<i32>,
        signal: Option<String>,
    },
}

/// How much a notice matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Severity {
    Info,
    Warning,
}

/// One thing that runs in a session's background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Terminal(String),
    Subagent(String),
}

/// What shows the client what a part shows.
pub(crate) type Show = Arc<dyn Fn(Shown) + Send + Sync>;

/// A part of a session, as its client sees it: what it shows and when.
pub(crate) trait Part: Send + Sync {
    /// From now on the part shows the client what happens through `show`.
    fn show_to(&self, _show: Show) {}

    /// What the client is shown again when it resumes the session.
    fn resumed(&self) -> Vec<Shown> {
        Vec::new()
    }

    /// What of the part runs in the session's background now.
    fn background(&self) -> Vec<Item> {
        Vec::new()
    }

    /// Stops `item` when it is the part's; whether it was.
    fn cancel(&self, _item: &Item) -> bool {
        false
    }

    /// A person asked the session `text`, before it is recorded.
    fn prompted(&self, _text: &str) {}

    /// Whether what the part has for the model starts a turn.
    fn wakes(&self) -> bool {
        false
    }

    /// The session closes: what the client is shown of it.
    fn closed(&self) -> Vec<Shown> {
        Vec::new()
    }

    /// The agent ends: what runs of the part ends now.
    fn ended(&self) {}
}

/// What a session's parts keep while it is held, one value of each type:
/// what a part keeps for the tools and the other parts to read (the jobs
/// the session runs, what a person let it do, its mode, the task it runs
/// as). It outlives where the session works: a session that enters a
/// worktree keeps it.
#[derive(Default)]
pub(crate) struct Data(Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>);

impl Data {
    /// The value of type `T`, when one is kept.
    pub(crate) fn get<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (held.get(&TypeId::of::<T>()).cloned()).and_then(|value| value.downcast().ok())
    }

    /// The value of type `T`, kept as its default when none was.
    pub(crate) fn get_or_default<T: Any + Send + Sync + Default>(&self) -> Arc<T> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let value = held
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()))
            .clone();
        value.downcast().unwrap_or_else(|_| Arc::new(T::default()))
    }

    /// Keeps `value`, in place of the one of its type kept before; it, kept.
    pub(crate) fn insert<T: Any + Send + Sync>(&self, value: T) -> Arc<T> {
        let value = Arc::new(value);
        let kept: Arc<dyn Any + Send + Sync> = value.clone();
        (self.0.lock().unwrap_or_else(PoisonError::into_inner)).insert(TypeId::of::<T>(), kept);
        value
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::Data;

    #[derive(Default)]
    struct Count(AtomicUsize);

    #[test]
    fn a_value_is_kept_once_for_its_type_and_replaced_by_the_next() {
        let data = Data::default();
        assert!(data.get::<Count>().is_none());
        data.get_or_default::<Count>()
            .0
            .fetch_add(1, Ordering::SeqCst);
        data.get_or_default::<Count>()
            .0
            .fetch_add(1, Ordering::SeqCst);
        assert_eq!(data.get::<Count>().unwrap().0.load(Ordering::SeqCst), 2);
        data.insert(Count::default());
        assert_eq!(data.get::<Count>().unwrap().0.load(Ordering::SeqCst), 0);
        // A value of another type is kept beside it.
        data.insert(String::from("kept"));
        assert_eq!(
            data.get::<String>().as_deref().map(String::as_str),
            Some("kept")
        );
    }
}
