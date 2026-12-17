//! Where a session's tools work: its workspace root, the trees and hosts
//! its project is granted, the sandbox runtime and the session's own
//! temporary directory, and the version of each file the session has read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use horizon_sandbox::runtime::SandboxRuntime;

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
    grants: Vec<crate::config::ProjectGrant>,
    sandbox: Arc<dyn SandboxRuntime>,
    temp_root: PathBuf,
}

impl Places {
    pub fn new(
        grants: Vec<crate::config::ProjectGrant>,
        sandbox: Arc<dyn SandboxRuntime>,
        temp_root: PathBuf,
    ) -> Self {
        Self {
            grants,
            sandbox,
            temp_root,
        }
    }

    /// Session `id`'s place, working in `root`; its grants are those of the
    /// repository `project` is in, looked up by its main checkout's top
    /// level (or `project` itself outside a repository).
    pub(crate) fn place(&self, id: &str, root: &Path, project: &Path) -> Place {
        Place::new(
            root,
            self.grants_for(project),
            self.sandbox(),
            self.temp_root.join(id),
        )
    }

    /// The grants of the repository `project` is in, looked up by its main
    /// checkout's top level (or `project` itself outside a repository).
    pub(crate) fn grants_for(&self, project: &Path) -> Grants {
        let project = super::worktree::project_root(project).unwrap_or_else(|| {
            project
                .canonicalize()
                .unwrap_or_else(|_| project.to_path_buf())
        });
        Grants {
            trees: crate::config::grants::trees_for_project(&self.grants, &project),
            domains: crate::config::grants::domains_for_project(&self.grants, &project),
        }
    }

    /// The sandbox runtime.
    pub(crate) fn sandbox(&self) -> Arc<dyn SandboxRuntime> {
        self.sandbox.clone()
    }
}

pub(crate) struct Place {
    root: PathBuf,
    grants: Grants,
    sandbox: Arc<dyn SandboxRuntime>,
    temp_dir: PathBuf,
    /// The modification time of each file as the session last read or wrote
    /// it.
    read: Arc<Mutex<HashMap<PathBuf, SystemTime>>>,
    /// Whether `root` is in a repository's primary checkout.
    primary: bool,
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
            root,
            grants: Grants {
                trees: (grants.trees.into_iter())
                    .map(|tree| tree.canonicalize().unwrap_or(tree))
                    .collect(),
                domains: grants.domains,
            },
            sandbox,
            temp_dir,
            read: Arc::new(Mutex::default()),
        }
    }

    /// The same place with `grants` and `sandbox` instead, keeping where it
    /// works, its temporary directory and the versions of the files it
    /// read.
    pub(crate) fn renewed(&self, grants: Grants, sandbox: Arc<dyn SandboxRuntime>) -> Self {
        Self {
            primary: self.primary,
            root: self.root.clone(),
            grants: Grants {
                trees: (grants.trees.into_iter())
                    .map(|tree| tree.canonicalize().unwrap_or(tree))
                    .collect(),
                domains: grants.domains,
            },
            sandbox,
            temp_dir: self.temp_dir.clone(),
            read: self.read.clone(),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn grants(&self) -> &Grants {
        &self.grants
    }

    /// Whether its project grants the session `host`: by name, or `*.` and
    /// a domain above it.
    pub(crate) fn grants_host(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        (self.grants.domains.iter()).any(|domain| {
            let domain = domain.to_ascii_lowercase();
            match domain.strip_prefix("*.") {
                Some(above) => host.ends_with(&format!(".{above}")),
                None => domain == host,
            }
        })
    }

    /// Whether the session works in a repository's primary checkout.
    pub(crate) fn primary(&self) -> bool {
        self.primary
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
