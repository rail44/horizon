//! A session's title from its transcript: its first message from the
//! person, as a tab can show it.

use crate::title::derive_session_title;

use crate::agent_model::{AgentFrameItem, MessageRole};

/// The title text for a transcript: the first message from the person
/// whose text survives [`derive_session_title`] (blank messages are
/// skipped), or `None` while no such message exists yet.
pub fn derive_title_from_items(items: &[AgentFrameItem]) -> Option<String> {
    items.iter().find_map(|item| match item {
        AgentFrameItem::Message(message) if message.role == MessageRole::User => {
            derive_session_title(&message.text)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_model::Message;

    // Explicitly-typed builders keep the literals shallow and the
    // assertions' intent readable.
    fn message(role: MessageRole, text: &str) -> AgentFrameItem {
        AgentFrameItem::Message(Message {
            id: text.to_string(),
            role,
            text: text.to_string(),
            attachments: Vec::new(),
            pictures: Vec::new(),
        })
    }

    fn user_message(text: &str) -> AgentFrameItem {
        message(MessageRole::User, text)
    }

    #[test]
    fn the_first_usable_user_message_supplies_the_title() {
        let items = vec![user_message("  fix the flaky test in\nsession.rs  ")];
        assert_eq!(
            derive_title_from_items(&items),
            Some("fix the flaky test in session.rs".to_string())
        );
    }

    #[test]
    fn a_blank_user_message_is_skipped_for_a_later_usable_one() {
        let items = vec![user_message("   "), user_message("real ask")];
        assert_eq!(
            derive_title_from_items(&items),
            Some("real ask".to_string())
        );
    }

    #[test]
    fn a_transcript_without_a_user_message_yields_no_title() {
        assert_eq!(derive_title_from_items(&[]), None);
        let answers = [message(MessageRole::Assistant, "an answer")];
        assert_eq!(derive_title_from_items(&answers), None);
    }
}
