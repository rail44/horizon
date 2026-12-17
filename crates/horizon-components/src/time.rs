//! How long ago something was, in a few characters or as a sentence says
//! it, a written timestamp read as milliseconds since the Unix epoch, and
//! a clock a view reads those ages from.

use std::time::{SystemTime, UNIX_EPOCH};

use horizon_ui::{Accessor, Setter, memo, signal};

/// How long ago `at_ms` was at `now_ms`, in a few characters: `now`,
/// `5m`, `3h`, `2d`, `3w`. Both arguments are unix milliseconds.
pub fn age(at_ms: u64, now_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "now".to_string(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        1440..10080 => format!("{}d", minutes / 1440),
        _ => format!("{}w", minutes / 10080),
    }
}

/// [`age`] as a sentence says it: `just now`, `5m ago`, `3h ago`.
pub fn age_sentence(at_ms: u64, now_ms: u64) -> String {
    let age = age(at_ms, now_ms);
    if age == "now" {
        "just now".to_string()
    } else {
        format!("{age} ago")
    }
}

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

/// Now, in milliseconds since the Unix epoch; 0 when the clock cannot be
/// read.
pub fn now_ms() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |since| since.as_millis() as u64)
}

/// A clock a view's ages are read from: [`Clock::now`] is read again when
/// what the view shows (`changes`) changes, and when a key is pressed in
/// the view ([`Clock::key_pressed`]).
#[derive(Clone, Copy)]
pub struct Clock {
    now: Accessor<u64>,
    pressed: Setter<u64>,
}

impl Clock {
    /// A clock read by `reading` again when `changes` changes, and when a
    /// key is pressed in the view.
    pub fn new(
        reading: impl Fn() -> u64 + Send + Sync + 'static,
        changes: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (pressed, set_pressed) = signal(0u64);
        let now = memo(move |_| {
            changes();
            pressed.track();
            reading()
        });
        Self {
            now,
            pressed: set_pressed,
        }
    }

    /// The time last read, in milliseconds since the Unix epoch.
    pub fn now(&self) -> Accessor<u64> {
        self.now
    }

    /// Reads the clock again, as a key pressed in the view does.
    pub fn key_pressed(&self) {
        self.pressed
            .update(|pressed| *pressed = pressed.wrapping_add(1));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use horizon_ui::{Owner, signal};

    use super::*;

    #[test]
    fn ages_read_in_the_largest_unit_that_fits() {
        let now = 10_000_000_000u64;
        assert_eq!(age(now, now), "now");
        assert_eq!(age(now - 59_000, now), "now");
        assert_eq!(age(now - 60_000, now), "1m");
        assert_eq!(age(now - 5 * 60_000, now), "5m");
        assert_eq!(age(now - 3 * 3_600_000, now), "3h");
        assert_eq!(age(now - 2 * 86_400_000, now), "2d");
        assert_eq!(age(now - 21 * 86_400_000, now), "3w");
        // A clock behind the message reads as now rather than underflowing.
        assert_eq!(age(now + 1_000, now), "now");
    }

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
    fn an_age_says_the_same_thing_as_a_sentence() {
        let now = 10_000_000_000u64;
        assert_eq!(age_sentence(now, now), "just now");
        assert_eq!(age_sentence(now - 5 * 60_000, now), "5m ago");
        assert_eq!(age_sentence(now - 3 * 3_600_000, now), "3h ago");
        assert_eq!(age_sentence(now - 2 * 86_400_000, now), "2d ago");
        assert_eq!(age_sentence(now - 21 * 86_400_000, now), "3w ago");
        assert_eq!(age_sentence(now + 1_000, now), "just now");
    }

    #[test]
    fn a_clock_reads_again_when_what_is_shown_changes_and_when_a_key_is_pressed() {
        let owner = Owner::new();
        owner.set();
        let (changed, set_changed) = signal(0u64);
        let reads = Arc::new(AtomicU64::new(0));
        let counter = reads.clone();
        let clock = Clock::new(
            move || counter.fetch_add(1, Ordering::Relaxed),
            move || changed.track(),
        );
        let first = clock.now().get();
        let after_first = reads.load(Ordering::Relaxed);
        set_changed.set(1);
        let second = clock.now().get();
        let after_changed = reads.load(Ordering::Relaxed);
        assert_ne!(second, first);
        assert!(after_changed > after_first);
        clock.key_pressed();
        let third = clock.now().get();
        assert_ne!(third, second);
        assert!(reads.load(Ordering::Relaxed) > after_changed);
    }
}
