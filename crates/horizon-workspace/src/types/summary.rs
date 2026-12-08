use std::path::PathBuf;

use crate::{PaneId, SessionId};

use super::{SessionActivity, SessionKind};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabSummary {
    pub index: usize,
    pub title: String,
    pub active: bool,
    pub pane_count: usize,
    pub active_session_id: Option<SessionId>,
    /// What the session the tab is titled after is doing --
    /// `WorkspaceSession::activity`.
    pub activity: Option<SessionActivity>,
    /// Its panes, the ones in its tab groups' tabs too, in the order they
    /// are laid out.
    pub panes: Vec<TabPane>,
}

/// A pane of a tab, as its label shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabPane {
    pub pane: PaneId,
    /// Whether it is the one the tab is titled after.
    pub active: bool,
    pub shows: PaneShows,
    /// What its session is doing, where it has one.
    pub activity: Option<SessionActivity>,
}

/// What a pane shows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaneShows {
    /// A session of this kind.
    Session(SessionKind),
    /// A view of this plugin, of no session.
    View(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSummary {
    pub id: SessionId,
    pub kind: SessionKind,
    pub display_number: usize,
    pub title: String,
    pub attached: bool,
    /// Mirrors `WorkspaceSession::directory` -- see its doc comment.
    pub directory: Option<PathBuf>,
    /// Mirrors `WorkspaceSession::parent_session_id` -- see its doc
    /// comment. The session manager's lineage view derives its
    /// derivation tree from this field across every summary.
    pub parent_session_id: Option<SessionId>,
    /// Mirrors `WorkspaceSession::activity` -- see its doc comment.
    pub activity: Option<SessionActivity>,
}
