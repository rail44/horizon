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
    /// The extensions loaded.
    pub(super) fn extensions(&self) -> Vec<Arc<Extension>> {
        self.kept().extensions.loaded.borrow().clone()
    }

    /// The extension named `name`, if one was loaded.
    pub(super) fn extension(&self, name: &str) -> Option<Arc<Extension>> {
        (self.kept().extensions.loaded.borrow().iter())
            .find(|extension| extension.name == name)
            .cloned()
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

    /// The extensions loaded and where each is from, as the control plane
    /// says them.
    pub(super) fn extensions_body(&self) -> EnvelopeBody {
        let kept = self.kept();
        let tried = kept.extensions.tried.borrow();
        let extensions = (kept.extensions.loaded.borrow().iter())
            .map(|extension| {
                let source = if tried.iter().any(|(_, file)| *file == extension.file) {
                    "temporary"
                } else if kept.extensions.own.contains(&extension.file) {
                    "own"
                } else {
                    "configured"
                };
                ExtensionEntry {
                    name: extension.name.to_string(),
                    source: source.to_string(),
                    file: extension.file.to_string_lossy().into_owned(),
                }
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
        let panes: Vec<_> = self.model.with_untracked(|model| {
            (model.all_pane_ids().into_iter())
                .filter(|pane| {
                    (model.pane_plugin(*pane)).is_some_and(|plugin| {
                        let (extension, _) = crate::extension::view_named(&plugin.name);
                        names.contains(&extension)
                    })
                })
                .collect()
        });
        for pane in panes {
            self.remake_pane(pane);
        }
        self.keep_hosted_now();
    }
}
