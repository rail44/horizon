//! `Reload Terminal Runtime`: the terminal runtime's sessions handed to its
//! next image (`docs/terminald-handover-design.md`), attached to again and
//! their panes drawn again. A workspace the reload leaves with no tab gets
//! one new terminal. The agent's child is started again with the window
//! instead.

use std::rc::Rc;

use horizon_shell_runtime::TerminalSessionHandle;
use horizon_ui::reactive_graph::traits::{Update, WithUntracked};
use horizon_workspace::{SessionId, SessionInventory, SessionKind, Workspace};
use uuid::Uuid;

use super::held::{inventory_of, take_in};
use super::{Reloading, Shell};
use crate::plugin::Running;
use crate::terminal::Session;
use crate::terminal::plugin::TerminalPlugin;

/// The sessions extensions host, with their kinds.
fn hosted_sessions(model: &Workspace) -> Vec<(SessionKind, SessionId)> {
    (model.session_summaries().iter())
        .filter(|session| matches!(session.kind, SessionKind::Hosted(_)))
        .map(|session| (session.kind, session.id))
        .collect()
}

impl Shell {
    /// Lets go of the views of the panes of `kind` and has the panes
    /// arranged again, which makes them anew. (Not here: this is also
    /// called after a layout, when no element can be made.)
    pub(super) fn remake_panes(&self, kind: SessionKind) {
        self.remake_panes_where(|of| of == kind);
    }

    /// [`Shell::remake_panes`] for every hosted kind.
    pub(super) fn remake_hosted_panes(&self) {
        self.remake_panes_where(|of| matches!(of, SessionKind::Hosted(_)));
    }

    fn remake_panes_where(&self, kind_of: impl Fn(SessionKind) -> bool) {
        let kept = self.kept();
        let panes: Vec<_> = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter(|id| {
                    let session = model.pane_session_id(*id);
                    session
                        .and_then(|session| model.session_kind(session))
                        .is_some_and(&kind_of)
                })
                .collect()
        });
        // (With none, nothing is arranged again.)
        if panes.is_empty() {
            return;
        }
        for id in panes {
            let view = kept.panes.borrow_mut().remove(&id);
            if let Some(view) = view {
                view.owner.cleanup();
                view.element.remove();
            }
        }
        self.set_rearranged
            .update(|times| *times = times.wrapping_add(1));
    }

    /// Lets go of one pane's view and has the panes arranged again, which
    /// makes it anew.
    pub(super) fn remake_pane(&self, pane: horizon_workspace::PaneId) {
        let view = self.kept().panes.borrow_mut().remove(&pane);
        if let Some(view) = view {
            view.owner.cleanup();
            view.element.remove();
        }
        self.set_rearranged
            .update(|times| *times = times.wrapping_add(1));
    }

    pub(super) fn reload_terminal_runtime(&self) {
        let kept = self.kept();
        let Some(reload) = kept.reload_terminals.clone() else {
            return;
        };
        if kept.reloading.get().is_some() {
            return;
        }
        kept.reloading.set(Some(Reloading::Terminals));
        // The panes keep their sessions until the new ones are attached: a
        // pane made in between would start a terminal of its own.
        self.in_background(
            move || reload(),
            |shell, attached| shell.terminals_reloaded(attached),
        );
    }

    fn terminals_reloaded(&self, attached: Result<Vec<(Uuid, TerminalSessionHandle)>, String>) {
        let kept = self.kept();
        let attached = match attached {
            Ok(attached) => attached,
            // The panes are drawn again on what the new connection has
            // of their sessions; the command can be given again.
            Err(error) => {
                eprintln!("failed to list terminal sessions: {error}");
                Vec::new()
            }
        };
        let running: Vec<Running> = (attached.iter())
            .map(|(session, _)| Running {
                session: SessionId::from_uuid(*session),
                directory: None,
                parent: None,
            })
            .collect();
        // The workspace goes by what the runtime runs now, as it does when
        // the shell opens. (The hosted sessions are as the workspace has
        // them: their hosts were not asked.)
        self.set_model.update(|model| {
            let hosted = hosted_sessions(model);
            let inventory =
                SessionInventory::new(inventory_of::<TerminalPlugin>(&running).chain(hosted));
            if let Err(error) = take_in(model, inventory, &running) {
                eprintln!("failed to bring the workspace to the terminal runtime: {error}");
            }
        });
        {
            let mut sessions = kept.sessions.borrow_mut();
            sessions.clear();
            for (session, handle) in attached {
                sessions.insert(
                    SessionId::from_uuid(session),
                    Rc::new(Session::attached(handle)),
                );
            }
        }
        kept.reloading.set(None);
        kept.refocus.set(true);
        self.set_model.update(|model| {
            if model.is_empty() {
                model.open_tab_with_new_session_activated(SessionKind::Terminal, true);
            }
        });
        self.remake_panes(SessionKind::Terminal);
    }
}
