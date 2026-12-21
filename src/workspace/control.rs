//! What the control plane asks of the shell: the external commands this
//! shell carries out so far (terminals, agents, sessions), and the two
//! queries.

use horizon_control::contract::{
    EnvelopeBody, Query, SessionEntry, Sessions, State, Workspace as Snapshot,
};
use horizon_control::host::executor::{ControlRequest, error_body};
use horizon_project::worktree_repository;
use horizon_shell_runtime::control_invoke::{self, Command};
use horizon_workspace::commands::core_commands;
use horizon_workspace::types::{Attention, SessionActivity};
use horizon_workspace::{PaneId, PluginPane, SessionId, SessionKind, Workspace, parse_session_id};

use super::{Reveal, Shell, Shown, Start, plugins};
use crate::plugin::{Begins, Given, Plugin as _, SessionPlugin as _};
use crate::preview::Target;
use crate::terminal::plugin::TerminalPlugin;

/// The answer to a command this shell has no view or runtime for yet.
const NOT_YET: &str = "this command is not carried out yet";

/// Where a new session's pane goes, and where the session starts from.
struct Placed {
    /// The session whose pane it splits, and how.
    split: Option<(SessionId, horizon_workspace::SplitAxis)>,
    /// The session that asked for it.
    issuer: Option<SessionId>,
    /// The directory it was asked for from.
    asked_in: Option<std::path::PathBuf>,
}

impl Shell {
    pub fn control(&self, request: &ControlRequest) -> EnvelopeBody {
        match request {
            ControlRequest::Invoke(invoke) => (control_invoke::parse(invoke))
                .and_then(|command| self.invoke(command))
                .unwrap_or_else(error_body),
            ControlRequest::Query(query) => self.query(query),
        }
    }

    /// Carries out what the control plane asks and answers through
    /// `reply`: at once, or, for what is a round trip to the agent
    /// runtime, from a thread when that is back.
    pub fn control_answering(
        &self,
        request: &ControlRequest,
        reply: impl FnOnce(EnvelopeBody) + Send + 'static,
    ) {
        let later = match request {
            ControlRequest::Invoke(invoke) => control_invoke::parse(invoke).ok(),
            ControlRequest::Query(_) => None,
        };
        match later {
            // (Answered once the components are read, off the UI thread.)
            Some(Command::ExtensionUse { file }) => {
                self.use_extension(file, move |shell, used| {
                    reply(match used {
                        Ok(_) => shell.extensions_body(),
                        Err(error) => error_body(error),
                    });
                });
            }
            Some(Command::ExtensionReset { name }) => {
                let reply = std::sync::Arc::new(std::sync::Mutex::new(Some(reply)));
                let answered = reply.clone();
                let reset = self.reset_extensions(name.as_deref(), move |shell| {
                    if let Some(reply) = answered.lock().unwrap().take() {
                        reply(shell.extensions_body());
                    }
                });
                // (Refused, nothing is read and the answer is this one.)
                if let Err(error) = reset
                    && let Some(reply) = reply.lock().unwrap().take()
                {
                    reply(error_body(error));
                }
            }
            // An extension's command is answered with what it answers.
            Some(Command::ExtensionCommand {
                extension,
                name,
                arguments,
            }) => {
                let found = (self.extension(&extension))
                    .ok_or_else(|| format!("no extension `{extension}`"))
                    .and_then(|found| {
                        let command = (found.commands.iter())
                            .find(|command| command.name == name)
                            .map(|command| command.name)
                            .ok_or_else(|| format!("`{extension}` has no command `{name}`"))?;
                        found.check_command(command, &arguments)?;
                        Ok((found, command))
                    });
                match found {
                    Ok((found, command)) => {
                        self.run_extension_command_with(&found, command, arguments, |answer| {
                            reply(match answer {
                                Ok(text) => EnvelopeBody::Answered { text },
                                Err(error) => error_body(error),
                            });
                        });
                    }
                    Err(error) => reply(error_body(error)),
                }
            }
            // A new agent session is answered with the id its agent
            // names it with.
            Some(Command::New { .. }) => {
                let body = self.control(request);
                let started = match &body {
                    EnvelopeBody::Ok {
                        session_id: Some(id),
                    } => parse_session_id(id),
                    _ => None,
                };
                let reply: super::naming::Awaiting = Box::new(reply);
                match started {
                    Some(session) => {
                        if let Err(reply) = self.answer_when_named(session, reply) {
                            reply(body);
                        }
                    }
                    None => reply(body),
                }
            }
            _ => reply(self.control(request)),
        }
    }

    fn invoke(&self, command: Command) -> Result<EnvelopeBody, String> {
        let done = Ok(EnvelopeBody::Ok { session_id: None });
        match command {
            Command::Attach {
                session_id,
                activate,
            } => {
                let mut attached = None;
                self.model_changed(|model| {
                    attached =
                        model.attach_existing_session_to_split_activated(session_id, activate);
                });
                attached.ok_or("unknown session")?;
                if activate {
                    self.focus_active();
                }
                done
            }
            Command::Terminate(session) => match self.terminate_session(session) {
                true => done,
                false => Err("unknown session".to_string()),
            },
            Command::New {
                plugin,
                arguments,
                named,
                directory,
                split,
                issuer,
                activate,
            } => {
                let given = Given {
                    arguments,
                    named,
                    directory,
                };
                self.new_pane(&plugin, given, split, issuer, activate)
            }
            Command::PluginCommand(name) => match self.command(&name) {
                Some(command) if !command.enabled => {
                    Err(format!("`{name}` cannot be carried out now"))
                }
                Some(command) if self.run(&command) => done,
                _ => Err(format!(
                    "unknown command `{name}`: not one of the shell's, nor of the plugin the \
                     cursor's pane shows"
                )),
            },
            _ => Err(NOT_YET.to_string()),
        }
    }

    /// A new pane of the plugin `name`, made from what was `given` for it
    /// as the plugin says its pane is made. A terminal or an agent is a
    /// new session, begun where the session split, or else the one that
    /// asked (`issuer`), is. A view that shows the same already is made
    /// again in its place.
    fn new_pane(
        &self,
        name: &str,
        given: Given,
        split: Option<(SessionId, horizon_workspace::SplitAxis)>,
        issuer: Option<SessionId>,
        activate: bool,
    ) -> Result<EnvelopeBody, String> {
        // Where it was asked for from: none from a client that says none.
        let asked_in = Some(given.directory.clone()).filter(|at| !at.as_os_str().is_empty());
        if name == TerminalPlugin::NAME {
            let begins = TerminalPlugin::begin(given)?;
            let at = Placed {
                split,
                issuer,
                asked_in,
            };
            return self.new_session(SessionKind::Terminal, begins, at, activate);
        }
        // A session of an extension that hosts them, of what its argument
        // names, as it is first told `--prompt`; the rest given by name is
        // its extension's to take or refuse.
        let hosting = self
            .extension(name)
            .filter(|extension| super::hosted::hosts(extension));
        if let Some(extension) = hosting {
            let mut given = given;
            let prompt = given.named("prompt");
            let variant = given.argument();
            let named = std::mem::take(&mut given.named);
            given.done()?;
            let begins = Begins {
                prompt,
                variant,
                named,
            };
            let kind = SessionKind::hosted(extension.name);
            // (A linked worktree is another session's: one started from in
            // it works in its repository, as one made from a session there
            // does, board #130.)
            let asked_in = asked_in.map(|at| worktree_repository(&at).unwrap_or(at));
            let at = Placed {
                split,
                issuer,
                asked_in,
            };
            return self.new_session(kind, begins, at, activate);
        }
        let made = match plugins::created(name, given.clone()) {
            Some(made) => made?,
            None => self.created_by_extension(name, given)?,
        };
        if let Some(Some(target)) = plugins::previewed(&made) {
            return self.open_preview(target, split, activate);
        }
        let reveal = match activate {
            true => Reveal::WithKeys,
            false => Reveal::Stay,
        };
        if self.shown_already(&made, reveal, Shown::Remake) {
            return Ok(EnvelopeBody::Ok { session_id: None });
        }
        self.opened(|model| match split {
            Some((target, axis)) => model.split_session_with_view(target, made, axis, activate),
            None => Some(model.open_tab_with_view_activated(made, activate)),
        })
        .ok_or("unknown split target session")?;
        if activate {
            self.focus_active();
        }
        Ok(EnvelopeBody::Ok { session_id: None })
    }

    /// Runs `open` on the model and brings the panes' views to it: what it
    /// opened, and the session with it, exist from here. `None` where the
    /// split's session is not one.
    fn opened<T>(&self, open: impl FnOnce(&mut Workspace) -> Option<T>) -> Option<T> {
        let mut opened = None;
        self.model_changed(|model| opened = open(model));
        // (The model has the pane's state before its view is made.)
        self.reconcile();
        opened
    }

    /// The pane the extension `name` makes from what was `given`.
    pub(super) fn created_by_extension(
        &self,
        name: &str,
        mut given: Given,
    ) -> Result<PluginPane, String> {
        let (extension, view) = self.extension_view(name).ok_or_else(|| {
            if !self.extensions_read() {
                return format!(
                    "the extensions are still being read; `{name}` may be one of them: ask again"
                );
            }
            let mut known: Vec<String> = (plugins::NAMES.iter())
                .map(|name| name.to_string())
                .collect();
            for extension in self.extensions() {
                known.extend((extension.views.iter()).map(|view| view.named.to_string()));
            }
            format!("unknown plugin `{name}` (there are: {})", known.join(", "))
        })?;
        let state = self.created_from(&extension, view, &mut given)?;
        given.done()?;
        Ok(plugins::extension_pane(&extension, view, state))
    }

    /// A new session of `kind` in a pane placed `at`, as `begins` says it
    /// begins.
    fn new_session(
        &self,
        kind: SessionKind,
        begins: Begins,
        at: Placed,
        activate: bool,
    ) -> Result<EnvelopeBody, String> {
        let Placed {
            split,
            issuer,
            asked_in,
        } = at;
        let kept = self.kept();
        if kind != SessionKind::Terminal && self.host_of(kind).is_none() {
            return Err(NOT_YET.to_string());
        }
        let Begins {
            prompt,
            variant,
            named,
        } = begins;
        let made = self.opened(|model| {
            let made = match split {
                Some((target, axis)) => {
                    model.split_session_with_new_session(target, kind, axis, activate)
                }
                None => Some(model.open_tab_with_new_session_activated(kind, activate)),
            };
            // It starts where the session split is, or else where it was
            // asked for from, or else where the one that asked is.
            if let Some(made) = made {
                let start = Start {
                    from: split.map(|(target, _)| target).or(issuer),
                    directory: match split {
                        Some(_) => None,
                        None => asked_in.clone(),
                    },
                    prompt: prompt.clone(),
                    variant: variant.clone(),
                    named: named.clone(),
                };
                kept.starting.borrow_mut().insert(made, start);
            }
            made
        });
        let made = made.ok_or("unknown split target session")?;
        if activate {
            self.focus_active();
        }
        Ok(EnvelopeBody::Ok {
            session_id: Some(made.as_uuid().to_string()),
        })
    }

    /// A preview pane on `target`: the pane that shows its file already,
    /// which reads it again; or an empty preview pane under the cursor;
    /// or a new one.
    fn open_preview(
        &self,
        target: Target,
        split: Option<(SessionId, horizon_workspace::SplitAxis)>,
        activate: bool,
    ) -> Result<EnvelopeBody, String> {
        if !target.path.is_file() {
            return Err(format!("not a file: {}", target.path.display()));
        }
        let previews: Vec<(PaneId, Option<Target>)> = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter_map(|pane| Some((pane, plugins::previewed(model.pane_plugin(pane)?)?)))
                .collect()
        });
        let showing = |path: &std::path::Path| {
            (previews.iter())
                .find(|(_, shown)| shown.as_ref().is_some_and(|shown| shown.path == path))
        };
        let cursor = self.model.with_untracked(Workspace::cursor_pane_id);
        let empty =
            (previews.iter()).find(|(pane, shown)| shown.is_none() && Some(*pane) == cursor);
        // The pane is made again on what it is to show, which reads the
        // file anew even if it is the one it showed.
        let path = target.path.clone();
        let shown = plugins::preview_of(Some(target));
        let pane = match showing(&path).or(empty) {
            Some((pane, _)) => {
                let pane = *pane;
                self.set_model
                    .update(|model| _ = model.set_pane_plugin(pane, shown));
                self.remake_pane(pane);
                pane
            }
            None => {
                let opened = self.opened(|model| match split {
                    Some((session, axis)) => {
                        model.split_session_with_view(session, shown, axis, activate)
                    }
                    None => Some(model.open_tab_with_view_activated(shown, activate)),
                });
                opened.ok_or("unknown split target session")?
            }
        };
        if activate {
            self.change(|model| _ = model.reveal_pane(pane));
            self.focus_active();
        }
        Ok(EnvelopeBody::Ok { session_id: None })
    }

    fn query(&self, query: &Query) -> EnvelopeBody {
        match query.what.as_str() {
            "extensions" => self.extensions_body(),
            "sessions" => EnvelopeBody::Sessions(Sessions {
                sessions: self.model.with_untracked(|model| {
                    (model.session_summaries().into_iter())
                        .filter(|session| !model.session_is_unstarted(session.id))
                        .map(|session| SessionEntry {
                            session_id: session.id.as_uuid().to_string(),
                            kind: session.kind.label().to_string(),
                            attached: session.attached,
                            title: session.title,
                            activity: session.activity.map(super::activity::entry),
                        })
                        .collect()
                }),
            }),
            "state" => {
                let state = self.command_state();
                // (What the session on the cursor's pane is doing, as the
                // workspace knows it.)
                let (pending_approval, turn_in_flight) = self.model.with_untracked(|model| {
                    state_flags(
                        model
                            .active_session_id()
                            .and_then(|session| model.session_activity(session)),
                    )
                });
                EnvelopeBody::State(State {
                    tab_count: state.tab_count,
                    visible_pane_count: state.visible_pane_count,
                    has_active_session: state.has_active_session,
                    detached_session_count: state.detached_session_count,
                    has_pending_approval: pending_approval,
                    has_turn_in_flight: turn_in_flight,
                    destructive_commands: destructive_commands(),
                })
            }
            "workspace" => EnvelopeBody::Workspace(Snapshot {
                snapshot: (self.model)
                    .with_untracked(horizon_workspace::snapshot::workspace_snapshot),
            }),
            other => error_body(format!("unknown query `{other}`")),
        }
    }
}

/// Whether the active session waits on its owner to allow or refuse
/// something, and whether it is at work, as `state` answers with them:
/// `(has_pending_approval, has_turn_in_flight)`.
fn state_flags(activity: Option<&SessionActivity>) -> (bool, bool) {
    let attention = activity.and_then(SessionActivity::attention);
    (
        attention == Some(Attention::Approval),
        activity.is_some_and(SessionActivity::working),
    )
}

/// The destructive commands by their external names.
fn destructive_commands() -> Vec<String> {
    (core_commands().into_iter())
        .filter(|spec| spec.destructive)
        .map(|spec| spec.name.to_string())
        .chain(std::iter::once("terminate-session".to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_workspace::types::{BlockedOn, Doing, HostedActivity, ProgramState, ProgramStatus};

    fn activity(doing: Doing) -> SessionActivity {
        SessionActivity {
            doing,
            detail: None,
            since_ms: 0,
            seen: false,
        }
    }

    fn program(state: ProgramState, blocked_on: Option<BlockedOn>) -> SessionActivity {
        activity(Doing::Program(ProgramStatus {
            state,
            blocked_on,
            app: Some("claude-code".into()),
        }))
    }

    /// An agent session's activity, as the agent extension reads its
    /// status.
    fn agent(word: &str) -> SessionActivity {
        activity(Doing::Hosted(HostedActivity {
            app: None,
            icon: None,
            state: word.to_string(),
            attention: (word == "waiting-for-approval").then_some(Attention::Approval),
            working: matches!(word, "running" | "running-a-tool"),
            present: true,
            finished: false,
        }))
    }

    /// A terminal's program blocked on a permission, or at work, is read
    /// as an agent waiting for an approval, or with a turn in flight.
    #[test]
    fn a_program_waits_for_approval_and_is_at_work_as_an_agent_does() {
        assert_eq!(state_flags(None), (false, false));
        let blocked = program(ProgramState::Blocked, Some(BlockedOn::Permission));
        assert_eq!(state_flags(Some(&blocked)), (true, false));
        let working = program(ProgramState::Working, None);
        assert_eq!(state_flags(Some(&working)), (false, true));
        let asking = program(ProgramState::Blocked, Some(BlockedOn::Question));
        assert_eq!(state_flags(Some(&asking)), (false, false));
        let idle = program(ProgramState::Idle, None);
        assert_eq!(state_flags(Some(&idle)), (false, false));

        let approving = agent("waiting-for-approval");
        assert_eq!(state_flags(Some(&approving)), (true, false));
        let running = agent("running-a-tool");
        assert_eq!(state_flags(Some(&running)), (false, true));
    }

    #[test]
    fn destructive_commands_names_every_destructive_shell_command_and_terminate_session() {
        assert_eq!(
            destructive_commands(),
            vec![
                "terminate-active-session".to_string(),
                "terminate-all-detached-sessions".to_string(),
                "terminate-session".to_string(),
            ]
        );
    }
}
