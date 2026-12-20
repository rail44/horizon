//! Helpers the agent's tests share: the library's unit tests (included by
//! path) and the binary's tests over ACP (`tests/acp.rs`).

use std::path::Path;
use std::process::Command;

/// Runs git in `dir`, sent to `dir`'s repository whatever the test's
/// environment says, and reading no configuration but the repository's
/// own: the machine's global and system files are not a test's to read (a
/// global `core.hooksPath` would run its hooks from every fixture commit).
pub fn git(dir: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    command.args(args).current_dir(dir);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(key);
    }
    command.env("GIT_CONFIG_NOSYSTEM", "1");
    command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    assert!(command.status().unwrap().success(), "git {args:?}");
}
