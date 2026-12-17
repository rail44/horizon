//! The agent's configuration as its files say it: `config.toml`, what
//! `rad-agent configure` set up beside it (`providers.toml`, `providers/`)
//! and the keys. It is read when the process starts and again, when one of
//! the files changed, before a session is opened and at the start of a
//! turn. What is read is one value, shared by `Arc` and replaced whole, so
//! that nothing sees half of a change; a turn keeps the one it started
//! with.
//!
//! A changed file that cannot be read or does not parse leaves everything
//! as it was: no part of the change is taken, and each session is told once
//! of the change. A key the keystore does not answer holds a change back
//! only when the settings in use have a key of that name: only a key that
//! was there can be lost.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use horizon_sandbox::runtime::FenceRuntime;

use crate::assembly;
use crate::config::{self, Config, Context};
use crate::decision::{self, Decisions};
use crate::judge;
use crate::keys::{self, Keys};
use crate::parts::{Calls, Settings};
use crate::provider::known::Definition;
use crate::provider::setup::{Home, Setup};
use crate::provider::{self, Models, Unreached};
use crate::tools::place::Places;
use crate::{Prompting, Services};

/// Everything the configuration files say, as one value: the models
/// sessions run on, the decision model and the settings a session has with
/// it, the search service and what a prompt reads, the grants and the
/// sandbox runtime, and whether clearing and compaction run.
pub(crate) struct Configuration {
    /// The models sessions run on; why there is none to run on.
    pub(crate) models: Result<Arc<Models>, Unreached>,
    /// The decision model the judge and the continuation check ask.
    pub(crate) decisions: Option<Arc<Decisions>>,
    /// The settings the parts give a session.
    pub(crate) settings: Vec<Arc<dyn Settings>>,
    /// What every session's turns are given beyond where they work.
    pub(crate) services: Services,
    /// What shows the sessions' tool calls.
    pub(crate) calls: Calls,
    /// Where sessions work: the grants, the sandbox runtime and the
    /// temporary directories.
    pub(crate) places: Places,
    /// Whether clearing and compaction run.
    pub(crate) context: Context,
}

/// What the files say now, as [`Live::current`] found them.
#[derive(Clone)]
pub(crate) struct Current {
    pub(crate) configuration: Arc<Configuration>,
    /// A changed file that cannot be used, since the last read: the change
    /// it belongs to, and why. The settings from before are used.
    pub(crate) unusable: Option<Unusable>,
    /// The configuration this call replaced, when it read the files again.
    pub(crate) replaced: Option<Arc<Configuration>>,
}

/// A changed file that cannot be used.
#[derive(Clone)]
pub(crate) struct Unusable {
    /// Identifies the change: each failed read has one of its own, so a
    /// session tells of each once.
    pub(crate) id: u64,
    pub(crate) why: String,
}

/// The agent's configuration, and how to read it again from its files.
pub(crate) struct Live {
    source: Source,
    state: Mutex<State>,
    /// One read at a time: two sessions starting a turn at once read the
    /// files once.
    reading: tokio::sync::Mutex<()>,
}

/// Where the configuration comes from: the files, what is set up beside
/// `config.toml`, the keystore, and the environment as the process
/// started with it.
#[derive(Clone)]
struct Source {
    /// The file `config.toml`, where there is one.
    config: Option<PathBuf>,
    /// What is set up beside it.
    home: Home,
    environment: Environment,
    /// The operating system's keystore. Where `providers.toml` says the
    /// keys are kept in a file, `keys.toml` is read instead.
    keystore: Arc<dyn Keys>,
}

/// What the environment said when the process started: it stays as it was.
#[derive(Clone)]
struct Environment {
    /// `$HOME`: where a prompt reads the user's files, and what a leading
    /// `~/` in the configuration expands against.
    home: Option<PathBuf>,
    /// `fence` as found on `PATH`, for when `[sandbox]` names none.
    fence_on_path: PathBuf,
    /// Where sessions' temporary directories go.
    temp_root: PathBuf,
}

struct State {
    /// The watched files' metadata as of the last check.
    stamp: Stamp,
    /// Whether the keys are kept in `keys.toml`, which is then watched.
    keys_in_file: bool,
    /// What the files said when they were last read whole.
    configuration: Arc<Configuration>,
    /// The names of the keys the configuration in use was read with (their
    /// values are not kept): only a key that was there can be lost.
    keys: BTreeSet<String>,
    /// A changed file that could not be used since they were last read.
    unusable: Option<Unusable>,
    /// The files as they were at the last failed read: one that keeps
    /// failing is the same change to tell of.
    failed: Option<Stamp>,
    /// Given to the next failed read.
    next_failure: u64,
}

/// What one read of the files said.
struct Read {
    configuration: Configuration,
    keys_in_file: bool,
    /// The names of the keys that were there.
    keys: BTreeSet<String>,
    /// The names of the keys the keys could not answer, with why.
    unread: Vec<(String, String)>,
}

/// Why the files cannot be used.
struct Unread {
    why: String,
    /// Whether it is tried again at the next check: a keystore that is
    /// locked or not reached changes no file to notice when it answers.
    again: bool,
}

impl Unread {
    /// A file that cannot be read or does not parse.
    fn file(why: String) -> Self {
        Self { why, again: false }
    }

    /// A key the settings in use have that the keystore did not answer.
    fn keystore(why: String) -> Self {
        Self { why, again: true }
    }
}

/// The metadata of the watched files: a file that appeared or is gone is a
/// change too.
type Stamp = BTreeMap<PathBuf, Option<Mark>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Mark {
    modified: SystemTime,
    len: u64,
}

impl Live {
    /// The configuration read from the file `config`, what is set up at
    /// `home`, and `keys` (the operating system's keystore); `var` reads
    /// the environment, which stays as it is here.
    pub(crate) fn start(
        config: Option<PathBuf>,
        var: impl Fn(&str) -> Option<String>,
        home: &Home,
        keys: Arc<dyn Keys>,
    ) -> Self {
        let source = Source {
            config,
            home: home.clone(),
            environment: Environment {
                home: var("HOME")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from),
                fence_on_path: fence_on_path(&var),
                temp_root: std::env::temp_dir().join("rad-agent"),
            },
            keystore: keys,
        };
        // (Taken before the read: the keystore can wait on a person there,
        // and a file saved meanwhile is a change to read again.)
        let mut stamp = source.stamp(false);
        let read = source.begin();
        source.watch_keys(&mut stamp, read.keys_in_file);
        let state = State {
            stamp,
            keys_in_file: read.keys_in_file,
            configuration: Arc::new(read.configuration),
            keys: read.keys,
            unusable: None,
            failed: None,
            next_failure: 1,
        };
        Self {
            source,
            state: Mutex::new(state),
            reading: tokio::sync::Mutex::new(()),
        }
    }

    /// What the files said when they were last read: what an operation
    /// that does not check the files goes by.
    pub(crate) fn latest(&self) -> Current {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        Current {
            configuration: state.configuration.clone(),
            unusable: state.unusable.clone(),
            replaced: None,
        }
    }

    /// What the files say now: reads them again when they changed since
    /// the last check. A changed file that cannot be used leaves the
    /// settings as they were, and says why.
    pub(crate) async fn current(&self) -> Current {
        if self.unchanged() {
            return self.latest();
        }
        let _reading = self.reading.lock().await;
        let (stamp, keys_in_file) = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            (state.stamp.clone(), state.keys_in_file)
        };
        // (Taken before the read: a file that changes while it is read is
        // read again at the next check.)
        let fresh = self.source.stamp(keys_in_file);
        if fresh == stamp {
            return self.latest();
        }
        let source = self.source.clone();
        // The keystore waits on its own: the files are read off the async
        // threads.
        let read = tokio::task::spawn_blocking(move || source.read()).await;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match read {
            Ok(Ok(read)) => {
                // (A key the keys could not answer holds the reading back
                // only when taking it would lose a key the settings in use
                // have: only a key that was there can be lost.)
                let lost = read
                    .unread
                    .iter()
                    .find(|(name, _)| state.keys.contains(name));
                if let Some((name, why)) = lost {
                    let unread =
                        Unread::keystore(format!("could not read the key `{name}`: {why}"));
                    let unusable = state.failed(fresh, unread);
                    return Current {
                        configuration: state.configuration.clone(),
                        unusable: Some(unusable),
                        replaced: None,
                    };
                }
                let replaced =
                    std::mem::replace(&mut state.configuration, Arc::new(read.configuration));
                state.stamp = fresh;
                state.keys_in_file = read.keys_in_file;
                self.source.watch_keys(&mut state.stamp, read.keys_in_file);
                state.keys = read.keys;
                state.unusable = None;
                state.failed = None;
                Current {
                    configuration: state.configuration.clone(),
                    unusable: None,
                    replaced: Some(replaced),
                }
            }
            Ok(Err(unread)) => {
                let unusable = state.failed(fresh, unread);
                Current {
                    configuration: state.configuration.clone(),
                    unusable: Some(unusable),
                    replaced: None,
                }
            }
            Err(error) => {
                let unread = Unread::file(format!("reading the configuration failed: {error}"));
                let unusable = state.failed(fresh, unread);
                Current {
                    configuration: state.configuration.clone(),
                    unusable: Some(unusable),
                    replaced: None,
                }
            }
        }
    }

    /// Whether the watched files are as they were at the last check.
    fn unchanged(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.source.stamp(state.keys_in_file) == state.stamp
    }
}

impl State {
    /// Notes that the changed files `fresh` cannot be used: everything stays
    /// as it was, and this change is one to tell each session of. A failure
    /// that a keystore left is tried again at the next check; another is
    /// kept as seen until a file changes.
    fn failed(&mut self, fresh: Stamp, unread: Unread) -> Unusable {
        let same = self.failed.as_ref() == Some(&fresh);
        let id = match (same, &self.unusable) {
            (true, Some(unusable)) => unusable.id,
            _ => {
                let id = self.next_failure;
                self.next_failure += 1;
                id
            }
        };
        if !unread.again {
            self.stamp = fresh.clone();
        }
        self.failed = Some(fresh);
        let unusable = Unusable {
            id,
            why: unread.why,
        };
        self.unusable = Some(unusable.clone());
        unusable
    }
}

impl Source {
    /// What the process starts with: a file that cannot be used leaves
    /// what it held at its default, as it always has.
    fn begin(&self) -> Read {
        let config = config::read(self.config.as_deref());
        let setup = self.home.setup().unwrap_or_else(|why| {
            eprintln!("rad-agent: {why}");
            Setup::default()
        });
        let keys = keys::of(&self.home, &setup, self.keystore.as_ref());
        let asked = Asked::new(&keys);
        let configuration = self.build(
            &config,
            &setup,
            provider::set_up(&self.home, &setup),
            &asked,
        );
        Read {
            configuration,
            keys_in_file: keys::in_file(&self.home, &setup),
            keys: asked.present(),
            unread: asked.unread(),
        }
    }

    /// Everything the files say; why they cannot be used when a file
    /// cannot be read or does not parse. Which keys it was read with, and
    /// which it could not read, are kept for the check of the reading.
    fn read(&self) -> Result<Read, Unread> {
        let config = config::load(self.config.as_deref()).map_err(Unread::file)?;
        let setup = self.home.setup().map_err(Unread::file)?;
        let keys = keys::of(&self.home, &setup, self.keystore.as_ref());
        if let Some(file) = keys.file() {
            file.check().map_err(Unread::file)?;
        }
        let set_up = provider::set_up(&self.home, &setup).map_err(Unread::file)?;
        let asked = Asked::new(&keys);
        let configuration = self.build(&config, &setup, Ok(set_up), &asked);
        Ok(Read {
            configuration,
            keys_in_file: keys::in_file(&self.home, &setup),
            keys: asked.present(),
            unread: asked.unread(),
        })
    }

    /// What the configuration is of `config` and `setup`, the providers
    /// `set_up` (or why they are not) and `keys`. What a file that parsed
    /// gets wrong is said on standard error.
    fn build(
        &self,
        config: &Config,
        setup: &Setup,
        set_up: Result<Vec<Definition>, String>,
        keys: &dyn Keys,
    ) -> Configuration {
        let fence = (config.sandbox.fence_path(self.environment.home.as_deref()))
            .unwrap_or_else(|| self.environment.fence_on_path.clone());
        let models = match set_up {
            Ok(set_up) => provider::Models::read(config, set_up, keys),
            Err(why) => Err(Unreached {
                why,
                configure: false,
            }),
        };
        let models = models.map(Arc::new);
        if let Err(unreached) = &models {
            eprintln!("rad-agent: no model to run on: {}", unreached.why);
        }
        let decisions = match decision::Decisions::read(config, setup, keys, judge::TIMEOUT) {
            Some(Ok(reached)) => Some(Arc::new(reached)),
            Some(Err(why)) => {
                eprintln!("rad-agent: no decision model: {why}");
                None
            }
            None => None,
        };
        // A key that is not read is none: the search goes without one.
        let exa = (keys.get(&crate::tools::web::search::KEY.kept_as())).unwrap_or_default();
        let services = Services {
            search: match crate::tools::web::search::Exa::with_key(exa) {
                Some(exa) => Some(Arc::new(exa) as Arc<dyn crate::tools::web::Search>),
                None => (crate::tools::web::search::ExaPublic::new())
                    .map(|exa| Arc::new(exa) as Arc<dyn crate::tools::web::Search>),
            },
            prompting: Arc::new(Prompting::new(
                self.environment.home.clone(),
                config::trusted_projects(config, self.environment.home.as_deref()),
            )),
        };
        Configuration {
            settings: assembly::settings(decisions.is_some()),
            calls: assembly::calls(&services),
            models,
            decisions,
            places: Places::new(
                config::project_grants(config, self.environment.home.as_deref()),
                Arc::new(FenceRuntime::new(fence)),
                self.environment.temp_root.clone(),
            ),
            services,
            context: config.context,
        }
    }

    /// The metadata of the files the configuration comes from: `config.toml`,
    /// `providers.toml`, the files of `providers/`, and `keys.toml` where the
    /// keys are kept in a file (or one is there to be fixed).
    fn stamp(&self, keys_in_file: bool) -> Stamp {
        let mut stamp = Stamp::new();
        if let Some(config) = &self.config {
            stamp.insert(config.clone(), mark(config));
        }
        let Some(dir) = self.home.directory() else {
            return stamp;
        };
        let providers = dir.join("providers.toml");
        stamp.insert(providers.clone(), mark(&providers));
        if let Ok(entries) = std::fs::read_dir(dir.join("providers")) {
            for entry in entries.flatten() {
                let path = entry.path();
                stamp.insert(path.clone(), mark(&path));
            }
        }
        if let Some(keys) = self.home.keys_file() {
            let keys_mark = mark(&keys);
            // (One that is there is watched even where the keys are kept in
            // the keystore: a `providers.toml` that changed to a file of
            // keys and could not be used yet is fixed by fixing the file.)
            if keys_in_file || keys_mark.is_some() {
                stamp.insert(keys, keys_mark);
            }
        }
        stamp
    }

    /// Keeps `keys.toml` in `stamp` where it is watched: where the keys are
    /// kept in a file, or where the file is there.
    fn watch_keys(&self, stamp: &mut Stamp, keys_in_file: bool) {
        let Some(keys) = self.home.keys_file() else {
            return;
        };
        if keys_in_file || mark(&keys).is_some() {
            stamp.entry(keys).or_insert(None);
        } else {
            stamp.remove(&keys);
        }
    }
}

/// The keys a reading asks for, noting which were there and which the keys
/// could not answer: a keystore that is locked or not reached leaves a key
/// unread.
struct Asked<'a> {
    keys: &'a dyn Keys,
    answers: Mutex<Answers>,
}

#[derive(Default)]
struct Answers {
    /// The names of the keys that were there (their values are not kept).
    present: BTreeSet<String>,
    /// The names of the keys the keys could not answer, with why.
    unread: Vec<(String, String)>,
}

impl<'a> Asked<'a> {
    fn new(keys: &'a dyn Keys) -> Self {
        Self {
            keys,
            answers: Mutex::new(Answers::default()),
        }
    }

    /// The names of the keys that were there.
    fn present(&self) -> BTreeSet<String> {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.present.clone()
    }

    /// The names of the keys the keys could not answer, with why.
    fn unread(&self) -> Vec<(String, String)> {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.unread.clone()
    }
}

impl Keys for Asked<'_> {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let read = self.keys.get(name);
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        match &read {
            Ok(Some(key)) if !key.is_empty() => {
                answers.present.insert(name.to_string());
            }
            Err(why) => answers.unread.push((name.to_string(), why.clone())),
            _ => {}
        }
        read
    }

    fn set(&self, name: &str, key: &str) -> Result<(), String> {
        self.keys.set(name, key)
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        self.keys.remove(name)
    }
}

/// `path`'s metadata, when it is there.
fn mark(path: &Path) -> Option<Mark> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(Mark {
        modified: metadata.modified().ok()?,
        len: metadata.len(),
    })
}

/// `fence` as found on `PATH`, or the bare name (which then fails to
/// start, and the sandbox reads as unavailable).
fn fence_on_path(var: impl Fn(&str) -> Option<String>) -> PathBuf {
    (var("PATH").iter())
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("fence"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from("fence"))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use crate::configure::{self, Ask};
    use crate::keys::Held;
    use crate::provider::known;

    /// A directory of the test's own, with `config.toml` naming `local/m`
    /// and the endpoint `local`.
    fn configured(about: &str) -> (tempfile::TempDir, Home) {
        let dir = tempfile::Builder::new()
            .prefix(&format!("rad-agent-live-{about}-"))
            .tempdir()
            .unwrap();
        let home = Home::at(dir.path());
        std::fs::write(
            dir.path().join("config.toml"),
            "default_model = { provider = \"local\", model = \"m\" }\n",
        )
        .unwrap();
        home.save_custom(&known::endpoint("local", "http://127.0.0.1:9/v1"))
            .unwrap();
        (dir, home)
    }

    fn live(home: &Home, keys: Arc<dyn Keys>) -> Live {
        Live::start(
            Some(home.directory().unwrap().join("config.toml")),
            |_| None,
            home,
            keys,
        )
    }

    fn default_model(configuration: &Configuration) -> String {
        let models = configuration.models.as_ref().expect("models");
        models.default_choice().model.clone()
    }

    #[test]
    fn a_changed_file_is_read_again_and_an_unchanged_one_is_not() {
        let (dir, home) = configured("changed");
        let keys: Arc<dyn Keys> = Arc::new(Held::of(&[("local", "secret")]));
        let live = live(&home, keys);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = live.current().await;
            assert!(first.replaced.is_none());
            assert!(first.unusable.is_none());
            assert_eq!(default_model(&first.configuration), "m");
            std::fs::write(
                dir.path().join("config.toml"),
                "default_model = { provider = \"local\", model = \"m2\" }\n",
            )
            .unwrap();
            let second = live.current().await;
            assert!(second.replaced.is_some());
            assert_eq!(default_model(&second.configuration), "m2");
            let third = live.current().await;
            assert!(third.replaced.is_none());
            assert_eq!(default_model(&third.configuration), "m2");
        });
    }

    #[test]
    fn a_changed_file_that_does_not_parse_keeps_the_settings_and_its_change_is_one_to_tell() {
        let (dir, home) = configured("broken");
        let keys: Arc<dyn Keys> = Arc::new(Held::of(&[("local", "secret")]));
        let live = live(&home, keys);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = live.current().await;
            assert!(first.unusable.is_none());
            std::fs::write(dir.path().join("config.toml"), "default_model = {\n").unwrap();
            let broken = live.current().await;
            assert!(broken.replaced.is_none());
            assert_eq!(default_model(&broken.configuration), "m");
            let unusable = broken.unusable.expect("a change to tell of");
            assert!(unusable.why.contains("config.toml"), "{}", unusable.why);
            assert!(unusable.why.contains("could not parse"), "{}", unusable.why);
            // The same change is not read again, and is the one to tell of.
            let again = live.current().await;
            assert!(again.replaced.is_none());
            assert_eq!(
                again.unusable.map(|unusable| unusable.id),
                Some(unusable.id)
            );
            // Right again: the change is taken.
            std::fs::write(
                dir.path().join("config.toml"),
                "default_model = { provider = \"local\", model = \"m2\" }\n",
            )
            .unwrap();
            let fixed = live.current().await;
            assert!(fixed.replaced.is_some());
            assert!(fixed.unusable.is_none());
            assert_eq!(default_model(&fixed.configuration), "m2");
            // Broken again: a change of its own.
            std::fs::write(dir.path().join("config.toml"), "default_model = {\n").unwrap();
            let broken_again = live.current().await;
            let other = broken_again.unusable.expect("a change to tell of");
            assert_ne!(other.id, unusable.id);
            assert_eq!(default_model(&broken_again.configuration), "m2");
        });
    }

    /// A keystore that counts what is asked of it.
    struct Counting(Held, AtomicUsize);

    impl Keys for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            if name == "local" {
                self.1.fetch_add(1, Ordering::SeqCst);
            }
            self.0.get(name)
        }

        fn set(&self, name: &str, key: &str) -> Result<(), String> {
            self.0.set(name, key)
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.0.remove(name)
        }
    }

    #[test]
    fn two_reads_at_once_read_the_files_once() {
        let (dir, home) = configured("at-once");
        let keys = Arc::new(Counting(
            Held::of(&[("local", "secret")]),
            AtomicUsize::new(0),
        ));
        let live = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        let read = keys.1.load(Ordering::SeqCst);
        std::fs::write(
            dir.path().join("config.toml"),
            "default_model = { provider = \"local\", model = \"m2\" }\n",
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (a, b) = tokio::join!(live.current(), live.current());
            assert_eq!(default_model(&a.configuration), "m2");
            assert_eq!(default_model(&b.configuration), "m2");
        });
        assert_eq!(keys.1.load(Ordering::SeqCst) - read, 1);
    }

    #[test]
    fn the_keys_of_a_file_are_read_again_when_the_file_changes() {
        let (dir, home) = configured("keys-file");
        std::fs::write(dir.path().join("providers.toml"), "keys = \"file\"\n").unwrap();
        let keys: Arc<dyn Keys> = Arc::new(Held::default());
        let live = live(&home, keys);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = live.current().await;
            let models = first.configuration.models.as_ref().unwrap();
            assert!(models.model(models.default_choice()).is_err());
            // The key file appears: the provider is reached.
            std::fs::write(dir.path().join("keys.toml"), "local = \"secret\"\n").unwrap();
            let keyed = live.current().await;
            assert!(keyed.replaced.is_some());
            let models = keyed.configuration.models.as_ref().unwrap();
            assert!(models.model(models.default_choice()).is_ok());
            // One that does not parse leaves the settings as they were.
            std::fs::write(dir.path().join("keys.toml"), "local = \n").unwrap();
            let broken = live.current().await;
            assert!(broken.replaced.is_none());
            let unusable = broken.unusable.expect("a change to tell of");
            assert!(unusable.why.contains("keys.toml"), "{}", unusable.why);
            let models = broken.configuration.models.as_ref().unwrap();
            assert!(models.model(models.default_choice()).is_ok());
        });
    }

    /// A person who answers what a test wrote for them.
    struct Scripted(VecDeque<&'static str>);

    impl Ask for Scripted {
        fn pick(&mut self, prompt: &str, choices: &[String]) -> Result<Option<usize>, String> {
            let part = self
                .0
                .pop_front()
                .unwrap_or_else(|| panic!("nothing answers `{prompt}`"));
            let place = choices.iter().position(|choice| choice.contains(part));
            Ok(Some(
                place.unwrap_or_else(|| panic!("no `{part}` in {choices:?}")),
            ))
        }

        fn text(&mut self, _prompt: &str) -> Result<String, String> {
            Ok(self.0.pop_front().unwrap_or_default().to_string())
        }

        fn secret(&mut self, _prompt: &str) -> Result<String, String> {
            Ok(self.0.pop_front().unwrap_or_default().to_string())
        }

        fn say(&mut self, _line: &str) {}
    }

    #[test]
    fn a_key_stored_by_configure_is_seen() {
        let (dir, home) = configured("configure");
        let keys = Arc::new(Held::default());
        let live = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = live.current().await;
            let models = first.configuration.models.as_ref().unwrap();
            assert!(models.model(models.default_choice()).is_err());
            let mut person = Scripted(VecDeque::from([
                "[local]",
                "Store a new key",
                "secret",
                "Done",
            ]));
            configure::run(&home, keys.as_ref(), &mut person).unwrap();
            assert!(dir.path().join("providers.toml").exists());
            let keyed = live.current().await;
            assert!(keyed.replaced.is_some());
            let models = keyed.configuration.models.as_ref().unwrap();
            assert!(models.model(models.default_choice()).is_ok());
        });
    }

    /// A keystore whose client waits on a runtime of its own, as the
    /// operating system's does.
    struct Waiting(Held);

    impl Keys for Waiting {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.block_on(async {});
            }
            self.0.get(name)
        }

        fn set(&self, name: &str, key: &str) -> Result<(), String> {
            self.0.set(name, key)
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.0.remove(name)
        }
    }

    #[test]
    fn the_keystore_is_read_off_the_async_threads() {
        let (dir, home) = configured("waiting");
        let keys: Arc<dyn Keys> = Arc::new(Waiting(Held::of(&[("local", "secret")])));
        // As the process starts: before its runtime is made.
        let live = live(&home, keys);
        std::fs::write(
            dir.path().join("config.toml"),
            "default_model = { provider = \"local\", model = \"m2\" }\n",
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let current = runtime.block_on(live.current());
        assert!(
            current.unusable.is_none(),
            "{:?}",
            current.unusable.map(|unusable| unusable.why)
        );
        assert!(current.replaced.is_some());
        assert_eq!(default_model(&current.configuration), "m2");
    }

    fn configured_on(dir: &Path, model: &str) {
        std::fs::write(
            dir.join("config.toml"),
            format!("default_model = {{ provider = \"local\", model = \"{model}\" }}\n"),
        )
        .unwrap();
    }

    /// A keystore that saves `config` while it waits on the first key it is
    /// asked for, as a person does while a keystore prompt waits.
    struct Saving {
        held: Held,
        config: PathBuf,
        saved: AtomicBool,
    }

    impl Keys for Saving {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            if !self.saved.swap(true, Ordering::SeqCst) {
                configured_on(self.config.parent().unwrap(), "m2");
            }
            self.held.get(name)
        }

        fn set(&self, name: &str, key: &str) -> Result<(), String> {
            self.held.set(name, key)
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.held.remove(name)
        }
    }

    #[test]
    fn a_file_saved_while_the_start_waits_on_the_keystore_is_seen_as_a_change() {
        let (dir, home) = configured("saved");
        let keys: Arc<dyn Keys> = Arc::new(Saving {
            held: Held::of(&[("local", "secret")]),
            config: dir.path().join("config.toml"),
            saved: AtomicBool::new(false),
        });
        let live = live(&home, keys);
        assert_eq!(default_model(&live.latest().configuration), "m");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let current = runtime.block_on(live.current());
        assert!(
            current.replaced.is_some(),
            "the file saved while the start read is a change"
        );
        assert_eq!(default_model(&current.configuration), "m2");
    }

    /// A keystore that is locked: it answers no key while it is.
    struct Locked {
        held: Held,
        locked: AtomicBool,
    }

    impl Keys for Locked {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            if self.locked.load(Ordering::SeqCst) {
                return Err("the keystore is locked".to_string());
            }
            self.held.get(name)
        }

        fn set(&self, name: &str, key: &str) -> Result<(), String> {
            self.held.set(name, key)
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.held.remove(name)
        }
    }

    #[test]
    fn a_keystore_that_does_not_answer_keeps_the_settings_and_is_tried_again() {
        let (dir, home) = configured("locked");
        let keys = Arc::new(Locked {
            held: Held::of(&[("local", "secret")]),
            locked: AtomicBool::new(false),
        });
        let live = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = live.current().await;
            assert_eq!(default_model(&first.configuration), "m");
            // Locked, a change is not taken; the session is told of it.
            keys.locked.store(true, Ordering::SeqCst);
            configured_on(dir.path(), "m2");
            let locked = live.current().await;
            assert!(locked.replaced.is_none());
            assert_eq!(default_model(&locked.configuration), "m");
            let unusable = locked.unusable.expect("a change to tell of");
            assert!(unusable.why.contains("keystore"), "{}", unusable.why);
            assert!(unusable.why.contains("local"), "{}", unusable.why);
            // Tried again at each check: the same change, told once.
            for _ in 0..3 {
                let again = live.current().await;
                assert!(again.replaced.is_none());
                assert_eq!(
                    again.unusable.map(|unusable| unusable.id),
                    Some(unusable.id)
                );
                assert_eq!(default_model(&again.configuration), "m");
            }
            // Another change while it is locked is a change of its own.
            configured_on(dir.path(), "m3");
            let other = live.current().await;
            let other = other.unusable.expect("a change to tell of");
            assert_ne!(other.id, unusable.id);
            // Unlocked, the change is taken without any file changing.
            keys.locked.store(false, Ordering::SeqCst);
            let taken = live.current().await;
            assert!(taken.replaced.is_some());
            assert!(taken.unusable.is_none());
            assert_eq!(default_model(&taken.configuration), "m3");
        });
    }

    /// A keystore that refuses one key from the moment it is told to.
    struct Refusing {
        held: Held,
        name: &'static str,
        refusing: AtomicBool,
    }

    impl Refusing {
        fn new(held: Held, name: &'static str) -> Self {
            Self {
                held,
                name,
                refusing: AtomicBool::new(false),
            }
        }

        fn refuse(&self) {
            self.refusing.store(true, Ordering::SeqCst);
        }
    }

    impl Keys for Refusing {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            if self.refusing.load(Ordering::SeqCst) && name == self.name {
                return Err("the keystore refused".to_string());
            }
            self.held.get(name)
        }

        fn set(&self, name: &str, key: &str) -> Result<(), String> {
            self.held.set(name, key)
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            self.held.remove(name)
        }
    }

    #[test]
    fn only_the_keys_a_reading_asks_for_count() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // A key the reading never asks for does not stop it.
        let (dir, home) = configured("unasked");
        let keys = Arc::new(Refusing::new(
            Held::of(&[("local", "secret")]),
            "someone_else",
        ));
        keys.refuse();
        let reading = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        configured_on(dir.path(), "m2");
        runtime.block_on(async {
            let current = reading.current().await;
            assert!(current.unusable.is_none());
            assert!(current.replaced.is_some());
        });
        // The search key is one it asks for: the one in use is lost.
        let (dir, home) = configured("asked");
        let keys = Arc::new(Refusing::new(
            Held::of(&[("local", "secret"), ("web_search.exa", "search-key")]),
            "web_search.exa",
        ));
        let reading = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        keys.refuse();
        configured_on(dir.path(), "m2");
        runtime.block_on(async {
            let current = reading.current().await;
            assert!(current.replaced.is_none());
            let unusable = current.unusable.expect("a change to tell of");
            assert!(unusable.why.contains("web_search.exa"), "{}", unusable.why);
        });
    }

    /// A keystore that never answers, counting what is asked of it.
    struct Never(AtomicUsize);

    impl Keys for Never {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(format!("the keystore: no entry for `{name}`"))
        }

        fn set(&self, _name: &str, _key: &str) -> Result<(), String> {
            Err("the keystore: no service".to_string())
        }

        fn remove(&self, _name: &str) -> Result<(), String> {
            Err("the keystore: no service".to_string())
        }
    }

    #[test]
    fn a_keystore_that_never_answers_takes_a_change_with_a_provider_that_needs_no_key() {
        // A directory of the test's own whose model is the built-in
        // provider that takes no key.
        let dir = tempfile::Builder::new()
            .prefix("rad-agent-live-keyless-")
            .tempdir()
            .unwrap();
        let home = Home::at(dir.path());
        std::fs::write(
            dir.path().join("config.toml"),
            "default_model = { provider = \"ollama\", model = \"m\" }\n",
        )
        .unwrap();
        home.save(&Setup {
            enabled: vec!["ollama".to_string()],
            ..Setup::default()
        })
        .unwrap();
        let keys = Arc::new(Never(AtomicUsize::new(0)));
        let live = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        assert_eq!(default_model(&live.latest().configuration), "m");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // The key it could not read (the search's) is none in use:
            // the change is taken.
            std::fs::write(
                dir.path().join("config.toml"),
                "default_model = { provider = \"ollama\", model = \"m2\" }\n",
            )
            .unwrap();
            let taken = live.current().await;
            assert!(taken.unusable.is_none());
            assert!(taken.replaced.is_some());
            assert_eq!(default_model(&taken.configuration), "m2");
            // Not tried again until a file changes.
            let read = keys.0.load(Ordering::SeqCst);
            let again = live.current().await;
            assert!(again.replaced.is_none());
            assert!(again.unusable.is_none());
            assert_eq!(keys.0.load(Ordering::SeqCst), read);
        });
    }

    #[test]
    fn a_new_provider_whose_key_cannot_be_read_is_taken_when_no_key_in_use_is_lost() {
        let (_dir, home) = configured("new-provider");
        let keys = Arc::new(Refusing::new(Held::of(&[("local", "secret")]), "other"));
        keys.refuse();
        let live = live(&home, Arc::clone(&keys) as Arc<dyn Keys>);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let first = live.current().await;
            assert_eq!(default_model(&first.configuration), "m");
            // A provider appears whose key cannot be read: the key in use
            // is still there, so the change is taken.
            home.save_custom(&known::endpoint("other", "http://127.0.0.1:9/v1"))
                .unwrap();
            let taken = live.current().await;
            assert!(taken.unusable.is_none());
            assert!(taken.replaced.is_some());
            let models = taken.configuration.models.as_ref().unwrap();
            assert!(models.model(models.default_choice()).is_ok());
            let other = crate::provider::Choice {
                provider: "other".to_string(),
                model: "m".to_string(),
            };
            assert!(models.reaches(&other));
            let Err(unreached) = models.model(&other) else {
                panic!("a provider whose key could not be read gave a model");
            };
            assert!(
                unreached.why.contains("its key was not read"),
                "{unreached}"
            );
        });
    }
}
