//! The workspace's sessions as plugins are given them (`horizon:ui`'s
//! `sessions` and `session-control`): what the model says of each, said
//! again whenever the model changes, and what a plugin asks done to one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use horizon_project::project_root_from_files;
use horizon_workspace::lineage::abbreviate_directory;
use horizon_workspace::types::{Attention, Doing, SessionActivity, SessionSummary};
use horizon_workspace::{SessionId, SessionKind, Workspace, parse_session_id};

use super::Shell;
use crate::plugin_host::{
    Session, SessionActivity as Told, SessionAsk, SessionAsks, SessionAttention, SessionProject,
};

/// The project a session that works in `directory` is in: the repository
/// by the name of its directory, or else the directory by its path.
fn project(directory: &Path) -> SessionProject {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match project_root_from_files(directory) {
        Some(root) => SessionProject {
            name: (root.file_name()).map_or_else(
                || root.display().to_string(),
                |name| name.to_string_lossy().into(),
            ),
            root: root.to_string_lossy().into_owned(),
        },
        None => SessionProject {
            name: abbreviate_directory(directory, home.as_deref()),
            root: directory.to_string_lossy().into_owned(),
        },
    }
}

fn told(activity: SessionActivity) -> Told {
    Told {
        state: activity.state().to_string(),
        attention: activity.attention().map(|attention| match attention {
            Attention::Approval => SessionAttention::Approval,
            Attention::Input => SessionAttention::Input,
            Attention::Login => SessionAttention::Login,
            Attention::Blocked => SessionAttention::Blocked,
            Attention::Failed => SessionAttention::Failed,
            Attention::Unseen => SessionAttention::Unseen,
        }),
        working: activity.working(),
        app: match &activity.doing {
            Doing::Program(program) => program.app.clone(),
            Doing::Hosted(hosted) => hosted.app.clone(),
        },
        icon: match &activity.doing {
            Doing::Program(_) => None,
            Doing::Hosted(hosted) => hosted.icon.clone(),
        },
        since_ms: activity.since_ms,
        seen: activity.seen,
        detail: activity.detail,
    }
}

/// A session as a plugin is told of it. A directory's project is found
/// once: finding it reads the directory's ancestors.
fn session(summary: SessionSummary, projects: &mut HashMap<PathBuf, SessionProject>) -> Session {
    let project = summary.directory.as_ref().map(|directory| {
        (projects.entry(directory.clone()))
            .or_insert_with(|| project(directory))
            .clone()
    });
    Session {
        id: summary.id.as_uuid().to_string(),
        kind: summary.kind.label().to_string(),
        title: summary.title,
        attached: summary.attached,
        directory: (summary.directory).map(|directory| directory.to_string_lossy().into_owned()),
        project,
        activity: summary.activity.map(told),
    }
}

/// The sessions `model` has, as plugins are told of them; the projects
/// their directories are in found once, in `projects`.
pub(super) fn sessions_told(
    model: &Workspace,
    projects: &mut HashMap<PathBuf, SessionProject>,
) -> Vec<Session> {
    // (One its host has not started is its pane and no more: not listed.)
    (model.session_summaries().into_iter())
        .filter(|summary| !model.session_is_unstarted(summary.id))
        .map(|summary| session(summary, projects))
        .collect()
}

impl Shell {
    /// What this shell does with its sessions for `extension`: any of
    /// them where its manifest says so (`governs_all`), else those it
    /// hosts. Any is shown.
    pub(super) fn session_asks(&self, extension: &'static str, governs_all: bool) -> SessionAsks {
        let shell = *self;
        SessionAsks {
            act: Rc::new(
                move |ask| match shell.refused(extension, governs_all, &ask) {
                    Some(why) => eprintln!("horizon: {extension}: {why}"),
                    None => shell.asked_of_session(ask),
                },
            ),
        }
    }

    /// Why `extension` may not do `ask`, where it may not: it acts on a
    /// session it does not host, and its manifest does not say it acts on
    /// any.
    fn refused(&self, extension: &str, governs_all: bool, ask: &SessionAsk) -> Option<String> {
        let id = match ask {
            SessionAsk::Show(_) | SessionAsk::Open { .. } => return None,
            _ if governs_all => return None,
            SessionAsk::Terminate(id) | SessionAsk::OpenTerminal(id) => id,
            SessionAsk::Begin { was, .. } => was,
        };
        let hosted = parse_session_id(id)
            .is_some_and(|session| self.host_keeping(session) == Some(extension));
        (!hosted).then(|| {
            format!(
                "the session {id} is not one it hosts, and its access does not say it acts \
                 on the workspace's sessions"
            )
        })
    }

    /// Does to a session what a plugin asked. A session the workspace
    /// does not have is left alone.
    fn asked_of_session(&self, ask: SessionAsk) {
        match ask {
            SessionAsk::Show(id) => {
                if let Some(session) = parse_session_id(&id) {
                    self.show_session(session);
                }
            }
            SessionAsk::Terminate(id) => {
                if let Some(session) = parse_session_id(&id) {
                    self.terminate_session(session);
                }
            }
            SessionAsk::OpenTerminal(id) => {
                let directory = parse_session_id(&id).and_then(|session| {
                    (self.model).with_untracked(|model| {
                        model.session_directory(session).map(Path::to_path_buf)
                    })
                });
                if let Some(directory) = directory {
                    self.open_terminal_in(directory);
                }
            }
            SessionAsk::Begin { was, is } => {
                if let (Some(was), Some(is)) = (parse_session_id(&was), parse_session_id(&is)) {
                    self.begin_session(was, is);
                }
            }
            SessionAsk::Open {
                extension,
                id,
                beside,
            } => {
                if let (Some(session), Some(beside)) =
                    (parse_session_id(&id), parse_session_id(&beside))
                {
                    self.open_hosted(&extension, session, beside);
                }
            }
        }
    }

    /// Shows the session `session` that `extension` hosts, which the
    /// workspace keeps from here where it did not: as one that works where
    /// `beside` was started.
    fn open_hosted(&self, extension: &str, session: SessionId, beside: SessionId) {
        let kind = SessionKind::hosted(extension);
        if self.host_of(kind).is_none() {
            return;
        }
        self.change(|model| {
            let Some(directory) = model.session_start_directory(beside).map(PathBuf::from) else {
                return;
            };
            if model.session_kind(session).is_none() {
                model.register_detached_session(kind, session);
                model.set_session_directory(session, directory.clone());
                model.set_session_start_directory(session, directory);
            }
            model.show_session(session);
        });
    }
}

impl Shell {
    /// A new terminal tab whose shell starts in `directory`.
    pub(super) fn open_terminal_in(&self, directory: PathBuf) {
        let kept = self.kept();
        self.change(|model| {
            model.exit_workspace_mode();
            let session = model.open_tab_with_new_session_activated(
                horizon_workspace::SessionKind::Terminal,
                true,
            );
            (kept.starting.borrow_mut()).insert(session, super::Start::within(directory));
        });
    }
}
