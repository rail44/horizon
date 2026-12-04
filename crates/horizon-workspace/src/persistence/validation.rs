//! Validate persisted sessions, layout membership, and attachment references.

use super::{
    AxisState, LayoutState, PaneState, SessionId, SessionKind, TabGroupId, TabId,
    WORKSPACE_STATE_VERSION, WorkspaceState, WorkspaceStateError, state_error,
};
use std::collections::{HashMap, HashSet};

impl WorkspaceState {
    pub(super) fn validate(&self) -> Result<(), WorkspaceStateError> {
        if self.version != WORKSPACE_STATE_VERSION {
            return Err(WorkspaceStateError::UnsupportedVersion {
                found: self.version,
                supported: WORKSPACE_STATE_VERSION,
            });
        }
        // An empty workspace -- a root tab group with no tab -- is a valid,
        // persistable state, so there is no "at least one tab" rule here.
        if self.next_terminal_display_number == 0 || self.next_hosted_display_number == 0 {
            return Err(state_error("display counters must be positive"));
        }

        let sessions = validate_sessions(self)?;
        validate_tabs(self, &sessions)
    }
}

fn validate_sessions(
    state: &WorkspaceState,
) -> Result<HashMap<SessionId, SessionKind>, WorkspaceStateError> {
    let mut session_ids = HashSet::new();
    let mut display_numbers = HashSet::new();
    let mut max_terminal = 0;
    let mut max_agent = 0;
    let mut sessions = HashMap::new();
    for session in &state.sessions {
        if !session_ids.insert(session.id) {
            return Err(state_error(format!(
                "duplicate session id {:?}",
                session.id
            )));
        }
        if session.display_number == 0 {
            return Err(state_error("session display numbers must be positive"));
        }
        if session.title.trim().is_empty() {
            return Err(state_error("session titles must not be empty"));
        }
        let kind = SessionKind::from(session.kind.clone());
        if !display_numbers.insert((kind.label(), session.display_number)) {
            return Err(state_error(format!(
                "duplicate {} display number {}",
                kind.label(),
                session.display_number
            )));
        }
        match kind {
            SessionKind::Terminal => max_terminal = max_terminal.max(session.display_number),
            SessionKind::Hosted(_) => max_agent = max_agent.max(session.display_number),
        }
        sessions.insert(session.id, kind);
    }
    if state.next_terminal_display_number <= max_terminal
        || state.next_hosted_display_number <= max_agent
    {
        return Err(state_error(
            "display counter must exceed every allocated number",
        ));
    }

    Ok(sessions)
}

fn validate_tabs(
    state: &WorkspaceState,
    sessions: &HashMap<SessionId, SessionKind>,
) -> Result<(), WorkspaceStateError> {
    let mut found = Found::default();
    state.root.validate(None, true, &mut found)?;
    let mut pane_ids = HashSet::new();
    let mut attached_sessions = HashSet::new();
    for pane in &found.panes {
        if !pane_ids.insert(pane.id) {
            return Err(state_error(format!("duplicate pane id {:?}", pane.id)));
        }
        validate_attachment(pane, sessions, &mut attached_sessions)?;
    }
    if let Some(focus) = state.focus
        && !pane_ids.contains(&focus)
    {
        return Err(state_error(format!("focus {focus:?} is not a pane")));
    }
    Ok(())
}

fn validate_attachment(
    pane: &PaneState,
    sessions: &HashMap<SessionId, SessionKind>,
    attached_sessions: &mut HashSet<SessionId>,
) -> Result<(), WorkspaceStateError> {
    let Some(session_id) = pane.session_id else {
        // A view of no session shows any plugin but a session kind's.
        // (A hosted kind's plugin is its extension, whose views of no
        // session are its own panes: only the terminal's is a session's.)
        let session_plugin = SessionKind::Terminal.plugin_name() == pane.plugin.name;
        if session_plugin {
            return Err(state_error(format!(
                "pane {:?} shows a session's plugin but has no session attachment",
                pane.id
            )));
        }
        return Ok(());
    };
    let Some(session_kind) = sessions.get(&session_id) else {
        return Err(state_error(format!(
            "pane {:?} references unknown session {session_id:?}",
            pane.id
        )));
    };
    if pane.plugin.name != session_kind.plugin_name() {
        return Err(state_error(format!(
            "pane {:?} shows {} but its session {session_id:?} is of kind {}",
            pane.id,
            pane.plugin.name,
            session_kind.label()
        )));
    }
    if !attached_sessions.insert(session_id) {
        return Err(state_error(format!(
            "session {session_id:?} is attached to multiple panes"
        )));
    }
    Ok(())
}

/// What validating a tree has met so far: its panes, and its groups' and
/// tabs' ids.
#[derive(Default)]
struct Found<'a> {
    panes: Vec<&'a PaneState>,
    groups: HashSet<TabGroupId>,
    tabs: HashSet<TabId>,
}

impl LayoutState {
    /// Holds the tree to the invariants (`docs/workspace-layout-design.md`)
    /// and gathers its panes, and its groups' and tabs' ids to be told apart.
    fn validate<'a>(
        &'a self,
        parent_axis: Option<AxisState>,
        root: bool,
        found: &mut Found<'a>,
    ) -> Result<(), WorkspaceStateError> {
        match self {
            Self::Pane { pane } => found.panes.push(pane),
            Self::Tabs { id, shown, tabs } => {
                if !found.groups.insert(*id) {
                    return Err(state_error(format!("duplicate tab group id {id:?}")));
                }
                if tabs.is_empty() && !root {
                    return Err(state_error("only the root tab group may have no tab"));
                }
                if !tabs.is_empty() && !tabs.iter().any(|tab| tab.id == *shown) {
                    return Err(state_error(format!(
                        "tab group {id:?} shows a tab it does not have"
                    )));
                }
                for tab in tabs {
                    if !found.tabs.insert(tab.id) {
                        return Err(state_error(format!("duplicate tab id {:?}", tab.id)));
                    }
                    // The tab's panes are those its tree adds.
                    let before = found.panes.len();
                    tab.root.validate(None, false, found)?;
                    if !found.panes[before..]
                        .iter()
                        .any(|pane| pane.id == tab.active_pane)
                    {
                        return Err(state_error(format!(
                            "active pane {:?} is not in tab {:?}",
                            tab.active_pane, tab.id
                        )));
                    }
                }
            }
            Self::Split { axis, children } => {
                if children.len() < 2 {
                    return Err(state_error("split must contain at least two children"));
                }
                if parent_axis.is_some_and(|parent| parent == *axis) {
                    return Err(state_error(
                        "nested splits with the same axis are not canonical",
                    ));
                }
                for child in children {
                    if !child.weight.is_finite() || child.weight <= 0.0 {
                        return Err(state_error("split weights must be finite and positive"));
                    }
                    child.node.validate(Some(*axis), false, found)?;
                }
            }
        }
        Ok(())
    }
}
