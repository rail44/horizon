//! The sessions of before, as a list of them says each: by its title, or
//! that it has none, and how long ago it was written to.

/// A session of before, as its agent lists it (ACP's `SessionInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    /// What the workspace knows the session by.
    pub id: String,
    pub title: Option<String>,
    /// When it was written to last, an RFC 3339 timestamp.
    pub updated_at: Option<String>,
}

/// A row of the list: the session, what it is called, and what is said
/// beside that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub about: String,
}

/// What a session with no title is listed as.
pub const UNTITLED: &str = "Untitled session";
/// Said in place of the rows when there is none.
pub const NONE: &str = "No session of before here";

/// The days from 1970-01-01 to the day `year`-`month`-`day`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_era_days - 719_468
}

/// The milliseconds since the Unix epoch an RFC 3339 timestamp says: its
/// date and time to the second, and its offset.
pub fn epoch_ms(written: &str) -> Option<u64> {
    let number = |from: usize, to: usize| written.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let rest = written.get(19..)?;
    // (After the seconds: a fraction, then `Z` or an offset.)
    let zone = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone {
        "Z" | "z" => 0,
        zone => {
            let sign = match zone.get(0..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            let hours = zone.get(1..3)?.parse::<i64>().ok()?;
            let minutes = zone.get(4..6)?.parse::<i64>().ok()?;
            sign * (hours * 3600 + minutes * 60)
        }
    };
    let seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds * 1000).ok()
}

/// How long ago `since_ms` was at `now_ms`, in a few characters.
fn ago(since_ms: u64, now_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(since_ms) / 60_000;
    match minutes {
        0 => "now".to_string(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        1440..10080 => format!("{}d", minutes / 1440),
        _ => format!("{}w", minutes / 10080),
    }
}

/// The rows for what is typed: each of `sessions` whose title holds
/// `query`, in their order, with how long before `now_ms` it was written
/// to.
pub fn rows(sessions: &[Past], query: &str, now_ms: u64) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    (sessions.iter())
        .map(|session| (session, session.title.as_deref().unwrap_or(UNTITLED)))
        .filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
        .map(|(session, name)| Row {
            id: session.id.clone(),
            name: name.to_string(),
            about: (session.updated_at.as_deref())
                .and_then(epoch_ms)
                .map(|since| ago(since, now_ms))
                .unwrap_or_default(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timestamp_is_read_to_the_second_with_its_offset() {
        assert_eq!(epoch_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch_ms("2026-12-08T01:27:00Z"), Some(1_796_693_220_000));
        assert_eq!(
            epoch_ms("2026-12-08T10:27:00.250+09:00"),
            Some(1_796_693_220_000)
        );
        assert_eq!(epoch_ms("yesterday"), None);
    }

    #[test]
    fn sessions_are_listed_by_title_and_narrowed_by_what_is_typed() {
        let sessions = [
            Past {
                id: "a".to_string(),
                title: Some("Fix the tab strip".to_string()),
                updated_at: Some("1970-01-01T00:00:00Z".to_string()),
            },
            Past {
                id: "b".to_string(),
                title: None,
                updated_at: None,
            },
        ];
        let listed = rows(&sessions, "", 2 * 3_600_000);
        assert_eq!(
            (listed[0].name.as_str(), listed[0].about.as_str()),
            ("Fix the tab strip", "2h")
        );
        assert_eq!(
            (listed[1].name.as_str(), listed[1].about.as_str()),
            (UNTITLED, "")
        );
        let found = rows(&sessions, "TAB", 0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "a");
    }
}
