//! Path resolution for the board event log.
//!
//! The canonical store is `<data-home>/horizon/board/<sanitized-root>/events.jsonl`,
//! where `<sanitized-root>` is the main git root's absolute path with every
//! `/` replaced by `-` (matching the knowledge layer's convention in
//! `crates/horizon-agent/src/knowledge.rs`). Linked worktrees share one
//! store because the main root — not the worktree root — is sanitised.

use std::path::{Path, PathBuf};

/// Where Horizon keeps its data (`horizon_project::data_home`), else the
/// temporary directory.
fn data_home() -> PathBuf {
    horizon_project::data_home().unwrap_or_else(std::env::temp_dir)
}

/// The main git root for `dir` (`horizon_project::project_root`), so
/// linked worktrees map to the same store. `None` when not inside a git
/// repo.
pub fn main_root(dir: &Path) -> Option<PathBuf> {
    horizon_project::project_root(dir)
}

/// Computes the events.jsonl path for the project whose main root is `root`.
pub fn events_path(root: &Path) -> PathBuf {
    events_path_in(&data_home(), root)
}

/// [`events_path`] under the data home `data_home`.
pub fn events_path_in(data_home: &Path, root: &Path) -> PathBuf {
    data_home
        .join("horizon")
        .join("board")
        .join(horizon_project::sanitized(root))
        .join("events.jsonl")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projects_board_is_its_events_under_horizons_data() {
        let path = events_path_in(Path::new("/data"), Path::new("/home/user/src/project"));
        assert_eq!(
            path,
            PathBuf::from("/data/horizon/board/-home-user-src-project/events.jsonl")
        );
    }
}
