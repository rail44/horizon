//! A directory's project, and where Horizon keeps a project's data: what
//! the board and the wiki, in the shell's processes and as extensions in
//! a guest, name a project's store by.
//!
//! A project is the main repository toplevel a directory is in, as `git
//! rev-parse --git-common-dir` answers it, canonicalized, so a linked
//! worktree names its main checkout. Where git cannot be run (a wasm
//! guest) it is read from the repository's own files.

use std::path::{Path, PathBuf};

/// The main repository toplevel of `dir`, canonicalized: the parent of
/// `git rev-parse --git-common-dir`, as the knowledge layer and the board
/// resolve it, so a linked worktree names its main checkout.
#[cfg(not(target_family = "wasm"))]
pub fn project_root(dir: &Path) -> Option<PathBuf> {
    let mut command = std::process::Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let output = command
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let common = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    std::fs::canonicalize(common.parent()?).ok()
}

/// The main repository toplevel of `dir`, canonicalized: the parent of
/// `git rev-parse --git-common-dir`, as the knowledge layer and the board
/// resolve it, so a linked worktree names its main checkout.
#[cfg(target_family = "wasm")]
pub fn project_root(dir: &Path) -> Option<PathBuf> {
    project_root_from_files(dir).map(|root| resolved(&root).unwrap_or(root))
}

/// The main repository toplevel of `dir`, read from the repository's own
/// files: the parent of the directory git keeps what its worktrees share
/// in. For where git cannot be run (a wasm guest); it reads what
/// `git rev-parse --git-common-dir` answers from, for a repository laid
/// out as git lays one out.
pub fn project_root_from_files(dir: &Path) -> Option<PathBuf> {
    let (at, git) = dir.ancestors().find_map(|at| {
        let git = at.join(".git");
        std::fs::symlink_metadata(&git).ok().map(|_| (at, git))
    })?;
    // The main checkout: `.git` is the directory itself.
    if git.is_dir() {
        return Some(at.to_path_buf());
    }
    // A linked worktree: `.git` names its own directory, which names the
    // shared one.
    let text = std::fs::read_to_string(&git).ok()?;
    let own = at.join(text.trim().strip_prefix("gitdir:")?.trim());
    let common = match std::fs::read_to_string(own.join("commondir")) {
        Ok(shared) => own.join(shared.trim()),
        // (A submodule's: its own directory is the shared one.)
        Err(_) => own,
    };
    plain(&common).parent().map(Path::to_path_buf)
}

/// `path` with its `.` and `..` taken out, without asking the file
/// system.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => _ = plain.pop(),
            other => plain.push(other),
        }
    }
    plain
}

/// `path` with its symbolic links followed, as `std::fs::canonicalize`
/// answers where it can be run: WASI has no call for it, and a guest that
/// named a project by a path through a link (`/var` on macOS) would look
/// for another project's wiki than the host's. `None` when a part cannot
/// be read.
#[cfg(any(target_family = "wasm", test))]
fn resolved(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut resolved = PathBuf::new();
    let mut pending: Vec<PathBuf> = path
        .components()
        .rev()
        .map(|part| PathBuf::from(part.as_os_str()))
        .collect();
    let mut links = 0;
    while let Some(part) = pending.pop() {
        match part.components().next()? {
            Component::Prefix(_) | Component::RootDir => resolved = part,
            Component::CurDir => {}
            Component::ParentDir => _ = resolved.pop(),
            Component::Normal(_) => {
                let at = resolved.join(&part);
                if !std::fs::symlink_metadata(&at)
                    .ok()?
                    .file_type()
                    .is_symlink()
                {
                    resolved = at;
                    continue;
                }
                links += 1;
                if links > 40 {
                    return None;
                }
                let target = std::fs::read_link(&at).ok()?;
                pending.extend(
                    target
                        .components()
                        .rev()
                        .map(|part| PathBuf::from(part.as_os_str())),
                );
            }
        }
    }
    Some(resolved)
}

/// Where Horizon keeps its data, as the agent's data home is resolved too:
/// `$HORIZON_DATA_HOME`, else `$XDG_DATA_HOME`, else `~/.local/share`.
/// `HORIZON_DATA_HOME` moves Horizon's own data alone: a process that sets
/// it for a second instance does not move the data home of every program
/// it starts. `None` where none is named and there is no home.
pub fn data_home() -> Option<PathBuf> {
    let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    match named("HORIZON_DATA_HOME").or_else(|| named("XDG_DATA_HOME")) {
        Some(value) => Some(PathBuf::from(value)),
        None => std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(|home| PathBuf::from(home).join(".local").join("share")),
    }
}

/// A project's main root as a directory's name: every `/` a `-`
/// (`/home/me/src/horizon` is `-home-me-src-horizon`).
pub fn sanitized(project_root: &Path) -> String {
    project_root.to_string_lossy().replace('/', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The package's own directory, as cargo gives it to a test it runs.
    fn package_dir() -> PathBuf {
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn a_project_is_found_from_its_files_as_git_finds_it() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        // A main checkout, and a worktree of it laid out as git lays one
        // out.
        let main = root.join("project");
        std::fs::create_dir_all(main.join(".git/worktrees/side")).unwrap();
        std::fs::create_dir_all(main.join("src/deep")).unwrap();
        let side = root.join("elsewhere/side");
        std::fs::create_dir_all(side.join("src")).unwrap();
        let own = main.join(".git/worktrees/side");
        std::fs::write(side.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();

        assert_eq!(project_root_from_files(&main), Some(main.clone()));
        assert_eq!(
            project_root_from_files(&main.join("src/deep")),
            Some(main.clone())
        );
        assert_eq!(
            project_root_from_files(&side.join("src")),
            Some(main.clone())
        );
        assert_eq!(project_root_from_files(&root.join("elsewhere")), None);
    }

    /// The same answer as git's, for this repository's own checkout
    /// (which may be a worktree).
    #[test]
    fn a_project_found_from_its_files_is_the_one_git_names() {
        let here = package_dir();
        let Some(named) = project_root(&here) else {
            return;
        };
        let read = project_root_from_files(&here).and_then(|root| root.canonicalize().ok());
        assert_eq!(read, Some(named));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_through_links_resolves_as_canonicalize_answers() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path();
        std::fs::create_dir_all(root.join("real/deep")).unwrap();
        std::os::unix::fs::symlink("real", root.join("relative")).unwrap();
        std::os::unix::fs::symlink(root.join("real/deep"), root.join("absolute")).unwrap();
        for path in [
            root.join("relative/deep"),
            root.join("absolute/../deep"),
            root.join("real/./deep"),
        ] {
            assert_eq!(resolved(&path), path.canonicalize().ok(), "{path:?}");
        }
        assert_eq!(resolved(&root.join("missing")), None);
    }

    #[test]
    fn a_project_is_named_after_its_root_with_its_slashes_taken_out() {
        assert_eq!(
            sanitized(Path::new("/home/me/src/horizon")),
            "-home-me-src-horizon"
        );
    }

    // nextest runs each test in a process of its own: the environment set
    // here is this test's alone.
    #[test]
    fn horizon_data_home_is_named_ahead_of_the_xdg_one() {
        // SAFETY: this test's process is its own, and nothing else in it
        // reads the environment meanwhile.
        unsafe { std::env::set_var("XDG_DATA_HOME", "/xdg") };
        unsafe { std::env::set_var("HORIZON_DATA_HOME", "/horizon") };
        assert_eq!(data_home(), Some(PathBuf::from("/horizon")));
        unsafe { std::env::set_var("HORIZON_DATA_HOME", "") };
        assert_eq!(data_home(), Some(PathBuf::from("/xdg")));
    }
}
