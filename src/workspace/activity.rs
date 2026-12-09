//! What a session is doing, as the shell takes it in from the two
//! runtimes and as it shows it: the dot on its pane's icon on a tab's
//! label, and the entry `horizon sessions` answers with.

use horizon_components::{Badge, Tone};
use horizon_control::contract::ActivityEntry;
use horizon_terminal_core::{ProgramBlockedOn, TerminalProgramStatus};
use horizon_workspace::types::{
    Attention, BlockedOn, Doing, ProgramState, ProgramStatus, SessionActivity,
};

/// The time an activity is taken in at, in milliseconds since the epoch.
pub(super) fn now_ms() -> u64 {
    (std::time::SystemTime::now())
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// A program's report as the terminal runtime sends it, as the model
/// keeps it: what it is doing, and its words about it.
pub(super) fn reported(status: TerminalProgramStatus) -> (Doing, Option<String>) {
    use horizon_terminal_core::ProgramState as Wire;
    let doing = Doing::Program(ProgramStatus {
        state: match status.state {
            Wire::Idle => ProgramState::Idle,
            Wire::Working => ProgramState::Working,
            Wire::Done => ProgramState::Done,
            Wire::Blocked => ProgramState::Blocked,
            Wire::Error => ProgramState::Error,
        },
        blocked_on: status.blocked_on.map(|on| match on {
            ProgramBlockedOn::Permission => BlockedOn::Permission,
            ProgramBlockedOn::Question => BlockedOn::Question,
            ProgramBlockedOn::Auth => BlockedOn::Auth,
        }),
        app: status.app,
    });
    (doing, status.message)
}

/// What a session is doing, as a dot on its pane's icon shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Dot {
    /// It waits on its person: to approve, to answer, to log in.
    Waits,
    Failed,
    /// It finished something its person has not looked at.
    Unseen,
    /// It is at work: a ring turns in place of the dot.
    Working,
}

impl Dot {
    /// The badge it is drawn as.
    pub(super) fn badge(self) -> Badge {
        let tone = match self {
            Self::Waits => Tone::Warning,
            Self::Failed => Tone::Danger,
            Self::Unseen => Tone::Accent,
            Self::Working => Tone::Info,
        };
        Badge {
            tone,
            turning: self == Self::Working,
        }
    }
}

/// The dot on a session's pane's icon, for a session doing something; a
/// session at rest has none.
pub(super) fn dot(activity: &SessionActivity) -> Option<Dot> {
    Some(match activity.attention() {
        Some(Attention::Unseen) => Dot::Unseen,
        Some(Attention::Failed) => Dot::Failed,
        Some(Attention::Approval | Attention::Input | Attention::Login | Attention::Blocked) => {
            Dot::Waits
        }
        None if activity.working() => Dot::Working,
        None => return None,
    })
}

/// A session's activity as `horizon sessions` answers with it.
pub(super) fn entry(activity: SessionActivity) -> ActivityEntry {
    ActivityEntry {
        state: activity.state().to_string(),
        attention: activity.attention().map(|on| on.label().to_string()),
        seen: activity.seen,
        since_ms: activity.since_ms,
        app: match &activity.doing {
            Doing::Program(program) => program.app.clone(),
            Doing::Hosted(_) => None,
        },
        detail: activity.detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_workspace::types::HostedActivity;

    fn program(state: ProgramState) -> SessionActivity {
        SessionActivity {
            doing: Doing::Program(ProgramStatus {
                state,
                blocked_on: None,
                app: Some("claude-code".into()),
            }),
            detail: None,
            since_ms: 0,
            seen: false,
        }
    }

    /// An agent session's activity, as the agent extension reads its
    /// status.
    fn agent(word: &str) -> SessionActivity {
        SessionActivity {
            doing: Doing::Hosted(HostedActivity {
                app: None,
                icon: None,
                state: word.to_string(),
                attention: (word == "waiting-for-approval").then_some(Attention::Approval),
                working: matches!(word, "running" | "running-a-tool"),
                present: !matches!(word, "loading" | "unavailable" | "terminated"),
                finished: word == "completed",
            }),
            detail: None,
            since_ms: 0,
            seen: false,
        }
    }

    #[test]
    fn finished_work_is_marked_as_news_until_it_is_seen() {
        for mut done in [program(ProgramState::Done), agent("completed")] {
            assert_eq!(dot(&done), Some(Dot::Unseen));
            assert_eq!(entry(done.clone()).attention.as_deref(), Some("unseen"));
            done.seen = true;
            assert_eq!(dot(&done), None);
            assert_eq!(entry(done.clone()).attention, None);
        }
    }

    #[test]
    fn a_session_that_waits_says_what_for() {
        let mut blocked = program(ProgramState::Blocked);
        let Doing::Program(status) = &mut blocked.doing else {
            unreachable!()
        };
        status.blocked_on = Some(BlockedOn::Permission);
        blocked.detail = Some("approve Bash: touch notes.txt".into());
        assert_eq!(dot(&blocked), Some(Dot::Waits));
        assert_eq!(
            entry(blocked.clone()).detail.as_deref(),
            Some("approve Bash: touch notes.txt")
        );
        let waiting = agent("waiting-for-approval");
        assert_eq!(dot(&waiting), Some(Dot::Waits));
        assert_eq!(entry(waiting).attention.as_deref(), Some("approval"));

        let mut long = program(ProgramState::Error);
        let Doing::Program(status) = &mut long.doing else {
            unreachable!()
        };
        status.app = None;
        assert_eq!(dot(&long), Some(Dot::Failed));
    }

    #[test]
    fn a_session_at_work_has_a_dot_and_one_at_rest_or_not_there_has_none() {
        assert_eq!(dot(&program(ProgramState::Working)), Some(Dot::Working));
        assert_eq!(dot(&agent("running-a-tool")), Some(Dot::Working));
        assert_eq!(dot(&program(ProgramState::Idle)), None);
        assert_eq!(dot(&agent("waiting-for-input")), None);
        for gone in ["loading", "unavailable", "terminated"] {
            assert_eq!(dot(&agent(gone)), None);
        }
    }
}
