//! One instance for each extension (`docs/extension-boundary-design.md`,
//! "An extension's shape"): its panes, its view at the bottom of the
//! window, its commands and what it opens are in it, and it runs while any
//! of them holds it ([`Hold`]). It is let go of once none does, and made
//! again when something asks for it next. One that stopped -- it trapped
//! -- is left to what holds it, which says what it said, and what asks
//! next is given another.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use horizon_ui::Owner;

use super::Shell;
use crate::extension::{Extension, Running};
use crate::plugin_host::{Asks, Failure, JobAsks};

/// Told the state each of an instance's views says, by the view's root.
type States = Rc<RefCell<HashMap<u64, Rc<dyn Fn(String)>>>>;

/// An extension's instance, and what holds it.
pub(super) struct Instance {
    pub running: Rc<Running>,
    /// What it said if it trapped.
    pub failed: Failure,
    /// What its work beside the page's is made under.
    owner: Owner,
    holds: Cell<usize>,
    /// Told the state each of its views says, by the view's root.
    states: States,
}

impl Instance {
    /// Has the pane its view `root` is in told the state the view says.
    pub fn says_state_to(&self, root: u64, told: impl Fn(String) + 'static) {
        self.states.borrow_mut().insert(root, Rc::new(told));
    }

    /// Lets go of its view `root`: the place it was shown in is gone.
    pub fn unmount(&self, root: u64) {
        self.states.borrow_mut().remove(&root);
        self.running.unmount(root);
    }
}

/// What holds an extension's instance, for as long as it is kept.
pub(super) struct Hold {
    shell: Shell,
    name: &'static str,
    instance: Rc<Instance>,
}

impl Hold {
    pub fn instance(&self) -> &Rc<Instance> {
        &self.instance
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let left = self.instance.holds.get() - 1;
        self.instance.holds.set(left);
        if left > 0 {
            return;
        }
        // (A shell gone has let go of its instances with it.)
        let Some(kept) = self.shell.kept.try_with(Rc::clone) else {
            return;
        };
        let mut instances = kept.instances.borrow_mut();
        let this = (instances.get(self.name)).is_some_and(|kept| Rc::ptr_eq(kept, &self.instance));
        if this {
            instances.remove(self.name);
        }
        drop(instances);
        self.instance.owner.cleanup();
    }
}

impl Shell {
    /// A hold on `extension`'s instance: the one running, or one made for
    /// it.
    pub(super) fn hold(&self, extension: &Arc<Extension>) -> Result<Hold, String> {
        let kept = self.kept();
        let running = (kept.instances.borrow().get(extension.name))
            .filter(|instance| !instance.running.stopped())
            .cloned();
        let instance = match running {
            Some(instance) => instance,
            None => {
                let instance = self.instantiate(extension)?;
                (kept.instances.borrow_mut()).insert(extension.name, instance.clone());
                instance
            }
        };
        Ok(self.held(extension.name, instance))
    }

    /// A hold on `instance`, of the extension `name`.
    fn held(&self, name: &'static str, instance: Rc<Instance>) -> Hold {
        instance.holds.set(instance.holds.get() + 1);
        Hold {
            shell: *self,
            name,
            instance,
        }
    }

    /// The state of a new pane of `extension`, made in its instance on
    /// `file` where nobody types (`Extension::created_on`).
    pub(super) fn created_on(
        &self,
        extension: &Arc<Extension>,
        file: Option<std::path::PathBuf>,
        directory: &std::path::Path,
    ) -> Result<Option<String>, String> {
        let held = self.hold(extension)?;
        extension.created_on(&held.instance().running, file, directory)
    }

    /// The state of a new pane of `extension`, made in its instance from
    /// what the command line gave (`Extension::created_from`).
    pub(super) fn created_from(
        &self,
        extension: &Arc<Extension>,
        given: &mut crate::plugin::Given,
    ) -> Result<Option<String>, String> {
        let held = self.hold(extension)?;
        extension.created_from(&held.instance().running, given)
    }

    /// Whether the extension `name` has an instance running.
    pub fn running(&self, name: &str) -> bool {
        self.kept().instances.borrow().contains_key(name)
    }

    /// Has the next to ask for `name`'s instance given another: the one
    /// there is left to what holds it (an extension read again).
    pub(super) fn forget_instance(&self, name: &str) {
        self.kept().instances.borrow_mut().remove(name);
    }

    /// `extension` in an instance of its own, given all the shell lends
    /// an extension, which follows the page.
    fn instantiate(&self, extension: &Arc<Extension>) -> Result<Rc<Instance>, String> {
        let kept = self.kept();
        let states: States = Rc::default();
        // What holds it while its jobs run, by their numbers; the instance
        // they hold, once it is made.
        let (shell, name) = (*self, extension.name);
        let this: Rc<std::cell::OnceCell<std::rc::Weak<Instance>>> = Rc::default();
        let jobs: Rc<RefCell<HashMap<u64, Hold>>> = Rc::default();
        let ending = jobs.clone();
        let made = this.clone();
        let told = states.clone();
        let asks = Asks {
            open_url: Some(kept.open_url.clone()),
            set_state: Some(Rc::new(move |view, state| {
                let told = told.borrow().get(&view).cloned();
                if let Some(told) = told {
                    told(state);
                }
            })),
            theme: Some(self.theme_asks()),
            sessions: Some(self.session_asks()),
            modal: Some(self.modal_asks(Some(extension.clone()))),
            workspace: Some(self.workspace_asks()),
            jobs: Some(JobAsks {
                began: Rc::new(move |id| {
                    let instance = this.get().and_then(std::rc::Weak::upgrade);
                    if let Some(instance) = instance {
                        let held = shell.held(name, instance);
                        jobs.borrow_mut().insert(id, held);
                    }
                }),
                ended: Rc::new(move |id| {
                    // (Taken out before it is let go of: its instance may go
                    // with it.)
                    let held = ending.borrow_mut().remove(&id);
                    drop(held);
                }),
            }),
            provided: Some(self.provided_asks()),
            agent_program: kept.agent_program.clone(),
        };
        // (The shell's, not that of whatever asked first: the instance
        // outlives it.)
        let owner = kept.owner.child();
        let failed = owner.with(Failure::new);
        let running = match extension.instantiate(asks, kept.wake.clone(), failed) {
            Ok(running) => Rc::new(running),
            Err(error) => {
                owner.cleanup();
                return Err(error);
            }
        };
        owner.with(|| running.follow());
        let instance = Rc::new(Instance {
            running,
            failed,
            owner,
            holds: Cell::new(0),
            states,
        });
        let _ = made.set(Rc::downgrade(&instance));
        Ok(instance)
    }
}
