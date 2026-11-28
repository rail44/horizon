//! Sessions an extension hosts, as the workspace keeps them
//! (`horizon:ui/hosted-sessions`, `docs/agent-as-extension-design.md`).
//! The workspace's sessions of a kind are hosted by the extension of that
//! name: it holds the extension's `session` for each it keeps, shown in a
//! pane or not, reads what the session list shows of it as that changes,
//! and lets go of it once the session is terminated. What it holds keeps
//! the extension's instance (`crate::provided`).
//!
//! The workspace calls the extension from the host, with no store of its
//! own: a call's answer is taken in once the page's effects run after it
//! has come.

use horizon_ui::reactive_graph::traits::{Update, WithUntracked};
use std::collections::HashSet;
use std::path::PathBuf;

use horizon_ui::El;
use horizon_ui::reactive_graph::signal::RwSignal;
use horizon_workspace::types::{AgentStatus, Doing};
use horizon_workspace::{PaneId, PluginPane, SessionId, SessionKind};

use super::{Shell, Start, plugins};
use crate::provided::{Carried, ProvidedCall};

/// The interface a hosting extension exports.
pub const HOSTED: &str = "horizon:ui/hosted-sessions";

/// The extension that hosts the workspace's agent sessions: the one of the
/// kind's name.
pub const AGENTS: &str = "agent";

/// What a call of a hosting extension gave.
type Answer = Result<Vec<Carried>, String>;

/// What is done with a call's answer.
type Then = Box<dyn FnOnce(Shell, Answer)>;

/// A call's answer, and what is done with it.
pub(super) struct Answering {
    answered: tokio::sync::oneshot::Receiver<Result<Vec<Carried>, String>>,
    then: Then,
}

/// A session the workspace keeps of an extension's.
pub(super) struct Hosted {
    extension: &'static str,
    /// The number the extension's `session` is held under.
    held: u32,
    /// The wait for its summary to change; dropped with this, which ends
    /// the wait.
    watching: Option<Answering>,
}

/// What the session list shows of a session, as its extension says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub title: Option<String>,
    pub directory: Option<String>,
    pub doing: String,
    pub detail: Option<String>,
}

impl Summary {
    fn of(carried: Option<Carried>) -> Option<Self> {
        let Some(Carried::Record(fields)) = carried else {
            return None;
        };
        let text = |carried: &Carried| match carried {
            Carried::String(text) => Some(text.clone()),
            _ => None,
        };
        let optional = |carried: &Carried| match carried {
            Carried::Option(Some(inner)) => text(inner),
            _ => None,
        };
        let mut summary = Self::default();
        for (name, value) in &fields {
            match name.as_str() {
                "title" => summary.title = optional(value),
                "directory" => summary.directory = optional(value),
                "doing" => summary.doing = text(value).unwrap_or_default(),
                "detail" => summary.detail = optional(value),
                _ => {}
            }
        }
        Some(summary)
    }
}

/// What a board row says of an agent session doing `status`.
fn board_activity(status: AgentStatus) -> crate::board::activity::BoardSessionActivity {
    use crate::board::activity::BoardSessionActivity as Told;
    match status {
        AgentStatus::Loading => Told::Loading,
        AgentStatus::Unavailable => Told::Unavailable,
        AgentStatus::Starting => Told::Starting,
        AgentStatus::Running => Told::Running,
        AgentStatus::ToolRunning => Told::ToolRunning,
        AgentStatus::WaitingForInput => Told::WaitingForInput,
        AgentStatus::WaitingForApproval => Told::WaitingForApproval,
        AgentStatus::Cancelled => Told::Cancelled,
        AgentStatus::Completed => Told::Completed,
        AgentStatus::Failed => Told::Failed,
        AgentStatus::Paused => Told::Paused,
        AgentStatus::Terminated => Told::Terminated,
    }
}

/// The session a `start` or a `resume` gave, by the number it is held
/// under.
fn held_of(answer: Answer) -> Result<u32, String> {
    match answer.as_deref() {
        Ok([Carried::Result(Ok(Some(held)))]) => match **held {
            Carried::Held { id, .. } => Ok(id),
            _ => Err("no session was given".to_string()),
        },
        Ok([Carried::Result(Err(Some(error)))]) => match &**error {
            Carried::String(error) => Err(error.clone()),
            other => Err(format!("{other:?}")),
        },
        Ok(_) => Err("no session was given".to_string()),
        Err(error) => Err(error.clone()),
    }
}

/// The extension's session held under `held`, lent to a call.
fn lent(held: u32) -> Carried {
    Carried::Held {
        id: held,
        resource: "session".to_string(),
        owned: false,
    }
}

impl Shell {
    /// Calls `function` of `extension`'s hosted sessions with `args`; `then`
    /// is given the answer once it has come.
    fn call_hosting(
        &self,
        extension: &str,
        function: &str,
        args: Vec<Carried>,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<Vec<Carried>, String>>, String> {
        let (running, serving) = self.provider_named(extension, HOSTED)?;
        let (answer, answered) = tokio::sync::oneshot::channel();
        running.queue(serving.call(ProvidedCall {
            interface: HOSTED.to_string(),
            function: function.to_string(),
            args,
            answer,
        }));
        Ok(answered)
    }

    fn after_hosting(
        &self,
        extension: &str,
        function: &str,
        args: Vec<Carried>,
        then: impl FnOnce(Shell, Result<Vec<Carried>, String>) + 'static,
    ) {
        match self.call_hosting(extension, function, args) {
            Ok(answered) => self.kept().hosting.borrow_mut().push(Answering {
                answered,
                then: Box::new(then),
            }),
            Err(error) => then(*self, Err(error)),
        }
    }

    /// Keeps `session`, which `extension` hosts: its extension's session is
    /// resumed, and what the session list shows of it followed. What did
    /// not come of it is said on stderr.
    pub fn keep_hosted(&self, extension: &'static str, session: SessionId) {
        let id = Carried::String(session.as_uuid().to_string());
        self.kept().resuming.borrow_mut().insert(session);
        self.after_hosting(extension, "resume", vec![id], move |shell, answer| {
            shell.kept().resuming.borrow_mut().remove(&session);
            let held = match held_of(answer) {
                Ok(held) => held,
                // Out of reach, as the session list says, until a pane of
                // it is made.
                Err(error) => {
                    eprintln!(
                        "horizon: the session {} of `{extension}`: {error}",
                        session.as_uuid()
                    );
                    shell.kept().unreachable.borrow_mut().insert(session);
                    let now_ms = (std::time::SystemTime::now())
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_millis() as u64);
                    let doing = Some(Doing::Agent(AgentStatus::Unavailable));
                    shell.model.update(|model| {
                        model.set_session_activity(session, doing, Some(error), now_ms);
                    });
                    return;
                }
            };
            let kept = shell.kept();
            let replaced = kept.hosted.borrow_mut().insert(
                session,
                Hosted {
                    extension,
                    held,
                    watching: None,
                },
            );
            if let Some(replaced) = replaced {
                shell.release_held(replaced.extension, replaced.held);
            }
            shell.read_summary(session);
        });
    }

    /// Starts a session `extension` hosts for the workspace's `was`, in
    /// `directory`; once it has its id the workspace keeps it under that
    /// (`Shell::rename_agent_session`), or hears it did not start.
    pub fn start_hosted(
        &self,
        extension: &'static str,
        was: SessionId,
        directory: String,
        instructions: Option<String>,
        prompt: Option<String>,
    ) {
        let text = |text: Option<String>| {
            Carried::Option(text.map(|text| Box::new(Carried::String(text))))
        };
        let start = Carried::Record(vec![
            ("directory".to_string(), Carried::String(directory)),
            ("instructions".to_string(), text(instructions)),
            ("prompt".to_string(), text(prompt)),
        ]);
        self.after_hosting(extension, "start", vec![start], move |shell, answer| {
            let held = match held_of(answer) {
                Ok(held) => held,
                Err(error) => return shell.agent_session_unnamed(was, &error),
            };
            shell.after_hosting(
                extension,
                "[method]session.id",
                vec![lent(held)],
                move |shell, answer| {
                    let named = match answer.as_deref() {
                        Ok([Carried::String(id)]) => (uuid::Uuid::parse_str(id).ok())
                            .map(SessionId::from_uuid)
                            .ok_or_else(|| format!("{id:?} is not a session id")),
                        Ok(_) => Err("the session gave no id".to_string()),
                        Err(error) => Err(error.clone()),
                    };
                    let is = match named {
                        Ok(is) => is,
                        Err(error) => {
                            shell.release_held(extension, held);
                            return shell.agent_session_unnamed(was, &error);
                        }
                    };
                    shell.kept().hosted.borrow_mut().insert(
                        is,
                        Hosted {
                            extension,
                            held,
                            watching: None,
                        },
                    );
                    shell.rename_agent_session(was, is);
                    shell.read_summary(is);
                    shell.remake_session_panes(is);
                },
            );
        });
    }

    /// Reads what the session list shows of `session`, and waits for it to
    /// change.
    fn read_summary(&self, session: SessionId) {
        let Some((extension, held)) = (self.kept().hosted.borrow().get(&session))
            .map(|hosted| (hosted.extension, hosted.held))
        else {
            return;
        };
        self.after_hosting(
            extension,
            "[method]session.summary",
            vec![lent(held)],
            move |shell, answer| {
                let summary = answer.ok().and_then(|mut given| Summary::of(given.pop()));
                if let Some(summary) = summary {
                    shell.take_in_summary(session, summary);
                }
                shell.watch_summary(session);
            },
        );
    }

    fn watch_summary(&self, session: SessionId) {
        let kept = self.kept();
        let mut hosted = kept.hosted.borrow_mut();
        let Some(hosted) = hosted.get_mut(&session) else {
            return;
        };
        let changed = vec![lent(hosted.held)];
        match self.call_hosting(hosted.extension, "[method]session.changed", changed) {
            Ok(answered) => {
                hosted.watching = Some(Answering {
                    answered,
                    then: Box::new(move |shell, _| shell.read_summary(session)),
                });
            }
            Err(error) => eprintln!("horizon: the session {}: {error}", session.as_uuid()),
        }
    }

    /// What the session list shows of `session`, into the model.
    fn take_in_summary(&self, session: SessionId, summary: Summary) {
        let now_ms = (std::time::SystemTime::now())
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let doing = AgentStatus::from_label(&summary.doing).map(Doing::Agent);
        // What a board row says of a session bound to its task.
        if let Some(Doing::Agent(status)) = &doing {
            let told = board_activity(*status);
            (self.kept().board_activity).update(|known| _ = known.insert(session, told));
        }
        self.model.update(|model| {
            let title = summary
                .title
                .as_deref()
                .and_then(horizon_workspace::title::derive_session_title);
            model.set_session_derived_title(session, title.as_deref());
            if let Some(directory) = &summary.directory {
                model.set_session_directory(session, directory.into());
            }
            if let Some(doing) = doing {
                model.set_session_activity(session, Some(doing), summary.detail.clone(), now_ms);
            }
        });
        horizon_ui::relayout();
    }

    /// Ends `session`, which an extension hosts, and lets go of it.
    pub fn terminate_hosted(&self, session: SessionId) {
        let Some(hosted) = self.kept().hosted.borrow_mut().remove(&session) else {
            return;
        };
        let (extension, held) = (hosted.extension, hosted.held);
        drop(hosted);
        self.after_hosting(
            extension,
            "[method]session.terminate",
            vec![lent(held)],
            move |shell, _| shell.release_held(extension, held),
        );
    }

    /// Lets go of `session`, which an extension hosts; the session goes on.
    pub fn let_go_of_hosted(&self, session: SessionId) {
        if let Some(hosted) = self.kept().hosted.borrow_mut().remove(&session) {
            self.release_held(hosted.extension, hosted.held);
        }
    }

    /// Whether the workspace keeps `session` of an extension's.
    pub fn keeps_hosted(&self, session: SessionId) -> bool {
        self.kept().hosted.borrow().contains_key(&session)
    }

    /// Takes in the answers that have come to calls of hosting
    /// extensions.
    pub(super) fn take_hosting_answers(&self) {
        let kept = self.kept();
        let mut came = Vec::new();
        kept.hosting
            .borrow_mut()
            .retain_mut(|answering| match answering.answered.try_recv() {
                Ok(answer) => {
                    came.push((answering.then_taken(), answer));
                    false
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => true,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    came.push((answering.then_taken(), Err("no answer came".to_string())));
                    false
                }
            });
        for hosted in kept.hosted.borrow_mut().values_mut() {
            let Some(watching) = &mut hosted.watching else {
                continue;
            };
            match watching.answered.try_recv() {
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
                answer => {
                    let answer = answer
                        .map_err(|_| "no answer came".to_string())
                        .and_then(|a| a);
                    let mut watching = hosted.watching.take().expect("watching");
                    came.push((watching.then_taken(), answer));
                }
            }
        }
        drop(kept);
        for (then, answer) in came {
            then(*self, answer);
        }
    }
}

impl Shell {
    /// The view of the agent session `session` in the pane `pane`: the
    /// hosting extension's pane of it. A session that `begins` is started
    /// first, and has no view until it has its id, when its panes are
    /// made again.
    pub(super) fn hosted_pane(
        &self,
        pane: PaneId,
        session: SessionId,
        begins: Option<Start>,
    ) -> Option<(El, plugins::Shown)> {
        let kept = self.kept();
        plugins::extension(AGENTS)?;
        kept.agent_program.as_ref()?;
        if let Some(start) = begins {
            // It works where the session it was made from is.
            let directory = start.directory.or_else(|| {
                let from = start.from?;
                (self.model)
                    .with_untracked(|model| model.session_directory(from).map(PathBuf::from))
            });
            let directory = (directory.or_else(|| std::env::current_dir().ok()))
                .unwrap_or_else(|| PathBuf::from("/"));
            kept.unnamed.borrow_mut().entry(session).or_default();
            self.model
                .update(|model| model.set_session_directory(session, directory.clone()));
            self.start_hosted(
                AGENTS,
                session,
                directory.to_string_lossy().into_owned(),
                start.instructions,
                start.prompt,
            );
            return None;
        }
        if kept.unnamed.borrow().contains_key(&session) {
            return None;
        }
        // (One out of reach is tried again: a pane of it was asked for.)
        kept.unreachable.borrow_mut().remove(&session);
        if !self.keeps_hosted(session) && !kept.resuming.borrow().contains(&session) {
            self.keep_hosted(AGENTS, session);
        }
        let shown = PluginPane {
            name: AGENTS.to_string(),
            title: String::new(),
            state: serde_json::Value::String(format!("{{session: \"{}\"}}", session.as_uuid())),
        };
        self.mount_plugin(pane, &shown, RwSignal::new(Vec::new()))
    }

    /// Keeps the workspace's agent sessions, and ends those it no longer
    /// has: one resumed that the agent has not is no session of the
    /// workspace's either.
    pub(super) fn keep_hosted_sessions(&self, sessions: &HashSet<SessionId>) {
        let kept = self.kept();
        let gone: Vec<SessionId> = (kept.hosted.borrow().keys())
            .filter(|session| !sessions.contains(session))
            .copied()
            .collect();
        for session in gone {
            self.terminate_hosted(session);
        }
        // (With no agent's program, there are no agent sessions to host.)
        if !self.extensions_read()
            || plugins::extension(AGENTS).is_none()
            || kept.agent_program.is_none()
        {
            return;
        }
        let agents: Vec<SessionId> = self.model.with_untracked(|model| {
            (model.session_summaries().into_iter())
                .filter(|summary| summary.kind == SessionKind::Agent)
                .map(|summary| summary.id)
                .collect()
        });
        for session in agents {
            let waiting = kept.unnamed.borrow().contains_key(&session)
                || kept.starting.borrow().contains_key(&session)
                || kept.resuming.borrow().contains(&session)
                || kept.unreachable.borrow().contains(&session);
            if !waiting && !self.keeps_hosted(session) {
                self.keep_hosted(AGENTS, session);
            }
        }
    }

    /// [`Shell::keep_hosted_sessions`] for the sessions the model has now.
    pub(super) fn keep_hosted_now(&self) {
        let sessions: HashSet<SessionId> = self.model.with_untracked(|model| {
            (model.session_summaries().iter())
                .map(|session| session.id)
                .collect()
        });
        self.keep_hosted_sessions(&sessions);
    }

    /// Makes the panes that show `session` again.
    fn remake_session_panes(&self, session: SessionId) {
        let kept = self.kept();
        let panes: Vec<PaneId> = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter(|pane| model.pane_session_id(*pane) == Some(session))
                .collect()
        });
        if panes.is_empty() {
            return;
        }
        for pane in panes {
            let view = kept.panes.borrow_mut().remove(&pane);
            if let Some(view) = view {
                view.owner.cleanup();
                view.element.remove();
            }
        }
        self.rearranged
            .update(|times| *times = times.wrapping_add(1));
    }
}

impl Answering {
    fn then_taken(&mut self) -> Then {
        std::mem::replace(&mut self.then, Box::new(|_, _| {}))
    }
}
