//! How a session's directory is written short and which repository it is
//! in: what a session manager lists.

/// Abbreviates `root` for a session's directory as a list shows it:
/// `~`-relative when `root` sits under `home`, else the full path. `home`
/// is resolved by the caller, so this reads neither the filesystem nor
/// `$HOME`.
pub fn abbreviate_directory(root: &std::path::Path, home: Option<&std::path::Path>) -> String {
    if let Some(home) = home
        && let Ok(relative) = root.strip_prefix(home)
    {
        return if relative.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", relative.display())
        };
    }
    root.display().to_string()
}

/// The repository `directory` is in, by its root: for a directory in a
/// linked worktree, the repository the worktree is one of, wherever the
/// worktree is. `None` outside any repository.
///
/// A linked worktree's `.git` is a file that names its metadata,
/// `<repository>/.git/worktrees/<name>`; the repository is read from
/// that path. No `git` is run.
pub fn project_root(directory: &std::path::Path) -> Option<std::path::PathBuf> {
    directory.ancestors().find_map(|ancestor| {
        let git = ancestor.join(".git");
        if git.is_dir() {
            return Some(ancestor.to_path_buf());
        }
        linked_repository(ancestor)
    })
}

/// The repository whose linked worktree `directory` is in, by its root;
/// `None` when the nearest checkout `directory` is in is not a linked
/// worktree (a main checkout, a submodule), or there is none.
pub fn worktree_repository(directory: &std::path::Path) -> Option<std::path::PathBuf> {
    let checkout = (directory.ancestors())
        .find(|ancestor| std::fs::symlink_metadata(ancestor.join(".git")).is_ok())?;
    linked_repository(checkout)
}

/// The repository `worktree` is a linked worktree of, when its `.git` is
/// the file a linked worktree has.
fn linked_repository(worktree: &std::path::Path) -> Option<std::path::PathBuf> {
    let named = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let metadata = std::path::Path::new(named.trim().strip_prefix("gitdir:")?.trim());
    // (Relative to the worktree where it is written so.)
    let metadata = worktree.join(metadata);
    let worktrees = metadata.parent()?;
    let common = worktrees.parent()?;
    let is_linked = worktrees.file_name()? == "worktrees" && common.file_name()? == ".git";
    is_linked.then(|| common.parent().map(std::path::Path::to_path_buf))?
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::abbreviate_directory;

    #[test]
    fn a_root_under_home_renders_home_relative() {
        assert_eq!(
            abbreviate_directory(
                Path::new("/home/user/scratch/notes"),
                Some(Path::new("/home/user")),
            ),
            "~/scratch/notes"
        );
    }

    #[test]
    fn a_root_equal_to_home_itself_renders_the_bare_tilde() {
        assert_eq!(
            abbreviate_directory(Path::new("/home/user"), Some(Path::new("/home/user"))),
            "~"
        );
    }

    #[test]
    fn a_root_not_under_home_falls_back_to_the_full_path() {
        assert_eq!(
            abbreviate_directory(
                Path::new("/mnt/data/project"),
                Some(Path::new("/home/user"))
            ),
            "/mnt/data/project"
        );
    }

    #[test]
    fn a_worktrees_project_is_the_repository_it_is_a_worktree_of() {
        use super::project_root;

        let base = std::env::temp_dir().join(format!(
            "horizon-project-root-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let repository = base.join("repository");
        let inside = repository.join(".claude/worktrees/inside");
        let outside = base.join("elsewhere/outside");
        let plain = base.join("plain/notes");
        for directory in [
            repository.join(".git/worktrees/inside"),
            repository.join(".git/worktrees/outside"),
            repository.join("src/deep"),
            inside.join("src"),
            outside.join("src"),
            plain.clone(),
        ] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let metadata = |name: &str| repository.join(".git/worktrees").join(name);
        std::fs::write(
            inside.join(".git"),
            format!("gitdir: {}\n", metadata("inside").display()),
        )
        .unwrap();
        // As git writes it with `worktree.useRelativePaths`.
        std::fs::write(
            outside.join(".git"),
            "gitdir: ../../repository/.git/worktrees/outside\n",
        )
        .unwrap();

        assert_eq!(
            project_root(&repository.join("src/deep")),
            Some(repository.clone())
        );
        assert_eq!(project_root(&inside.join("src")), Some(repository.clone()));
        let found = project_root(&outside.join("src")).expect("a repository");
        assert_eq!(
            found.canonicalize().unwrap(),
            repository.canonicalize().unwrap()
        );
        assert_eq!(project_root(&plain), None);

        // Only a directory in a linked worktree names the repository the
        // worktree is of: the main checkout's own, even under the
        // worktrees kept inside it, does not.
        use super::worktree_repository;
        assert_eq!(
            worktree_repository(&inside.join("src")),
            Some(repository.clone())
        );
        assert_eq!(worktree_repository(&repository.join("src/deep")), None);
        assert_eq!(worktree_repository(&repository.join(".claude")), None);
        assert_eq!(worktree_repository(&plain), None);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
