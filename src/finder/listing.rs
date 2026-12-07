//! The files under a directory, as a finder lists them.
//!
//! What `.gitignore`, `.ignore` and git's own excludes leave out is left
//! out, and so is `.git` itself; files whose names start with a dot are
//! listed. The shell's picker follows links wherever they lead; a listing
//! an extension is given (`horizon:ui/finder`) follows them only into the
//! directory listed.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::WalkBuilder;

/// How many files the picker is handed at a time.
const BATCH: usize = 512;

/// Whether `path` is one of the files wanted: any file when `types` is
/// empty, else one of one of them (`crate::media_type`).
fn wanted(path: &Path, types: &[String]) -> bool {
    types.is_empty() || crate::media_type::is_of(path, types)
}

/// The name `path` is handed over as, by `names`: a part that is not
/// UTF-8 has its characters replaced, or leaves the path unnamed.
fn named(path: &Path, names: Names) -> Option<String> {
    match names {
        Names::Lossy => Some(
            (path.components())
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
        ),
        Names::Utf8Only => (path.components())
            .map(|part| part.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()
            .map(|parts| parts.join("/")),
    }
}

/// How a walk of a directory goes.
pub(crate) struct Rules<'a> {
    /// The types of the files wanted: any file when empty.
    pub types: &'a [String],
    /// Whether a link is followed wherever it leads, or only into the
    /// directory walked.
    pub links: Links,
    /// What is done with a name that is not UTF-8.
    pub names: Names,
    /// What the walk may spend, if it is bounded.
    pub budget: Option<Budget>,
    /// How many paths are handed over at a time, and how many bytes of
    /// them.
    pub batch: Batch,
}

/// Whether a link is followed wherever it leads, or only into the
/// directory walked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Links {
    Everywhere,
    InsideRoot,
}

/// What is done with an entry whose name is not UTF-8: shown with the
/// characters replaced, or left out and the walk marked incomplete.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Names {
    Lossy,
    Utf8Only,
}

/// What a walk may spend before it stops.
#[derive(Clone, Copy)]
pub(crate) struct Budget {
    /// How many entries may be looked at.
    pub entries: usize,
    /// How many bytes of paths may be handed over.
    pub bytes: usize,
}

/// How many paths a walk hands over at a time.
#[derive(Clone, Copy)]
pub(crate) struct Batch {
    pub paths: usize,
    pub bytes: usize,
}

/// The paths a walk has not handed over yet, and how many bytes of them.
struct Pending {
    /// How many paths one batch holds, and how many bytes.
    batch: Batch,
    paths: Vec<String>,
    bytes: usize,
}

impl Pending {
    fn new(batch: Batch) -> Self {
        Self {
            batch,
            paths: Vec::new(),
            bytes: 0,
        }
    }

    /// Takes `name` in, and the batch it filled, if it filled one.
    fn push(&mut self, name: String) -> Option<Vec<String>> {
        let full = !self.paths.is_empty()
            && (self.paths.len() >= self.batch.paths || self.bytes + name.len() > self.batch.bytes);
        let filled = if full {
            self.bytes = 0;
            Some(std::mem::take(&mut self.paths))
        } else {
            None
        };
        self.bytes += name.len();
        self.paths.push(name);
        filled
    }

    /// The paths left to hand over, if any.
    fn take(&mut self) -> Option<Vec<String>> {
        (!self.paths.is_empty()).then(|| std::mem::take(&mut self.paths))
    }
}

/// How a walk ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// Every entry was looked at.
    Complete,
    /// A budget stopped the walk.
    Limited,
    /// An entry could not be read, or its name not represented.
    Incomplete,
}

/// The files under `root` of one of `types`, as paths from `root` with `/`
/// between their parts, handed to `found` in batches until `stopped` says
/// to stop: the shell's picker's walk, which follows links wherever they
/// lead and names every file.
pub(super) fn walk(
    root: &Path,
    types: &[String],
    stopped: &AtomicBool,
    found: impl FnMut(Vec<String>),
) {
    let rules = Rules {
        types,
        links: Links::Everywhere,
        names: Names::Lossy,
        budget: None,
        batch: Batch {
            paths: BATCH,
            bytes: usize::MAX,
        },
    };
    let _ = walk_with(root, &rules, stopped, found);
}

/// The files under `root`, by `rules`, handed to `found` in batches, each
/// of at most its paths and bytes, until the walk is over or `stopped`
/// says to stop. How it ended; `None` when it was stopped.
///
/// A walk confined to `root` reads the links it meets, and leaves out the
/// ones whose targets are outside it -- resolved, not compared as paths.
pub(crate) fn walk_with(
    root: &Path,
    rules: &Rules<'_>,
    stopped: &AtomicBool,
    mut found: impl FnMut(Vec<String>),
) -> Option<End> {
    let confined = (rules.links == Links::InsideRoot).then(|| root.to_path_buf());
    let filtering = confined.clone();
    let mut walk = WalkBuilder::new(root);
    walk.hidden(false)
        .follow_links(true)
        .filter_entry(move |entry| {
            if entry.file_name() == ".git" {
                return false;
            }
            let Some(root) = &filtering else {
                return true;
            };
            // (A link whose target is not inside the directory is left
            // out, and so is what it leads to.)
            if !entry.path_is_symlink() {
                return true;
            }
            (entry.path().canonicalize()).is_ok_and(|target| target.starts_with(root.as_path()))
        })
        .sort_by_file_name(Ord::cmp);
    let mut pending = Pending::new(rules.batch);
    let mut visited = 0usize;
    let mut emitted = 0usize;
    let mut incomplete = false;
    let mut limited = false;
    for entry in walk.build() {
        if stopped.load(Ordering::Relaxed) {
            return None;
        }
        let entry = match entry {
            Ok(entry) => entry,
            // (An entry that cannot be read: the picker goes on without
            // it, and a listing says it may be incomplete.)
            Err(_) => {
                incomplete |= rules.names == Names::Utf8Only;
                continue;
            }
        };
        if let Some(budget) = rules.budget {
            if visited >= budget.entries {
                limited = true;
                break;
            }
            visited += 1;
        }
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(path) = entry.path().strip_prefix(root) else {
            continue;
        };
        if !wanted(path, rules.types) {
            continue;
        }
        // (A name that is not UTF-8 is no path to hand on.)
        let Some(name) = named(path, rules.names) else {
            incomplete = true;
            continue;
        };
        if name.len() > rules.batch.bytes {
            // (A name that cannot fit in a batch is left out.)
            incomplete = true;
            continue;
        }
        if let Some(budget) = rules.budget
            && emitted + name.len() > budget.bytes
        {
            limited = true;
            break;
        }
        emitted += name.len();
        if let Some(paths) = pending.push(name) {
            found(paths);
        }
    }
    if stopped.load(Ordering::Relaxed) {
        return None;
    }
    if let Some(paths) = pending.take() {
        found(paths);
    }
    Some(match (incomplete, limited) {
        (true, _) => End::Incomplete,
        (false, true) => End::Limited,
        (false, false) => End::Complete,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    use super::{Batch, Budget, End, Links, Names, Rules, walk, walk_with};

    fn listed(root: &Path, types: &[&str]) -> Vec<String> {
        let types: Vec<String> = types.iter().map(|text| text.to_string()).collect();
        let found = Mutex::new(Vec::new());
        walk(root, &types, &AtomicBool::new(false), |batch| {
            found.lock().unwrap().extend(batch)
        });
        found.into_inner().unwrap()
    }

    /// A directory of the test's own, `name` in it, there and empty.
    fn directory(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("hzb-listing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// The walk `rules` describes, as the batches it hands over, and how
    /// it ended.
    fn walked(
        root: &Path,
        rules: &Rules<'_>,
        stopped: &AtomicBool,
    ) -> (Vec<Vec<String>>, Option<End>) {
        let batches = Mutex::new(Vec::new());
        let end = walk_with(root, rules, stopped, |batch| {
            batches.lock().unwrap().push(batch)
        });
        (batches.into_inner().unwrap(), end)
    }

    fn all(batches: &[Vec<String>]) -> Vec<String> {
        (batches.iter().flatten()).cloned().collect()
    }

    #[test]
    fn ignored_files_and_git_s_own_are_left_out_and_dot_files_are_listed() {
        let root = directory("ignored");
        for directory in [".git", ".notes", "docs", "target"] {
            std::fs::create_dir_all(root.join(directory)).unwrap();
        }
        for (file, text) in [
            (".gitignore", "target/\n"),
            (".git/description.md", ""),
            (".notes/todo.md", ""),
            ("docs/a.MD", ""),
            ("docs/b.txt", ""),
            ("target/built.md", ""),
            ("README.md", ""),
        ] {
            std::fs::write(root.join(file), text).unwrap();
        }
        // (`.gitignore` is read where there is a repository.)
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(
            listed(&root, &["text/markdown"]),
            [".notes/todo.md", "README.md", "docs/a.MD"]
        );
        assert!(listed(&root, &[]).contains(&"docs/b.txt".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The rules a listing an extension is given has.
    fn listing() -> Rules<'static> {
        Rules {
            types: &[],
            links: Links::InsideRoot,
            names: Names::Utf8Only,
            budget: None,
            batch: Batch {
                paths: 128,
                bytes: 64 << 10,
            },
        }
    }

    #[test]
    fn a_listing_follows_the_links_inside_the_directory_and_leaves_the_ones_that_lead_out() {
        let outside = directory("outside");
        std::fs::write(outside.join("secret.txt"), "").unwrap();
        let root = directory("links");
        std::fs::write(root.join("real.txt"), "").unwrap();
        std::os::unix::fs::symlink(root.join("real.txt"), root.join("in.txt")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("out.txt")).unwrap();
        let (batches, end) = walked(&root, &listing(), &AtomicBool::new(false));
        assert_eq!(end, Some(End::Complete));
        assert_eq!(all(&batches), ["in.txt", "real.txt"]);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// (In the sandboxed profile: a walk that follows a directory link asks
    /// walkdir to open every directory above it, `/` among them, which the
    /// sandbox denies -- so this runs in the full gate only.)
    #[test]
    fn a_listing_does_not_descend_a_link_that_leads_out_of_the_directory() {
        let outside = directory("outside-dir");
        std::fs::write(outside.join("secret.txt"), "").unwrap();
        let root = directory("links-dir");
        std::fs::write(root.join("real.txt"), "").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
        let (batches, end) = walked(&root, &listing(), &AtomicBool::new(false));
        assert_eq!(end, Some(End::Complete));
        assert_eq!(all(&batches), ["real.txt"]);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_name_that_is_not_utf8_is_left_out_and_the_listing_says_it_is_incomplete() {
        let root = directory("not-utf8");
        std::fs::write(root.join("good.txt"), "").unwrap();
        let name = std::ffi::OsStr::from_bytes(b"bad-\xff.txt");
        std::fs::write(root.join(name), "").unwrap();
        let (batches, end) = walked(&root, &listing(), &AtomicBool::new(false));
        assert_eq!(all(&batches), ["good.txt"]);
        assert_eq!(end, Some(End::Incomplete));
        // (The picker names it with the characters replaced, as it did.)
        assert_eq!(listed(&root, &[]), ["bad-\u{fffd}.txt", "good.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_listing_hands_over_batches_in_order_and_ends_once() {
        let root = directory("batches");
        let names: Vec<String> = (0..10).map(|at| format!("file-{at}.txt")).collect();
        for name in &names {
            std::fs::write(root.join(name), "").unwrap();
        }
        let rules = Rules {
            types: &[],
            links: Links::InsideRoot,
            names: Names::Utf8Only,
            budget: None,
            batch: Batch {
                paths: 3,
                bytes: 64 << 10,
            },
        };
        let (batches, end) = walked(&root, &rules, &AtomicBool::new(false));
        assert_eq!(end, Some(End::Complete));
        assert_eq!(batches.len(), 4);
        assert!(batches.iter().all(|batch| batch.len() <= 3));
        assert_eq!(all(&batches), names);
        // (Bytes bound a batch as well as paths.)
        let rules = Rules {
            batch: Batch {
                paths: 128,
                bytes: 15,
            },
            ..rules
        };
        let (batches, end) = walked(&root, &rules, &AtomicBool::new(false));
        assert_eq!(end, Some(End::Complete));
        assert!(
            batches
                .iter()
                .all(|batch| (batch.iter()).map(String::len).sum::<usize>() <= 15)
        );
        assert_eq!(all(&batches), names);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_budget_stops_a_listing_and_says_it_is_limited() {
        let root = directory("budget");
        for at in 0..5 {
            std::fs::write(root.join(format!("file-{at}.txt")), "").unwrap();
        }
        let rules = Rules {
            types: &[],
            links: Links::InsideRoot,
            names: Names::Utf8Only,
            budget: Some(Budget {
                entries: 3,
                bytes: 16 << 20,
            }),
            batch: Batch {
                paths: 128,
                bytes: 64 << 10,
            },
        };
        let (batches, end) = walked(&root, &rules, &AtomicBool::new(false));
        assert_eq!(end, Some(End::Limited));
        assert_eq!(all(&batches), ["file-0.txt", "file-1.txt"]);
        // (A name that cannot fit in a batch is left out, and said.)
        let rules = Rules {
            budget: None,
            batch: Batch {
                paths: 128,
                bytes: 4,
            },
            ..rules
        };
        let (batches, end) = walked(&root, &rules, &AtomicBool::new(false));
        assert_eq!(end, Some(End::Incomplete));
        assert!(all(&batches).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_listing_that_is_stopped_ends_without_saying_how() {
        let root = directory("stopped");
        for at in 0..5 {
            std::fs::write(root.join(format!("file-{at}.txt")), "").unwrap();
        }
        let rules = Rules {
            types: &[],
            links: Links::InsideRoot,
            names: Names::Utf8Only,
            budget: None,
            batch: Batch {
                paths: 1,
                bytes: 64 << 10,
            },
        };
        let stopped = AtomicBool::new(false);
        let batches = Mutex::new(Vec::new());
        let end = walk_with(&root, &rules, &stopped, |batch| {
            batches.lock().unwrap().push(batch);
            stopped.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(end, None);
        assert_eq!(batches.into_inner().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
