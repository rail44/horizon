//! The view chooser: which view a new pane shows. A terminal, a session
//! of an extension that hosts them (the agent's), or a view of an
//! extension's (the board, the Markdown view, the wiki and the theme
//! settings are extensions the shell comes with; the agent's settings
//! are a view of the extension that hosts its sessions); an extension
//! that makes its pane on a file has the file found next. The view that
//! lists the extensions is the shell's own (`manage_extensions`).

use horizon_components::PickerRow;
use horizon_ui::El;
use horizon_workspace::SessionKind;

use super::manage_extensions::ExtensionsPlugin;
use super::{Modal, Placement, Shell, picker, plugins};
use crate::extension::Extension;
use crate::plugin::Plugin;
use std::sync::Arc;

/// What a new pane shows.
enum Choice {
    Session(SessionKind),
    /// An extension's view of a pane, by its name.
    Extension(Arc<Extension>, &'static str),
    /// The view that lists the extensions.
    Extensions,
}

/// The views to choose from whose titles hold `query`.
fn matching(shell: Shell, query: &str) -> Vec<(String, Choice)> {
    let mut choices = vec![(
        "Terminal".to_string(),
        Choice::Session(SessionKind::Terminal),
    )];
    // A session of each extension that hosts them, by its title; its
    // pane is the session's.
    let extensions = shell.extensions();
    for extension in extensions
        .iter()
        .filter(|extension| super::hosted::hosts(extension))
    {
        let kind = SessionKind::hosted(extension.name);
        choices.push((extension.title.clone(), Choice::Session(kind)));
    }
    // Each view of a pane of each extension. (One with none is its
    // commands only.) The session's view of one that hosts them is
    // listed above, as a session.
    for extension in extensions {
        let hosts = super::hosted::hosts(&extension);
        // (One made from a text the command line gives is made there.)
        for view in (extension.views.iter())
            .filter(|view| view.made_where_nobody_types() && !(hosts && view.is_main()))
        {
            let choice = Choice::Extension(extension.clone(), view.name);
            choices.push((view.title.clone(), choice));
        }
    }
    choices.push((ExtensionsPlugin::TITLE.to_string(), Choice::Extensions));
    choices.retain(|(title, ..)| picker::holds(query, title));
    choices
}

/// The views a new pane can show, to pick one for `placement` from: in a
/// sheet over the workspace, or as what a workspace with no tab shows.
pub(super) fn view(shell: Shell, placement: Placement) -> El {
    let rows = move |query: String| {
        (matching(shell, &query).into_iter())
            .map(|(title, choice)| PickerRow {
                value: choice,
                name: title,
                about: String::new(),
                danger: false,
                disabled: false,
            })
            .collect()
    };
    let picked = move |choice: Choice| {
        shell.set_modal.set(None);
        match choice {
            Choice::Session(kind) => shell.create(kind, placement),
            Choice::Extensions => {
                shell.create_plugin(plugins::pane::<ExtensionsPlugin>(()), placement);
            }
            Choice::Extension(extension, view) if extension.file_asked_for(view).is_some() => {
                shell.open(Modal::Finder(extension.name, view, placement));
            }
            // (Made from nothing a person is asked for: where the pane was
            // asked for, and what may be left out.)
            Choice::Extension(extension, view) => {
                match shell.created_on(&extension, view, None, &shell.working_directory()) {
                    Ok(state) => shell
                        .create_plugin(plugins::extension_pane(&extension, view, state), placement),
                    Err(error) => {
                        eprintln!("horizon: {}: {error}", extension.name);
                        shell.focus_active();
                    }
                }
            }
        }
    };
    picker::view(rows, picked, "open")
}
