//! The sessions as the tree of what each was derived from
//! (`docs/session-relationship-design.md`), and how a session's directory
//! is written short: what a session manager lists.

use std::collections::{HashMap, HashSet};

use crate::SessionId;
use crate::types::SessionSummary;

/// Every session in the subtree rooted at `root` (that session plus every
/// transitive descendant) -- design decision 5's subtree-terminate: "clean
/// a whole lineage branch at once." A malformed parent cycle ends the
/// walk rather than spinning it forever.
pub fn subtree_session_ids(sessions: &[SessionSummary], root: SessionId) -> Vec<SessionId> {
    let mut children: HashMap<SessionId, Vec<SessionId>> = HashMap::new();
    for session in sessions {
        if let Some(parent) = session.parent_session_id {
            children.entry(parent).or_default().push(session.id);
        }
    }
    let mut result = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        result.push(id);
        if let Some(kids) = children.get(&id) {
            stack.extend(kids.iter().copied());
        }
    }
    result
}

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
    use std::collections::HashSet;

    use crate::SessionId;
    use crate::types::SessionKind;

    use std::path::Path;

    use super::{SessionSummary, abbreviate_directory, subtree_session_ids};

    fn summary(
        id: SessionId,
        title: &str,
        parent: Option<SessionId>,
        directory: Option<&str>,
    ) -> SessionSummary {
        SessionSummary {
            id,
            kind: SessionKind::Hosted("agent"),
            display_number: 1,
            title: title.to_string(),
            attached: false,
            directory: directory.map(std::path::PathBuf::from),
            parent_session_id: parent,
            activity: None,
        }
    }

    #[test]
    fn subtree_session_ids_is_just_the_root_when_it_has_no_children() {
        let root = SessionId::new();
        let unrelated = SessionId::new();
        let sessions = vec![
            summary(root, "root", None, None),
            summary(unrelated, "unrelated", None, None),
        ];

        assert_eq!(subtree_session_ids(&sessions, root), vec![root]);
    }

    #[test]
    fn subtree_session_ids_never_loops_on_a_malformed_parent_cycle() {
        let a = SessionId::new();
        let b = SessionId::new();
        let sessions = vec![
            summary(a, "a", Some(b), None),
            summary(b, "b", Some(a), None),
        ];

        let ids: HashSet<_> = subtree_session_ids(&sessions, a).into_iter().collect();

        assert_eq!(ids, [a, b].into_iter().collect());
    }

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
