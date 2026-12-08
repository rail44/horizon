//! Horizon's single configuration file.
//!
//! See `config.example.toml` at the repo root for every knob with its
//! default. This module owns locating and parsing the TOML file into a
//! [`RawConfig`]; `horizon-agent`'s `config` module and the shell
//! crate's `keymap`/`theme`/`terminal` modules each read the section
//! relevant to them and apply their own env-var precedence and built-in
//! defaults on top (env var > this file > built-in default).
//!
//! Named `[[providers]]` entries describe endpoints and credentials only,
//! each reached as a rig vendor (`vendor`, [`DEFAULT_VENDOR`] when unset).
//! Models are chosen by three top-level `{ provider, model }` pairs:
//! `default_model` for conversation sessions, `small_model` for titles, and
//! `decision_model` for approval judgments and turn-continuation checks.
//! No provider entries means the built-in `default` entry, OpenAI's vendor.
//! Endpoint URLs come only from the file; secrets remain environment-only.
//! A missing file uses defaults. Invalid files warn at startup; reload errors
//! retain the previously applied configuration. Reload applies provider changes
//! to new sessions and title calls, alongside theme and keybindings.

pub mod grants;
pub mod layouts;
mod warnings;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

pub use grants::{ProjectGrant, RawExtensionGrant, RawGrantsConfig, RawProjectGrant};
pub use layouts::{Layout, LayoutAxis, LayoutError};

/// Overrides the config file path outright, bypassing the XDG/home lookup
/// below entirely. Primarily for tests and for running multiple Horizon
/// configurations side by side.
#[cfg(not(test))]
const CONFIG_PATH_VAR: &str = "HORIZON_CONFIG";
#[cfg(not(test))]
const XDG_CONFIG_HOME_VAR: &str = "XDG_CONFIG_HOME";
#[cfg(not(test))]
const HOME_VAR: &str = "HOME";

/// The config file's schema. Every field is optional (or an empty map) so
/// that a file which only sets a handful of knobs is valid, and so is no
/// file at all (`RawConfig::default()`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawConfig {
    /// Named provider entries in file order.
    pub providers: Vec<RawNamedProviderConfig>,
    /// `default_model = { provider, model }`: what a conversation session
    /// runs when nothing else selected a model. `None` (or a pair that does
    /// not resolve) means no model at all: sessions start without one.
    #[serde(deserialize_with = "deserialize_lenient_model_pair")]
    pub default_model: Option<RawModelPair>,
    /// `small_model = { provider, model }`: the model titles run on. The
    /// provider's vendor must speak OpenAI's wire; `None` (or an invalid
    /// pair) has the session's own model make them.
    #[serde(deserialize_with = "deserialize_lenient_model_pair")]
    pub small_model: Option<RawModelPair>,
    /// `decision_model = { provider, model }`: the System One decision model
    /// approval judgments and turn-continuation checks ask. The provider
    /// must be an entry with a `decision_url`; `None` (or an invalid pair)
    /// disables both: every call the containment tiers ask about is put to
    /// a person, and a turn ends where the model ends it.
    #[serde(deserialize_with = "deserialize_lenient_model_pair")]
    pub decision_model: Option<RawModelPair>,
    pub terminal: RawTerminalConfig,
    pub ui: RawUiConfig,
    /// Key chord string (e.g. `"ctrl+shift+t"`) to `CommandId` string (e.g.
    /// `"new-terminal"`) — parsed and validated by `app::keymap`. Also
    /// accepts the reserved pseudo-command `"open-palette"` (not a real
    /// `CommandId`), which overrides the chord that opens the command
    /// palette itself.
    pub keybindings: HashMap<String, String>,
    /// `[theme]`: the app's one color scheme. See [`RawThemeConfig`].
    pub theme: RawThemeConfig,
    /// `[grants]`: per-project filesystem trees and network destinations
    /// agent sessions start with. See the [`grants`] module doc for why
    /// this is user-owned config rather than anything the repository or
    /// the approval flow can write.
    pub grants: RawGrantsConfig,
    /// `[sandbox]`: the runtime the agent's `bash` calls are contained by.
    /// See [`RawSandboxConfig`].
    pub sandbox: RawSandboxConfig,
    /// `[agents.<name>]`: the ACP agents an agent session can be of,
    /// besides Horizon's own, in the file's order. See [`RawAgents`].
    pub agents: RawAgents,
    /// `[context]`: what `horizon-agent` does as a session's conversation
    /// nears its model's window. See [`RawContextConfig`].
    pub context: RawContextConfig,
    /// `trusted_projects`: absolute repository toplevels whose repository
    /// content (its skills, its `AGENTS.md` instructions) an
    /// agent session may load into its system prompt. A session whose
    /// project root is NOT listed here gets the user's skills and
    /// `~/.agents/AGENTS.md` only. Same semantics as `[[grants.project]]`
    /// `root`: each entry is the project's main-repository toplevel, a
    /// session in a worktree resolves back to it, and matching is exact.
    pub trusted_projects: Vec<String>,
    /// `extensions`: the directories of the extension packages panes can
    /// show, each holding a `plugin.toml` and the component it names. Read
    /// at startup.
    pub extensions: Vec<String>,
    /// `[layouts.<name>]`: trees the workspace can be put in, by name, as
    /// the file writes them; read with [`RawConfig::layout`].
    pub layouts: BTreeMap<String, toml::Value>,
    /// `startup_layout`: the layout the workspace is put in when Horizon
    /// starts, after it is restored. Not read again on `Reload Config`.
    pub startup_layout: Option<String>,
}

impl RawConfig {
    /// The layout named `name`, read: refused where the file has none of
    /// that name, or where it is not well formed.
    pub fn layout(&self, name: &str) -> Result<Layout, String> {
        let value = (self.layouts.get(name)).ok_or_else(|| format!("no layout `{name}`"))?;
        Layout::read(value).map_err(|error| format!("the layout `{name}`: {error}"))
    }
}

/// The name of Horizon's own agent, which every list of agents has first.
pub const OWN_AGENT: &str = "horizon";

/// `[agents.<name>]`: the ACP agents Horizon can start for an agent
/// session, each by its name, in the file's order
/// (`docs/agent-as-extension-design.md`, "Agents of other makers").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawAgents(pub Vec<(String, RawAgentConfig)>);

impl<'de> Deserialize<'de> for RawAgents {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> serde::de::Visitor<'de> for Entries {
            type Value = RawAgents;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a table of agents, each by its name")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<RawAgents, A::Error> {
                let mut entries = Vec::new();
                while let Some((name, entry)) = map.next_entry::<String, RawAgentConfig>()? {
                    entries.push((name, entry));
                }
                Ok(RawAgents(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

/// An agent Horizon can start for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredAgent {
    pub name: String,
    pub start: AgentStart,
}

/// How an agent is started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentStart {
    /// By a program, then its arguments.
    Command { program: PathBuf, args: Vec<String> },
    /// As the ACP registry's entry of this id says
    /// (`docs/agent-as-extension-design.md`, "Agents from the ACP
    /// registry").
    Registry(String),
}

impl ConfiguredAgent {
    /// An agent started by `program` and `args`.
    pub fn command(name: &str, program: PathBuf, args: Vec<String>) -> Self {
        Self {
            name: name.to_string(),
            start: AgentStart::Command { program, args },
        }
    }
}

impl RawAgents {
    /// The agents a session can be of: Horizon's own first, started from
    /// `own` unless the file names a command for `horizon`, then the
    /// file's others in its order. An entry with neither a program nor a
    /// registry's id is left out; one with both is started by its program.
    pub fn agents(&self, own: PathBuf) -> Vec<ConfiguredAgent> {
        let mut agents = vec![ConfiguredAgent::command(OWN_AGENT, own, Vec::new())];
        for (name, entry) in &self.0 {
            let start = match (entry.program(), entry.registry()) {
                (Some((program, args)), _) => AgentStart::Command { program, args },
                (None, Some(id)) => AgentStart::Registry(id),
                (None, None) => continue,
            };
            let agent = ConfiguredAgent {
                name: name.clone(),
                start,
            };
            match agents.iter_mut().find(|known| known.name == *name) {
                Some(known) => *known = agent,
                None => agents.push(agent),
            }
        }
        agents
    }
}

/// `[agents.<name>]`: one ACP agent, which Horizon starts as its child and
/// speaks ACP v2 to over its standard input and output.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawAgentConfig {
    /// The program, then its arguments.
    pub command: Option<Vec<String>>,
    /// The id of the ACP registry's entry it is started as, in place of a
    /// command.
    pub registry: Option<String>,
}

impl RawAgentConfig {
    /// The program and its arguments, `~/` expanded in the program; `None`
    /// when unset or empty.
    pub fn program(&self) -> Option<(PathBuf, Vec<String>)> {
        let (program, args) = self.command.as_deref()?.split_first()?;
        let program = program.trim();
        if program.is_empty() {
            return None;
        }
        Some((expand_home(program), args.to_vec()))
    }

    /// The registry's id; `None` when unset or empty.
    pub fn registry(&self) -> Option<String> {
        let id = self.registry.as_deref()?.trim();
        (!id.is_empty()).then(|| id.to_string())
    }
}

/// `[context]`: what `horizon-agent` does as a session's conversation nears
/// its model's window (docs/agent-oikit-runtime-design.md, "文脈の管理").
/// Read when the agent starts.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RawContextConfig {
    /// Whether old tool results are sent as a line saying what they were.
    /// Default on.
    pub clearing: bool,
    /// Whether the conversation's earlier part is summarized. Default on.
    pub compaction: bool,
}

impl Default for RawContextConfig {
    fn default() -> Self {
        Self {
            clearing: true,
            compaction: true,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawSandboxConfig {
    /// The `fence` binary. `None`: `fence` as found on `PATH`, which a
    /// Horizon started from a desktop entry may not have Homebrew's
    /// directory on. A leading `~/` is expanded against `$HOME`.
    pub fence: Option<String>,
}

impl RawSandboxConfig {
    /// The configured `fence` path, `~/` expanded; `None` when unset.
    pub fn fence_path(&self) -> Option<PathBuf> {
        let fence = self.fence.as_deref()?.trim();
        if fence.is_empty() {
            return None;
        }
        Some(expand_home(fence))
    }
}

/// The vendor an entry names when it names none: OpenAI's own dialect,
/// which with a `base_url` is any endpoint speaking OpenAI's
/// chat-completions wire that rig has no dialect of its own for.
pub const DEFAULT_VENDOR: &str = "openai";

/// One `[[providers]]` entry as the file writes it: an endpoint and the
/// name of its credential variable. There is no model here: the picker's
/// candidates come from the provider's own `/models` listing, and the
/// top-level `default_model`/`small_model`/`decision_model` pairs name the models that run
/// when nothing else selected one.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawNamedProviderConfig {
    pub name: String,
    /// The rig vendor the entry is reached as (`"anthropic"`, `"ollama"`,
    /// `"openrouter"`, ...): its dialect, the way its requests are spelled,
    /// and the catalog its models' facts are read from. `None` is
    /// [`DEFAULT_VENDOR`]. Which names exist is rig's to say, so this crate
    /// takes the name as written and `horizon-agent` resolves it.
    pub vendor: Option<String>,
    pub base_url: Option<String>,
    /// The environment variable **name** (never a value) the entry's API key
    /// is read from. `None` means the vendor's own variable, which
    /// `horizon-agent` reads from rig.
    pub api_key_env: Option<String>,
    /// The full URL of the entry's System One decision route (e.g.
    /// `https://ollama.com/v1/systemone`). It is not derived from
    /// `base_url`: providers serve the route at unrelated paths, so an
    /// entry `decision_model` names must state it.
    pub decision_url: Option<String>,
}

/// A top-level `{ provider, model }` pair as the file writes it
/// (`default_model`, `small_model`, `decision_model`): a `[[providers]]` entry name plus a
/// model id.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawModelPair {
    pub provider: String,
    pub model: String,
    /// The reasoning effort a session starts with (`"none"`, `"minimal"`,
    /// ... `"max"`), read on `default_model` only; `horizon-agent` reads the
    /// word.
    pub effort: Option<String>,
    /// The model's context window in tokens, read on `default_model` only:
    /// what the agent sizes its context management by when the provider
    /// does not say it, or says more than it serves.
    pub context_window: Option<usize>,
}

/// A `{ provider, model }` pair whose provider names a resolved entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedModelPair {
    pub provider: String,
    pub model: String,
    /// The pair's `effort`, as written.
    pub effort: Option<String>,
    /// The pair's `context_window`, as written.
    pub context_window: Option<usize>,
}

/// [`RawConfig::resolved_small_model`]'s output: the entry the `small_model`
/// pair names, plus the model id titles run on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedSmallModel {
    pub provider: ResolvedProviderConfig,
    pub model: String,
}

/// [`RawConfig::resolved_decision_model`]'s output: the entry the
/// `decision_model` pair names, its decision URL, and the
/// decision model id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedDecisionModel {
    pub provider: ResolvedProviderConfig,
    /// The entry's `decision_url`, present by construction.
    pub url: String,
    pub model: String,
}

/// One resolved provider entry — [`RawConfig::resolved_providers`]'s output:
/// entry defaults applied and
/// nameless entries dropped. The agent (`agent/src/provider.rs`) reaches the
/// entry `default_model` names, reading its key from the named variable. The
/// file's URLs are used as written; no environment variable overrides them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedProviderConfig {
    pub name: String,
    /// The entry's `vendor`, or [`DEFAULT_VENDOR`].
    pub vendor: String,
    pub base_url: Option<String>,
    /// The entry's `api_key_env`; `None` leaves the vendor's own variable.
    pub api_key_env: Option<String>,
    pub decision_url: Option<String>,
}

/// [`RawConfig::resolved_providers`]'s whole output: the effective entry
/// list (file order) and the conversation default model, when the
/// `default_model` pair resolves against that list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvidersResolution {
    pub providers: Vec<ResolvedProviderConfig>,
    pub default_model: Option<ResolvedModelPair>,
}

/// The implicit entry used when no providers are configured.
pub const DEFAULT_PROVIDER_NAME: &str = "default";

impl RawConfig {
    /// Apply entry defaults, drop nameless entries, and resolve the conversation
    /// default model. An empty file surface yields the built-in `default`
    /// entry on [`DEFAULT_VENDOR`].
    pub fn resolved_providers(&self) -> ProvidersResolution {
        let mut providers: Vec<ResolvedProviderConfig> = Vec::new();
        if self.providers.is_empty() {
            providers.push(ResolvedProviderConfig {
                name: DEFAULT_PROVIDER_NAME.to_string(),
                vendor: DEFAULT_VENDOR.to_string(),
                base_url: None,
                api_key_env: None,
                decision_url: None,
            });
        } else {
            for entry in &self.providers {
                if entry.name.is_empty() {
                    continue;
                }
                providers.push(ResolvedProviderConfig {
                    name: entry.name.clone(),
                    vendor: (entry.vendor.clone()).unwrap_or_else(|| DEFAULT_VENDOR.to_string()),
                    base_url: entry.base_url.clone(),
                    api_key_env: entry.api_key_env.clone(),
                    decision_url: entry.decision_url.clone(),
                });
            }
        }
        let default_model =
            resolve_pair(DEFAULT_MODEL_KEY, self.default_model.as_ref(), &providers)
                .ok()
                .map(|(_, pair)| pair);
        ProvidersResolution {
            providers,
            default_model,
        }
    }

    /// The `default_model` pair resolved against the provider entries, or
    /// why it does not (absent, no model id, unknown entry).
    pub fn resolved_default_model(&self) -> Result<ResolvedModelPair, String> {
        self.resolved_pair(DEFAULT_MODEL_KEY, self.default_model.as_ref())
            .map(|(_, pair)| pair)
    }

    /// The `small_model` pair resolved against the provider entries; an
    /// invalid pair never redirects a request to another entry. Whether its
    /// vendor speaks OpenAI's wire, as the judge needs, is rig's to say:
    /// `horizon-agent` checks it where it builds the connection.
    pub fn resolved_small_model(&self) -> Result<ResolvedSmallModel, String> {
        let (entry, pair) = self.resolved_pair(SMALL_MODEL_KEY, self.small_model.as_ref())?;
        Ok(ResolvedSmallModel {
            provider: entry,
            model: pair.model,
        })
    }

    /// The `decision_model` pair resolved against the provider entries. Its
    /// provider must state a `decision_url`; an invalid pair never redirects
    /// a request to another entry.
    pub fn resolved_decision_model(&self) -> Result<ResolvedDecisionModel, String> {
        let (entry, pair) = self.resolved_pair(DECISION_MODEL_KEY, self.decision_model.as_ref())?;
        let url = entry.decision_url.clone().ok_or_else(|| {
            format!(
                "{DECISION_MODEL_KEY}: provider {:?} has no decision_url — {}",
                pair.provider,
                pair_consequence(DECISION_MODEL_KEY)
            )
        })?;
        Ok(ResolvedDecisionModel {
            provider: entry,
            url,
            model: pair.model,
        })
    }

    /// `pair` under `key`, resolved against the effective provider entries.
    fn resolved_pair(
        &self,
        key: &str,
        pair: Option<&RawModelPair>,
    ) -> Result<(ResolvedProviderConfig, ResolvedModelPair), String> {
        resolve_pair(key, pair, &self.resolved_providers().providers)
    }
}

/// The top-level key naming the conversation sessions' default model.
pub const DEFAULT_MODEL_KEY: &str = "default_model";
/// The top-level key naming the model titles, and approval judgments when
/// no decision model is available, use.
pub const SMALL_MODEL_KEY: &str = "small_model";
/// The top-level key naming the decision model approval judgments and
/// turn-continuation checks ask.
pub const DECISION_MODEL_KEY: &str = "decision_model";

/// What stops working while the pair under `key` does not resolve.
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

/// Resolves one top-level `{ provider, model }` pair against `providers`.
/// The error names `key` and what runs instead.
fn resolve_pair(
    key: &str,
    pair: Option<&RawModelPair>,
    providers: &[ResolvedProviderConfig],
) -> Result<(ResolvedProviderConfig, ResolvedModelPair), String> {
    let consequence = pair_consequence(key);
    let pair = pair.ok_or_else(|| {
        format!(
            "{key}: not set — {consequence} (set {key} = {{ provider = \"...\", model = \"...\" }})"
        )
    })?;
    if pair.model.is_empty() {
        return Err(format!("{key}: has no model id — {consequence}"));
    }
    let entry = providers
        .iter()
        .find(|entry| entry.name == pair.provider)
        .ok_or_else(|| {
            format!(
                "{key}: provider {:?} names no [[providers]] entry — {consequence}",
                pair.provider
            )
        })?;
    Ok((
        entry.clone(),
        ResolvedModelPair {
            provider: pair.provider.clone(),
            model: pair.model.clone(),
            effort: pair.effort.clone(),
            context_window: pair.context_window,
        },
    ))
}

/// Deserializes a top-level `{ provider, model }` pair leniently: a value
/// that is not such a table becomes `None` instead of failing the whole
/// file's parse (the per-value policy [`deserialize_lenient_f64`] applies
/// too). `warnings::model_pair_warnings` names the wrong shape.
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

/// Value-level warnings for the provider sections, beside the name-walking
/// [`warnings`] module (same warn-and-continue policy, never fail startup).
/// Collected once per parse alongside key-name warnings.
pub fn provider_config_warnings(config: &RawConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Err(error) = config.resolved_default_model() {
        warnings.push(error);
    }
    if let Err(error) = config.resolved_small_model() {
        warnings.push(error);
    }
    if let Err(error) = config.resolved_decision_model() {
        warnings.push(error);
    }
    for (index, entry) in config.providers.iter().enumerate() {
        if entry.name.is_empty() {
            warnings.push(format!(
                "[[providers]]: entry {index} has no name, dropping it (name it so a model pair can select it)"
            ));
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for entry in &config.providers {
        if entry.name.is_empty() {
            continue;
        }
        if seen.contains(&entry.name.as_str()) {
            warnings.push(format!(
                "[[providers]]: duplicate name {} — the later entry is shadowed",
                entry.name
            ));
        } else {
            seen.push(entry.name.as_str());
        }
    }
    warnings
}

/// `[terminal]`: cell rendering metrics for the spawned shell. See
/// `terminal::font_size` (the shell crate) for the built-in default
/// `font_size` falls back to when unset here. `line_height`/`term`/
/// `shell`/`shell_args`/`scrollback_lines` were retired in the 2026-07-18
/// config-narrowing wave (see the module doc) — each is now a fixed
/// built-in default or formula in the shell crate.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawTerminalConfig {
    pub font_size: Option<f32>,
}

/// `[theme]`: the app's one color scheme — named role overrides for the
/// chrome palette (flattened into this struct's `colors` map, e.g.
/// `"accent"`, `"terminal_cursor"`) plus the nested `[theme.ansi]` table for
/// the 16 base ANSI slots. Both are parsed and validated by `ui::theme`
/// (`colors` against its accessor names, `ansi` field-by-field). Keeping
/// `ansi` a named field alongside the flattened map — rather than putting
/// everything in one flat namespace — leaves room for a future named-scheme
/// layer (e.g. `[theme.schemes.dracula]`) to nest in the same way without
/// reshaping either table's keys.
///
/// [`Serialize`] is what lets the shell hand this section to a preview-pane
/// plugin (`src/preview/`) as JSON and have the guest deserialize it back
/// into the same struct the scheme resolver consumes. JSON rather than TOML:
/// `colors` is `#[serde(flatten)]`ed and `ansi` is a sub-table, an ordering
/// TOML's "values before tables" rule rejects.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct RawThemeConfig {
    pub ansi: RawThemeAnsiConfig,
    /// The WCAG contrast-ratio target for `text_primary` against
    /// `surface_base`, feeding `ui::theme`'s seed derivation
    /// (`docs/theme-design.md`). Clamped to `[4.5, 21.0]` and defaulted
    /// (both by `ui::theme`, not here) when absent or unparsable.
    /// Deserialized leniently via [`deserialize_lenient_f64`] rather than
    /// as a plain `Option<f64>`: a plain typed field would fail *the whole
    /// config file's* parse on a type mismatch (e.g. a quoted string),
    /// whereas every other `[theme]` value (the hex-string roles below,
    /// `ansi`'s slots) only ever drops that *one* entry to its built-in
    /// default -- see that function's doc for the mechanism.
    #[serde(deserialize_with = "deserialize_lenient_f64")]
    pub text_contrast: Option<f64>,
    /// Palette name (matching a `ui::theme` accessor, e.g. `"accent"`) to a
    /// `#rrggbb`/`#rgb` hex string. Flattened so this and `ansi` above share
    /// the same `[theme]` table in TOML.
    #[serde(flatten)]
    pub colors: HashMap<String, String>,
}

/// Deserializes an optional TOML value into `Option<f64>`, accepting both
/// TOML integers and floats and silently discarding (`None`, not a parse
/// error) any other type -- unlike `#[serde(default)]` on a plain
/// `Option<f64>` field, which errors the *entire file's* parse on a type
/// mismatch. Mirrors the "warn and skip, never fail startup" policy
/// `ui::theme` already applies per-entry to hex-string `[theme]` values
/// (an unparsable one falls back to that role's built-in default, not a
/// startup failure) -- this is the same policy applied at the TOML-type
/// level instead of the hex-string level, since `text_contrast` is a bare
/// number rather than a string `ui::theme` parses itself.
fn deserialize_lenient_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<toml::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| {
        value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64))
    }))
}

/// `[theme.ansi]`: the six normal-hue ANSI color slots, each an optional
/// `#rrggbb`/`#rgb` hex string -- the seed's own hue set
/// (`docs/theme-design.md`'s 2026-07-16 "config surface narrowed to the
/// seed" decision; the ten bright/black/white slots are derived-only and no
/// longer configurable). See `ui::theme::ansi` for the built-in defaults
/// each falls back to when unset here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct RawThemeAnsiConfig {
    pub red: Option<String>,
    pub green: Option<String>,
    pub yellow: Option<String>,
    pub blue: Option<String>,
    pub magenta: Option<String>,
    pub cyan: Option<String>,
}

/// `[ui]`: the app-wide font family, shared by the terminal, agent
/// transcript, and workspace agent controls. See `terminal::resolved_font`
/// (the shell crate) for the built-in default this falls back to when
/// unset here. `window_width`/`window_height` were retired in the
/// 2026-07-18 config-narrowing wave (see the module doc) — the window now
/// always opens at a fixed built-in size (`main.rs`, the shell crate).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawUiConfig {
    pub font_family: Option<String>,
    /// On every how many refreshes of the display a CSS animation is drawn,
    /// when nothing else changes the page (`src/application.rs`, the shell
    /// crate). `None` takes the built-in 3; 0 is taken as 1. Applied by
    /// `Reload Config`.
    pub animation_every_nth_refresh: Option<u32>,
}

/// Loads and caches the config file for the lifetime of the process. Config
/// is applied at startup only, so every call after the first returns the
/// same cached value instead of re-reading the file.
///
/// Under `#[cfg(test)]` this resolves to built-in defaults unconditionally:
/// tests assert about built-in defaults and must not be affected by the
/// developer's personal config at `~/.config/horizon/config.toml`. Tests
/// that genuinely need to parse a file use `load_from_path` directly (see
/// `crates/horizon-config/src/tests.rs`) or read `config.example.toml` by path (the
/// example-file drift guards).
pub fn load() -> &'static RawConfig {
    static CONFIG: OnceLock<RawConfig> = OnceLock::new();
    #[cfg(test)]
    {
        CONFIG.get_or_init(RawConfig::default)
    }
    #[cfg(not(test))]
    {
        CONFIG.get_or_init(|| load_from_path(resolve_config_path().as_deref()))
    }
}

#[cfg(not(test))]
fn resolve_config_path() -> Option<PathBuf> {
    resolve_config_path_from(
        std::env::var(CONFIG_PATH_VAR).ok(),
        std::env::var(XDG_CONFIG_HOME_VAR).ok(),
        std::env::var(HOME_VAR).ok(),
    )
}

/// The config file path [`load`]/[`reload`] themselves resolve to
/// (`HORIZON_CONFIG` > `XDG_CONFIG_HOME` > `HOME`), exposed for a caller
/// that needs to *write* to the same file those read from -- the theme
/// settings view's explicit Save action is the one caller today. `None` means the same thing it means for
/// [`load`]: no `HOME`/`XDG_CONFIG_HOME` to fall back to.
///
/// `#[cfg(test)]` resolves to `None` unconditionally, mirroring [`load`]/
/// [`reload`]'s own gate for the same reason: a test process must never
/// observe the developer's real environment or resolve to their real
/// `~/.config/horizon/config.toml`. Tests that need to exercise real path
/// resolution use [`resolve_config_path_from`] directly (see this module's
/// own tests), same as `load`/`reload`'s existing test seams.
pub fn resolved_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        resolve_config_path()
    }
}

/// Pure path-resolution logic, factored out of [`resolve_config_path`] so it
/// can be unit-tested without mutating process environment variables —
/// `cargo test` runs tests in parallel within one process, so real env
/// mutation in a test would race every other test reading the same
/// variable.
fn resolve_config_path_from(
    horizon_config: Option<String>,
    xdg_config_home: Option<String>,
    home: Option<String>,
) -> Option<PathBuf> {
    if let Some(path) = non_empty(horizon_config) {
        return Some(PathBuf::from(path));
    }
    let config_home = match non_empty(xdg_config_home) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(non_empty(home)?).join(".config"),
    };
    Some(config_home.join("horizon").join("config.toml"))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

/// This process's `$HOME`, for the `~` expansions in this file (`[grants]`'
/// and [`expand_home`]'s). Borrowed from `horizon_sandbox` rather than
/// re-read here so the expansions and the "is this tree `$HOME` itself?"
/// refusal always agree about what `$HOME` is. Unlike [`resolve_config_path`]
/// this is *not* `#[cfg(test)]`-gated: it never resolves the developer's real
/// config file, and the pure `grants::resolve` (which every expansion test
/// drives directly) takes `home` as an argument anyway.
fn home_dir() -> Option<PathBuf> {
    horizon_sandbox::home_dir()
}

/// `value` with a leading `~/` expanded against `$HOME`: as written when it
/// has no `~/`, or when there is no `$HOME` to expand it against.
fn expand_home(value: &str) -> PathBuf {
    match value.strip_prefix("~/") {
        Some(rest) => home_dir().map_or_else(|| PathBuf::from(value), |home| home.join(rest)),
        None => PathBuf::from(value),
    }
}

/// Every validated `[[grants.project]]` entry -- what decides which trees
/// a session's project may write to (`grants::trees_for_project`), read
/// when the agent starts. Entries this crate refused
/// (over-broad, unexpandable) are already dropped, having warned on stderr
/// when the file was read.
pub fn project_grants(config: &RawConfig) -> Vec<ProjectGrant> {
    grants::resolve(&config.grants.project, home_dir().as_deref()).0
}

/// Every validated `trusted_projects` entry — what decides whether
/// repository skills and `AGENTS.md` instructions may be
/// loaded into the prompt (`agent/src/prompting.rs`). Each
/// entry is expanded the same way `[[grants.project]]` `root` is (a leading
/// `~/` against `$HOME`, then required to be absolute); an entry that
/// doesn't survive that expansion is warned about on stderr and dropped,
/// matching `grants::resolve`'s warn-and-ignore policy.
pub fn trusted_projects(config: &RawConfig) -> Vec<std::path::PathBuf> {
    let home = home_dir();
    let mut resolved = Vec::new();
    for entry in &config.trusted_projects {
        match grants::expand(entry, home.as_deref()) {
            Some(path) => grants::push_unique(&mut resolved, &path),
            None => warn(format!(
                "trusted_projects: entry {entry:?} is not an absolute path (and no $HOME is set \
                 to expand a leading \"~/\" against), ignoring it"
            )),
        }
    }
    resolved
}

/// The outcome of trying to read and parse the config file at some path,
/// before either [`load_from_path`] (startup: every non-success case folds
/// into `RawConfig::default()` plus a stderr warning) or [`reload_from_path`]
/// (`Reload Config`: a parse/read error must NOT reset to defaults, since
/// that would blow away a working theme/keymap over a typo -- see that
/// function's doc comment) decides what to do with it. Factored out so the
/// two callers can't drift on what counts as "missing" vs. "malformed".
enum ConfigRead {
    /// No file at all -- the common case, not a warning; equivalent to
    /// `RawConfig::default()`.
    Missing,
    /// Boxed: `RawConfig` is a few hundred bytes (every section's fields,
    /// several `HashMap`s) while the other variants are a plain `String` --
    /// boxing keeps this enum from ballooning to the size of its largest
    /// variant (`clippy::large_enum_variant`).
    Parsed(Box<RawConfig>),
    /// The file exists but could not be read (permissions, a symlink loop,
    /// ...).
    ReadError(String),
    /// The file exists and was read, but isn't valid TOML (or doesn't match
    /// `RawConfig`'s shape).
    ParseError(String),
}

fn read_config(path: Option<&Path>) -> ConfigRead {
    let Some(path) = path else {
        return ConfigRead::Missing;
    };
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        // No file written yet is the common case, not a warning.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ConfigRead::Missing,
        Err(error) => {
            return ConfigRead::ReadError(format!("could not read {}: {error}", path.display()));
        }
    };
    match parse(&contents) {
        Ok(config) => {
            warn_about(&contents, &config);
            ConfigRead::Parsed(Box::new(config))
        }
        Err(error) => {
            ConfigRead::ParseError(format!("could not parse {}: {error}", path.display()))
        }
    }
}

/// Says on stderr what a file that parsed as `config` gets wrong: keys
/// nothing reads, grants refused, and model selections that do not resolve.
/// Called once per successful parse, so both [`load_from_path`] (startup) and
/// [`reload_from_path`] (`Reload Config`) get them through this one call
/// site.
fn warn_about(contents: &str, config: &RawConfig) {
    let mut warnings = warnings::collect_warnings(contents);
    warnings.extend(grants::resolve(&config.grants.project, home_dir().as_deref()).1);
    warnings.extend(provider_config_warnings(config));
    for warning in warnings {
        warn(warning);
    }
}

/// Says one config diagnostic on stderr, prefixed as every one is.
fn warn(message: impl std::fmt::Display) {
    eprintln!("horizon config: {message}");
}

fn load_from_path(path: Option<&Path>) -> RawConfig {
    match read_config(path) {
        ConfigRead::Missing => RawConfig::default(),
        ConfigRead::Parsed(config) => *config,
        ConfigRead::ReadError(message) | ConfigRead::ParseError(message) => {
            warn(format!("{message} -- using built-in defaults"));
            RawConfig::default()
        }
    }
}

/// Re-reads and parses the config file fresh from disk, bypassing [`load`]'s
/// startup-only cache -- `Reload Config`'s entry point (the
/// `CommandId::ReloadConfig` arm in the shell crate's `workspace.rs`).
/// Unlike [`load_from_path`] (used
/// only at startup, where nothing has been "applied" yet, so falling back to
/// defaults on any error is always safe), a reload distinguishes a missing
/// file (`Ok(RawConfig::default())` -- rewriting the process's whole
/// theme/keymap state back to defaults because the file got deleted is a
/// legitimate reload outcome, not a failure) from a read or parse error
/// (`Err`, so the caller can leave the currently applied theme/keymap
/// untouched instead of resetting them over a typo). Not gated by
/// `#[cfg(test)]` itself (unlike [`resolve_config_path`]): it takes the path
/// as a plain argument rather than reading the environment, so it's exactly
/// as safe to compile and call from a test as `load_from_path` is -- see
/// this module's tests.
pub fn reload_from_path(path: Option<&Path>) -> Result<RawConfig, String> {
    match read_config(path) {
        ConfigRead::Missing => Ok(RawConfig::default()),
        ConfigRead::Parsed(config) => Ok(*config),
        ConfigRead::ReadError(message) | ConfigRead::ParseError(message) => Err(message),
    }
}

/// `Reload Config`'s path resolution + fresh parse: re-resolves the config
/// path (in case `HORIZON_CONFIG`/`XDG_CONFIG_HOME`/`HOME` changed since
/// startup -- not the common case, but no more expensive to re-check than to
/// assume) and re-reads the file, entirely bypassing [`load`]'s cache. See
/// [`reload_from_path`] for the missing-file/error distinction.
///
/// Under `#[cfg(test)]` this resolves to built-in defaults unconditionally,
/// mirroring [`load`]'s own test-mode behavior for the same reason: a test
/// process must never observe the developer's real
/// `~/.config/horizon/config.toml`. The `CommandId::ReloadConfig` arm
/// (this function's one caller) is therefore not unit-tested directly --
/// like `reload_agent_runtime`, which spawns a real process, there is
/// nothing left to exercise here once `reload_from_path` (this module's
/// tests) and the theme/keymap apply functions it feeds (`theme::reload_from`'s
/// and the shell crate's `keymap::resolve_keybindings`'s own tests) are
/// each covered on their own.
pub fn reload() -> Result<RawConfig, String> {
    #[cfg(test)]
    {
        Ok(RawConfig::default())
    }
    #[cfg(not(test))]
    {
        reload_from_path(resolve_config_path().as_deref())
    }
}

/// Parse the current file contract. Legacy configuration is converted offline.
pub fn parse(contents: &str) -> Result<RawConfig, String> {
    let root = toml::from_str::<toml::Table>(contents).map_err(|error| error.to_string())?;
    if root.contains_key("provider") {
        return Err("[provider] was removed; convert it to [[providers]] using the procedure in docs/provider-configuration.md".into());
    }
    let entries = root.get("providers").and_then(toml::Value::as_array);
    if (entries.into_iter().flatten()).any(|entry| entry.get("kind").is_some()) {
        return Err("[[providers]] `kind` was replaced by `vendor`; rewrite each entry as docs/provider-configuration.md describes".into());
    }
    toml::Value::Table(root)
        .try_into()
        .map_err(|error: toml::de::Error| error.to_string())
}

#[cfg(test)]
mod tests;
