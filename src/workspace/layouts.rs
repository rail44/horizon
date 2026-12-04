//! The layouts of the configuration (`[layouts.<name>]`,
//! `docs/workspace-layout-design.md`): the list to choose one from, and
//! putting the workspace in one -- by the `Apply Layout…` command, and in
//! `startup_layout` once the extensions are read.

use horizon_components::{Picker, PickerRow};
use horizon_config::{Layout, LayoutAxis};
use horizon_ui::{Callback, Component, El};
use horizon_workspace::{Arrangement, SplitAxis};

use super::{Shell, styles};
use crate::plugin::{Given, Plugin};
use crate::terminal::plugin::TerminalPlugin;

impl Shell {
    /// The names of the configuration's layouts, in order.
    fn layout_names(&self) -> Vec<String> {
        self.kept()
            .config
            .borrow()
            .layouts
            .keys()
            .cloned()
            .collect()
    }

    /// Puts the workspace in the configuration's layout `name`. What is
    /// not done is said on stderr, as a command that fails is.
    pub fn apply_layout(&self, name: &str) {
        let layout = self.kept().config.borrow().layout(name);
        let arrangement = layout.and_then(|layout| self.arrangement_of(&layout));
        match arrangement {
            // The model, and the keys given once the page is free: this may
            // be asked while the page is laid out, as the extensions
            // arrive, when no pane's view can be made.
            Ok(arrangement) => {
                self.set_model
                    .update(|model| _ = model.arrange(&arrangement));
                let shell = *self;
                horizon_ui::spawn(async move {
                    shell.reconcile();
                    shell.focus_active();
                });
            }
            Err(error) => eprintln!("horizon: {error}"),
        }
    }

    /// Puts the workspace in `startup_layout`, the first time the
    /// extensions are read: a layout's views may be theirs.
    pub(super) fn apply_startup_layout(&self) {
        let kept = self.kept();
        if kept.startup_layout_applied.replace(true) {
            return;
        }
        let name = kept.config.borrow().startup_layout.clone();
        if let Some(name) = name {
            self.apply_layout(&name);
        }
    }

    /// `layout` with its views made, each as `horizon new <name>
    /// <arguments>` makes it, from where the cursor's session works.
    fn arrangement_of(&self, layout: &Layout) -> Result<Arrangement, String> {
        Ok(match layout {
            Layout::View { name, arguments } => {
                let hosting = self
                    .extension(crate::extension::view_named(name).0)
                    .is_some_and(|extension| super::hosted::hosts(&extension));
                if name == TerminalPlugin::NAME || hosting {
                    return Err(format!(
                        "a layout's views hold no session: `{name}` is not one"
                    ));
                }
                let given = Given {
                    arguments: arguments.clone(),
                    directory: self.working_directory(),
                    ..Given::default()
                };
                let made = match super::plugins::created(name, given.clone()) {
                    Some(made) => made?,
                    None => self.created_by_extension(name, given)?,
                };
                Arrangement::View(made)
            }
            Layout::Workspace => Arrangement::Workspace,
            Layout::Split { axis, children } => Arrangement::Split {
                axis: match axis {
                    LayoutAxis::Horizontal => SplitAxis::Horizontal,
                    LayoutAxis::Vertical => SplitAxis::Vertical,
                },
                children: (children.iter())
                    .map(|(weight, child)| Ok((*weight, self.arrangement_of(child)?)))
                    .collect::<Result<_, String>>()?,
            },
            Layout::Tabs(tabs) => Arrangement::Tabs(
                (tabs.iter())
                    .map(|tab| self.arrangement_of(tab))
                    .collect::<Result<_, String>>()?,
            ),
        })
    }
}

/// The list of the configuration's layouts, one chosen to put the
/// workspace in.
pub(super) fn view(shell: Shell) -> El {
    let rows = move |query: String| {
        let query = query.trim().to_ascii_lowercase();
        (shell.layout_names().into_iter())
            .filter(|name| query.is_empty() || name.to_ascii_lowercase().contains(&query))
            .map(|name| PickerRow {
                value: name.clone(),
                name,
                about: String::new(),
                danger: false,
                disabled: false,
            })
            .collect()
    };
    let picked = move |name: String| {
        shell.set_modal.set(None);
        shell.apply_layout(&name);
    };
    Picker {
        rows: Callback::new(rows),
        on_pick: Callback::new(picked),
        enter: "apply".to_string(),
        prompt: "Search...".into(),
        nothing: None,
        escape: ("close".to_string(), None),
    }
    .view()
    .class(styles::PICKER)
}
