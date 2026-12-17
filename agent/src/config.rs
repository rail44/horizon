//! The agent's own configuration file, `config.toml` in its config
//! directory (`agent/config.example.toml` shows every key): which models
//! run, how a conversation near its model's window is managed, the sandbox
//! runtime, what each project's sessions start with, and which projects
//! are trusted to add to the prompt.
//!
//! The providers the model pairs name are not in this file:
//! `rad-agent configure` sets them up beside it
//! (docs/provider-configuration.md).
//!
//! A missing file is the defaults. What a file gets wrong is said on
//! standard error and left out; a file that does not parse is the
//! defaults ([`load`] says why it cannot be used).

pub mod grants;

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub use grants::{ProjectGrant, RawGrantsConfig, RawProjectGrant};

/// The variable that names the file, in place of the one in the config
/// directory.
pub const PATH_VAR: &str = "RAD_AGENT_CONFIG";

/// The agent's directory under the user's config directory.
const DIRECTORY: &str = "rad-agent";

/// The file: the one [`PATH_VAR`] names, else `config.toml` of the agent's
/// directory under `XDG_CONFIG_HOME`, else under `~/.config`. `var` reads
/// the environment.
pub fn path(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    if let Some(path) = set(PATH_VAR) {
        return Some(PathBuf::from(path));
    }
    let config_home = match set("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(set("HOME")?).join(".config"),
    };
    Some(config_home.join(DIRECTORY).join("config.toml"))
}

/// The file's schema. Every key is optional, and so is the file.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// `default_model = { provider, model }`: what a session runs on.
    /// `None` (or a pair that does not resolve) is no model at all.
    #[serde(deserialize_with = "deserialize_lenient_model_pair")]
    pub default_model: Option<RawModelPair>,
    /// `small_model = { provider, model }`: the model titles are made
    /// with; `None` (or an invalid pair) has the session's own make them.
    #[serde(deserialize_with = "deserialize_lenient_model_pair")]
    pub small_model: Option<RawModelPair>,
    /// `decision_model = { provider, model }`: the System One decision
    /// model approval judgments and turn-continuation checks ask. The
    /// provider names a decision endpoint; `None` (or an invalid pair)
    /// disables both.
    #[serde(deserialize_with = "deserialize_lenient_model_pair")]
    pub decision_model: Option<RawModelPair>,
    /// `[context]`: see [`Context`].
    pub context: Context,
    /// `[sandbox]`: see [`Sandbox`].
    pub sandbox: Sandbox,
    /// `[grants]`: per-project filesystem trees and network destinations
    /// sessions start with. See the [`grants`] module.
    pub grants: RawGrantsConfig,
    /// `trusted_projects`: absolute repository toplevels whose repository
    /// content (its skills, its `AGENTS.md` instructions) a session may
    /// load into its system prompt. Each entry is the project's
    /// main-repository toplevel, as `[[grants.project]]`'s `root` is.
    pub trusted_projects: Vec<String>,
}

/// `[context]`: what the agent does as a session's conversation nears its
/// model's window (docs/agent-oikit-runtime-design.md, "文脈の管理").
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Context {
    /// Whether old tool results are sent as a line saying what they were.
    /// Default on.
    pub clearing: bool,
    /// Whether the conversation's earlier part is summarized. Default on.
    pub compaction: bool,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            clearing: true,
            compaction: true,
        }
    }
}

/// `[sandbox]`: the runtime `bash` calls are contained by.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sandbox {
    /// The `fence` binary. `None`: `fence` as found on `PATH`. A leading
    /// `~/` is expanded against `$HOME`.
    pub fence: Option<String>,
}

impl Sandbox {
    /// The configured `fence` path, `~/` expanded against `home`; `None`
    /// when unset.
    pub fn fence_path(&self, home: Option<&Path>) -> Option<PathBuf> {
        let fence = self.fence.as_deref()?.trim();
        if fence.is_empty() {
            return None;
        }
        Some(match fence.strip_prefix("~/") {
            Some(rest) => home.map_or_else(|| PathBuf::from(fence), |home| home.join(rest)),
            None => PathBuf::from(fence),
        })
    }
}

/// A top-level `{ provider, model }` pair as the file writes it: the name
/// of a provider `rad-agent configure` has set up, plus a model id.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawModelPair {
    pub provider: String,
    pub model: String,
    /// The reasoning effort a session starts with (`"none"`, `"minimal"`,
    /// ... `"max"`), read on `default_model` only.
    pub effort: Option<String>,
    /// The model's context window in tokens, read on `default_model` only:
    /// what context management is sized by when the provider does not say
    /// it, or says more than it serves.
    pub context_window: Option<usize>,
}

/// A `{ provider, model }` pair that is set and names a model. Whether its
/// provider is one that is set up is the provider module's to say.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedModelPair {
    pub provider: String,
    pub model: String,
    /// The pair's `effort`, as written.
    pub effort: Option<String>,
    /// The pair's `context_window`, as written.
    pub context_window: Option<usize>,
}

impl Config {
    /// The `default_model` pair, or why there is none.
    pub fn resolved_default_model(&self) -> Result<ResolvedModelPair, String> {
        resolve_pair(DEFAULT_MODEL_KEY, self.default_model.as_ref())
    }

    /// The `small_model` pair, or why there is none.
    pub fn resolved_small_model(&self) -> Result<ResolvedModelPair, String> {
        resolve_pair(SMALL_MODEL_KEY, self.small_model.as_ref())
    }

    /// The `decision_model` pair, or why there is none. Its provider names
    /// a decision endpoint `rad-agent configure` has set up.
    pub fn resolved_decision_model(&self) -> Result<ResolvedModelPair, String> {
        resolve_pair(DECISION_MODEL_KEY, self.decision_model.as_ref())
    }
}

/// The key naming the sessions' default model.
pub const DEFAULT_MODEL_KEY: &str = "default_model";
/// The key naming the model titles are made with.
pub const SMALL_MODEL_KEY: &str = "small_model";
/// The key naming the decision model approval judgments and
/// turn-continuation checks ask.
pub const DECISION_MODEL_KEY: &str = "decision_model";

/// What stops working while the pair under `key` is not there.
fn pair_consequence(key: &str) -> &'static str {
    match key {
        DEFAULT_MODEL_KEY => "sessions start without a model",
        DECISION_MODEL_KEY => {
            "approval judgments and turn-continuation checks are disabled: calls are put to a \
             person"
        }
        _ => "titles are disabled",
    }
}

/// One `{ provider, model }` pair, set and naming a provider and a model.
/// The error names `key` and what runs instead.
fn resolve_pair(key: &str, pair: Option<&RawModelPair>) -> Result<ResolvedModelPair, String> {
    let consequence = pair_consequence(key);
    let pair = pair.ok_or_else(|| {
        format!(
            "{key}: not set — {consequence} (set {key} = {{ provider = \"...\", model = \"...\" }})"
        )
    })?;
    if pair.provider.is_empty() {
        return Err(format!("{key}: names no provider — {consequence}"));
    }
    if pair.model.is_empty() {
        return Err(format!("{key}: has no model id — {consequence}"));
    }
    Ok(ResolvedModelPair {
        provider: pair.provider.clone(),
        model: pair.model.clone(),
        effort: pair.effort.clone(),
        context_window: pair.context_window,
    })
}

/// Deserializes a `{ provider, model }` pair leniently: a value that is
/// not such a table is `None` instead of failing the whole file's parse.
/// [`key_warnings`] names the wrong shape.
fn deserialize_lenient_model_pair<'de, D>(deserializer: D) -> Result<Option<RawModelPair>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<toml::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match value {
        toml::Value::Table(_) => value.try_into().ok(),
        _ => None,
    }))
}

/// Why each model pair does not resolve, for those that do not.
pub fn pair_warnings(config: &Config) -> Vec<String> {
    let pairs = [
        config.resolved_default_model(),
        config.resolved_small_model(),
        config.resolved_decision_model(),
    ];
    pairs.into_iter().filter_map(Result::err).collect()
}

/// This process's `$HOME`, as the sandbox reads it: the `~` expansions
/// here and its "is this tree `$HOME` itself?" refusal agree.
fn home_dir() -> Option<PathBuf> {
    horizon_sandbox::home_dir()
}

/// Every validated `[[grants.project]]` entry, a leading `~/` expanded
/// against `home`. Entries refused (over-broad, unexpandable) are dropped,
/// having been warned of when the file was read.
pub fn project_grants(config: &Config, home: Option<&Path>) -> Vec<ProjectGrant> {
    grants::resolve(&config.grants.project, home).0
}

/// Every `trusted_projects` entry, expanded as `[[grants.project]]`'s
/// `root` is (a leading `~/` against `$HOME`, then required to be
/// absolute), and the entries that are not such a path.
fn resolve_trusted(config: &Config, home: Option<&Path>) -> (Vec<PathBuf>, Vec<String>) {
    let mut resolved = Vec::new();
    let mut warnings = Vec::new();
    for entry in &config.trusted_projects {
        match grants::expand(entry, home) {
            Some(path) => grants::push_unique(&mut resolved, &path),
            None => warnings.push(format!(
                "trusted_projects: entry {entry:?} is not an absolute path (and no $HOME is set \
                 to expand a leading \"~/\" against), ignoring it"
            )),
        }
    }
    (resolved, warnings)
}

/// The projects trusted to add their skills and `AGENTS.md` instructions
/// to the prompt (`prompting`), a leading `~/` expanded against `home`.
pub fn trusted_projects(config: &Config, home: Option<&Path>) -> Vec<PathBuf> {
    resolve_trusted(config, home).0
}

/// The file's contents as a [`Config`], or why they are not one.
pub fn parse(contents: &str) -> Result<Config, String> {
    let root = toml::from_str::<toml::Table>(contents).map_err(|error| error.to_string())?;
    toml::Value::Table(root)
        .try_into()
        .map_err(|error: toml::de::Error| error.to_string())
}

/// The file at `path`: the defaults where there is none, or why it is not
/// read or does not parse. What it gets wrong is said on standard error.
pub fn load(path: Option<&Path>) -> Result<Config, String> {
    let Some(path) = path else {
        return Ok(Config::default());
    };
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Config::default());
        }
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    let config =
        parse(&contents).map_err(|error| format!("could not parse {}: {error}", path.display()))?;
    for warning in warnings(&contents, &config) {
        warn(warning);
    }
    Ok(config)
}

/// The file at `path`: the defaults where there is none, or where it is
/// not read or does not parse. What it gets wrong is said on standard
/// error.
pub fn read(path: Option<&Path>) -> Config {
    load(path).unwrap_or_else(|why| {
        warn(format_args!("{why} -- using the defaults"));
        Config::default()
    })
}

fn warn(message: impl std::fmt::Display) {
    eprintln!("rad-agent config: {message}");
}

/// What a file that parsed as `config` gets wrong: keys nothing reads,
/// grants and trusted projects refused, model pairs that do not resolve.
fn warnings(contents: &str, config: &Config) -> Vec<String> {
    let home = home_dir();
    let mut warnings = key_warnings(contents);
    warnings.extend(grants::resolve(&config.grants.project, home.as_deref()).1);
    warnings.extend(resolve_trusted(config, home.as_deref()).1);
    warnings.extend(pair_warnings(config));
    warnings
}

/// The keys the file's top level reads.
const TOP_LEVEL_KEYS: &[&str] = &[
    DEFAULT_MODEL_KEY,
    SMALL_MODEL_KEY,
    DECISION_MODEL_KEY,
    "context",
    "sandbox",
    "grants",
    "trusted_projects",
];
/// The keys `default_model` reads; the other pairs read the first two.
const PAIR_KEYS: &[&str] = &["provider", "model", "effort", "context_window"];
/// The keys each section reads, by the section's name.
const SECTION_KEYS: &[(&str, &[&str])] = &[
    ("context", &["clearing", "compaction"]),
    ("sandbox", &["fence"]),
    ("grants", &["project"]),
];
/// The keys a `[[grants.project]]` entry reads.
const PROJECT_GRANT_KEYS: &[&str] = &["root", "trees", "network"];

/// A warning for each key nothing reads (serde drops one silently), and
/// for each model pair that is not an inline table.
fn key_warnings(contents: &str) -> Vec<String> {
    let Ok(root) = toml::from_str::<toml::Table>(contents) else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    let warnings = &mut warnings;
    unread(warnings, "top level", &root, TOP_LEVEL_KEYS);
    for (section, known) in SECTION_KEYS {
        if let Some(toml::Value::Table(table)) = root.get(*section) {
            unread(warnings, &format!("[{section}]"), table, known);
        }
    }
    let projects = (root.get("grants"))
        .and_then(|grants| grants.get("project"))
        .and_then(toml::Value::as_array);
    for entry in projects.into_iter().flatten() {
        if let toml::Value::Table(table) = entry {
            unread(warnings, "[[grants.project]]", table, PROJECT_GRANT_KEYS);
        }
    }
    for key in [DEFAULT_MODEL_KEY, SMALL_MODEL_KEY, DECISION_MODEL_KEY] {
        let known = match key {
            DEFAULT_MODEL_KEY => PAIR_KEYS,
            _ => &PAIR_KEYS[..2],
        };
        match root.get(key) {
            Some(toml::Value::Table(table)) => unread(warnings, key, table, known),
            Some(_) => warnings.push(format!(
                "{key}: not an inline table ({key} = {{ provider = \"...\", model = \"...\" }}), \
                 ignoring it"
            )),
            None => {}
        }
    }
    std::mem::take(warnings)
}

/// Warns of each key of `table`, which is at `place`, that is not `known`.
fn unread(warnings: &mut Vec<String>, place: &str, table: &toml::Table, known: &[&str]) {
    for key in table.keys().filter(|key| !known.contains(&key.as_str())) {
        warnings.push(format!(
            "{place}: unrecognized key {key:?} (a typo?), ignoring it"
        ));
    }
}

#[cfg(test)]
mod tests;
