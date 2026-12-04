//! The interfaces extensions provide to others (`crate::provided`): each
//! served by the provider's one instance (`instances`), which it holds
//! while a call into it has not returned or a resource it handed out is
//! held.

use std::cell::RefCell;
use std::rc::Rc;

use super::Shell;
use crate::extension::Running;
use crate::plugin_host::ProvidedAsks;
use crate::provided::{ProvidedCall, ProvidedNow, Serving};

/// The instances of the extensions that provide interfaces to others,
/// while something keeps each.
#[derive(Default)]
pub(super) struct Providers {
    instances: RefCell<Vec<Providing>>,
}

/// An extension providing interfaces to others: what serves them, and
/// what holds its instance while a call into it has not returned or a
/// resource it handed out is held.
struct Providing {
    name: &'static str,
    held: super::instances::Hold,
    serving: Rc<Serving>,
}

impl Providing {
    fn running(&self) -> &Rc<Running> {
        &self.held.instance().running
    }
}

impl Shell {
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
        let running = (kept.providers.instances.borrow().iter())
            .find(|providing| {
                providing.serving.provides(interface)
                    && named.is_none_or(|named| providing.name == named)
                    && !providing.running().stopped()
            })
            .map(|providing| (providing.running().clone(), providing.serving.clone()));
        if let Some(running) = running {
            return Ok(running);
        }
        let extension = (self.extensions().into_iter())
            .find(|extension| {
                extension.provides.contains_key(interface)
                    && named.is_none_or(|named| extension.name == named)
            })
            .ok_or_else(|| match named {
                Some(named) => format!("no extension `{named}` provides `{interface}`"),
                None => format!("no extension provides `{interface}`"),
            })?;
        let held = self.hold(&extension).map_err(|error| {
            format!(
                "`{}`, which provides `{interface}`: {error}",
                extension.name
            )
        })?;
        let running = held.instance().running.clone();
        let serving = Serving::new(extension.provides.clone(), kept.wake.clone());
        kept.providers.instances.borrow_mut().push(Providing {
            name: extension.name,
            held,
            serving: serving.clone(),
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
        let providing = (kept.providers.instances.borrow().iter())
            .find(|providing| providing.serving.provides(interface))
            .map(|providing| (providing.running().clone(), providing.serving.clone()));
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
        let providing = (kept.providers.instances.borrow().iter())
            .find(|providing| providing.name == extension)
            .map(|providing| (providing.running().clone(), providing.serving.clone()));
        if let Some((running, serving)) = providing {
            running.queue(serving.release(id));
        }
    }

    /// Lets go of the instances of providers nothing keeps, or that
    /// stopped: what one said when it trapped is said.
    pub(super) fn let_go_of_idle_providers(&self) {
        let kept = self.kept();
        let (go, stay): (Vec<Providing>, Vec<Providing>) =
            (kept.providers.instances.take().into_iter())
                .partition(|providing| providing.serving.idle() || providing.running().stopped());
        // (One made while these go is kept.)
        kept.providers.instances.borrow_mut().splice(0..0, stay);
        for gone in go {
            let failed = gone
                .held
                .instance()
                .failed
                .said
                .try_get_untracked()
                .flatten();
            if let Some(error) = failed {
                eprintln!("horizon: the provider `{}`: {error}", gone.name);
            }
            drop(gone);
        }
    }

    /// Lets go of `name`'s instance as a provider, read again: the next
    /// call is made in an instance of it as it is now. The sessions it
    /// hosts are forgotten, to be kept again there; what another extension
    /// holds of it is held no longer, and is refused when given back.
    pub(super) fn let_go_of_provider(&self, name: &str) {
        let kept = self.kept();
        let (gone, stay): (Vec<Providing>, Vec<Providing>) =
            (kept.providers.instances.take().into_iter())
                .partition(|providing| providing.name == name);
        kept.providers.instances.borrow_mut().splice(0..0, stay);
        if !gone.is_empty() {
            self.forget_hosted_of(name);
        }
        // (Its instance ends once nothing else holds it.)
        drop(gone);
    }

    /// How many instances of providers there are.
    pub fn providing(&self) -> usize {
        self.kept().providers.instances.borrow().len()
    }
}
