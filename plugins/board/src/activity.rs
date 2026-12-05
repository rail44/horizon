//! What a board row reports about the session bound to it: the states and
//! how each one reads, from what the workspace says a session is doing.

use std::collections::HashMap;

use horizon_board::Item;

use super::chrome;

/// The activity of one session a board item is bound to.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BoardSessionActivity {
    /// Bound to a session the shell has not resolved yet.
    Loading,
    /// Bound to a session the shell cannot reach.
    Unavailable,
    Starting,
    Running,
    ToolRunning,
    /// A normal completed answer also enters this state. It alone does not
    /// request an owner decision.
    WaitingForInput,
    WaitingForApproval,
    /// Its agent cannot tell what it does now.
    Unknown,
    Cancelled,
    Completed,
    Failed,
    Paused,
    Terminated,
}

/// An activity is what it is: another is another chip.
impl horizon_ui::Keyed for BoardSessionActivity {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

impl BoardSessionActivity {
    /// What a board row says of a session the workspace says is doing
    /// `state` (`horizon:ui/sessions`' `activity`, in its runtime's word).
    pub fn of(state: &str) -> Self {
        match state {
            "unavailable" => Self::Unavailable,
            "starting" => Self::Starting,
            "running" => Self::Running,
            "running-a-tool" => Self::ToolRunning,
            "waiting-for-input" => Self::WaitingForInput,
            "waiting-for-approval" => Self::WaitingForApproval,
            "unknown" => Self::Unknown,
            "cancelled" => Self::Cancelled,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "paused" => Self::Paused,
            "terminated" => Self::Terminated,
            _ => Self::Loading,
        }
    }

    /// Which of an item's two bound sessions the row shows when both are
    /// bound: the higher number wins.
    fn priority(self) -> u8 {
        match self {
            Self::Failed => 100,
            Self::WaitingForApproval => 90,
            Self::Running | Self::ToolRunning => 80,
            Self::Paused => 70,
            Self::WaitingForInput => 60,
            Self::Unavailable => 50,
            Self::Cancelled => 40,
            Self::Loading | Self::Starting | Self::Unknown => 30,
            Self::Completed | Self::Terminated => 20,
        }
    }

    /// How the activity reads on a row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Loading => chrome::LOADING,
            Self::Unavailable => chrome::UNREACHABLE,
            Self::Starting => chrome::STARTING,
            Self::Running => chrome::RUNNING,
            Self::ToolRunning => chrome::TOOL_RUNNING,
            Self::WaitingForInput => chrome::WAITING_FOR_INPUT,
            Self::WaitingForApproval => chrome::WAITING_FOR_APPROVAL,
            Self::Unknown => chrome::UNKNOWN,
            Self::Cancelled => chrome::CANCELLED,
            Self::Completed => chrome::COMPLETED,
            Self::Failed => chrome::FAILED,
            Self::Paused => chrome::PAUSED,
            Self::Terminated => chrome::TERMINATED,
        }
    }
}

/// The activity recorded for one bound session id. An id nothing has
/// reported on yet is still being resolved.
fn session_activity(
    id: &str,
    states: &HashMap<String, BoardSessionActivity>,
) -> BoardSessionActivity {
    (states.get(id).copied()).unwrap_or(BoardSessionActivity::Loading)
}

/// The one activity a row shows for an item that may be bound to both a task
/// session and a reviewer session.
pub fn task_session_state(
    item: &Item,
    states: &HashMap<String, BoardSessionActivity>,
) -> Option<BoardSessionActivity> {
    [
        item.session_id.as_deref(),
        item.review_session_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(|id| session_activity(id, states))
    .max_by_key(|state| state.priority())
}

#[cfg(test)]
mod tests {
    use super::{BoardSessionActivity, task_session_state};
    use horizon_board::Item;
    use std::collections::HashMap;

    #[test]
    fn list_prioritizes_failure_approval_running_then_waiting_across_both_sessions() {
        let (task, review) = ("task".to_string(), "review".to_string());
        let mut item = Item {
            session_id: Some(task.clone()),
            review_session_id: Some(review.clone()),
            ..Default::default()
        };
        let mut states = HashMap::new();
        for (task_state, review_state, expected) in [
            (
                BoardSessionActivity::WaitingForInput,
                BoardSessionActivity::ToolRunning,
                BoardSessionActivity::ToolRunning,
            ),
            (
                BoardSessionActivity::Failed,
                BoardSessionActivity::Running,
                BoardSessionActivity::Failed,
            ),
            (
                BoardSessionActivity::Running,
                BoardSessionActivity::Failed,
                BoardSessionActivity::Failed,
            ),
            (
                BoardSessionActivity::WaitingForApproval,
                BoardSessionActivity::Running,
                BoardSessionActivity::WaitingForApproval,
            ),
            (
                BoardSessionActivity::WaitingForInput,
                BoardSessionActivity::Completed,
                BoardSessionActivity::WaitingForInput,
            ),
        ] {
            states.insert(task.clone(), task_state);
            states.insert(review.clone(), review_state);
            assert_eq!(task_session_state(&item, &states), Some(expected));
            assert!(!item.is_closed);
        }
        states.insert(review, BoardSessionActivity::Failed);
        item.review_session_id = None;
        assert_eq!(
            task_session_state(&item, &states),
            Some(BoardSessionActivity::WaitingForInput)
        );
        item.session_id = None;
        assert_eq!(task_session_state(&item, &states), None);
    }

    /// What the workspace says a session is doing, in its runtime's word,
    /// is what a row says; a word it does not know is still being found.
    #[test]
    fn a_runtimes_word_is_what_a_row_says() {
        assert_eq!(
            BoardSessionActivity::of("running"),
            BoardSessionActivity::Running
        );
        assert_eq!(
            BoardSessionActivity::of("running-a-tool"),
            BoardSessionActivity::ToolRunning
        );
        assert_eq!(
            BoardSessionActivity::of("waiting-for-approval"),
            BoardSessionActivity::WaitingForApproval
        );
        assert_eq!(
            BoardSessionActivity::of("failed"),
            BoardSessionActivity::Failed
        );
        assert_eq!(
            BoardSessionActivity::of("idle"),
            BoardSessionActivity::Loading
        );
    }

    /// A bound id nothing has reported on is still resolving, not missing.
    #[test]
    fn an_unreported_binding_reads_as_loading() {
        let item = Item {
            session_id: Some("unreported".to_string()),
            ..Default::default()
        };
        assert_eq!(
            task_session_state(&item, &HashMap::new()),
            Some(BoardSessionActivity::Loading)
        );
    }
}
