//! The plugins a pane can show: the commands each carries out, and a
//! pane's view of one made on the state the model keeps for the pane.

use std::rc::Rc;
use std::sync::Arc;

use horizon_ui::blitz_dom::NodeId;
use horizon_ui::commands::Declared;
use horizon_ui::{Accessor, effect, signal};
use horizon_ui::{Component, El, el};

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

use horizon_workspace::{PaneId, PluginPane};

use super::Shell;
use super::instances::Hold;
use crate::background::Background;
use crate::extension::Extension;
use crate::plugin::{Given, Plugin};
use crate::plugin_host::{Failure, Limits, ThemeAsks};
use crate::preview::{Preview, PreviewPlugin, PreviewView, Target};
use crate::terminal::plugin::TerminalPlugin;
use horizon_theme::seed::{ResolvedFallback, Seed};
use horizon_theme_css::Theme;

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

/// The extension, and its view of a pane, that the plugin name `name`
/// names (`crate::extension::view_named`), if one was loaded.
pub(super) fn view(name: &str) -> Option<(Arc<Extension>, &'static str)> {
    let (named, view) = crate::extension::view_named(name);
    let extension = extension(named)?;
    let view = extension.view(view)?.name;
    Some((extension, view))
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

/// A pane of `P` on `state`, as the model keeps it.
pub(super) fn pane<P: Plugin>(state: P::State) -> PluginPane {
    PluginPane {
        name: P::NAME.to_string(),
        title: P::TITLE.to_string(),
        state: serde_json::to_value(state).unwrap_or_default(),
    }
}

pub(super) const PREVIEW: &str = PreviewPlugin::NAME;

/// What a pane keeps of the plugin it shows.
#[derive(Clone)]
pub(super) struct Shown {
    pub plugin: &'static str,
    run: Rc<dyn Fn(&str) -> bool>,
    /// The commands the view declares in its document.
    declared: Accessor<Vec<Declared>>,
}

impl Shown {
    /// What a pane keeps of a plugin that could not be shown.
    fn none(plugin: &'static str) -> Self {
        Self {
            plugin,
            run: Rc::new(|_: &str| false),
            declared: Accessor::value(Vec::new()),
        }
    }

    /// What a pane keeps of `plugin`'s view under `root`, which says its
    /// commands and its title in its document: read after each layout, the
    /// commands with the elements that declare them, which `run_at`
    /// carries one out at. The title is the one the view says now.
    pub(super) fn of_document(
        plugin: &'static str,
        root: El,
        run_at: impl Fn(El, &str) -> bool + 'static,
    ) -> (Self, Accessor<Option<String>>) {
        let (declared, set_declared) = signal(Vec::<(El, Declared)>::new());
        let (title, set_title) = signal(None::<String>);
        horizon_ui::each_layout(move |page| {
            let now = page.commands_in(root);
            if declared.with_untracked(|was| *was != now) {
                set_declared.set(now);
            }
            let said = page.title_in(root);
            if title.with_untracked(|was| *was != said) {
                set_title.set(said);
            }
        });
        let shown = Self {
            plugin,
            run: Rc::new(move |command: &str| {
                let at = declared.with_untracked(|declared| {
                    (declared.iter())
                        .find(|(_, declared)| declared.name == command)
                        .map(|(element, _)| *element)
                });
                at.is_some_and(|element| run_at(element, command))
            }),
            declared: Accessor::from(move || {
                declared.with(|declared| {
                    (declared.iter())
                        .map(|(_, command)| command.clone())
                        .collect()
                })
            }),
        };
        (shown, title)
    }

    /// What a pane keeps of a built-in view under `root` that says its
    /// commands in its document, carried out in the shell.
    pub(super) fn built_in(plugin: &'static str, root: El) -> (Self, Accessor<Option<String>>) {
        Self::of_document(plugin, root, horizon_ui::commands::run)
    }

    /// The commands the view declares now.
    pub fn declared(&self) -> Vec<Declared> {
        self.declared.get_untracked()
    }

    /// Carries out the command named `name`; `false` when the plugin has
    /// none of that name.
    pub fn run(&self, name: &str) -> bool {
        (self.run)(name)
    }
}

impl Shell {
    /// The view of the plugin `shown` names, on its state: `None` when no
    /// plugin has that name or the state is not one it keeps.
    pub(super) fn mount_plugin(&self, pane: PaneId, shown: &PluginPane) -> Option<(El, Shown)> {
        let kept = self.kept();
        let state = &shown.state;
        match shown.name.as_str() {
            PreviewPlugin::NAME => {
                let target: Option<Target> = serde_json::from_value(state.clone()).ok()?;
                let preview = Preview::new(
                    Accessor::value(target),
                    Background::new(kept.wake.clone()),
                    kept.wake.clone(),
                );
                let root = PreviewView {
                    preview,
                    limits: Limits::default(),
                    wake: kept.wake.clone(),
                }
                .view();
                let (plugin, title) = Shown::built_in(PreviewPlugin::NAME, root);
                self.keeps_in_model(pane, shown, title, Accessor::value(shown.state.clone()));
                Some((root, plugin))
            }
            name => {
                let (extension, view) = view(name)?;
                Some(self.mount_extension(pane, extension, view, shown))
            }
        }
    }

    /// Keeps in the model, for `pane`, what its plugin's view keeps: the
    /// `state` it says and the `title` it says in its document, else the
    /// one `shown` was made with.
    fn keeps_in_model(
        &self,
        pane: PaneId,
        shown: &PluginPane,
        title: Accessor<Option<String>>,
        state: Accessor<serde_json::Value>,
    ) {
        let shell = *self;
        let name = shown.name.clone();
        let made = shown.title.clone();
        effect(move |_| {
            let now = PluginPane {
                name: name.clone(),
                title: title.get().unwrap_or_else(|| made.clone()),
                state: state.get(),
            };
            shell.kept_in_model(pane, now);
        });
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
            feed: self.kept().theme_feed.clone(),
            path: horizon_config::resolved_path(),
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

    /// Keeps what plugins are told the configuration's theme's seed is up
    /// with the theme.
    pub(super) fn feed_theme(&self) {
        let shell = *self;
        effect(move |_| {
            let scheme = shell.theme.with(|theme| *theme.scheme());
            let config = shell.kept().config.borrow().clone();
            // The seed a theme that came from no seed would have had: what
            // the keys the configuration leaves out are read as.
            let fallback = ResolvedFallback {
                surface_base: scheme.background,
                // Red, green, yellow, blue, magenta, cyan.
                hues: std::array::from_fn(|slot| scheme.ansi[slot + 1]),
                accent: scheme.accent,
            };
            let written = horizon_theme_css::written(&config.theme);
            (shell.kept().theme_feed).set_seed(&Seed::from_written(&written, fallback));
        });
    }

    /// `extension`'s view `view` made on `state` in its instance, in an
    /// element of its own that says so where it could not be made or the
    /// instance has failed since, and what holds the instance with the
    /// view's root.
    pub(super) fn run_extension(
        &self,
        extension: &Arc<Extension>,
        view: &str,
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
        match held.instance().running.mount(view, state) {
            Ok(node) => {
                root.child(El(NodeId::from_u64(node)));
                (root, Some((held, node)))
            }
            Err(error) => {
                failed.set.update(|failed| {
                    failed.get_or_insert(error);
                });
                // (What it said is read for as long as the element is
                // there: the instance is held, stopped, until then.)
                horizon_ui::on_cleanup(move || drop(held));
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
        view: &'static str,
        shown: &PluginPane,
    ) -> (El, Shown) {
        let (state, set_state) = signal(shown.state.clone());
        let name = extension.view_name(view);
        let (root, held) = self.run_extension(&extension, view, shown.state.as_str());
        let Some((held, view)) = held else {
            return (root, Shown::none(name));
        };
        // The state its view says, kept for the pane; the view let go of,
        // and the instance with it if nothing else holds it, as the pane
        // goes.
        let instance = held.instance().clone();
        instance.shown_in(view, pane, move |text| {
            set_state.set(serde_json::Value::String(text))
        });
        let running = instance.running.clone();
        horizon_ui::on_cleanup(move || {
            instance.unmount(view);
            drop(held);
        });
        let (plugin, title) = Shown::of_document(name, root, move |element, command| {
            running.command(element, command)
        });
        self.keeps_in_model(pane, shown, title, state);
        (root, plugin)
    }
}

/// The names of the plugins this shell has of its own.
pub(super) const NAMES: [&str; 2] = [TerminalPlugin::NAME, PreviewPlugin::NAME];

/// The pane the view plugin `name` of this shell's own makes from what
/// was `given` for it; `None` when no such plugin has the name (a
/// terminal and an agent are sessions, made as those are).
pub(super) fn created(name: &str, given: Given) -> Option<Result<PluginPane, String>> {
    fn made<P: Plugin>(given: Given) -> Result<PluginPane, String> {
        Ok(pane::<P>(P::create(given)?))
    }
    Some(match name {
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
