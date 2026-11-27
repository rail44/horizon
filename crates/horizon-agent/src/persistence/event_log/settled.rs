//! Where a conversation can branch: the positions between turns
//! (`docs/agent-core-extension-design.md`, "分岐できる位置"). A branch from
//! such a position carries no tool call without its result.

use crate::contract::{Event, MessageRole};

use super::turn::ends_turn;

/// A fold over a branch's events that tells whether the position after the
/// last one is settled.
#[derive(Clone, Debug, Default)]
pub struct Settled {
    turn_open: bool,
}

impl Settled {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_settled(&self) -> bool {
        !self.turn_open
    }

    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::MessageCommitted(message)
                if matches!(
                    message.role,
                    MessageRole::User | MessageRole::TaskNotification | MessageRole::AutoContinue
                ) =>
            {
                self.turn_open = true;
            }
            event if ends_turn(event) => self.turn_open = false,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{Message, SessionState, TurnEndReason};

    fn after(events: &[Event]) -> Vec<bool> {
        let mut settled = Settled::new();
        events
            .iter()
            .map(|event| {
                settled.apply(event);
                settled.is_settled()
            })
            .collect()
    }

    #[test]
    fn a_turn_is_settled_once_it_ends() {
        let events = [
            Event::StateChanged(SessionState::WaitingForUser),
            Event::MessageCommitted(Message {
                role: MessageRole::User,
                text: "hi".into(),
            }),
            Event::TurnEnded(TurnEndReason::Completed),
        ];
        assert_eq!(after(&events), [true, false, true]);
    }
}
