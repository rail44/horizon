//! The question before a pane's session is ended from its context menu,
//! over the workspace: the same one a session's row in the list asks.

use horizon_components::{AlertDialog, Dialog};
use horizon_ui::{Callback, Component, El};
use horizon_workspace::SessionId;

use super::{Shell, styles};

/// Asks whether to end `session`.
pub(super) fn view(shell: Shell, session: SessionId) -> El {
    let title = shell.model.with_untracked(|model| {
        (model.session_summaries().into_iter())
            .find(|summary| summary.id == session)
            .map_or_else(|| "this session".to_string(), |summary| summary.title)
    });
    let alert = AlertDialog {
        title: format!("Terminate “{title}”?").into(),
        description: "It ends what runs in it.".into(),
        action: "Terminate".into(),
        action_key: Some("y".to_string()),
        cancel: "Keep".into(),
        danger: true,
        on_action: Callback::new(move |()| {
            shell.set_modal.set(None);
            shell.terminate_session(session);
            shell.focus_active();
        }),
        on_cancel: Callback::new(move |()| {
            shell.set_modal.set(None);
            shell.focus_active();
        }),
    };
    Dialog {
        content: alert.view(),
        on_dismiss: Callback::new(move |()| {
            shell.set_modal.set(None);
            shell.focus_active();
        }),
    }
    .class(styles::OVER_WORKSPACE)
}
