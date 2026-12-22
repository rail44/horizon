//! The extensions the shell comes with and the ones the configuration
//! names, kept to what their components are: read again when the
//! configuration is, and one whose component is built again is read again
//! by itself. The panes that show an extension read again are made again,
//! on the state they keep.
//!
//! One still being written is tried where the one in use is: `horizon
//! extension use <file>` takes it in place of the one of its name, with
//! all the shell gives an extension, until `horizon extension reset` (or
//! the `Reset Extensions` command) lets go of it or the shell is started
//! again. Reading the configuration again leaves it in.
//!
//! One the configuration disables (`disabled_extensions`) is read, for
//! what its manifest says, and not run: to all but the view that lists
//! the extensions ([`super::manage_extensions`]) it is not there.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::Arc;

use horizon_control::contract::{EnvelopeBody, ExtensionEntry};

use super::{ReadExtensions, Shell};
use crate::extension::Extension;
use crate::watch::{self, Changed};

/// The extensions the shell has loaded and what reads them. Only this
/// module takes one in, and it does so by [`Shell::take_in`], which also
/// lets go of what ran of the one it replaces: reading an extension again
/// makes all of it again (`docs/extension-boundary-design.md`, "One
/// instance for each extension").
pub(super) struct Extensions {
    /// The extensions loaded: the shell's own, `config.toml`'s
    /// `extensions` and those in use for now.
    loaded: RefCell<Vec<Arc<Extension>>>,
    /// The components of the extensions that come with the shell.
    own: Vec<PathBuf>,
    /// What reads the extensions.
    read: ReadExtensions,
    /// The extensions in use for now from files `horizon extension use`
    /// named, by their names: each in place of the one of its name until
    /// it is reset.
    tried: RefCell<Vec<(&'static str, PathBuf)>>,
    /// The extensions have been read, since the shell was started.
    read_yet: Cell<bool>,
    /// The extensions whose components are watched.
    watched: RefCell<Vec<Watched>>,
}

impl Extensions {
    pub(super) fn new(own: Vec<PathBuf>, read: ReadExtensions) -> Self {
        Self {
            loaded: RefCell::default(),
            own,
            read,
            tried: RefCell::default(),
            read_yet: Cell::new(false),
            watched: RefCell::default(),
        }
    }
}

/// What is taken in when extensions are read.
enum Read {
    /// All of them, in place of every one loaded.
    All(Vec<Arc<Extension>>),
    /// One, in place of the one of its name.
    One(Arc<Extension>),
}

/// An extension whose component is watched.
pub(super) struct Watched {
    /// The component's file.
    file: PathBuf,
    changed: Changed,
    _watcher: watch::Watched,
}

impl Shell {
    /// The extensions loaded, and enabled.
    pub(super) fn extensions(&self) -> Vec<Arc<Extension>> {
        let mut extensions = self.installed_extensions();
        extensions.retain(|extension| self.extension_enabled(extension.name));
        extensions
    }

    /// The extension named `name`, if one was loaded and is enabled.
    pub(super) fn extension(&self, name: &str) -> Option<Arc<Extension>> {
        (self.extensions().into_iter()).find(|extension| extension.name == name)
    }

    /// The extensions loaded, those disabled too.
    pub(super) fn installed_extensions(&self) -> Vec<Arc<Extension>> {
        self.kept().extensions.loaded.borrow().clone()
    }

    /// Whether the configuration in use leaves the extension `name`
    /// enabled.
    pub(super) fn extension_enabled(&self, name: &str) -> bool {
        let kept = self.kept();
        let config = kept.config.borrow();
        !(config.disabled_extensions.iter()).any(|disabled| disabled == name)
    }

    /// What a pane of the plugin `name` says where that is a view of an
    /// extension that is disabled.
    pub(super) fn said_disabled(&self, name: &str) -> Option<String> {
        let (named, _) = crate::extension::view_named(name);
        let installed = self.installed_extensions();
        let extension = installed.iter().find(|extension| extension.name == named)?;
        (!self.extension_enabled(named)).then(|| {
            format!(
                "The extension “{}” is disabled. `Manage Extensions` enables it.",
                extension.title
            )
        })
    }

    /// Enables the extension `name`, or disables it, now and in the
    /// configuration's file. An error is why the file was not written; it
    /// is done all the same, for as long as the shell runs.
    pub fn enable_extension(&self, name: &str, enabled: bool) -> Result<(), String> {
        let kept = self.kept();
        let mut disabled = kept.config.borrow().disabled_extensions.clone();
        disabled.retain(|other| other != name);
        if !enabled {
            disabled.push(name.to_string());
        }
        self.disable_extensions(disabled);
        let Some(file) = &kept.settings_file else {
            return Ok(());
        };
        crate::config_document::edit(file, |document| {
            let names =
                crate::config_document::array(document.as_table_mut(), "disabled_extensions")
                    .map_err(|error| crate::config_document::said(file, &error))?;
            crate::config_document::include(names, name, !enabled);
            Ok(())
        })
    }

    /// Has the extensions `disabled` names be the ones disabled. What runs
    /// of one disabled is let go of, and its panes say so; the sessions it
    /// hosts are kept in the workspace, out of reach until it is enabled
    /// again.
    pub(super) fn disable_extensions(&self, disabled: Vec<String>) {
        let kept = self.kept();
        let (mut changed, mut stopped) = (Vec::new(), Vec::new());
        for extension in self.installed_extensions() {
            let name = extension.name;
            let enabled = !disabled.iter().any(|disabled| disabled == name);
            if enabled != self.extension_enabled(name) {
                changed.push(name);
                if !enabled {
                    stopped.push(name);
                }
            }
        }
        // (Before it is disabled: its sessions are found by it.)
        for name in &stopped {
            self.stop_extension(name);
        }
        kept.config.borrow_mut().disabled_extensions = disabled;
        if changed.is_empty() {
            return;
        }
        self.unreach_sessions_of(&stopped);
        self.remake_panes_of(&changed);
        self.remake_panes_where(|model, pane| {
            let kind =
                (model.pane_session_id(pane)).and_then(|session| model.session_kind(session));
            matches!(kind, Some(horizon_workspace::SessionKind::Hosted(name)) if changed.contains(&name))
        });
        self.set_extensions_taken.update(|taken| *taken += 1);
    }

    /// Lets go of what runs of the extension `name` beside its panes and
    /// the status bar: what it asks its person, its view over the
    /// workspace, its instance as a provider with the sessions it hosts,
    /// and its jobs.
    fn stop_extension(&self, name: &str) {
        let kept = self.kept();
        self.refuse_permits_of(name);
        let over = (kept.over.borrow().as_ref()).is_some_and(|over| over.is_of(name));
        if over {
            self.set_modal.set(None);
        }
        self.let_go_of_provider(name);
        self.forget_hosted_of(name);
        self.stop_instance(name);
    }

    /// The extension, and its view of a pane, that the plugin name `name`
    /// names (`crate::extension::view_named`), if one was loaded.
    pub(super) fn extension_view(&self, name: &str) -> Option<(Arc<Extension>, &'static str)> {
        let (named, view) = crate::extension::view_named(name);
        let extension = self.extension(named)?;
        let view = extension.view(view)?.name;
        Some((extension, view))
    }

    /// Whether the extensions have been read since the shell was
    /// started: they are read once it is drawn, and a pane of one is
    /// there to make from then.
    pub fn extensions_read(&self) -> bool {
        self.kept().extensions.read_yet.get()
    }

    /// Takes `read` in, and lets go of what ran of each extension it
    /// replaces: its instance, its instance as a provider and the sessions
    /// it hosted. The panes showing one are made again, in an instance of
    /// it as it is now.
    fn take_in(&self, read: Read) {
        let names: Vec<&'static str> = {
            let kept = self.kept();
            let mut loaded = kept.extensions.loaded.borrow_mut();
            match read {
                Read::All(extensions) => {
                    let mut names: Vec<&'static str> =
                        loaded.iter().map(|extension| extension.name).collect();
                    names.extend(extensions.iter().map(|extension| extension.name));
                    *loaded = extensions;
                    names
                }
                Read::One(extension) => {
                    let name = extension.name;
                    match loaded.iter_mut().find(|loaded| loaded.name == name) {
                        Some(loaded) => *loaded = extension,
                        None => loaded.push(extension),
                    }
                    vec![name]
                }
            }
        };
        self.remake_panes_of(&names);
        self.set_extensions_taken.update(|taken| *taken += 1);
    }

    /// The icon of the view the plugin name `name` names, where its
    /// extension's manifest says one: followed as extensions are taken in.
    pub(super) fn view_icon(&self, name: &str) -> Option<String> {
        self.extensions_taken.track();
        let (named, view) = crate::extension::view_named(name);
        self.extension(named)?.view(view)?.icon.clone()
    }

    /// Reads the components at `files` and the shell's own again, off the
    /// UI thread, and takes them in place of the extensions loaded.
    pub(super) fn reload_extensions(&self, files: Vec<String>) {
        self.reload_extensions_then(files, |_| {});
    }

    /// [`reload_extensions`](Self::reload_extensions), and `then` once
    /// they are taken in. Those in use for now come before `files`, and so
    /// in place of what `files` or the shell's own have of their names.
    fn reload_extensions_then(
        &self,
        files: Vec<String>,
        then: impl FnOnce(Shell) + Send + 'static,
    ) {
        let kept = self.kept();
        let own = kept.extensions.own.clone();
        let read = kept.extensions.read.clone();
        let mut tried: Vec<String> = (kept.extensions.tried.borrow().iter())
            .map(|(_, file)| file.to_string_lossy().into_owned())
            .collect();
        tried.extend(files);
        let files = tried;
        self.in_background(
            move || read(&files, &own),
            |shell, loaded| {
                shell.kept().extensions.read_yet.set(true);
                shell.take_in(Read::All(loaded));
                shell.apply_startup_layout();
                shell.watch_extensions();
                // The sessions extensions host are kept from here. (No
                // element is made now: the panes are arranged again.)
                shell.remake_hosted_panes();
                shell.keep_hosted_now();
                then(shell);
            },
        );
    }

    /// Takes the extension whose component is `file` in place of the one
    /// of its name, for now. `then` hears its name once it is in, or what
    /// kept its component from loading.
    pub(super) fn use_extension(
        &self,
        file: PathBuf,
        then: impl FnOnce(Shell, Result<&'static str, String>) + Send + 'static,
    ) {
        self.in_background(
            move || Extension::load(&file).map(|extension| (file, extension)),
            |shell, loaded| match loaded {
                Ok((file, extension)) => {
                    let name = extension.name;
                    {
                        let kept = shell.kept();
                        let mut tried = kept.extensions.tried.borrow_mut();
                        tried.retain(|(other, _)| *other != name);
                        tried.push((name, file));
                    }
                    shell.take_in(Read::One(Arc::new(extension)));
                    shell.watch_extensions();
                    then(shell, Ok(name));
                }
                Err(error) => then(shell, Err(error)),
            },
        );
    }

    /// Lets go of what [`use_extension`](Self::use_extension) took in --
    /// the one named `name`, or all -- and reads the configuration's and
    /// the shell's own again; `then` once they are in. Refused where
    /// `name` is not one in use for now.
    pub(super) fn reset_extensions(
        &self,
        name: Option<&str>,
        then: impl FnOnce(Shell) + Send + 'static,
    ) -> Result<(), String> {
        let kept = self.kept();
        {
            let mut tried = kept.extensions.tried.borrow_mut();
            match name {
                Some(name) if !tried.iter().any(|(other, _)| *other == name) => {
                    return Err(format!(
                        "`{name}` is not an extension `horizon extension use` put in"
                    ));
                }
                Some(name) => tried.retain(|(other, _)| *other != name),
                None => tried.clear(),
            }
        }
        let files = kept.config.borrow().extensions.clone();
        self.reload_extensions_then(files, then);
        Ok(())
    }

    /// Where `extension` is from: `temporary`, `own` or `configured`
    /// (`horizon_control::contract::ExtensionEntry`).
    pub(super) fn extension_source(&self, extension: &Extension) -> &'static str {
        let kept = self.kept();
        let tried = kept.extensions.tried.borrow();
        if tried.iter().any(|(_, file)| *file == extension.file) {
            "temporary"
        } else if kept.extensions.own.contains(&extension.file) {
            "own"
        } else {
            "configured"
        }
    }

    /// The extensions loaded and where each is from, as the control plane
    /// says them.
    pub(super) fn extensions_body(&self) -> EnvelopeBody {
        let kept = self.kept();
        let extensions = (kept.extensions.loaded.borrow().iter())
            .map(|extension| ExtensionEntry {
                name: extension.name.to_string(),
                source: self.extension_source(extension).to_string(),
                file: extension.file.to_string_lossy().into_owned(),
                enabled: self.extension_enabled(extension.name),
            })
            .collect();
        EnvelopeBody::Extensions(horizon_control::contract::Extensions { extensions })
    }

    /// Watches the component of each extension loaded.
    pub(super) fn watch_extensions(&self) {
        let kept = self.kept();
        let watched = (kept.extensions.loaded.borrow().iter())
            .filter_map(|extension| {
                let changed = Changed::default();
                let watcher =
                    watch::on(extension.file.clone(), changed.clone(), kept.wake.clone())?;
                Some(Watched {
                    file: extension.file.clone(),
                    changed,
                    _watcher: watcher,
                })
            })
            .collect();
        *kept.extensions.watched.borrow_mut() = watched;
    }

    /// Reads again the extensions whose components were built again since
    /// this was last asked. One that does not load leaves the extension
    /// as it was.
    pub(super) fn follow_extensions(&self) {
        let built: Vec<PathBuf> = (self.kept().extensions.watched.borrow().iter())
            .filter(|watched| watched.changed.settled())
            .map(|watched| watched.file.clone())
            .collect();
        for file in built {
            self.in_background(
                move || Extension::load(&file).map_err(|error| (file, error)),
                |shell, loaded| match loaded {
                    Ok(extension) => shell.take_in(Read::One(Arc::new(extension))),
                    Err((directory, error)) => {
                        eprintln!("horizon extension {}: {error}", directory.display());
                    }
                },
            );
        }
    }

    /// Makes again the panes that show a plugin among `names`, and the
    /// status bar where it is one of them; the sessions they host are
    /// kept again.
    fn remake_panes_of(&self, names: &[&str]) {
        // (In an instance of the extension as it is read now: the one
        // there was is let go of as a provider too, with what ran in it,
        // so that a session is started, resumed and shown in one
        // instance.)
        for name in names {
            self.forget_instance(name);
            self.let_go_of_provider(name);
        }
        self.remake_status_bar(names);
        self.remake_panes_where(|model, pane| {
            (model.pane_plugin(pane)).is_some_and(|plugin| {
                let (extension, _) = crate::extension::view_named(&plugin.name);
                names.contains(&extension)
            })
        });
        self.keep_hosted_now();
    }
}
