//! A view a pane shows as a plugin: it keeps a state of its own, which
//! the workspace saves under the plugin's name and hands back when the
//! pane is made again.
//!
//! What a built-in view implements here is what an extension's view
//! module has (`docs/extension-boundary-design.md`, "An extension's
//! shape"): a name, a state and `create`. Its view is a component the
//! workspace makes, which says its commands and its title in its
//! document as an extension's does.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// What a new pane is made from, as it was given: on the command line
/// (`horizon new <plugin> ..`), or by whoever chose the plugin.
#[derive(Clone, Debug, Default)]
pub struct Given {
    /// In the order they were given.
    pub arguments: Vec<String>,
    /// Those given by name (`--prompt value`).
    pub named: BTreeMap<String, String>,
    /// Where a file among them is a path from.
    pub directory: PathBuf,
}

impl Given {
    /// Takes the next argument.
    pub fn argument(&mut self) -> Option<String> {
        (!self.arguments.is_empty()).then(|| self.arguments.remove(0))
    }

    /// Takes the next argument as a file there is: `what` says what was
    /// wanted where there is none.
    pub fn file(&mut self, what: &str) -> Result<PathBuf, String> {
        let path = self.argument().ok_or_else(|| format!("{what} is needed"))?;
        let path = self.directory.join(path);
        match path.is_file() {
            true => Ok(path),
            false => Err(format!("not a file: {}", path.display())),
        }
    }

    /// Takes the argument given under `name`.
    pub fn named(&mut self, name: &str) -> Option<String> {
        self.named.remove(name)
    }

    /// What was given and not taken is refused.
    pub fn done(self) -> Result<(), String> {
        if let Some(argument) = self.arguments.first() {
            return Err(format!("nothing takes `{argument}`"));
        }
        match self.named.keys().next() {
            Some(name) => Err(format!("nothing takes `--{name}`")),
            None => Ok(()),
        }
    }
}

pub trait Plugin {
    /// What the workspace saves a pane of it under.
    const NAME: &'static str;
    /// A pane's title in the tab strip, unless its view says another.
    const TITLE: &'static str;
    /// What a pane of it keeps across runs.
    type State: Serialize + DeserializeOwned + Clone + PartialEq + 'static;

    /// The state of a new pane, made from what was given for it.
    fn create(given: Given) -> Result<Self::State, String>;
}

/// A plugin whose panes show sessions of one kind, which run in a runtime
/// of their own: what the host asks of it to list the sessions the
/// runtime runs and to end one.
pub trait SessionPlugin: Plugin {
    const KIND: horizon_workspace::SessionKind;
    /// A session as the shell holds it.
    type Session;
    /// The runtime the sessions run in.
    type Runtime: ?Sized;

    /// How a new session begins, from what was given for its pane.
    fn begin(given: Given) -> Result<Begins, String>;

    /// The sessions the runtime runs.
    fn running(runtime: &Self::Runtime) -> Result<Vec<Running>, String>;

    /// Ends a session the shell holds.
    fn end(session: &Self::Session);
}

/// How a new session begins.
#[derive(Clone, Debug, Default)]
pub struct Begins {
    /// What it is told first.
    pub prompt: Option<String>,
    /// Which of its kind's own it is of (an agent session's agent); none,
    /// its extension chooses or asks.
    pub variant: Option<String>,
    /// What else it was given by name, for its extension to take.
    pub named: BTreeMap<String, String>,
}

/// A session a runtime runs, and what the runtime says of it.
#[derive(Clone, Debug)]
pub struct Running {
    pub session: horizon_workspace::SessionId,
    /// Where it works.
    pub directory: Option<std::path::PathBuf>,
    /// The session it was derived from.
    pub parent: Option<horizon_workspace::SessionId>,
}
