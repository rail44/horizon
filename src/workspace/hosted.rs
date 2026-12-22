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

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use horizon_project::{project_root_from_files, worktree_repository};
use horizon_ui::El;
use horizon_workspace::types::{Attention, Doing, HostedActivity};
use horizon_workspace::{PaneId, PluginPane, SessionId, SessionKind, parse_session_id};

use super::{Shell, Start, plugins};
use crate::provided::{Carried, ProvidedCall};
use crate::wake::Wake;

/// What the host calls of a hosting extension itself, typed (`world
/// hosting`): what does not go through [`Carried`].
mod hosting {
    wasmtime::component::bindgen!({
        path: "crates/horizon-ui/wit",
        world: "hosting",
        exports: { default: async | store },
    });
}

use hosting::exports::horizon::ui::hosted_sessions as given;

/// The interface a hosting extension exports.
pub use crate::provided::HOSTED;

/// Whether `extension` hosts sessions: it exports [`HOSTED`].
pub(super) fn hosts(extension: &crate::extension::Extension) -> bool {
    extension.provides.contains_key(HOSTED)
}

/// What a call of a hosting extension gave.
type Answer = Result<Vec<Carried>, String>;

/// What is done with a call's answer.
type Then = Box<dyn FnOnce(Shell, Answer)>;

/// A call's answer, and what is done with it.
/// The sessions extensions host, as the workspace keeps them.
#[derive(Default)]
pub(super) struct Hosting {
    /// The sessions extensions host that the workspace keeps.
    hosted: RefCell<HashMap<SessionId, Hosted>>,
    /// The answers awaited from hosting extensions.
    answering: RefCell<Vec<Answering>>,
    /// The sessions extensions host that are being resumed for the
    /// workspace.
    resuming: RefCell<HashSet<SessionId>>,
    /// The sessions extensions host that would not resume: not tried again
    /// until a pane of one is made.
    unreachable: RefCell<HashSet<SessionId>>,
    /// How many times each hosting extension's instance has been let go
    /// of, by its name (`Shell::forget_hosted_of`): an answer to a resume
    /// asked before is not taken in.
    let_go: RefCell<HashMap<String, u64>>,
}

struct Answering {
    answered: tokio::sync::oneshot::Receiver<Result<Vec<Carried>, String>>,
    then: Then,
}

/// A session the workspace keeps of an extension's.
struct Hosted {
    extension: &'static str,
    /// The number the extension's `session` is held under.
    held: u32,
    /// Its summary as the extension last gave it, which the extension
    /// gives for as long as this is held.
    summary: Option<tokio::sync::watch::Receiver<Summary>>,
}

impl Hosted {
    /// `extension`'s session held under `held`, whose summary is followed
    /// from here.
    fn new(extension: &'static str, held: u32) -> Self {
        Self {
            extension,
            held,
            summary: None,
        }
    }
}

/// What the session list shows of a session, as its extension says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub title: Option<String>,
    pub directory: Option<String>,
    pub doing: String,
    pub app: Option<String>,
    pub icon: Option<String>,
    pub detail: Option<String>,
    pub attention: Option<Attention>,
    pub working: bool,
    pub present: bool,
    pub finished: bool,
}

impl From<given::Summary> for Summary {
    fn from(given: given::Summary) -> Self {
        Self {
            title: given.title,
            directory: given.directory,
            doing: given.doing,
            app: given.app,
            icon: given.icon,
            detail: given.detail,
            attention: given.attention.map(|attention| match attention {
                given::Attention::Approval => Attention::Approval,
                given::Attention::Input => Attention::Input,
                given::Attention::Login => Attention::Login,
                given::Attention::Blocked => Attention::Blocked,
                given::Attention::Failed => Attention::Failed,
            }),
            working: given.working,
            present: given.present,
            finished: given.finished,
        }
    }
}

/// Takes in a session's summary as its extension's stream gives it: the
/// latest, which the shell reads when the page is woken.
struct Told {
    latest: tokio::sync::watch::Sender<Summary>,
    wake: Wake,
}

impl<D> wasmtime::component::StreamConsumer<D> for Told {
    type Item = given::Summary;

    fn poll_consume(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        store: wasmtime::StoreContextMut<D>,
        mut source: wasmtime::component::Source<'_, given::Summary>,
        _: bool,
    ) -> std::task::Poll<wasmtime::Result<wasmtime::component::StreamResult>> {
        use wasmtime::component::StreamResult;
        // (The shell has let go of the session.)
        if self.latest.is_closed() {
            return std::task::Poll::Ready(Ok(StreamResult::Dropped));
        }
        let mut taken = None;
        source.read(store, &mut taken)?;
        if let Some(given) = taken {
            self.latest.send_replace(Summary::from(given));
            self.wake.wake();
        }
        std::task::Poll::Ready(Ok(StreamResult::Completed))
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
    /// The extension that hosts sessions of `kind`: the one of the kind's
    /// name.
    pub(super) fn host_of(&self, kind: SessionKind) -> Option<&'static str> {
        let SessionKind::Hosted(name) = kind else {
            return None;
        };
        let extension = self.extension(name).filter(|extension| hosts(extension))?;
        Some(extension.name)
    }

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
            Ok(answered) => self.kept().hosting.answering.borrow_mut().push(Answering {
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
        self.kept().hosting.resuming.borrow_mut().insert(session);
        let let_go = |shell: Shell| (shell.kept().hosting.let_go.borrow().get(extension)).copied();
        let asked_of = let_go(*self);
        self.after_hosting(extension, "resume", vec![id], move |shell, answer| {
            // (Asked of an instance let go of since: it is resumed in the
            // next.)
            if let_go(shell) != asked_of {
                return;
            }
            shell.kept().hosting.resuming.borrow_mut().remove(&session);
            let held = match held_of(answer) {
                Ok(held) => held,
                // Out of reach, as the session list says, until a pane of
                // it is made.
                Err(error) => {
                    eprintln!(
                        "horizon: the session {} of `{extension}`: {error}",
                        session.as_uuid()
                    );
                    shell
                        .kept()
                        .hosting
                        .unreachable
                        .borrow_mut()
                        .insert(session);
                    let now_ms = horizon_components::now_ms();
                    let doing = Some(Doing::Hosted(HostedActivity::unavailable()));
                    shell.set_model.update(|model| {
                        model.set_session_activity(session, doing, Some(error), now_ms);
                    });
                    return;
                }
            };
            let kept = shell.kept();
            let replaced = kept
                .hosting
                .hosted
                .borrow_mut()
                .insert(session, Hosted::new(extension, held));
            if let Some(replaced) = replaced {
                shell.release_held(replaced.extension, replaced.held);
            }
            shell.follow_summary(session);
        });
    }

    /// Starts a session `extension` hosts for the workspace's `was`, in
    /// `directory`, as `begins` says; once it has its id the workspace
    /// keeps it under that (`Shell::rename_agent_session`), or hears it did
    /// not start.
    pub fn start_hosted(
        &self,
        extension: &'static str,
        was: SessionId,
        directory: String,
        begins: crate::plugin::Begins,
    ) {
        let crate::plugin::Begins {
            prompt,
            variant,
            named,
        } = begins;
        let text = |text: Option<String>| {
            Carried::Option(text.map(|text| Box::new(Carried::String(text))))
        };
        let named = (named.into_iter())
            .map(|(name, value)| {
                Carried::Tuple(vec![Carried::String(name), Carried::String(value)])
            })
            .collect();
        let start = Carried::Record(vec![
            ("directory".to_string(), Carried::String(directory)),
            ("prompt".to_string(), text(prompt)),
            ("variant".to_string(), text(variant)),
            ("named".to_string(), Carried::List(named)),
        ]);
        self.after_hosting(extension, "start", vec![start], move |shell, answer| {
            let held = match held_of(answer) {
                Ok(held) => held,
                Err(error) => return shell.start_refused(was, &error),
            };
            shell.after_hosting(
                extension,
                "[method]session.id",
                vec![lent(held)],
                move |shell, answer| {
                    let named = match answer.as_deref() {
                        Ok([Carried::String(id)]) => parse_session_id(id)
                            .ok_or_else(|| format!("{id:?} is not a session id")),
                        Ok(_) => Err("the session gave no id".to_string()),
                        Err(error) => Err(error.clone()),
                    };
                    let is = match named {
                        Ok(is) => is,
                        Err(error) => {
                            shell.release_held(extension, held);
                            return shell.start_refused(was, &error);
                        }
                    };
                    shell
                        .kept()
                        .hosting
                        .hosted
                        .borrow_mut()
                        .insert(is, Hosted::new(extension, held));
                    shell.rename_agent_session(was, is);
                    shell.follow_summary(is);
                    shell.remake_session_panes(is);
                },
            );
        });
    }

    /// The session started as `was` did not start (its extension refused,
    /// or its person picked none of what it asked): whoever waits is told
    /// why, and the workspace ends it, with its panes, as nothing of it
    /// is there to show or to resume.
    fn start_refused(&self, was: SessionId, error: &str) {
        eprintln!("horizon: a session did not start: {error}");
        self.agent_session_unnamed(was, error);
        self.kept().starting.borrow_mut().remove(&was);
        self.terminate_session(was);
    }

    /// Follows what the session list shows of `session`: its extension's
    /// `summary`, a state, taken in as it changes, for as long as the
    /// session is kept.
    fn follow_summary(&self, session: SessionId) {
        let kept = self.kept();
        let mut hosted = kept.hosting.hosted.borrow_mut();
        let Some(hosted) = hosted.get_mut(&session) else {
            return;
        };
        let (running, serving) = match self.provider_named(hosted.extension, HOSTED) {
            Ok(found) => found,
            Err(error) => {
                eprintln!("horizon: the session {}: {error}", session.as_uuid());
                return;
            }
        };
        let (latest, followed) = tokio::sync::watch::channel(Summary::default());
        hosted.summary = Some(followed);
        let wake = kept.wake.clone();
        running.queue(serving.lending(hosted.held, move |held, plugin, accessor| {
            Box::pin(async move {
                let none = || wasmtime::Error::msg("the extension has no `session.summary`");
                let summary = accessor.with(|mut access| {
                    let instance = plugin.instance;
                    let within =
                        (instance.get_export_index(&mut access, None, HOSTED)).ok_or_else(none)?;
                    let index = (instance.get_export_index(
                        &mut access,
                        Some(&within),
                        "[method]session.summary",
                    ))
                    .ok_or_else(none)?;
                    instance.get_typed_func::<(wasmtime::component::ResourceAny,), ((
                        given::Summary,
                        wasmtime::component::StreamReader<given::Summary>,
                    ),)>(&mut access, index)
                })?;
                let ((now, changes),) = summary.call_concurrent(accessor, (held,)).await?;
                latest.send_replace(Summary::from(now));
                wake.wake();
                accessor.with(|mut access| changes.pipe(&mut access, Told { latest, wake }))
            })
        }));
    }

    /// What the session list shows of `session`, into the model.
    fn take_in_summary(&self, session: SessionId, summary: Summary) {
        let now_ms = horizon_components::now_ms();
        let doing = Some(Doing::Hosted(HostedActivity {
            state: summary.doing.clone(),
            app: summary.app,
            icon: summary.icon,
            attention: summary.attention,
            working: summary.working,
            present: summary.present,
            finished: summary.finished,
        }));
        self.set_model.update(|model| {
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
        let Some(hosted) = self.kept().hosting.hosted.borrow_mut().remove(&session) else {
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
        if let Some(hosted) = self.kept().hosting.hosted.borrow_mut().remove(&session) {
            self.release_held(hosted.extension, hosted.held);
        }
    }

    /// Forgets the sessions `extension` hosts, held in its instance that
    /// is let go of: each is kept again in the next (those that would not
    /// resume are tried there too). A resume under way there is not
    /// waited for.
    pub(super) fn forget_hosted_of(&self, extension: &str) {
        let kept = self.kept();
        *(kept
            .hosting
            .let_go
            .borrow_mut()
            .entry(extension.to_string()))
        .or_default() += 1;
        (kept.hosting.hosted.borrow_mut()).retain(|_, hosted| hosted.extension != extension);
        let of_it: HashSet<SessionId> = self.model.with_untracked(|model| {
            (model.session_summaries().into_iter())
                .filter(|summary| self.host_of(summary.kind) == Some(extension))
                .map(|summary| summary.id)
                .collect()
        });
        (kept.hosting.resuming.borrow_mut()).retain(|session| !of_it.contains(session));
        (kept.hosting.unreachable.borrow_mut()).retain(|session| !of_it.contains(session));
    }

    /// Has the sessions the extensions `names` host be out of reach, as the
    /// session list shows them.
    pub(super) fn unreach_sessions_of(&self, names: &[&'static str]) {
        let now_ms = horizon_components::now_ms();
        let hosted: Vec<SessionId> = self.model.with_untracked(|model| {
            (model.session_summaries().into_iter())
                .filter(|summary| !model.session_is_unstarted(summary.id))
                .filter(|summary| {
                    matches!(summary.kind, SessionKind::Hosted(name) if names.contains(&name))
                })
                .map(|summary| summary.id)
                .collect()
        });
        if hosted.is_empty() {
            return;
        }
        self.set_model.update(|model| {
            for session in hosted {
                let doing = Some(Doing::Hosted(HostedActivity::unavailable()));
                model.set_session_activity(session, doing, None, now_ms);
            }
        });
    }

    /// Whether the workspace keeps `session` of an extension's.
    pub fn keeps_hosted(&self, session: SessionId) -> bool {
        self.kept().hosting.hosted.borrow().contains_key(&session)
    }

    /// The extension that hosts `session`, while the workspace keeps it;
    /// for one not started, the extension that is to start it.
    pub(super) fn host_keeping(&self, session: SessionId) -> Option<&'static str> {
        let keeping =
            (self.kept().hosting.hosted.borrow().get(&session)).map(|hosted| hosted.extension);
        keeping.or_else(|| {
            let unstarted = (self.model).with_untracked(|model| {
                (model.session_is_unstarted(session))
                    .then(|| model.session_kind(session))
                    .flatten()
            });
            self.host_of(unstarted?)
        })
    }

    /// Takes in the answers that have come to calls of hosting
    /// extensions.
    pub(super) fn take_hosting_answers(&self) {
        let kept = self.kept();
        let mut came = Vec::new();
        kept.hosting.answering.borrow_mut().retain_mut(|answering| {
            match answering.answered.try_recv() {
                Ok(answer) => {
                    came.push((answering.then_taken(), answer));
                    false
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => true,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    came.push((answering.then_taken(), Err("no answer came".to_string())));
                    false
                }
            }
        });
        let mut summaries = Vec::new();
        for (session, hosted) in kept.hosting.hosted.borrow_mut().iter_mut() {
            let Some(followed) = &mut hosted.summary else {
                continue;
            };
            if followed.has_changed().unwrap_or(false) {
                summaries.push((*session, followed.borrow_and_update().clone()));
            }
        }
        drop(kept);
        for (then, answer) in came {
            then(*self, answer);
        }
        for (session, summary) in summaries {
            self.take_in_summary(session, summary);
        }
    }
}

impl Shell {
    /// The view of the session `session` of `kind` in the pane `pane`: the
    /// hosting extension's pane of it. A session that `begins` is started
    /// first, and has no view until it has its id, when its panes are
    /// made again; one the model has as not started is not, and its pane
    /// is its extension's of a session to start in its directory
    /// (`Shell::begin_session`).
    pub(super) fn hosted_pane(
        &self,
        pane: PaneId,
        kind: SessionKind,
        session: SessionId,
        begins: Option<Start>,
    ) -> Option<(El, plugins::Shown)> {
        let kept = self.kept();
        let host = self.host_of(kind)?;
        let unstarted = (self.model).with_untracked(|model| model.session_is_unstarted(session));
        // (Its pane made for the first time, and not again after a restart.)
        let fresh = begins.is_some();
        if let Some(start) = begins {
            // It works where the session it was made from works; in the
            // repository, when that session works in a linked worktree, which
            // is that session's own (board #130). A session of the shell's is
            // known by the directory its runtime gives; one an extension
            // hosts, by where the shell started it, never by what its
            // extension says it works in.
            let directory = start.directory.or_else(|| {
                let from = start.from?;
                let inherited =
                    (self.model).with_untracked(|model| match model.session_kind(from) {
                        Some(SessionKind::Hosted(_)) => {
                            model.session_start_directory(from).map(PathBuf::from)
                        }
                        Some(SessionKind::Terminal) => {
                            model.session_directory(from).map(PathBuf::from)
                        }
                        None => None,
                    })?;
                Some(worktree_repository(&inherited).unwrap_or(inherited))
            });
            let directory = (directory.or_else(|| std::env::current_dir().ok()))
                .unwrap_or_else(|| PathBuf::from("/"));
            self.set_model.update(|model| {
                model.set_session_directory(session, directory.clone());
                // (The shell's own record, which outlives a restart and is
                // what the extension may list the files under.)
                model.set_session_start_directory(session, directory.clone());
            });
            if unstarted {
                return self.unstarted_pane(pane, host, session, fresh);
            }
            kept.unnamed.borrow_mut().entry(session).or_default();
            self.start_hosted(
                host,
                session,
                directory.to_string_lossy().into_owned(),
                crate::plugin::Begins {
                    prompt: start.prompt,
                    variant: start.variant,
                    named: start.named,
                },
            );
            return None;
        }
        if unstarted {
            return self.unstarted_pane(pane, host, session, fresh);
        }
        if kept.unnamed.borrow().contains_key(&session) {
            return None;
        }
        // (One out of reach is tried again: a pane of it was asked for.)
        kept.hosting.unreachable.borrow_mut().remove(&session);
        if !self.keeps_hosted(session) && !kept.hosting.resuming.borrow().contains(&session) {
            self.keep_hosted(host, session);
        }
        let shown = PluginPane {
            name: host.to_string(),
            title: String::new(),
            state: serde_json::Value::String(format!(
                "{{session: \"{}\", fresh: false}}",
                session.as_uuid()
            )),
        };
        self.mount_plugin(pane, &shown)
    }

    /// The view of `session`, which `host` has not started, in the pane
    /// `pane`: its extension's pane of a session to start in the directory
    /// the shell recorded for it, which is in the `project` given with it
    /// (the repository's root, or else the directory); `fresh`, where the
    /// pane is made for the first time.
    fn unstarted_pane(
        &self,
        pane: PaneId,
        host: &'static str,
        session: SessionId,
        fresh: bool,
    ) -> Option<(El, plugins::Shown)> {
        let directory = (self.model).with_untracked(|model| {
            model
                .session_start_directory(session)
                .map(|directory| directory.to_string_lossy().into_owned())
        });
        let directory = directory
            .or_else(|| Some(std::env::current_dir().ok()?.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "/".to_string());
        let project = project_root_from_files(std::path::Path::new(&directory)).map_or_else(
            || directory.clone(),
            |root| root.to_string_lossy().into_owned(),
        );
        let shown = PluginPane {
            name: host.to_string(),
            title: String::new(),
            state: serde_json::Value::String(format!(
                "{{session: \"{}\", directory: some({}), project: some({}), fresh: {fresh}}}",
                session.as_uuid(),
                serde_json::Value::String(directory),
                serde_json::Value::String(project)
            )),
        };
        self.mount_plugin(pane, &shown)
    }

    /// The session `was`, which its extension had not started, is the
    /// session `is` from here (`session-control.begin`): the workspace
    /// keeps it as it does any session an extension hosts, and its pane is
    /// made again as that session's.
    pub(super) fn begin_session(&self, was: SessionId, is: SessionId) {
        let shown = (self.model).with_untracked(|model| {
            (model.all_pane_ids().into_iter()).any(|pane| model.pane_session_id(pane) == Some(is))
        });
        let mut begun = false;
        self.change(|model| begun = model.begin_session(was, is));
        // (One a pane showed already is gone to, as it is.)
        if begun && !shown {
            self.remake_session_panes(is);
        }
    }

    /// Keeps the workspace's hosted sessions, and ends those it no longer
    /// has.
    pub(super) fn keep_hosted_sessions(&self, sessions: &HashSet<SessionId>) {
        let kept = self.kept();
        let gone: Vec<SessionId> = (kept.hosting.hosted.borrow().keys())
            .filter(|session| !sessions.contains(session))
            .copied()
            .collect();
        for session in gone {
            self.terminate_hosted(session);
        }
        if !self.extensions_read() {
            return;
        }
        let hosted: Vec<(&'static str, SessionId)> = self.model.with_untracked(|model| {
            // (One not started has nothing to resume.)
            (model.session_summaries().into_iter())
                .filter(|summary| !model.session_is_unstarted(summary.id))
                .filter_map(|summary| Some((self.host_of(summary.kind)?, summary.id)))
                .collect()
        });
        for (host, session) in hosted {
            let waiting = kept.unnamed.borrow().contains_key(&session)
                || kept.starting.borrow().contains_key(&session)
                || kept.hosting.resuming.borrow().contains(&session)
                || kept.hosting.unreachable.borrow().contains(&session);
            if !waiting && !self.keeps_hosted(session) {
                self.keep_hosted(host, session);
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
        self.remake_panes_where(|model, pane| model.pane_session_id(pane) == Some(session));
    }
}

impl Answering {
    fn then_taken(&mut self) -> Then {
        std::mem::replace(&mut self.then, Box::new(|_, _| {}))
    }
}
