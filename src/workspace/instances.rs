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

use horizon_workspace::PaneId;

use super::Shell;
use crate::extension::{Extension, Running};
use crate::plugin_host::{Asks, Failure, JobAsks};

/// Where each of an instance's views of a pane is, by the view's root: the
/// pane, and what is told the state the view says.
type Panes = Rc<RefCell<HashMap<u64, (PaneId, Rc<dyn Fn(String)>)>>>;

/// What holds an instance while its jobs run, by their numbers.
type Jobs = Rc<RefCell<HashMap<u64, Hold>>>;

/// Each extension's instance, by its name: the one running, while
/// something holds it.
#[derive(Default)]
pub(super) struct Instances {
    by_name: RefCell<HashMap<&'static str, Rc<Instance>>>,
}

/// An extension's instance, and what holds it.
pub(super) struct Instance {
    pub running: Rc<Running>,
    /// What it said if it trapped.
    pub failed: Failure,
    /// What its work beside the page's is made under.
    owner: Owner,
    holds: Cell<usize>,
    /// Where each of its views of a pane is, by the view's root.
    panes: Panes,
    /// What holds it while its jobs run, by their numbers.
    jobs: Jobs,
}

impl Instance {
    /// Its view `root` is in `pane`, which is told the state the view
    /// says.
    pub fn shown_in(&self, root: u64, pane: PaneId, told: impl Fn(String) + 'static) {
        self.panes.borrow_mut().insert(root, (pane, Rc::new(told)));
    }

    /// Lets go of its view `root`: the place it was shown in is gone.
    pub fn unmount(&self, root: u64) {
        self.panes.borrow_mut().remove(&root);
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

    /// The extension's name.
    pub fn of(&self) -> &'static str {
        self.name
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
        let mut instances = kept.instances.by_name.borrow_mut();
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
        let running = (kept.instances.by_name.borrow().get(extension.name))
            .filter(|instance| !instance.running.stopped())
            .cloned();
        let instance = match running {
            Some(instance) => instance,
            None => {
                let instance = self.instantiate(extension)?;
                (kept.instances.by_name.borrow_mut()).insert(extension.name, instance.clone());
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

    /// The state of a new pane of `extension`'s view `view`, made in its
    /// instance on `file` where nobody types (`Extension::created_on`).
    pub(super) fn created_on(
        &self,
        extension: &Arc<Extension>,
        view: &str,
        file: Option<std::path::PathBuf>,
        directory: &std::path::Path,
    ) -> Result<Option<String>, String> {
        let held = self.hold(extension)?;
        extension.created_on(view, &held.instance().running, file, directory)
    }

    /// The state of a new pane of `extension`'s view `view`, made in its
    /// instance from what the command line gave (`Extension::created_from`).
    pub(super) fn created_from(
        &self,
        extension: &Arc<Extension>,
        view: &str,
        given: &mut crate::plugin::Given,
    ) -> Result<Option<String>, String> {
        let held = self.hold(extension)?;
        extension.created_from(view, &held.instance().running, given)
    }

    /// Whether the extension `name` has an instance running.
    pub fn running(&self, name: &str) -> bool {
        self.kept().instances.by_name.borrow().contains_key(name)
    }

    /// Has the next to ask for `name`'s instance given another: the one
    /// there is left to what holds it (an extension read again).
    pub(super) fn forget_instance(&self, name: &str) {
        self.kept().instances.by_name.borrow_mut().remove(name);
    }

    /// [`forget_instance`](Self::forget_instance), its jobs let go of too:
    /// they hold it no longer.
    pub(super) fn stop_instance(&self, name: &str) {
        let instance = self.kept().instances.by_name.borrow_mut().remove(name);
        let jobs = instance.map(|instance| std::mem::take(&mut *instance.jobs.borrow_mut()));
        drop(jobs);
    }

    /// `extension` in an instance of its own, given all the shell lends
    /// an extension, which follows the page.
    fn instantiate(&self, extension: &Arc<Extension>) -> Result<Rc<Instance>, String> {
        let kept = self.kept();
        let panes: Panes = Rc::default();
        // What holds it while its jobs run, by their numbers; the instance
        // they hold, once it is made.
        let (shell, name) = (*self, extension.name);
        let this: Rc<std::cell::OnceCell<std::rc::Weak<Instance>>> = Rc::default();
        let jobs = Jobs::default();
        let (beginning, ending) = (jobs.clone(), jobs.clone());
        let made = this.clone();
        let told = panes.clone();
        let asking = panes.clone();
        let shown = extension.clone();
        let asks = Asks {
            open_url: Some(kept.open_url.clone()),
            open_file: Some(Rc::new(move |path: &str| {
                shell.open_file(std::path::Path::new(path));
            })),
            set_state: Some(Rc::new(move |view, state| {
                let told = told.borrow().get(&view).map(|(_, told)| told.clone());
                if let Some(told) = told {
                    told(state);
                }
            })),
            show: Some(Rc::new(move |show| {
                let from = (show.asking)
                    .and_then(|root| asking.borrow().get(&root).map(|(pane, _)| *pane));
                shell.show_view(&shown, show, from);
            })),
            // (What is the workspace's own is given as its manifest says.)
            theme: extension.governs.theme.then(|| self.theme_asks()),
            settings: Some(self.settings_asks(extension.name)),
            sessions: Some(self.session_asks(extension.name, extension.governs.sessions)),
            modal: Some(self.modal_asks(Some(extension.clone()))),
            workspace: extension.governs.workspace.then(|| self.workspace_asks()),
            jobs: Some(JobAsks {
                began: Rc::new(move |id| {
                    // (A job of one disabled since does not keep it.)
                    let instance = (this.get().and_then(std::rc::Weak::upgrade))
                        .filter(|_| shell.extension(name).is_some());
                    if let Some(instance) = instance {
                        let held = shell.held(name, instance);
                        beginning.borrow_mut().insert(id, held);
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
            finder: Some(self.finder_asks(extension.name)),
            // (What starts Horizon's own agent and its MCP servers, and
            // what starts the processes it asks for, for one that starts
            // programs.)
            agent_program: (kept.agent_program.clone()).filter(|_| extension.reaches.start),
            starter: (kept.starter.clone()).filter(|_| extension.reaches.start),
            permits: Some(self.permit_asks(extension)),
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
            panes,
            jobs,
        });
        let _ = made.set(Rc::downgrade(&instance));
        Ok(instance)
    }
}
