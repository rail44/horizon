pub use horizon_wire::SessionId;

use uuid::Uuid;

/// The session `text` names: a session id written as a UUID, or `None`
/// where `text` is no UUID.
pub fn parse_session_id(text: &str) -> Option<SessionId> {
    text.parse::<Uuid>().ok().map(SessionId::from_uuid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_session_id_reads_a_session_id_written_as_a_uuid() {
        let session = SessionId::new();
        assert_eq!(
            parse_session_id(&session.as_uuid().to_string()),
            Some(session)
        );
        assert_eq!(parse_session_id("no uuid"), None);
    }
}
