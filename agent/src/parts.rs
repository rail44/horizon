//! What a session's parts show its client, and when they are asked to
//! (docs/agent-oikit-runtime-design.md, "部品とクライアント"): a part says
//! what it shows in the units of ACP itself (a terminal, a child session,
//! the session's title, a notice, the background list), and the ACP side
//! sends each as ACP has it without knowing which part it came from.

use std::path::PathBuf;
use std::sync::Arc;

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
