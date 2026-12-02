//! Path resolution for the board event log.
//!
//! The canonical store is `<data-home>/horizon/board/<sanitized-root>/events.jsonl`,
//! where `<sanitized-root>` is the main git root's absolute path with every
//! `/` replaced by `-` (matching the knowledge layer's convention in
//! `crates/horizon-agent/src/knowledge.rs`). Linked worktrees share one
//! store because the main root — not the worktree root — is sanitised.

use std::path::{Path, PathBuf};

/// `$HORIZON_DATA_HOME` (if non-empty) → `$XDG_DATA_HOME` (if non-empty)
/// → `~/.local/share` (if `$HOME` non-empty) → `std::env::temp_dir()`.
/// Mirrors `horizon-agent::config::agent_data_home` so this crate stays
/// independent of `horizon-agent`. `HORIZON_DATA_HOME` moves Horizon's
/// own data alone: a process that sets it for a second instance does not
/// move the data home of every program it starts.
fn data_home() -> PathBuf {
    let non_empty = |value: Option<String>| value.filter(|v| !v.is_empty());
    let named = non_empty(std::env::var("HORIZON_DATA_HOME").ok())
        .or_else(|| non_empty(std::env::var("XDG_DATA_HOME").ok()));
    match named {
        Some(dir) => PathBuf::from(dir),
        None => match non_empty(std::env::var("HOME").ok()) {
            Some(home) => PathBuf::from(home).join(".local").join("share"),
            None => std::env::temp_dir(),
        },
    }
}

/// Sanitises a project root's absolute path into a directory-safe segment:
/// every `/` (including the leading one) becomes `-`. E.g.
/// `/home/user/src/project` → `-home-user-src-project`.
fn sanitize_root(root: &Path) -> String {
    root.to_string_lossy().replace('/', "-")
}

/// Resolves the *main* git root for `dir` via
/// `git rev-parse --git-common-dir` (so linked worktrees map to the same
/// store). Returns `None` when not inside a git repo.
///
/// `GIT_*` env vars (except `GIT_CEILING_DIRECTORIES`) are scrubbed so a
/// worktree's `GIT_DIR` doesn't redirect the command to the worktree's own
/// `.git` path — same hazard and same fix as the knowledge layer.
#[cfg(not(target_family = "wasm"))]
pub fn main_root(dir: &Path) -> Option<PathBuf> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    scrub_git_env(&mut cmd);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let common_dir = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let repo_root = common_dir.parent()?;
    std::fs::canonicalize(repo_root).ok()
}

/// Strips inherited `GIT_*` environment variables (except
/// `GIT_CEILING_DIRECTORIES`) so `git rev-parse` isn't misled by a
/// worktree-session's `GIT_DIR`/`GIT_WORK_TREE`.
#[cfg(not(target_family = "wasm"))]
fn scrub_git_env(cmd: &mut std::process::Command) {
    cmd.env_clear();
    // Re-export a minimal environment so git can still find its config.
    for key in ["PATH", "HOME", "XDG_CONFIG_HOME", "GIT_CEILING_DIRECTORIES"] {
        if let Ok(value) = std::env::var(key) {
            cmd.env(key, value);
        }
    }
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
        .join(sanitize_root(root))
        .join("events.jsonl")
}

#[cfg(test)]
mod tests {
    use super::*;

    // nextest runs each test in a process of its own: the environment set
    // here is this test's alone.
    #[test]
    fn horizon_data_home_is_named_ahead_of_the_xdg_one() {
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("XDG_DATA_HOME", "/xdg") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("HORIZON_DATA_HOME", "/horizon") };
        assert_eq!(data_home(), PathBuf::from("/horizon"));
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("HORIZON_DATA_HOME", "") };
        assert_eq!(data_home(), PathBuf::from("/xdg"));
    }

    #[test]
    fn sanitize_replaces_slashes() {
        let p = sanitize_root(Path::new("/home/user/src/project"));
        assert_eq!(p, "-home-user-src-project");
    }

    #[test]
    fn events_path_composition() {
        // We can't test data_home() without env manipulation, but we can
        // verify the suffix composition given a known data_home.
        let root = Path::new("/home/user/src/project");
        let suffix = PathBuf::from("horizon")
            .join("board")
            .join("-home-user-src-project")
            .join("events.jsonl");
        // The actual path is data_home().join(suffix) — just verify the
        // suffix is correct shape.
        let full = events_path(root);
        assert!(full.ends_with(&suffix));
    }
}
