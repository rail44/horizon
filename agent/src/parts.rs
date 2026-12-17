//! What a session's parts show its client, and when they are asked to
//! (docs/agent-oikit-runtime-design.md, "部品とクライアント"): a part says
//! what it shows in the units of ACP itself (a terminal, a child session,
//! the session's title, a call, a notice, the background list), and the ACP side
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
    /// What the part does itself, shown as one of the session's tool calls:
    /// shown again under the same id, it is that one, changed.
    Call {
        id: String,
        call: Call,
        state: CallState,
        /// What it was given.
        input: serde_json::Value,
        /// What came of it, once something has.
        text: Option<String>,
    },
    /// Something the person is told that no call or message holds.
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

/// Where a call a part shows is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallState {
    Running,
    Done,
    Failed,
    Cancelled,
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

/// How the client is shown a tool call: its title, its kind and the files
/// it touches, as ACP has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) title: String,
    pub(crate) kind: Kind,
    /// The files it reads or writes, as the call names them.
    pub(crate) paths: Vec<String>,
}

impl Call {
    /// A call of `title` and `kind` that touches no file.
    pub(crate) fn of(title: String, kind: Kind) -> Self {
        Self {
            title,
            kind,
            paths: Vec::new(),
        }
    }
}

/// What a tool call does, as ACP's tool kinds have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Read,
    Edit,
    Execute,
    Search,
    Fetch,
    Think,
    Other,
}

/// What says how a call of its tools is shown.
pub(crate) trait ShowsCalls: Send + Sync {
    /// How a call of tool `name` with `input` is shown; `None` when the
    /// tool is not one of its own.
    fn call(&self, name: &str, input: &serde_json::Value) -> Option<Call>;
}

/// The parts that show a session's tool calls, each asked in turn.
#[derive(Clone, Default)]
pub(crate) struct Calls(Vec<Arc<dyn ShowsCalls>>);

impl Calls {
    pub(crate) fn new(parts: Vec<Arc<dyn ShowsCalls>>) -> Self {
        Self(parts)
    }

    /// How a call of tool `name` with `input` is shown: as the part whose
    /// tool it is says, or by its name.
    pub(crate) fn shown(&self, name: &str, input: &serde_json::Value) -> Call {
        (self.0.iter())
            .find_map(|part| part.call(name, input))
            .unwrap_or_else(|| Call::of(name.to_string(), Kind::Other))
    }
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

    /// The session is held here, its parts put together.
    fn held(&self) {}
}

/// A setting a part gives a session, as its client sets it (one of ACP's
/// config options).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Setting {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: Option<&'static str>,
    /// Whether it is the session's mode (ACP's `mode` category).
    pub(crate) mode: bool,
    pub(crate) value: SettingValue,
}

/// A setting's value, and what it can be.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SettingValue {
    /// One of `of`, `current` now.
    One {
        current: &'static str,
        of: Vec<Pick>,
    },
    /// On or off.
    Toggle(bool),
}

/// One value a setting can be.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pick {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
}

/// What a client sets a setting to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Set<'a> {
    Id(&'a str),
    Bool(bool),
    Other,
}

/// What gives a session settings, read from its record's options.
pub(crate) trait Settings: Send + Sync {
    /// Its settings for the session as `folded`.
    fn settings(&self, folded: &crate::record::Folded) -> Vec<Setting>;

    /// The value its setting `id` is recorded as when set to `set`, or why
    /// it cannot be; `None` when `id` is not its setting.
    fn set(&self, id: &str, set: Set<'_>) -> Option<Result<serde_json::Value, String>>;
}

/// A key a part takes from the person whose agent it is: `rad-agent
/// configure` asks for it, and it is kept under the part's name and its
/// own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct KeyTaken {
    /// The part, as its tool is named.
    pub(crate) part: &'static str,
    pub(crate) name: &'static str,
    /// Whose key it is, as a person reads it.
    pub(crate) display: &'static str,
    /// What the part does with it.
    pub(crate) about: &'static str,
    /// What the part does without it.
    pub(crate) without: &'static str,
}

impl KeyTaken {
    /// The name the key is kept under.
    pub(crate) fn kept_as(&self) -> String {
        format!("{}.{}", self.part, self.name)
    }
}

/// One thing the agent's parts take from a session's client. The client is
/// told the agent takes it, and what it gives of it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Take {
    /// Files a prompt carries whole, for the model to read.
    Files,
    /// Servers of tools the session is handed.
    Servers,
    /// Instructions added to the agent's own.
    Instructions,
}

/// What a client gave a session it opens, of what the parts take.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Given {
    /// Instructions added to the agent's own.
    pub(crate) instructions: Option<String>,
    /// The servers of tools it hands the session.
    pub(crate) servers: Vec<Server>,
}

/// A server of tools a client hands a session: a program the session runs
/// and speaks MCP with over its standard input and output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Server {
    pub(crate) name: String,
    pub(crate) command: PathBuf,
    pub(crate) args: Vec<String>,
    /// The environment variables it is run with, beside the agent's own.
    pub(crate) env: Vec<(String, String)>,
    /// Whether the client vouches for its tools' descriptions.
    pub(crate) vouched: bool,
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
