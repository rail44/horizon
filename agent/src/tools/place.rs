//! Where a session's tools work: its workspace root, the trees and hosts
//! its project is granted, the sandbox runtime and the session's own
//! temporary directory, and the version of each file the session has read.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use horizon_sandbox::runtime::SandboxRuntime;

use super::web::Search;
use crate::prompting::Prompting;

/// What the configuration grants a project's sessions
/// (`[[grants.project]]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Grants {
    /// Trees a session may read without asking and its sandbox may write.
    pub(crate) trees: Vec<PathBuf>,
    /// Hosts its sandbox reaches.
    pub(crate) domains: Vec<String>,
}

/// What every session's place is made from: the configured grants, the
/// sandbox runtime, and where the sessions' temporary directories go.
#[derive(Clone)]
pub struct Places {
    grants: Vec<horizon_config::ProjectGrant>,
    sandbox: Arc<dyn SandboxRuntime>,
    temp_root: PathBuf,
    /// The search service `web_search` asks, when there is one.
    search: Option<Arc<dyn Search>>,
    prompting: Arc<Prompting>,
}

impl Places {
    pub fn new(
        grants: Vec<horizon_config::ProjectGrant>,
        sandbox: Arc<dyn SandboxRuntime>,
        temp_root: PathBuf,
    ) -> Self {
        Self {
            grants,
            sandbox,
            temp_root,
            search: None,
            prompting: Arc::default(),
        }
    }

    /// The places, with where their sessions' prompts read files from.
    pub fn with_prompting(mut self, prompting: Prompting) -> Self {
        self.prompting = Arc::new(prompting);
        self
    }

    /// The places, with `search` for `web_search`.
    pub(crate) fn searching(mut self, search: Option<Arc<dyn Search>>) -> Self {
        self.search = search;
        self
    }

    /// Session `id`'s place, working in `root`; its grants are those of
    /// `project`, the directory the session was started in.
    pub(crate) fn place(&self, id: &str, root: &Path, project: &Path) -> Place {
        let project = (project.canonicalize()).unwrap_or_else(|_| project.to_path_buf());
        let grants = Grants {
            trees: horizon_config::grants::trees_for_project(&self.grants, &project),
            domains: horizon_config::grants::domains_for_project(&self.grants, &project),
        };
        let mut place = Place::new(root, grants, self.sandbox.clone(), self.temp_root.join(id));
        place.search = self.search.clone();
        place.prompting = self.prompting.clone();
        place
    }
}

pub(crate) struct Place {
    root: PathBuf,
    grants: Grants,
    sandbox: Arc<dyn SandboxRuntime>,
    temp_dir: PathBuf,
    /// The modification time of each file as the session last read or wrote
    /// it.
    read: Mutex<HashMap<PathBuf, SystemTime>>,
    /// The files a tool read, wrote or edited since they were last taken.
    reached: Mutex<Vec<PathBuf>>,
    /// Whether `root` is in a repository's primary checkout.
    primary: bool,
    /// Whether the session writes nowhere (an `explore` task).
    writes_nowhere: bool,
    /// Whether the session is in the read-only mode, as its turn started.
    read_only: AtomicBool,
    /// The hosts a person let the session reach, beyond its grants: shared
    /// by every place of one session.
    hosts: Arc<Mutex<BTreeSet<String>>>,
    /// The session's background jobs: shared by every place of one session.
    jobs: Arc<super::jobs::Jobs>,
    search: Option<Arc<dyn Search>>,
    prompting: Arc<Prompting>,
    /// Whether a person let the session write its primary checkout.
    primary_allowed: AtomicBool,
}

impl Place {
    /// `root`, as the file system resolves it, with what else is given.
    pub(crate) fn new(
        root: &Path,
        grants: Grants,
        sandbox: Arc<dyn SandboxRuntime>,
        temp_dir: PathBuf,
    ) -> Self {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        Self {
            primary: super::worktree::checkout(&root) == super::worktree::Checkout::Primary,
            primary_allowed: AtomicBool::new(false),
            writes_nowhere: false,
            read_only: AtomicBool::new(false),
            hosts: Arc::default(),
            jobs: Arc::default(),
            search: None,
            prompting: Arc::default(),
            root,
            grants: Grants {
                trees: (grants.trees.into_iter())
                    .map(|tree| tree.canonicalize().unwrap_or(tree))
                    .collect(),
                domains: grants.domains,
            },
            sandbox,
            temp_dir,
            read: Mutex::default(),
            reached: Mutex::default(),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn grants(&self) -> &Grants {
        &self.grants
    }

    /// Whether the session works in a repository's primary checkout that
    /// no person has let it write yet: its sandbox does not write the
    /// checkout, and its file tools ask before they do.
    /// The place, writing nowhere: its file-writing tools are not offered
    /// and its sandbox writes only its temporary directory.
    pub(crate) fn writing_nowhere(mut self) -> Self {
        self.writes_nowhere = true;
        self
    }

    pub(crate) fn writes_nowhere(&self) -> bool {
        self.writes_nowhere
    }

    /// Puts the session in the read-only mode, or takes it out.
    pub(crate) fn set_read_only(&self, read_only: bool) {
        self.read_only.store(read_only, Ordering::SeqCst);
    }

    /// Whether the session is in the read-only mode: its calls that change
    /// files or run outside the sandbox are refused.
    pub(crate) fn read_only(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }

    /// Whether its sandbox writes only its temporary directory: it writes
    /// nowhere, or is in the read-only mode.
    pub(crate) fn writes_only_temp(&self) -> bool {
        self.writes_nowhere || self.read_only()
    }

    /// The place, sharing `hosts` with the session's other places.
    pub(crate) fn sharing_hosts(mut self, hosts: Arc<Mutex<BTreeSet<String>>>) -> Self {
        self.hosts = hosts;
        self
    }

    /// The place, sharing `jobs` with the session's other places.
    pub(crate) fn sharing_jobs(mut self, jobs: Arc<super::jobs::Jobs>) -> Self {
        self.jobs = jobs;
        self
    }

    /// The session's background jobs.
    pub(crate) fn jobs(&self) -> &Arc<super::jobs::Jobs> {
        &self.jobs
    }

    /// Whether the session may reach `host`: its project grants it (by
    /// name, or `*.` and a domain above it), or a person let it.
    pub(crate) fn reaches(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        let granted = (self.grants.domains.iter()).any(|domain| {
            let domain = domain.to_ascii_lowercase();
            match domain.strip_prefix("*.") {
                Some(above) => host.ends_with(&format!(".{above}")),
                None => domain == host,
            }
        });
        granted || (self.hosts.lock().unwrap_or_else(PoisonError::into_inner)).contains(&host)
    }

    /// A person let the session reach `host` from now on.
    pub(crate) fn allow_host(&self, host: &str) {
        (self.hosts.lock().unwrap_or_else(PoisonError::into_inner))
            .insert(host.to_ascii_lowercase());
    }

    /// The hosts a person let the session reach.
    pub(crate) fn allowed_hosts(&self) -> Vec<String> {
        (self.hosts.lock().unwrap_or_else(PoisonError::into_inner))
            .iter()
            .cloned()
            .collect()
    }

    /// The search service `web_search` asks, when there is one.
    pub(crate) fn search(&self) -> Option<&Arc<dyn Search>> {
        self.search.as_ref()
    }

    /// Where the session's prompt reads files from.
    pub(crate) fn prompting(&self) -> &Prompting {
        &self.prompting
    }

    pub(crate) fn primary_read_only(&self) -> bool {
        self.primary && !self.primary_allowed.load(Ordering::SeqCst)
    }

    /// A person let the session write its primary checkout, for as long as
    /// the session is held here.
    pub(crate) fn allow_primary(&self) {
        self.primary_allowed.store(true, Ordering::SeqCst);
    }

    pub(crate) fn sandbox(&self) -> &Arc<dyn SandboxRuntime> {
        &self.sandbox
    }

    /// The session's temporary directory, made private on first use.
    pub(crate) fn temp_dir(&self) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.temp_dir).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = std::fs::Permissions::from_mode(0o700);
            let _ = std::fs::set_permissions(&self.temp_dir, private);
        }
        Some(self.temp_dir.clone())
    }

    pub(crate) fn record_mtime(&self, path: PathBuf, mtime: SystemTime) {
        (self.read.lock().unwrap_or_else(PoisonError::into_inner)).insert(path, mtime);
    }

    /// Notes that a tool read, wrote or edited `path`.
    pub(crate) fn reached(&self, path: &Path) {
        (self.reached.lock().unwrap_or_else(PoisonError::into_inner)).push(path.to_path_buf());
    }

    /// The files a tool reached since this was last asked.
    pub(crate) fn take_reached(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.reached.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn recorded_mtime(&self, path: &Path) -> Option<SystemTime> {
        (self.read.lock().unwrap_or_else(PoisonError::into_inner))
            .get(path)
            .copied()
    }
}

/// A runtime that can contain nothing: every `bash` call runs on the host,
/// asked for.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct NoSandbox;

#[cfg(test)]
impl SandboxRuntime for NoSandbox {
    fn name(&self) -> &'static str {
        "none"
    }

    fn probe(&self) -> Result<(), horizon_sandbox::runtime::Unavailable> {
        Err(horizon_sandbox::runtime::Unavailable(
            "no sandbox in tests".into(),
        ))
    }

    fn contain(
        &self,
        _script: &str,
        _containment: &horizon_sandbox::runtime::Containment,
        _scratch: &Path,
    ) -> Result<horizon_sandbox::runtime::Contained, horizon_sandbox::runtime::RuntimeError> {
        unreachable!("nothing is contained without a sandbox")
    }

    fn refused_hosts(&self, _stderr: &str) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
impl Places {
    /// Places with no grants and no sandbox, their temporary directories
    /// under `temp_root`.
    pub(crate) fn for_test(temp_root: &Path) -> Self {
        Self::new(Vec::new(), Arc::new(NoSandbox), temp_root.join(".tmp"))
    }
}

#[cfg(test)]
impl Place {
    /// A place in `root` with no grants and no sandbox, its temporary
    /// directory under `root`.
    pub(crate) fn for_test(root: &Path) -> Self {
        Self::new(
            root,
            Grants::default(),
            Arc::new(NoSandbox),
            root.join(".tmp"),
        )
    }
}

/// A file's version as the file tools report it (`content_version`): its
/// modification time and size.
pub(crate) fn content_version(metadata: &std::fs::Metadata) -> Option<String> {
    let modified = metadata.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!(
        "{}.{:09}:{}",
        since.as_secs(),
        since.subsec_nanos(),
        metadata.len()
    ))
}

/// The modification time a [`content_version`] carries.
pub(crate) fn version_mtime(version: &str) -> Option<SystemTime> {
    let (time, _size) = version.split_once(':')?;
    let (secs, nanos) = time.split_once('.')?;
    Some(std::time::UNIX_EPOCH + std::time::Duration::new(secs.parse().ok()?, nanos.parse().ok()?))
}
