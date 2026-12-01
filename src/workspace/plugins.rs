//! The plugins a pane can show: the commands each carries out, and a
//! pane's view of one made on the state the model keeps for the pane.

use std::rc::Rc;
use std::sync::Arc;

use horizon_ui::blitz_dom::NodeId;
use horizon_ui::commands::Declared;
use horizon_ui::{Accessor, Setter, effect, signal};
use horizon_ui::{Callback, El, el};

mod styles {
    horizon_ui::css_module! {"
    .extension { flex: 1; min-height: 0; display: flex; flex-direction: column;
                 background: var(--background); color: var(--text); }
    .extension > * { flex: 1; min-height: 0; }
    .extension > .failed { flex: none; padding: var(--u16); color: var(--danger);
                           font-size: var(--meta-size); line-height: var(--meta-line);
                           white-space: pre-wrap; }
"}
}

use horizon_workspace::{PaneId, PluginPane, SessionId};

use super::Shell;
use super::instances::Hold;
use crate::background::Background;
use crate::board::plugin::{
    BoardListPlugin, BoardThreadPlugin, ListAsked, ThreadAsked, ThreadState,
};
use crate::board::{list, thread};
use crate::extension::Extension;
use crate::plugin::{Given, Mounted, Plugin};
use crate::plugin_host::{Failure, ThemeAsks};
use crate::preview::{PreviewPlugin, Target};
use crate::terminal::plugin::TerminalPlugin;
use horizon_theme::seed::{ResolvedFallback, Seed};
use horizon_theme_css::Theme;

/// A plugin's command, as the palette lists it and a key binding names
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Listed {
    pub plugin: &'static str,
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub destructive: bool,
}

fn listed<P: Plugin>() -> Vec<Listed> {
    (P::commands().into_iter())
        .map(|command| Listed {
            plugin: P::NAME,
            name: command.name,
            title: command.title,
            description: command.description,
            destructive: command.destructive,
        })
        .collect()
}

thread_local! {
    /// The extensions this shell loaded: its own, and `config.toml`'s
    /// `extensions`.
    static EXTENSIONS: std::cell::RefCell<Vec<Arc<Extension>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Takes in the extensions a pane can show.
pub(super) fn take_in(extensions: Vec<Arc<Extension>>) {
    EXTENSIONS.with(|kept| *kept.borrow_mut() = extensions);
}

/// The extensions loaded.
pub(super) fn extensions() -> Vec<Arc<Extension>> {
    EXTENSIONS.with(|kept| kept.borrow().clone())
}

/// Takes `extension` in, in place of the one of its name.
pub(super) fn put(extension: Arc<Extension>) {
    EXTENSIONS.with(|kept| {
        let mut kept = kept.borrow_mut();
        match kept.iter_mut().find(|loaded| loaded.name == extension.name) {
            Some(loaded) => *loaded = extension,
            None => kept.push(extension),
        }
    });
}

/// The extension named `name`, if one was loaded.
pub(super) fn extension(name: &str) -> Option<Arc<Extension>> {
    EXTENSIONS.with(|kept| {
        kept.borrow()
            .iter()
            .find(|extension| extension.name == name)
            .cloned()
    })
}

/// Every plugin's commands, in the order the palette lists them.
pub(super) fn commands() -> Vec<Listed> {
    let mut commands = listed::<BoardListPlugin>();
    commands.extend(listed::<BoardThreadPlugin>());
    commands.extend(listed::<PreviewPlugin>());
    commands.extend(listed::<TerminalPlugin>());
    commands
}

/// A pane of `P` on `state`, as the model keeps it.
pub(super) fn pane<P: Plugin>(state: P::State) -> PluginPane {
    PluginPane {
        name: P::NAME.to_string(),
        title: P::title(&state),
        state: serde_json::to_value(state).unwrap_or_default(),
    }
}

/// The board's two plugins, by name.
pub(super) const LIST: &str = BoardListPlugin::NAME;
pub(super) const THREAD: &str = BoardThreadPlugin::NAME;
pub(super) const PREVIEW: &str = PreviewPlugin::NAME;

/// What a pane keeps of the plugin it shows.
#[derive(Clone)]
pub(super) struct Shown {
    pub plugin: &'static str,
    run: Rc<dyn Fn(&str) -> bool>,
    enabled: Rc<dyn Fn(&str) -> bool>,
    /// The commands the view declares in its document, where it says them
    /// there (an extension's); a built-in plugin's are its `commands()`.
    declared: Option<Accessor<Vec<Declared>>>,
}

impl Shown {
    /// What a pane keeps of a plugin that could not be shown.
    fn none(plugin: &'static str) -> Self {
        Self {
            plugin,
            run: Rc::new(|_: &str| false),
            enabled: Rc::new(|_: &str| false),
            declared: None,
        }
    }

    /// The commands the view declares now, where it says them in its
    /// document.
    pub fn declared(&self) -> Option<Vec<Declared>> {
        self.declared.map(|declared| declared.get_untracked())
    }

    /// Carries out the command named `name`; `false` when the plugin has
    /// none of that name.
    pub fn run(&self, name: &str) -> bool {
        (self.run)(name)
    }

    /// Whether the command named `name` can be carried out now.
    pub fn enabled(&self, name: &str) -> bool {
        (self.enabled)(name)
    }
}

impl Shell {
    /// The view of the plugin `shown` names, on its state: `None` when no
    /// plugin has that name or the state is not one it keeps.
    pub(super) fn mount_plugin(
        &self,
        pane: PaneId,
        shown: &PluginPane,
        bound: Setter<Vec<SessionId>>,
    ) -> Option<(El, Shown)> {
        let shell = *self;
        let kept = self.kept();
        let background = || Background::new(kept.wake.clone());
        let activity = kept.board_activity;
        let state = &shown.state;
        match shown.name.as_str() {
            BoardListPlugin::NAME => {
                let source = self.board_source();
                let plugin = BoardListPlugin {
                    source,
                    background: background(),
                    activity,
                };
                self.mount(pane, plugin, state, move |asked| match asked {
                    ListAsked::View(list::Asked::OpenThread(task)) => {
                        shell.open_thread(pane, task);
                    }
                    ListAsked::Bound(sessions) => bound.set(sessions),
                })
            }
            BoardThreadPlugin::NAME => {
                let source = self.board_source();
                let plugin = BoardThreadPlugin {
                    source,
                    background: background(),
                    activity,
                };
                self.mount(pane, plugin, state, move |asked| match asked {
                    // (A task's session the workspace has is shown.)
                    ThreadAsked::View(thread::Asked::OpenSession { session, failed }) => {
                        let known = (shell.model)
                            .with_untracked(|model| model.session_kind(session).is_some());
                        match known {
                            true => shell.show_session(session),
                            false => failed.run("the workspace has no such session".to_string()),
                        }
                    }
                    // (Sending a task's session what was written is not the
                    // board's now: board #114, 2026-11-28.)
                    ThreadAsked::View(thread::Asked::Consult { failed, .. }) => {
                        failed.run("the board no longer sends a task's session".to_string());
                    }
                    ThreadAsked::Bound(sessions) => bound.set(sessions),
                    ThreadAsked::BackToList => shell.back_to_board_list(pane),
                })
            }
            PreviewPlugin::NAME => {
                let plugin = PreviewPlugin {
                    background: background(),
                    wake: kept.wake.clone(),
                };
                self.mount(pane, plugin, state, |never| match never {})
            }
            name => {
                let extension = extension(name)?;
                Some(self.mount_extension(pane, extension, shown))
            }
        }
    }

    /// `plugin`'s view on `state`, whose state the model keeps for the
    /// pane as it changes.
    fn mount<P: Plugin>(
        &self,
        _pane: PaneId,
        plugin: P,
        state: &serde_json::Value,
        ask: impl Fn(P::Asked) + 'static,
    ) -> Option<(El, Shown)> {
        let state: P::State = serde_json::from_value(state.clone()).ok()?;
        Some(self.shown::<P>(plugin.mount(state, Callback::new(ask))))
    }

    /// What a pane keeps of `P`'s view: its element, and its commands.
    pub(super) fn shown<P: Plugin>(&self, mounted: Mounted<P::Command>) -> (El, Shown) {
        let Mounted { view, run, enabled } = mounted;
        let commands = Rc::new(P::commands());
        let named = commands.clone();
        let run = move |name: &str| {
            let command = named.iter().find(|command| command.name == name);
            command.map(|command| run.run(command.command)).is_some()
        };
        let enabled = move |name: &str| {
            let Some(command) = commands.iter().find(|command| command.name == name) else {
                return false;
            };
            enabled
                .as_ref()
                .is_none_or(|enabled| enabled.run(command.command))
        };
        (
            view,
            Shown {
                plugin: P::NAME,
                run: Rc::new(run),
                enabled: Rc::new(enabled),
                declared: None,
            },
        )
    }

    /// Keeps `now` in the model for `pane`, if the model says otherwise.
    fn kept_in_model(&self, pane: PaneId, now: PluginPane) {
        let changed = (self.model)
            .with_untracked(|model| model.pane_plugin(pane).is_some_and(|kept| *kept != now));
        if changed {
            self.set_model
                .update(|model| _ = model.set_pane_plugin(pane, now));
        }
    }
}

impl Shell {
    /// What this shell does with its theme for a plugin: the seed the
    /// theme has, drawing the theme of another, and saving one.
    pub(super) fn theme_asks(&self) -> ThemeAsks {
        let shell = *self;
        let save = self.kept().save_theme.clone();
        ThemeAsks {
            now: Rc::new(move || {
                let config = shell.kept().config.borrow().clone();
                let scheme = shell.theme.with_untracked(|theme| *theme.scheme());
                // The seed a theme that came from no seed would have had:
                // what the keys the configuration leaves out are read as.
                let fallback = ResolvedFallback {
                    surface_base: scheme.background,
                    // Red, green, yellow, blue, magenta, cyan.
                    hues: std::array::from_fn(|slot| scheme.ansi[slot + 1]),
                    accent: scheme.accent,
                };
                let written = horizon_theme_css::written(&config.theme);
                let seed = Seed::from_written(&written, fallback);
                (seed, horizon_config::resolved_path())
            }),
            // The seed's theme, at the font size in use.
            apply: Rc::new(move |seed| {
                let kept = shell.kept();
                let mut config = kept.config.borrow().clone();
                config.theme = horizon_theme_css::theme_of(seed.to_written());
                let size = shell.theme.with_untracked(|theme| theme.font_size);
                let mut theme = Theme::from_config(&config);
                theme.font_size = size;
                *kept.config.borrow_mut() = config;
                shell.set_theme.set(theme);
            }),
            save: Rc::new(move |seed| match &save {
                Some(save) => save(seed),
                None => crate::theme_save::save(seed).map_err(|error| error.to_string()),
            }),
        }
    }

    /// The view of `extension` made on `state` in its instance, in an
    /// element of its own that says so where it could not be made or the
    /// instance has failed since, and what holds the instance with the
    /// view's root.
    pub(super) fn run_extension(
        &self,
        extension: &Arc<Extension>,
        state: Option<&str>,
    ) -> (El, Option<(Hold, u64)>) {
        let held = self.hold(extension);
        let failed = match &held {
            Ok(held) => held.instance().failed,
            Err(_) => Failure::new(),
        };
        let root = el("div").class(styles::EXTENSION).when(
            move || failed.said.get().is_some(),
            move || {
                el("div")
                    .class(styles::FAILED)
                    .text(move || failed.said.get().unwrap_or_default())
            },
        );
        let held = match held {
            Ok(held) => held,
            Err(error) => {
                failed.set.set(Some(error));
                return (root, None);
            }
        };
        match held.instance().running.mount(state) {
            Ok(node) => {
                root.child(El(NodeId::from_u64(node)));
                (root, Some((held, node)))
            }
            Err(error) => {
                failed.set.update(|failed| {
                    failed.get_or_insert(error);
                });
                (root, None)
            }
        }
    }

    /// A pane of `extension` on the state the model keeps for it, which
    /// goes back to the model as it changes, with the pane's title.
    fn mount_extension(
        &self,
        pane: PaneId,
        extension: Arc<Extension>,
        shown: &PluginPane,
    ) -> (El, Shown) {
        let shell = *self;
        let (title, set_title) = signal(shown.title.clone());
        let (state, set_state) = signal(shown.state.clone());
        let name = extension.name;
        let (root, held) = self.run_extension(&extension, shown.state.as_str());
        let Some((held, view)) = held else {
            return (root, Shown::none(name));
        };
        // The state its view says, kept for the pane; the view let go of,
        // and the instance with it if nothing else holds it, as the pane
        // goes.
        let instance = held.instance().clone();
        instance.says_state_to(view, move |text| {
            set_state.set(serde_json::Value::String(text))
        });
        let running = instance.running.clone();
        horizon_ui::on_cleanup(move || {
            instance.unmount(view);
            drop(held);
        });
        // What the pane keeps, and its title, as the pane says they are.
        effect(move |_| {
            let now = PluginPane {
                name: name.to_string(),
                title: title.get(),
                state: state.get(),
            };
            shell.kept_in_model(pane, now);
        });
        // The title and the commands its view says, read from its document
        // after each layout, the commands with the elements that declare
        // them.
        let (declared, set_declared) = signal(Vec::<(El, Declared)>::new());
        horizon_ui::each_layout(move |page| {
            let now = page.commands_in(root);
            if declared.with_untracked(|was| *was != now) {
                set_declared.set(now);
            }
            if let Some(said) = page.title_in(root)
                && title.with_untracked(|was| *was != said)
            {
                set_title.set(said);
            }
        });
        let shown = Shown {
            plugin: name,
            run: Rc::new(move |command: &str| {
                let at = declared.with_untracked(|declared| {
                    (declared.iter())
                        .find(|(_, declared)| declared.name == command)
                        .map(|(element, _)| *element)
                });
                at.is_some_and(|element| running.command(element, command))
            }),
            enabled: Rc::new(|_: &str| true),
            declared: Some(Accessor::from(move || {
                declared.with(|declared| {
                    (declared.iter())
                        .map(|(_, command)| command.clone())
                        .collect()
                })
            })),
        };
        (root, shown)
    }
}

/// The names of the plugins this shell has of its own.
pub(super) const NAMES: [&str; 4] = [
    TerminalPlugin::NAME,
    BoardListPlugin::NAME,
    BoardThreadPlugin::NAME,
    PreviewPlugin::NAME,
];

/// The pane the view plugin `name` of this shell's own makes from what
/// was `given` for it; `None` when no such plugin has the name (a
/// terminal and an agent are sessions, made as those are).
pub(super) fn created(name: &str, given: Given) -> Option<Result<PluginPane, String>> {
    fn made<P: Plugin>(given: Given) -> Result<PluginPane, String> {
        Ok(pane::<P>(P::create(given)?))
    }
    Some(match name {
        BoardListPlugin::NAME => made::<BoardListPlugin>(given),
        BoardThreadPlugin::NAME => made::<BoardThreadPlugin>(given),
        PreviewPlugin::NAME => made::<PreviewPlugin>(given),
        _ => return None,
    })
}

/// A preview pane on `target`.
pub(super) fn preview_of(target: Option<Target>) -> PluginPane {
    pane::<PreviewPlugin>(target)
}

/// What a preview pane shows, as the model keeps it.
pub(super) fn previewed(plugin: &PluginPane) -> Option<Option<Target>> {
    (plugin.name == PREVIEW).then(|| serde_json::from_value(plugin.state.clone()).ok().flatten())
}

/// A list pane.
pub(super) fn list() -> PluginPane {
    pane::<BoardListPlugin>(())
}

/// A thread pane on `task`.
pub(super) fn thread_on(task: u64) -> PluginPane {
    pane::<BoardThreadPlugin>(ThreadState { task })
}
