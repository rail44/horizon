//! What a workspace gives an extension beyond its view: the interfaces
//! other extensions provide (`crate::provided`), each provider's in one
//! instance that goes once nothing keeps it.

use std::rc::Rc;

use horizon_ui::Owner;

use super::Shell;
use crate::extension::Running;
use crate::plugin_host::{Asks, Failure, ProvidedAsks};
use crate::provided::{ProvidedCall, ProvidedNow, Serving};

/// The instance of an extension that provides interfaces to others, kept
/// while a call into it has not returned or a resource it handed out is
/// held.
pub(super) struct Providing {
    name: &'static str,
    running: Rc<Running>,
    serving: Rc<Serving>,
    failed: Failure,
    owner: Owner,
}

impl Shell {
    /// What an extension is given, beyond its pane's own.
    pub(super) fn extension_asks(&self) -> Asks {
        let kept = self.kept();
        Asks {
            open_url: Some(kept.open_url.clone()),
            set_state: None,
            theme: Some(self.theme_asks()),
            sessions: Some(self.session_asks()),
            modal: None,
            workspace: Some(self.workspace_asks()),
            jobs: None,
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
                // (Queued even here: a resource is dropped as a view is let
                // go of, which may be while the provider is in a call that
                // led to it.)
                release: Rc::new(move |interface, id| {
                    shell.release_provided(&interface, id, false);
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
        let asks = self.extension_asks();
        // (The shell's, not that of whatever called first: it outlives
        // that.)
        let owner = kept.owner.child();
        let failed = owner.with(Failure::new);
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
        let Some(kept) = self.kept.try_with(Rc::clone) else {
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
        let Some(kept) = self.kept.try_with(Rc::clone) else {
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
            if let Some(error) = gone.failed.said.try_get_untracked().flatten() {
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
}
