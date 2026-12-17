//! The sessions of before, as a list of them says each: by its title, or
//! that it has none, and when it was written to.

/// A session of before, as its agent lists it (ACP's `SessionInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    /// What the workspace knows the session by.
    pub id: String,
    pub title: Option<String>,
    /// When it was written to last, an RFC 3339 timestamp.
    pub updated_at: Option<String>,
}

/// A row of the list: the session, what it is called, and when it was
/// written to last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// When it was written to last, an RFC 3339 timestamp.
    pub updated_at: Option<String>,
}

/// What a session with no title is listed as.
pub const UNTITLED: &str = "Untitled session";
/// Said in place of the rows when there is none.
pub const NONE: &str = "No session of before here";

/// The rows for what is typed: each of `sessions` whose title holds
/// `query`, in their order, with when it was written to last.
pub fn rows(sessions: &[Past], query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    (sessions.iter())
        .map(|session| (session, session.title.as_deref().unwrap_or(UNTITLED)))
        .filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
        .map(|(session, name)| Row {
            id: session.id.clone(),
            name: name.to_string(),
            updated_at: session.updated_at.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_listed_by_title_and_narrowed_by_what_is_typed() {
        let sessions = [
            Past {
                id: "a".to_string(),
                title: Some("Fix the tab strip".to_string()),
                updated_at: Some("2026-12-08T01:27:00Z".to_string()),
            },
            Past {
                id: "b".to_string(),
                title: None,
                updated_at: None,
            },
        ];
        let listed = rows(&sessions, "");
        assert_eq!(
            (listed[0].name.as_str(), listed[0].updated_at.as_deref()),
            ("Fix the tab strip", Some("2026-12-08T01:27:00Z"))
        );
        assert_eq!(
            (listed[1].name.as_str(), listed[1].updated_at.as_deref()),
            (UNTITLED, None)
        );
        let found = rows(&sessions, "TAB");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "a");
    }
}
