//! Where a project's wiki lives: `$XDG_DATA_HOME/horizon/wiki/<sanitized-root>/`
//! (`~/.local/share/...` without the variable), `<sanitized-root>` being the
//! project's main repository toplevel with every `/` replaced by `-`, as the
//! knowledge layer and the board name theirs. Nothing here is ever placed in
//! the repository.
//!
//! Inside: one `<name>.md` per page (`index.md` is the overview),
//! `concepts.md` (the concept file), `threads/<page uuid>.jsonl` (each page's
//! comment log) and `snapshots/<uuid>.md` (a page as it was when a comment
//! was made).

use std::path::{Path, PathBuf};

use crate::{Result, WikiError};

/// The concept file's name; it is not a page.
pub const CONCEPTS_FILE: &str = "concepts.md";
/// The file that names the project the store is of.
const PROJECT_FILE: &str = "project";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// A store at an explicit directory (tests, tools given a path).
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The store of the project whose main repository toplevel is
    /// `project_root`. `None` when no data home can be found.
    pub fn for_project(project_root: &Path) -> Option<Self> {
        Some(Self::at(
            Self::wiki_root()?.join(horizon_project::sanitized(project_root)),
        ))
    }

    /// The directory above every project's store, which also holds the
    /// installation's owner id ([`crate::thread::owner_id`]).
    pub fn wiki_root() -> Option<PathBuf> {
        Some(Self::wiki_root_in(&horizon_project::data_home()?))
    }

    /// [`Self::wiki_root`] under the data home `data_home`.
    pub fn wiki_root_in(data_home: &Path) -> PathBuf {
        data_home.join("horizon").join("wiki")
    }

    /// [`Self::for_project`] under the data home `data_home`.
    pub fn for_project_in(data_home: &Path, project_root: &Path) -> Self {
        Self::at(Self::wiki_root_in(data_home).join(horizon_project::sanitized(project_root)))
    }

    /// The store of the project `dir` is in (any worktree of it resolves to
    /// the main repository). `None` outside a repository.
    pub fn for_dir(dir: &Path) -> Option<Self> {
        Self::for_project(&horizon_project::project_root(dir)?)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The project the store is of, as whoever last opened it from the
    /// project said ([`Self::remember_project`]): where a thread's agent
    /// session works. A store's directory name cannot be read back into
    /// its project.
    pub fn project(&self) -> Option<PathBuf> {
        let text = std::fs::read_to_string(self.dir.join(PROJECT_FILE)).ok()?;
        let root = PathBuf::from(text.trim());
        root.is_absolute().then_some(root)
    }

    /// Writes down that the store is of the project at `root`.
    pub fn remember_project(&self, root: &Path) -> Result<()> {
        if self.project().as_deref() == Some(root) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        crate::page::write_atomically(&self.dir.join(PROJECT_FILE), &root.to_string_lossy())
    }

    /// The file of page `name` (a slug: lowercase letters, digits, hyphens).
    pub fn page_path(&self, name: &str) -> Result<PathBuf> {
        validate_page_name(name)?;
        Ok(self.dir.join(format!("{name}.md")))
    }

    pub fn concepts_path(&self) -> PathBuf {
        self.dir.join(CONCEPTS_FILE)
    }
}

/// The names of the files in `dir`, in no particular order; a directory
/// that does not exist has none.
pub(crate) fn file_names(dir: &Path) -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    entries
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// A page name is a slug, and `concepts` is the concept file's.
pub fn validate_page_name(name: &str) -> Result<()> {
    let slug = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-');
    if !slug {
        return Err(WikiError::InvalidName(format!(
            "`{name}`: a page name uses lowercase letters, digits and hyphens"
        )));
    }
    if name == "concepts" {
        return Err(WikiError::InvalidName(
            "`concepts` is the concept file, not a page".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pages_file_is_under_the_store() {
        let store = Store::at("/data/wiki/x");
        assert_eq!(
            store.page_path("sandbox").unwrap(),
            PathBuf::from("/data/wiki/x/sandbox.md")
        );
        assert_eq!(
            store.concepts_path(),
            PathBuf::from("/data/wiki/x/concepts.md")
        );
    }

    #[test]
    fn page_names_are_slugs_and_concepts_is_reserved() {
        for good in ["index", "agent-tools", "a1"] {
            assert!(validate_page_name(good).is_ok(), "{good}");
        }
        for bad in ["", "../x", "Index", "a b", "-x", "x.md", "concepts"] {
            assert!(validate_page_name(bad).is_err(), "{bad}");
        }
    }
}
