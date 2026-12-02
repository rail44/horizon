//! The terminal as a plugin: a view of the session it is given, and the
//! clipboard's commands for it, which the view declares.

use std::rc::Rc;

use horizon_terminal_core::TerminalCommand;
use horizon_theme_css::TerminalLook;
use horizon_ui::commands::Command;
use horizon_ui::{Accessor, El, request_paste};

use super::{OpenLink, Session, Terminal, TerminalView, build};
use crate::plugin::{Plugin, Running, SessionPlugin};
use crate::terminald::Terminald;

pub struct TerminalPlugin {
    /// The session the pane shows, which the shell keeps.
    pub session: Rc<Session>,
    pub look: Accessor<TerminalLook>,
    pub open_link: Option<OpenLink>,
}

impl TerminalPlugin {
    /// The pane's view, with the clipboard's commands for it, and the
    /// view's own state, for whatever looks at what the view shows (the
    /// tests, the measurements).
    pub fn view_keeping(self) -> (El, Terminal) {
        let session = self.session.clone();
        let (view, terminal) = build(TerminalView {
            session: self.session,
            look: self.look,
            open_link: self.open_link,
        });
        let view = view.commands(vec![
            Command::new(
                "copy-terminal-selection",
                "Copy Terminal Selection",
                move || {
                    session.copy_selection();
                },
            )
            .description("Copy the active terminal's selection to the clipboard."),
            // (The clipboard's text arrives as a paste, at the view with
            // the keys.)
            Command::new("paste-into-terminal", "Paste into Terminal", request_paste)
                .description("Paste the clipboard's text into the active terminal."),
        ]);
        (view, terminal)
    }
}

impl Plugin for TerminalPlugin {
    const NAME: &'static str = "terminal";
    const TITLE: &'static str = "Terminal";
    type State = ();

    fn create(given: crate::plugin::Given) -> Result<(), String> {
        given.done()
    }
}

impl SessionPlugin for TerminalPlugin {
    const KIND: horizon_workspace::SessionKind = horizon_workspace::SessionKind::Terminal;
    type Session = Session;
    type Runtime = Terminald;

    fn begin(given: crate::plugin::Given) -> Result<crate::plugin::Begins, String> {
        given.done()?;
        Ok(crate::plugin::Begins::default())
    }

    fn running(runtime: &Terminald) -> Result<Vec<Running>, String> {
        let running = runtime.handle().terminal_list()?;
        Ok((running.iter())
            .map(|terminal| Running {
                session: horizon_workspace::SessionId::from_uuid(terminal.session_id),
                directory: None,
                parent: None,
            })
            .collect())
    }

    fn end(session: &Session) {
        session.send(TerminalCommand::Shutdown);
    }
}
