//! The event file source: opening `events.jsonl` and handing the text to
//! the tolerant decoder.
//!
//! The board has one writer, which appends a whole line at a time: a
//! reader in any process folds the file as it is, a line not yet whole at
//! its end left out.

use std::path::Path;

use crate::event::{self, ReadReport};

/// Reads and tolerantly decodes the event log. Returns an empty report
/// when the file doesn't exist yet (first invocation).
pub fn read(path: &Path) -> std::io::Result<ReadReport> {
    if !path.exists() {
        return Ok(ReadReport::default());
    }
    Ok(event::read_text(&std::fs::read_to_string(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{SCHEMA, VERSION};

    #[test]
    fn reader_keeps_unknown_event_high_water_and_physical_positions() {
        let path = std::env::temp_dir().join(format!(
            "horizon-board-reader-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let good = serde_json::json!({"schema":SCHEMA,"version":VERSION,"at":0,"type":"import-high-water","id":3});
        let unknown = serde_json::json!({"schema":SCHEMA,"version":VERSION,"at":0,"type":"future-record","id":77});
        std::fs::write(
            &path,
            format!("{good}\n{unknown}\nnot-json\n{good}\n{{torn"),
        )
        .unwrap();
        let report = read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(report.max_id, Some(77));
        assert_eq!(report.sequences, vec![1, 4]);
        assert_eq!(report.skipped_count, 1);
        assert_eq!(report.corrupt_count, 1);
        assert!(report.torn_trailing);
    }
}
