//! What is shown over the workspace: a sheet in the middle of it, with
//! the keys. A press outside the sheet leaves it, and so does Escape that
//! what is in it did not take; the keys then go back to the pane that
//! had them.
//!
//! The sheet is a dialog (`horizon_components::Dialog`), as one in a pane
//! is: what is in it says how large it is, and draws no frame.

use std::rc::Rc;
use std::sync::Arc;

use horizon_components::Dialog;
use horizon_ui::effect;
use horizon_ui::keys::Key;
use horizon_ui::{Callback, Component, El, el};

use super::{Modal, Over, Shell, styles};
use crate::extension::Extension;
use crate::plugin_host::ModalAsks;

pub(super) fn view(shell: Shell, inside: impl Component) -> El {
    let close = move || {
        shell.set_modal.set(None);
        shell.focus_active();
    };
    let sheet = el("div")
        .class(styles::SHEET)
        // (Every key is the sheet's: the status bar says none of what is
        // under it.)
        .keys_alone(vec![Key::new("esc", "close", close)])
        .child(inside);
    Dialog {
        content: sheet,
        on_dismiss: Callback::new(move |()| close()),
    }
    .class(styles::OVER_WORKSPACE)
}

/// Has an extension's view over the workspace (`horizon:ui/modal`) taken
/// out of its sheet, and its extension told, by whatever takes its place
/// there or leaves. The view is the extension's: the sheet is made
/// around it and removed from around it, and the view itself is neither
/// made nor removed here.
pub(super) fn follow_extensions(shell: Shell) {
    effect(move |_| {
        let now = shell.modal.get();
        let kept = shell.kept();
        let mut over = kept.over.borrow_mut();
        if (over.as_ref()).is_some_and(|over| now != Some(Modal::Extension(over.asked)))
            && let Some(over) = over.take()
        {
            over.gone();
        }
    });
}

impl Over {
    /// Whether it is a view of the extension `name`.
    pub(super) fn is_of(&self, name: &str) -> bool {
        self.held.as_ref().is_some_and(|held| held.of() == name)
    }

    /// Takes the view out of the sheet, the sheet away, and says so.
    fn gone(self) {
        self.view.detach();
        self.sheet.remove();
        self.there.set(false);
    }
}

impl Shell {
    /// What this shell does to put an extension's view over the workspace:
    /// `by`'s instance is held while it is there.
    pub(super) fn modal_asks(&self, by: Option<Arc<Extension>>) -> ModalAsks {
        let shell = *self;
        ModalAsks {
            open: Rc::new(move |node, there| {
                let kept = shell.kept();
                let asked = kept.over_asked.get() + 1;
                kept.over_asked.set(asked);
                let view = El(node);
                let sheet = self::view(shell, view);
                let held = (by.as_ref()).and_then(|by| shell.hold(by).ok());
                let before = kept.over.replace(Some(Over {
                    asked,
                    held,
                    view,
                    sheet,
                    there,
                }));
                if let Some(before) = before {
                    before.gone();
                }
                shell.root.child(sheet);
                shell.open(Modal::Extension(asked));
                view.focus_within();
            }),
            close: Rc::new(move |node| {
                // (An extension let go of as the shell itself goes asks
                // this of a shell that is gone.)
                let Some(kept) = shell.kept.try_with(Rc::clone) else {
                    return;
                };
                let there = (kept.over.borrow().as_ref()).is_some_and(|over| over.view.0 == node);
                if there {
                    shell.set_modal.set(None);
                    shell.focus_active();
                }
            }),
        }
    }
}
