//! The palette: the commands, narrowed by what is typed, the chosen one
//! run with Enter. The commands of the plugin the cursor's pane shows
//! come first, then the shell's own.

use horizon_components::{Picker, PickerRow};
use horizon_ui::{Callback, Component, El};
use horizon_workspace::Workspace;

use super::commands::Listed;
use super::{Shell, styles};

/// The commands that match `query`, in the palette's order: by a
/// command's title, its description, or what the shell sorts it under.
fn matching(shell: Shell, query: &str) -> Vec<Listed> {
    let query = query.trim().to_ascii_lowercase();
    let holds = |text: &str| text.to_ascii_lowercase().contains(&query);
    (shell.commands().into_iter())
        .filter(|command| {
            query.is_empty()
                || holds(&command.title)
                || holds(&command.description)
                || (command.category).is_some_and(|category| holds(&format!("{category:?}")))
        })
        .collect()
}

pub(super) fn view(shell: Shell) -> El {
    let rows = move |query: String| {
        // What a command can do follows the model.
        shell.model.track();
        (matching(shell, &query).into_iter())
            .map(|entry| PickerRow {
                name: entry.title.to_string(),
                about: entry.description.to_string(),
                danger: entry.destructive,
                disabled: !entry.enabled,
                value: entry,
            })
            .collect()
    };
    // A command is run on the mode's cursor, and the mode ends with it,
    // unless what it did was to open another list.
    let picked = move |entry: Listed| {
        shell.set_modal.set(None);
        shell.run(&entry);
        if shell.modal.get_untracked().is_none() {
            shell.change(Workspace::exit_workspace_mode);
        }
    };
    Picker {
        rows: Callback::new(rows),
        on_pick: Callback::new(picked),
        enter: "run".to_string(),
        prompt: "Search...".into(),
        nothing: None,
        escape: ("close".to_string(), None),
    }
    .view()
    .class(styles::PICKER)
}
