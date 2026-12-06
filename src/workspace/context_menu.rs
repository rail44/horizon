//! A pane's context menu: what a right-click in it offers. The commands
//! are the pane's view's and the shell's for a pane; one that cannot run
//! now is left out. The pane the menu is of is made the cursor's when an
//! item is chosen, so the command acts on it, and a session is ended only
//! once asked.

use horizon_components::{ContextMenu, MenuItem};
use horizon_ui::{Accessor, Callback, Component, El, Keyed};
use horizon_workspace::PaneId;

use super::{Shell, commands::Listed};

/// A context menu that is open: the pane it is of, and where the pointer
/// was, in page pixels. Another opening is another menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct State {
    /// What tells one opening from another.
    asked: u64,
    pub pane: PaneId,
    pub at: (f32, f32),
}

impl Keyed for State {
    type Key = u64;

    fn key(&self) -> u64 {
        self.asked
    }
}

impl Shell {
    /// Opens the context menu of `pane` where the pointer was.
    pub(super) fn open_context_menu(&self, pane: PaneId, x: f32, y: f32) {
        let kept = self.kept();
        let asked = kept.context_menu_asked.get() + 1;
        kept.context_menu_asked.set(asked);
        self.set_context_menu.set(Some(State {
            asked,
            pane,
            at: (x, y),
        }));
    }

    /// Shuts the context menu, the keys back where they were.
    pub(super) fn close_context_menu(&self) {
        if self.context_menu.with_untracked(Option::is_some) {
            self.set_context_menu.set(None);
            self.focus_active();
        }
    }
}

/// The menu `state` says, over the workspace.
pub(super) fn view(shell: Shell, state: State) -> El {
    let pane = state.pane;
    let commands: Accessor<Vec<Listed>> = Accessor::from(move || shell.menu_commands(pane));
    let items = Accessor::from(move || {
        (commands.get().into_iter())
            .map(|command| MenuItem {
                label: command.title,
                key: None,
                danger: command.destructive,
            })
            .collect::<Vec<_>>()
    });
    ContextMenu {
        items,
        at: state.at,
        within: Some(shell.root),
        on_select: Callback::new(move |index: usize| {
            shell.run_menu_command(pane, index);
        }),
        on_close: Callback::new(move |()| shell.close_context_menu()),
    }
    .view()
}
