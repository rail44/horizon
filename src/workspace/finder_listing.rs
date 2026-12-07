//! The files an extension is given (`horizon:ui/finder`): the listing of
//! the directory the shell started a session it hosts in.
//!
//! The walk is the picker's (`crate::finder::listing`), but a link that
//! leads out of the directory is left out, and the host bounds what a
//! guest may spend: so many batches queued, so many listings at once, so
//! much looked at. The directory is the shell's own record of where it
//! started the session, never what the extension says it works in, and a
//! session the shell started before it kept that record is refused until
//! it is started again.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use horizon_workspace::{SessionId, parse_session_id};

use super::Shell;
use crate::finder::{Batch, Budget, End, Links, Names, Rules, walk_with};
use crate::plugin_host::{
    FileAnswer, FinderAsks, FinderEnd, FinderItem, FinderListing, FinderUnread,
};

/// The most paths one batch of a listing holds.
const PATHS: usize = 128;

/// The most bytes of paths one batch of a listing holds.
const BYTES: usize = 64 << 10;

/// The most batches a walk queues for a guest that reads slowly.
const QUEUED: usize = 2;

/// The most listings one extension instance may have under way.
const PER_INSTANCE: usize = 2;

/// The most listings the host may have under way.
const HOST_WIDE: usize = 8;

/// The most entries one walk looks at.
const ENTRIES: usize = 100_000;

/// The most bytes of paths one walk hands over.
const EMITTED: usize = 16 << 20;

/// The most bytes of a file an extension is handed.
const READ: u64 = 16 << 20;

/// What the file at `path` under `root` holds, where it is a file there
/// (a link that leads out of `root` is not) of `most` bytes at most.
fn read_under(root: &Path, path: &str, most: u64) -> Result<Vec<u8>, FinderUnread> {
    use std::io::Read;

    let refused = |why: String| FinderUnread::Refused(why);
    let said = |error: std::io::Error| refused(format!("{path}: {error}"));
    // (Resolved, not compared as written: `..` and links are followed
    // first.)
    let file = root.join(path).canonicalize().map_err(said)?;
    if !file.starts_with(root) {
        return Err(refused(format!(
            "{path} is not under the session's directory"
        )));
    }
    let size = std::fs::metadata(&file).map_err(said)?;
    if !size.is_file() {
        return Err(refused(format!("{path} is not a file")));
    }
    if size.len() > most {
        return Err(FinderUnread::TooLarge(size.len()));
    }
    // (It may have grown since: no more than the limit is read.)
    let mut bytes = Vec::with_capacity(size.len() as usize);
    let opened = std::fs::File::open(&file).map_err(said)?;
    (opened.take(most + 1).read_to_end(&mut bytes)).map_err(said)?;
    match bytes.len() as u64 > most {
        true => Err(FinderUnread::TooLarge(bytes.len() as u64)),
        false => Ok(bytes),
    }
}

/// A listing under way: counted for as long as it goes.
struct UnderWay {
    /// Those of the extension instance that asked.
    instance: Arc<AtomicUsize>,
    /// Those of the host's.
    host: Arc<AtomicUsize>,
}

impl UnderWay {
    /// Counts one more listing under way, of the instance's and the host's.
    fn begin(instance: Arc<AtomicUsize>, host: Arc<AtomicUsize>) -> Self {
        instance.fetch_add(1, Ordering::Relaxed);
        host.fetch_add(1, Ordering::Relaxed);
        Self { instance, host }
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.instance.fetch_sub(1, Ordering::Relaxed);
        self.host.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The session `session_id` names, or why `session_id` is no session id.
fn named_session(session_id: &str) -> Result<SessionId, String> {
    parse_session_id(session_id).ok_or_else(|| format!("{session_id:?} is not a session id"))
}

impl Shell {
    /// What this shell does with `extension`'s instance's
    /// `finder.list-files`.
    pub(super) fn finder_asks(&self, extension: &'static str) -> FinderAsks {
        let shell = *self;
        // (The instance's own count: the calls of one instance go on side
        // by side, and those of the next are its own.)
        let under_way = Arc::new(AtomicUsize::new(0));
        FinderAsks {
            list: Rc::new(move |session_id| {
                shell.begin_listing(extension, session_id, under_way.clone())
            }),
            read: Rc::new(move |session_id, path, most, answer| {
                shell.read_listed(extension, session_id, path, most, answer);
            }),
        }
    }

    /// Reads the file at `path` under the directory of `session_id`, which
    /// `extension` hosts, on a thread of its own, and answers with what it
    /// holds: no more than `most` bytes, nor than [`READ`].
    fn read_listed(
        &self,
        extension: &'static str,
        session_id: &str,
        path: &str,
        most: u64,
        answer: FileAnswer,
    ) {
        let root =
            named_session(session_id).and_then(|session| self.listing_root(extension, session));
        let root = match root {
            Ok(root) => root,
            Err(why) => {
                let _ = answer.send(Err(FinderUnread::Refused(why)));
                return;
            }
        };
        let path = path.to_string();
        std::thread::spawn(move || {
            let _ = answer.send(read_under(&root, &path, most.min(READ)));
        });
    }

    /// Begins the listing of `session_id`, which `extension` hosts, for
    /// its instance that has `under_way` listings under way: the walk goes
    /// on a thread of its own, and what it finds is read from the stream
    /// the call answers with.
    fn begin_listing(
        &self,
        extension: &'static str,
        session_id: &str,
        under_way: Arc<AtomicUsize>,
    ) -> Result<FinderListing, String> {
        let session = named_session(session_id)?;
        let root = self.listing_root(extension, session)?;
        let kept = self.kept();
        if under_way.load(Ordering::Relaxed) >= PER_INSTANCE {
            return Err(format!(
                "`{extension}` has {PER_INSTANCE} listings under way already"
            ));
        }
        if kept.finder_walks.load(Ordering::Relaxed) >= HOST_WIDE {
            return Err(format!(
                "the host has {HOST_WIDE} listings under way already"
            ));
        }
        let counting = UnderWay::begin(under_way, kept.finder_walks.clone());
        let stopped = Arc::new(AtomicBool::new(false));
        let (sender, items) = tokio::sync::mpsc::channel(QUEUED);
        let stop = stopped.clone();
        let walked = root.clone();
        std::thread::spawn(move || {
            let _counting = counting;
            let types: Vec<String> = Vec::new();
            let rules = Rules {
                types: &types,
                links: Links::InsideRoot,
                names: Names::Utf8Only,
                budget: Some(Budget {
                    entries: ENTRIES,
                    bytes: EMITTED,
                }),
                batch: Batch {
                    paths: PATHS,
                    bytes: BYTES,
                },
            };
            let end = walk_with(&walked, &rules, &stop, |paths| {
                // (A guest that has gone takes no more: the walk stops.)
                if sender.blocking_send(FinderItem::Paths(paths)).is_err() {
                    stop.store(true, Ordering::Relaxed);
                }
            });
            if let Some(end) = end {
                let _ = sender.blocking_send(FinderItem::Finished(match end {
                    End::Complete => FinderEnd::Complete,
                    End::Limited => FinderEnd::Limited,
                    End::Incomplete => FinderEnd::Incomplete,
                }));
            }
        });
        Ok(FinderListing {
            directory: root.to_string_lossy().into_owned(),
            items,
            stopped,
        })
    }

    /// Where `extension` may list the files of `session`: the directory the
    /// shell started it in, for a session it hosts. A session of another
    /// extension's, of the shell's, or one the shell kept no directory for,
    /// is no listing.
    fn listing_root(&self, extension: &str, session: SessionId) -> Result<PathBuf, String> {
        if self.host_keeping(session) != Some(extension) {
            return Err(format!(
                "the session {} is not one `{extension}` hosts",
                session.as_uuid()
            ));
        }
        let recorded = (self.model).with_untracked(|model| {
            model
                .session_start_directory(session)
                .map(Path::to_path_buf)
        });
        let recorded = recorded.ok_or_else(|| {
            format!(
                "the shell has no directory for the session {}: it did not start it",
                session.as_uuid()
            )
        })?;
        // (Read again: the directory may have gone, or be one no longer.)
        let root = (recorded.canonicalize())
            .map_err(|error| format!("the directory {}: {error}", recorded.display()))?;
        if !root.is_dir() {
            return Err(format!("{} is no directory", recorded.display()));
        }
        Ok(root)
    }
}
