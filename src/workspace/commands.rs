//! The commands this shell carries out, of `horizon-workspace`'s command
//! model: the palette and the mode's keys are bindings to them.

use std::path::Path;
use std::sync::Arc;

use horizon_workspace::commands::{CommandCategory, CommandId, CommandState, command_entries};
use horizon_workspace::types::TabGroupId;
use horizon_workspace::{CloseCursorOutcome, PaneId, Side, Workspace};

use super::{Modal, Placement, Shell};
use crate::extension::{Extension, Running};

/// Says that an extension's own command was not carried out, or stopped.
fn command_failed(command: &str, error: &str) {
    eprintln!("horizon: the command `{command}`: {error}");
}

/// A command there is now, whoever carries it out: what the palette lists,
/// a key binding names and the command line asks for.
#[derive(Clone, Debug)]
pub(super) struct Listed {
    /// Its stable kebab-case id.
    pub name: String,
    pub title: String,
    pub description: String,
    /// What the shell sorts its own under.
    pub category: Option<CommandCategory>,
    pub destructive: bool,
    /// Whether it can be carried out now.
    pub enabled: bool,
    by: By,
}

/// Who carries a command out.
#[derive(Clone, Copy, Debug)]
enum By {
    Shell(CommandId),
    /// The plugin the cursor's pane shows.
    Pane,
    /// The extension of this name, for itself.
    Extension(&'static str),
}

/// The shell's commands a pane's context menu offers, in the palette's
/// order: the ones that act on a pane, not on the workspace or the shell.
const MENU_COMMANDS: [CommandId; 8] = [
    CommandId::SplitRight,
    CommandId::SplitDown,
    CommandId::SplitLeft,
    CommandId::SplitUp,
    CommandId::CloseActivePane,
    CommandId::MoveToTab,
    CommandId::OpenTerminalInSessionDirectory,
    CommandId::TerminateActiveSession,
];

impl Shell {
    /// Every command there is now, in the order the palette lists them:
    /// those of the plugin the cursor's pane shows, then the shell's own,
    /// then each extension's own.
    pub(super) fn commands(&self) -> Vec<Listed> {
        let pane = self.model.with_untracked(Workspace::cursor_pane_id);
        let shown = pane.and_then(|pane| self.view_of(pane)?.plugin);
        let of_pane = shown.into_iter().flat_map(|shown| {
            (shown.declared().into_iter()).map(|command| Listed {
                name: command.name,
                title: command.title,
                description: command.description,
                category: None,
                destructive: command.destructive,
                enabled: true,
                by: By::Pane,
            })
        });
        let own = (command_entries(self.command_state()).into_iter()).map(|entry| Listed {
            name: entry.spec.name.to_string(),
            title: entry.spec.title.to_string(),
            description: entry.spec.description.to_string(),
            category: Some(entry.spec.category),
            destructive: entry.spec.destructive,
            enabled: entry.enabled,
            by: By::Shell(entry.spec.id),
        });
        let extensions = self.extensions();
        // (One that takes arguments is asked for with them, not listed.)
        let of_extensions = extensions.iter().flat_map(|extension| {
            (extension.commands.iter())
                .filter(|command| command.parameters.is_empty())
                .map(|command| Listed {
                    name: command.name.to_string(),
                    title: command.title.to_string(),
                    description: command.description.to_string(),
                    category: None,
                    destructive: command.destructive,
                    enabled: true,
                    by: By::Extension(extension.name),
                })
        });
        of_pane.chain(own).chain(of_extensions).collect()
    }

    /// The command `name` names now. One of the shell's is found before
    /// one of the same name the cursor's pane has.
    pub(super) fn command(&self, name: &str) -> Option<Listed> {
        let mut named: Vec<Listed> = (self.commands().into_iter())
            .filter(|command| command.name == name)
            .collect();
        let own = named
            .iter()
            .position(|command| matches!(command.by, By::Shell(_)));
        (!named.is_empty()).then(|| named.swap_remove(own.unwrap_or(0)))
    }

    /// What a right-click in `pane` offers: the commands its view declares,
    /// then the shell's that act on a pane, with those that cannot run now
    /// left out. (Not the palette's list: another extension's own command
    /// is not the pane's.)
    pub(super) fn menu_commands(&self, pane: PaneId) -> Vec<Listed> {
        let shown = self.view_of(pane).and_then(|view| view.plugin);
        let of_pane = shown.into_iter().flat_map(|shown| {
            (shown.declared().into_iter()).map(|command| Listed {
                name: command.name,
                title: command.title,
                description: command.description,
                category: None,
                destructive: command.destructive,
                enabled: true,
                by: By::Pane,
            })
        });
        // (A pane alone in its tab has nowhere to move to.)
        let alone = self
            .model
            .with_untracked(|model| model.tab_panes(pane).len() == 1);
        let own = (command_entries(self.command_state_of(pane)).into_iter())
            .filter(|entry| MENU_COMMANDS.contains(&entry.spec.id))
            .filter(|entry| entry.enabled)
            .filter(|entry| !(alone && entry.spec.id == CommandId::MoveToTab))
            .map(|entry| Listed {
                name: entry.spec.name.to_string(),
                title: entry.spec.title.to_string(),
                description: entry.spec.description.to_string(),
                category: Some(entry.spec.category),
                destructive: entry.spec.destructive,
                enabled: entry.enabled,
                by: By::Shell(entry.spec.id),
            });
        of_pane.chain(own).collect()
    }

    /// Carries out the context menu's item `index` for `pane`: the pane is
    /// made the cursor's first, out of workspace mode, so the command acts
    /// on it. A session is ended only once asked. `false` where there is no
    /// such item now.
    pub(super) fn run_menu_command(&self, pane: PaneId, index: usize) -> bool {
        let Some(command) = self.menu_commands(pane).into_iter().nth(index) else {
            return false;
        };
        self.set_context_menu.set(None);
        self.model_changed(|model| {
            model.exit_workspace_mode();
            model.activate_pane(pane);
        });
        match command.by {
            By::Shell(CommandId::TerminateActiveSession) => {
                let session = self
                    .model
                    .with_untracked(|model| model.pane_session_id(pane));
                match session {
                    Some(session) => {
                        self.open(Modal::Terminate(session));
                        true
                    }
                    None => false,
                }
            }
            _ => {
                self.run(&command);
                self.focus_active();
                true
            }
        }
    }

    /// Carries a command out; `false` where whoever would is gone.
    pub(super) fn run(&self, command: &Listed) -> bool {
        match command.by {
            By::Shell(id) => {
                self.execute(id);
                true
            }
            By::Pane => self.execute_plugin(&command.name),
            By::Extension(extension) => match self.extension(extension) {
                Some(extension) => {
                    self.run_extension_command(&extension, &command.name);
                    true
                }
                None => false,
            },
        }
    }

    /// Carries out an extension's own command, in its instance.
    fn run_extension_command(&self, extension: &Arc<Extension>, command: &str) {
        let named = (extension.commands.iter()).find(|listed| listed.name == command);
        if let Some(named) = named {
            let name = named.name;
            self.run_extension_command_with(extension, name, Vec::new(), move |answer| {
                if let Err(error) = answer {
                    command_failed(name, &error);
                }
            });
        }
    }

    /// [`Shell::run_extension_command`], given its arguments as WAVE text:
    /// `answered` hears what it answers, or why it was not carried out.
    /// The instance is held until it has answered.
    pub(super) fn run_extension_command_with(
        &self,
        extension: &Arc<Extension>,
        command: &'static str,
        args: Vec<String>,
        answered: impl FnOnce(Result<String, String>) + 'static,
    ) {
        let held = match self.hold(extension) {
            Ok(held) => held,
            Err(error) => return answered(Err(error)),
        };
        let instance = held.instance().clone();
        let failed = instance.failed;
        extension.run_command(&instance.running, command, &args, move |answer| {
            // What it said if it stopped is why it did not answer.
            let answer = answer.map_err(|error| failed.said.get_untracked().unwrap_or(error));
            // Told at once: whoever waits (the command line) is told by a
            // channel. The instance is let go of after its turn, which this
            // is in.
            answered(answer);
            horizon_ui::spawn(async move { drop(held) });
        });
    }

    /// Runs what `start` does in `extension`'s instance, as an extension's
    /// command (`command` names it when it fails), held while it does:
    /// what it puts over the workspace holds it after.
    pub(super) fn run_for_extension(
        &self,
        extension: &Arc<Extension>,
        command: &'static str,
        start: impl FnOnce(&Running) -> Result<(), String>,
    ) {
        let held = match self.hold(extension) {
            Ok(held) => held,
            Err(error) => return command_failed(command, &error),
        };
        let instance = held.instance();
        if let Err(error) = start(&instance.running) {
            let said = instance.failed.said.get_untracked();
            command_failed(command, &said.unwrap_or(error));
        }
    }

    /// Says on stderr, once for each name, that a chord the
    /// configuration binds names no command where it was pressed: a
    /// pane's commands are those its view declares, known only then.
    pub(super) fn say_named_nothing(&self, name: &str) {
        let kept = self.kept();
        if kept.said_unknown.borrow_mut().insert(name.to_string()) {
            eprintln!("horizon config: the keybinding to `{name}` names no command here");
        }
    }

    /// What the commands' availability is decided from.
    pub(super) fn command_state(&self) -> CommandState {
        self.model.with_untracked(|model| CommandState {
            tab_count: model.tab_count(),
            visible_pane_count: model.visible_panes().len(),
            has_active_session: model.active_session_id().is_some(),
            detached_session_count: model.detached_session_count(),
            has_active_session_directory: (model.active_session_id())
                .is_some_and(|session| model.session_directory(session).is_some()),
        })
    }

    /// [`command_state`](Self::command_state) as `pane` has it, for the
    /// commands a context menu offers on it.
    fn command_state_of(&self, pane: PaneId) -> CommandState {
        self.model.with_untracked(|model| CommandState {
            tab_count: model.tab_count(),
            visible_pane_count: model.visible_panes().len(),
            has_active_session: model.pane_session_id(pane).is_some(),
            detached_session_count: model.detached_session_count(),
            has_active_session_directory: (model.pane_session_id(pane))
                .is_some_and(|session| model.session_directory(session).is_some()),
        })
    }

    pub fn execute(&self, command: CommandId) {
        self.execute_with_tab_group(command, None);
    }

    pub(super) fn execute_with_tab_group(&self, command: CommandId, group: Option<TabGroupId>) {
        let kept = self.kept();
        match command {
            CommandId::NewTab => self.place(group.map_or(Placement::NewTab, Placement::NewTabIn)),
            CommandId::SplitRight => self.place(Placement::Split(Side::Right)),
            CommandId::SplitDown => self.place(Placement::Split(Side::Down)),
            CommandId::SplitLeft => self.place(Placement::Split(Side::Left)),
            CommandId::SplitUp => self.place(Placement::Split(Side::Up)),
            CommandId::FocusNextPane => self.change(|model| model.focus_next()),
            CommandId::CloseActivePane => self.close_pane(),
            CommandId::CloseActiveTab => self.change(|model| {
                model.exit_workspace_mode();
                model.close_active_tab();
            }),
            // The session is the cursor's: ended before the mode, and the
            // cursor with it, is left.
            CommandId::TerminateActiveSession => {
                if let Some(session) = self.model.with_untracked(Workspace::cursor_session_id) {
                    self.terminate_session(session);
                }
                self.change(Workspace::exit_workspace_mode);
            }
            CommandId::TerminateAllDetachedSessions => self.change(|model| {
                for session in model.detached_session_summaries() {
                    model.terminate_session(session.id);
                }
            }),
            // A file that cannot be read leaves what is in use as it is.
            CommandId::ApplyLayout => self.open(Modal::Layouts),
            CommandId::ResetExtensions => _ = self.reset_extensions(None, |_| {}),
            CommandId::MoveToTab => self.open(Modal::MoveTo),
            CommandId::ReloadConfig => match kept.reload.as_ref().map(|reload| reload()) {
                Some(Ok(config)) => self.apply_config(&config),
                Some(Err(error)) => eprintln!("horizon config: reload failed: {error}"),
                None => {}
            },
            CommandId::ReloadTerminalRuntime => self.reload_terminal_runtime(),
            CommandId::IncreaseFontSize => self.step_font_size(1.),
            CommandId::DecreaseFontSize => self.step_font_size(-1.),
            CommandId::ResetFontSize => {
                let size = kept.configured_size.get();
                self.set_theme.update(|theme| theme.font_size = size);
            }
            CommandId::OpenTerminalInSessionDirectory => {
                let directory = self.model.with_untracked(|model| {
                    let session = model.active_session_id()?;
                    model.session_directory(session).map(Path::to_path_buf)
                });
                if let Some(directory) = directory {
                    self.open_terminal_in(directory);
                }
            }
        }
    }

    /// Closes the cursor's pane, or its tab when the pane is the tab's
    /// last. The sessions shown there go on: closing detaches them.
    pub(super) fn close_pane(&self) {
        self.change(|model| {
            if !matches!(model.close_cursor_pane_or_tab(), CloseCursorOutcome::Noop) {
                model.exit_workspace_mode();
            }
        });
    }
}
