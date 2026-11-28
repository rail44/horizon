//! What a workspace gives an extension beyond its view: the agent's
//! sessions, which the extension is a client of (`horizon:ui/agent`), its
//! own functions run apart from the view (`horizon:ui/calls`), each in an
//! instance that goes once the function says it is done, and the
//! interfaces other extensions provide (`crate::provided`), each
//! provider's in one instance that goes once nothing keeps it.
//!
//! A session an extension starts or resumes is one of the workspace's
//! agent sessions, as any is: listed, shown in a pane when asked, and its
//! approvals waited on there.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use horizon_control::contract::EnvelopeBody;
use horizon_ui::reactive_graph::owner::Owner;
use horizon_ui::reactive_graph::signal::RwSignal;
use horizon_ui::reactive_graph::traits::{GetUntracked, Update, WithValue};
use horizon_workspace::{SessionId, SessionKind};

use super::{Shell, Starting};
use crate::agent::AgentSession;
use crate::extension::{Extension, Running};
use crate::plugin_host::{
    AgentAnswer, AgentAsks, AgentLink, AgentStart, Asks, CallAsks, ProvidedAsks,
};
use crate::provided::{ProvidedCall, ProvidedNow, Serving};

/// An instance made for a call, kept until the function is done.
pub(super) struct Called {
    name: String,
    running: Rc<Running>,
    /// What it said if it trapped.
    failed: RwSignal<Option<String>>,
    /// What the instance's work beside the page's is made under.
    owner: Owner,
}

/// The instance of an extension that provides interfaces to others, kept
/// while a call into it has not returned or a resource it handed out is
/// held.
pub(super) struct Providing {
    name: &'static str,
    running: Rc<Running>,
    serving: Rc<Serving>,
    failed: RwSignal<Option<String>>,
    owner: Owner,
}

fn link_of(id: String, session: &AgentSession) -> AgentLink {
    AgentLink {
        id,
        messages: session.messages(),
        commands: session.commands(),
    }
}

impl Shell {
    /// The agent's sessions, for an extension.
    pub(super) fn agent_asks(&self) -> AgentAsks {
        let (starting, resuming) = (*self, *self);
        AgentAsks {
            start: Rc::new(move |start, answer| starting.start_for_extension(start, answer)),
            resume: Rc::new(move |id, answer| resuming.resume_for_extension(id, answer)),
        }
    }

    /// Running `extension`'s own functions apart from its view, if it has
    /// any.
    pub(super) fn call_asks(&self, extension: &Arc<Extension>) -> Option<CallAsks> {
        if extension.calls.is_empty() {
            return None;
        }
        let (shell, called) = (*self, extension.clone());
        Some(CallAsks {
            names: (extension.calls.iter())
                .map(|(name, _)| name.clone())
                .collect(),
            call: Rc::new(move |name, args| shell.run_call(&called, &name, &args)),
        })
    }

    /// What an extension is given, beyond its pane's own.
    pub(super) fn extension_asks(&self, extension: &Arc<Extension>) -> Asks {
        let kept = self.kept();
        Asks {
            open_url: Some(kept.open_url.clone()),
            set_title: None,
            theme: Some(self.theme_asks()),
            sessions: Some(self.session_asks()),
            modal: None,
            workspace: Some(self.workspace_asks()),
            agent: Some(self.agent_asks()),
            calls: self.call_asks(extension),
            provided: Some(self.provided_asks()),
            agent_program: kept.agent_program.clone(),
        }
    }

    /// The interfaces other extensions provide, for an extension.
    pub(super) fn provided_asks(&self) -> ProvidedAsks {
        let shell = *self;
        ProvidedAsks {
            call: Rc::new(move |call| shell.call_provider(call, false)),
            release: Rc::new(move |interface, id| shell.release_provided(&interface, id, false)),
            now: ProvidedNow {
                call: Rc::new(move |call| shell.call_provider(call, true)),
                release: Rc::new(move |interface, id| {
                    shell.release_provided(&interface, id, true);
                }),
            },
        }
    }

    /// The instance that provides `interface`: the one there is, else one
    /// made of the extension that provides it.
    fn provider_of(&self, interface: &str) -> Result<(Rc<Running>, Rc<Serving>), String> {
        self.provider(interface, None)
    }

    /// The instance of `extension`, which provides `interface`.
    pub(super) fn provider_named(
        &self,
        extension: &str,
        interface: &str,
    ) -> Result<(Rc<Running>, Rc<Serving>), String> {
        self.provider(interface, Some(extension))
    }

    fn provider(
        &self,
        interface: &str,
        named: Option<&str>,
    ) -> Result<(Rc<Running>, Rc<Serving>), String> {
        let kept = self.kept();
        let running = (kept.providing.borrow().iter())
            .find(|providing| {
                providing.serving.provides(interface)
                    && named.is_none_or(|named| providing.name == named)
                    && !providing.running.stopped()
            })
            .map(|providing| (providing.running.clone(), providing.serving.clone()));
        if let Some(running) = running {
            return Ok(running);
        }
        let extension = (super::plugins::extensions().into_iter())
            .find(|extension| {
                extension.provides.contains_key(interface)
                    && named.is_none_or(|named| extension.name == named)
            })
            .ok_or_else(|| match named {
                Some(named) => format!("no extension `{named}` provides `{interface}`"),
                None => format!("no extension provides `{interface}`"),
            })?;
        let asks = self.extension_asks(&extension);
        // (The shell's, not that of whatever called first: it outlives
        // that.)
        let owner = kept.owner.child();
        let failed = owner.with(|| RwSignal::new(None::<String>));
        let running = match extension.instantiate(asks, kept.wake.clone(), failed) {
            Ok(running) => Rc::new(running),
            Err(error) => {
                owner.cleanup();
                return Err(format!(
                    "`{}`, which provides `{interface}`: {error}",
                    extension.name
                ));
            }
        };
        owner.with(|| running.follow());
        let serving = Serving::new(extension.provides.clone(), kept.wake.clone());
        kept.providing.borrow_mut().push(Providing {
            name: extension.name,
            running: running.clone(),
            serving: serving.clone(),
            failed,
            owner,
        });
        Ok((running, serving))
    }

    /// Carries `call` to the instance that provides its interface: made
    /// there and then when `now`, else as the instance is driven.
    fn call_provider(&self, call: ProvidedCall, now: bool) {
        match self.provider_of(&call.interface) {
            Ok((running, serving)) if now => running.make(serving.call(call)),
            Ok((running, serving)) => running.queue(serving.call(call)),
            Err(error) => {
                let _ = call.answer.send(Err(error));
            }
        }
    }

    /// The resource of `interface`'s provider held under `id` is let go
    /// of: the provider's is dropped, if its instance is there, there and
    /// then when `now`.
    fn release_provided(&self, interface: &str, id: u32, now: bool) {
        // (A plugin let go of as the shell goes has nothing to tell.)
        let Some(kept) = self.kept.try_with_value(Rc::clone) else {
            return;
        };
        let providing = (kept.providing.borrow().iter())
            .find(|providing| providing.serving.provides(interface))
            .map(|providing| (providing.running.clone(), providing.serving.clone()));
        match providing {
            Some((running, serving)) if now => running.make(serving.release(id)),
            Some((running, serving)) => running.queue(serving.release(id)),
            None => {}
        }
    }

    /// The resource of `extension`'s held under `id` by the host is let go
    /// of.
    pub(super) fn release_held(&self, extension: &str, id: u32) {
        let Some(kept) = self.kept.try_with_value(Rc::clone) else {
            return;
        };
        let providing = (kept.providing.borrow().iter())
            .find(|providing| providing.name == extension)
            .map(|providing| (providing.running.clone(), providing.serving.clone()));
        if let Some((running, serving)) = providing {
            running.queue(serving.release(id));
        }
    }

    /// Lets go of the instances of providers nothing keeps, or that
    /// stopped: what one said when it trapped is said.
    pub(super) fn let_go_of_idle_providers(&self) {
        let kept = self.kept();
        let (go, stay): (Vec<Providing>, Vec<Providing>) = (kept.providing.take().into_iter())
            .partition(|providing| providing.serving.idle() || providing.running.stopped());
        // (One made while these go is kept.)
        kept.providing.borrow_mut().splice(0..0, stay);
        for gone in go {
            if let Some(error) = gone.failed.try_get_untracked().flatten() {
                eprintln!("horizon: the provider `{}`: {error}", gone.name);
            }
            gone.owner.cleanup();
            drop(gone.running);
        }
    }

    /// How many instances of providers there are.
    pub fn providing(&self) -> usize {
        self.kept().providing.borrow().len()
    }

    fn start_for_extension(&self, start: AgentStart, answer: AgentAnswer) {
        let kept = self.kept();
        let Some(spawn) = kept.spawn_agent.as_ref() else {
            let _ = answer.send(Err("this window starts no agent sessions".to_string()));
            return;
        };
        let directory = PathBuf::from(start.directory);
        let session = SessionId::new();
        self.model.update(|model| {
            model.register_detached_session(SessionKind::Agent, session);
            model.set_session_directory(session, directory.clone());
        });
        let started = Rc::new(spawn(Starting {
            session,
            from: None,
            directory: Some(directory),
            instructions: start.instructions,
            read_only_tools: start.read_only_tools,
        }));
        let link = link_of(String::new(), &started);
        kept.agents.borrow_mut().insert(session, started);
        kept.unnamed.borrow_mut().insert(session, Vec::new());
        // Answered by the name the agent gives it.
        let named = Box::new(move |named: EnvelopeBody| {
            let _ = answer.send(match named {
                EnvelopeBody::Ok {
                    session_id: Some(id),
                } => Ok(AgentLink { id, ..link }),
                _ => Err("the session did not start".to_string()),
            });
        });
        if let Err(named) = self.answer_when_named(session, named) {
            named(EnvelopeBody::Ok {
                session_id: Some(session.as_uuid().to_string()),
            });
        }
    }

    fn resume_for_extension(&self, id: String, answer: AgentAnswer) {
        let Ok(uuid) = uuid::Uuid::parse_str(&id) else {
            let _ = answer.send(Err(format!("{id:?} names no session")));
            return;
        };
        let session = SessionId::from_uuid(uuid);
        let kept = self.kept();
        if let Some(running) = kept.agents.borrow().get(&session) {
            let _ = answer.send(Ok(link_of(id, running)));
            return;
        }
        let Some(find) = (kept.agent_runtime.as_ref()).map(|runtime| runtime.find.clone()) else {
            let _ = answer.send(Err("the agent runtime is not available".to_string()));
            return;
        };
        self.in_background(
            move || find(session),
            move |shell, found| {
                let adopted = (found.ok().flatten())
                    .ok_or_else(|| format!("the agent has no session {id}"))
                    .and_then(|running| shell.adopt_agent(running));
                let linked = adopted.and_then(|()| {
                    let running = shell.kept().agents.borrow().get(&session).cloned();
                    (running.map(|running| link_of(id.clone(), &running)))
                        .ok_or_else(|| format!("the session {id} was not taken in"))
                });
                let _ = answer.send(linked);
            },
        );
    }

    /// Runs `extension`'s function `name` in an instance made for it, kept
    /// until the function is done ([`Shell::let_go_of_called`]).
    fn run_call(&self, extension: &Arc<Extension>, name: &str, args: &[String]) {
        let kept = self.kept();
        let asks = self.extension_asks(extension);
        // (The shell's, not that of the pane that called: the call
        // outlives it.)
        let owner = kept.owner.child();
        let failed = owner.with(|| RwSignal::new(None::<String>));
        match extension.run_call(name, args, asks, kept.wake.clone(), failed) {
            Ok(running) => {
                let running = Rc::new(running);
                owner.with(|| running.follow());
                kept.called.borrow_mut().push(Called {
                    name: format!("{}.{name}", extension.name),
                    running,
                    failed,
                    owner,
                });
            }
            Err(error) => {
                owner.cleanup();
                eprintln!("horizon: the call `{}.{name}`: {error}", extension.name);
            }
        }
    }

    /// Lets go of the instances made for calls whose function is done, or
    /// that stopped: what one said when it trapped is said.
    pub(super) fn let_go_of_called(&self) {
        let kept = self.kept();
        let (go, stay): (Vec<Called>, Vec<Called>) =
            (kept.called.take().into_iter()).partition(|called| called.running.stopped());
        // (One begun while these go is kept.)
        kept.called.borrow_mut().splice(0..0, stay);
        for gone in go {
            if let Some(error) = gone.failed.try_get_untracked().flatten() {
                eprintln!("horizon: the call `{}`: {error}", gone.name);
            }
            gone.owner.cleanup();
            drop(gone.running);
        }
    }

    /// How many instances made for calls there are.
    pub fn called(&self) -> usize {
        self.kept().called.borrow().len()
    }
}
