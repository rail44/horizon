//! The view chooser: which view a new pane shows. A terminal, a session
//! of an extension that hosts them (the agent's), or a view of an
//! extension's (the board, the Markdown view, the wiki and the theme
//! settings are extensions the shell comes with); an extension that
//! makes its pane on a file has the file found next.

use horizon_components::{Picker, PickerRow};
use horizon_ui::{Callback, Component, El};
use horizon_workspace::{PluginPane, SessionKind};

use super::{Modal, Placement, Shell, styles};
use crate::extension::Extension;
use std::sync::Arc;

/// What a new pane shows.
enum Choice {
    Session(SessionKind),
    /// An extension's view of a pane, by its name.
    Extension(Arc<Extension>, &'static str),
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
    // commands only.)
    for extension in (extensions.into_iter()).filter(|extension| !super::hosted::hosts(extension)) {
        // (One made from a text the command line gives is made there.)
        for view in (extension.views.iter()).filter(|view| view.made_where_nobody_types()) {
            let choice = Choice::Extension(extension.clone(), view.name);
            choices.push((view.title.clone(), choice));
        }
    }
    let query = query.trim().to_ascii_lowercase();
    choices.retain(|(title, ..)| query.is_empty() || title.to_ascii_lowercase().contains(&query));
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
        {
            shell.set_modal.set(None);
            match choice {
                Choice::Session(kind) => shell.create(kind, placement),
                Choice::Extension(extension, view) if extension.file_asked_for(view).is_some() => {
                    shell.open(Modal::Finder(extension.name, view, placement));
                }
                // (Made from nothing a person is asked for: where the
                // pane was asked for, and what may be left out.)
                Choice::Extension(extension, view) => {
                    match shell.created_on(&extension, view, None, &shell.working_directory()) {
                        Ok(state) => shell.create_plugin(
                            PluginPane {
                                name: extension.view_name(view).to_string(),
                                title: (extension.view(Some(view))).map_or_else(
                                    || extension.title.clone(),
                                    |view| view.title.clone(),
                                ),
                                state: state
                                    .map_or(serde_json::Value::Null, serde_json::Value::String),
                            },
                            placement,
                        ),
                        Err(error) => {
                            eprintln!("horizon: {}: {error}", extension.name);
                            shell.focus_active();
                        }
                    }
                }
            }
        }
    };
    Picker {
        rows: Callback::new(rows),
        on_pick: Callback::new(picked),
        enter: "open".to_string(),
        prompt: "Search...".into(),
        nothing: None,
        escape: ("close".to_string(), None),
    }
    .view()
    .class(styles::PICKER)
}
