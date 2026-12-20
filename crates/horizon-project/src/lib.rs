//! A directory's project, and where Horizon keeps a project's data: what
//! the board and the wiki, in the shell's processes and as extensions in
//! a guest, name a project's store by.
//!
//! A project is the main repository toplevel a directory is in, as `git
//! rev-parse --git-common-dir` answers it, canonicalized, so a linked
//! worktree names its main checkout. Where git cannot be run (a wasm
//! guest) or must not be (the shell's thread that draws) it is read from
//! the repository's own files.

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
/// resolve it, so a linked worktree names its main checkout. A guest
/// cannot run git: it is read from the repository's own files.
#[cfg(target_family = "wasm")]
pub fn project_root(dir: &Path) -> Option<PathBuf> {
    project_root_from_files(dir)
}

/// The main repository toplevel of `dir`, read from the repository's own
/// files and canonicalized as [`project_root`] names it: the parent of
/// the directory git keeps what its worktrees share in. It reads what
/// `git rev-parse --git-common-dir` answers from, for a repository laid
/// out as git lays one out; no `git` is run, for the shell's thread that
/// draws and for a guest. `None` outside any repository.
pub fn project_root_from_files(dir: &Path) -> Option<PathBuf> {
    let root = checkout(dir)?.root()?;
    Some(canonical(&root).unwrap_or(root))
}

/// The repository whose linked worktree `directory` is in, by its root,
/// canonicalized as [`project_root`] names it; `None` when the nearest
/// checkout `directory` is in is not a linked worktree (a main checkout,
/// a submodule), or there is none. No `git` is run.
pub fn worktree_repository(directory: &Path) -> Option<PathBuf> {
    let checkout = checkout(directory)?;
    if !checkout.linked {
        return None;
    }
    let root = checkout.root()?;
    Some(canonical(&root).unwrap_or(root))
}

/// A checkout as the `.git` of the nearest directory that has one names
/// it.
struct Checkout {
    /// The directory git keeps what the checkouts of a repository share
    /// in: the `.git` directory itself for a main checkout, the directory
    /// a linked worktree's `.git` names when it names no other (a
    /// submodule's).
    common: PathBuf,
    /// Whether `.git` is a linked worktree's file, which names its own
    /// directory, and that directory the shared one.
    linked: bool,
}

impl Checkout {
    /// The repository this checkout is of, by its root.
    fn root(&self) -> Option<PathBuf> {
        plain(&self.common).parent().map(Path::to_path_buf)
    }
}

/// The checkout `dir` is in, read from its files; `None` outside any.
fn checkout(dir: &Path) -> Option<Checkout> {
    let (at, git) = dir.ancestors().find_map(|at| {
        let git = at.join(".git");
        std::fs::symlink_metadata(&git).ok().map(|_| (at, git))
    })?;
    // The main checkout: `.git` is the directory itself.
    if git.is_dir() {
        return Some(Checkout {
            common: git,
            linked: false,
        });
    }
    // A linked worktree: `.git` names its own directory, which names the
    // shared one.
    let text = std::fs::read_to_string(&git).ok()?;
    let own = at.join(text.trim().strip_prefix("gitdir:")?.trim());
    match std::fs::read_to_string(own.join("commondir")) {
        Ok(shared) => Some(Checkout {
            common: own.join(shared.trim()),
            linked: true,
        }),
        // (A submodule's: its own directory is the shared one.)
        Err(_) => Some(Checkout {
            common: own,
            linked: false,
        }),
    }
}

/// `path` with its symbolic links followed, as [`project_root`] names a
/// project.
#[cfg(not(target_family = "wasm"))]
fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// `path` with its symbolic links followed, as [`project_root`] names a
/// project: WASI has no `canonicalize`, so [`resolved`] answers it.
#[cfg(target_family = "wasm")]
fn canonical(path: &Path) -> Option<PathBuf> {
    resolved(path)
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

    /// Only a directory in a linked worktree names the repository the
    /// worktree is of: a main checkout's own, even under the worktrees
    /// kept inside it, and a directory in no repository, do not. A
    /// worktree's `.git` is read where it names its metadata, relative or
    /// not.
    #[test]
    fn a_linked_worktree_names_the_repository_it_is_of() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let main = root.join("project");
        let inside = main.join(".claude/worktrees/inside");
        let outside = root.join("elsewhere/outside");
        let plain_dir = root.join("notes");
        let submodule = main.join("vendor/sub");
        for directory in [
            main.join(".git/worktrees/inside"),
            main.join(".git/worktrees/outside"),
            main.join(".git/modules/sub"),
            main.join("src/deep"),
            inside.join("src"),
            outside.join("src"),
            plain_dir.clone(),
            submodule.clone(),
        ] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let metadata = |name: &str| main.join(".git/worktrees").join(name);
        std::fs::write(
            inside.join(".git"),
            format!("gitdir: {}\n", metadata("inside").display()),
        )
        .unwrap();
        std::fs::write(metadata("inside").join("commondir"), "../..\n").unwrap();
        // As git writes it with `worktree.useRelativePaths`.
        std::fs::write(
            outside.join(".git"),
            "gitdir: ../../project/.git/worktrees/outside\n",
        )
        .unwrap();
        std::fs::write(metadata("outside").join("commondir"), "../..\n").unwrap();
        // A submodule's: its `.git` names a directory that names no
        // other.
        std::fs::write(submodule.join(".git"), "gitdir: ../../.git/modules/sub\n").unwrap();

        assert_eq!(worktree_repository(&inside.join("src")), Some(main.clone()));
        assert_eq!(
            worktree_repository(&outside.join("src")),
            Some(main.clone())
        );
        assert_eq!(worktree_repository(&main.join("src/deep")), None);
        assert_eq!(worktree_repository(&main.join(".claude")), None);
        assert_eq!(worktree_repository(&submodule), None);
        assert_eq!(worktree_repository(&plain_dir), None);
        // The repository a linked worktree is of is the project it is in.
        assert_eq!(
            project_root_from_files(&inside.join("src")),
            Some(main.clone())
        );
        assert_eq!(
            project_root_from_files(&outside.join("src")),
            Some(main.clone())
        );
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
