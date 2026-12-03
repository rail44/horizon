//! Where what a session's system prompt adds from files comes from: the
//! user's home, read always, and a project's repository, read only when
//! `config.toml`'s `trusted_projects` names it (its main checkout's top
//! level, so its worktrees are trusted with it).

use std::path::{Path, PathBuf};

use crate::tools::worktree::{self, GitDirs};

/// The user's home, and the projects trusted to add to the prompt.
#[derive(Clone, Debug, Default)]
pub struct Prompting {
    home: Option<PathBuf>,
    trusted: Vec<PathBuf>,
}

impl Prompting {
    /// With the user's `home` and the `trusted` projects' top levels.
    pub fn new(home: Option<PathBuf>, trusted: Vec<PathBuf>) -> Self {
        let trusted = (trusted.into_iter())
            .map(|path| path.canonicalize().unwrap_or(path))
            .collect();
        Self { home, trusted }
    }

    /// The user's home.
    pub(crate) fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// The directories of `root`'s project whose files the prompt reads,
    /// nearest first: `root` and those above it up to its repository's top
    /// level (`root` alone outside a repository); none when the project is
    /// not trusted.
    pub(crate) fn levels(&self, root: &Path) -> Vec<PathBuf> {
        if !self.trusts(root) {
            return Vec::new();
        }
        levels(root)
    }

    /// Whether `root`'s project is trusted: its main checkout's top level
    /// (or `root` itself, outside a repository) is one of `trusted`.
    pub(crate) fn trusts(&self, root: &Path) -> bool {
        let top = match worktree::git_dirs(root) {
            Some(GitDirs::Primary { dot_git }) => dot_git.parent().map(Path::to_path_buf),
            Some(GitDirs::Linked { common, .. }) => common.parent().map(Path::to_path_buf),
            None => Some(root.to_path_buf()),
        };
        let Some(top) = top else {
            return false;
        };
        let top = top.canonicalize().unwrap_or(top);
        self.trusted.contains(&top)
    }
}

/// `root` and the directories above it up to its repository's top level,
/// nearest first; `root` alone outside a repository.
pub(crate) fn levels(root: &Path) -> Vec<PathBuf> {
    let top = (root.ancestors()).find(|dir| dir.join(".git").exists());
    match top {
        Some(top) => (root.ancestors())
            .take_while(|dir| dir.starts_with(top))
            .map(Path::to_path_buf)
            .collect(),
        None => vec![root.to_path_buf()],
    }
}
