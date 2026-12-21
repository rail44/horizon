//! What a session another one started with `task` is: the session that
//! started it and its role, kept as the `task` state its record starts with
//! (docs/agent-oikit-runtime-design.md, "部品の記録").

use serde::{Deserialize, Serialize};

use crate::record::{Record, State};

/// The part's name in the record.
pub(crate) const PART: &str = "task";
/// How far into a record its `task` state is looked for: it is the first
/// line after the header.
const REACH: u64 = 16 * 1024;

/// What a task does: the role `task` starts it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    /// It reads and searches and writes nowhere.
    Explore,
    /// It has the tools of the session that started it.
    General,
}

/// What a session another one started with `task` is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Task {
    pub(crate) parent: String,
    pub(crate) role: Role,
}

impl Task {
    /// What keeps it in the record.
    pub(crate) fn state(&self) -> State {
        State::of(PART, self)
    }

    /// Whether the session writes nowhere: its file-writing tools are not
    /// offered and its sandbox writes only its temporary directory.
    pub(crate) fn writes_nowhere(&self) -> bool {
        self.role == Role::Explore
    }
}

/// What the session of `record` is, when another session started it.
pub(crate) fn of(record: &Record) -> Option<Task> {
    (record.states_within(PART, REACH).into_iter())
        .find_map(|value| serde_json::from_value(value).ok())
}

/// What runs the `task` tools on `turn`, when it is given one and the
/// session is not a child: a child starts no child of its own.
pub(crate) fn tools(
    turn: &crate::assembly::Turn<'_>,
) -> Option<std::sync::Arc<dyn oi_kit_agent::tool::ToolProvider<crate::turn::Loaded>>> {
    turn.run.tasks.clone().filter(|_| !turn.is_child())
}
