//! What the session list shows of an agent session: what it does, in the
//! list's word, and what that says of its attention, whether it works,
//! whether it is present and whether it has finished.

use horizon_session_model::agent_model::SessionStatus;

/// What the session list shows of a session.
pub struct Summary {
    pub title: Option<String>,
    pub directory: Option<String>,
    /// What it does: none until it has a state; ended reads as terminated.
    pub doing: Option<SessionStatus>,
    pub detail: Option<String>,
}

/// What a session does, from whether it has ended and its status: ended
/// reads as terminated.
pub fn doing(ended: bool, status: Option<SessionStatus>) -> Option<SessionStatus> {
    match ended {
        true => Some(SessionStatus::Terminated),
        false => status,
    }
}

/// What a session waits on its person for, as the session list shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Approval,
    Input,
    Failed,
}

/// What a session's doing reads as in the session list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub word: &'static str,
    pub attention: Option<Attention>,
    pub working: bool,
    pub present: bool,
    pub finished: bool,
}

/// A session that is there and at rest: present, not working, not
/// finished, waiting on nothing.
const REST: Shown = Shown {
    word: "",
    attention: None,
    working: false,
    present: true,
    finished: false,
};

impl Shown {
    /// What `doing` reads as: its word, its attention, whether it works,
    /// whether it is present and whether it has finished.
    pub fn of(doing: Option<SessionStatus>) -> Self {
        match doing {
            None => Shown {
                word: "loading",
                present: false,
                ..REST
            },
            Some(SessionStatus::Starting) => Shown {
                word: "starting",
                ..REST
            },
            Some(SessionStatus::Running) => Shown {
                word: "running",
                working: true,
                ..REST
            },
            Some(SessionStatus::ToolRunning) => Shown {
                word: "running-a-tool",
                working: true,
                ..REST
            },
            Some(SessionStatus::WaitingForInput) => Shown {
                word: "waiting-for-input",
                ..REST
            },
            Some(SessionStatus::WaitingForApproval) => Shown {
                word: "waiting-for-approval",
                attention: Some(Attention::Approval),
                ..REST
            },
            Some(SessionStatus::Unknown) => Shown {
                word: "unknown",
                ..REST
            },
            Some(SessionStatus::Cancelled) => Shown {
                word: "cancelled",
                ..REST
            },
            Some(SessionStatus::Completed) => Shown {
                word: "completed",
                finished: true,
                ..REST
            },
            Some(SessionStatus::Failed) => Shown {
                word: "failed",
                attention: Some(Attention::Failed),
                ..REST
            },
            Some(SessionStatus::Paused) => Shown {
                word: "paused",
                attention: Some(Attention::Input),
                ..REST
            },
            Some(SessionStatus::Terminated) => Shown {
                word: "terminated",
                present: false,
                ..REST
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_session_model::agent_model::SessionStatus::*;

    /// Every state a session can be in reads as its word, attention,
    /// whether it works, whether it is present and whether it has finished.
    #[test]
    fn every_state_reads_as_its_word_attention_working_present_and_finished() {
        let cases = [
            (
                false,
                None,
                Shown {
                    word: "loading",
                    present: false,
                    ..REST
                },
            ),
            (
                false,
                Some(Starting),
                Shown {
                    word: "starting",
                    ..REST
                },
            ),
            (
                false,
                Some(Running),
                Shown {
                    word: "running",
                    working: true,
                    ..REST
                },
            ),
            (
                false,
                Some(ToolRunning),
                Shown {
                    word: "running-a-tool",
                    working: true,
                    ..REST
                },
            ),
            (
                false,
                Some(WaitingForInput),
                Shown {
                    word: "waiting-for-input",
                    ..REST
                },
            ),
            (
                false,
                Some(WaitingForApproval),
                Shown {
                    word: "waiting-for-approval",
                    attention: Some(Attention::Approval),
                    ..REST
                },
            ),
            (
                false,
                Some(Unknown),
                Shown {
                    word: "unknown",
                    ..REST
                },
            ),
            (
                false,
                Some(Cancelled),
                Shown {
                    word: "cancelled",
                    ..REST
                },
            ),
            (
                false,
                Some(Completed),
                Shown {
                    word: "completed",
                    finished: true,
                    ..REST
                },
            ),
            (
                false,
                Some(Failed),
                Shown {
                    word: "failed",
                    attention: Some(Attention::Failed),
                    ..REST
                },
            ),
            (
                false,
                Some(Paused),
                Shown {
                    word: "paused",
                    attention: Some(Attention::Input),
                    ..REST
                },
            ),
            (
                false,
                Some(Terminated),
                Shown {
                    word: "terminated",
                    present: false,
                    ..REST
                },
            ),
            // A session that has ended reads as terminated, whatever its
            // last status was.
            (
                true,
                Some(Completed),
                Shown {
                    word: "terminated",
                    present: false,
                    ..REST
                },
            ),
            (
                true,
                None,
                Shown {
                    word: "terminated",
                    present: false,
                    ..REST
                },
            ),
        ];
        for (ended, status, shown) in cases {
            assert_eq!(
                Shown::of(doing(ended, status)),
                shown,
                "ended {ended}, status {status:?}"
            );
        }
    }
}
