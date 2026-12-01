//! Walking a directory for `fs_glob` and `fs_grep`: hidden files included,
//! ignore files honored, and the trees no search wants skipped.

use std::path::Path;

use ignore::{DirEntry, WalkBuilder};

const SKIPPED_DIR_NAMES: &[&str] = &[".git", "target", "node_modules"];
/// How many files one search visits at most.
pub(super) const MAX_FILES: usize = 20_000;

pub(super) fn scan_truncated_note(visited: usize) -> String {
    format!("scan truncated at {visited} files — narrow base_path or pattern")
}

fn is_skipped_dir(entry: &DirEntry) -> bool {
    entry.depth() > 0
        && entry
            .file_type()
            .is_some_and(|file_type| file_type.is_dir())
        && (entry.file_name().to_str()).is_some_and(|name| SKIPPED_DIR_NAMES.contains(&name))
}

pub(super) fn walk(base: &Path) -> impl Iterator<Item = DirEntry> + use<> {
    WalkBuilder::new(base)
        .hidden(false)
        .filter_entry(|entry| !is_skipped_dir(entry))
        .build()
        .filter_map(Result::ok)
}
