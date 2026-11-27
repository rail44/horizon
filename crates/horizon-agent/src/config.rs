//! Agent provider, tool, and persistence configuration.
//!
//! Per `docs/agent-tools-design.md`'s "Config" section and `AGENTS.md`'s
//! "Configuration" section: values here flow from (in precedence order)
//! environment variables, then Horizon's single config file (read by the
//! caller, never this crate -- see below), then a built-in default.
//! Secrets (`OPENAI_API_KEY`) are environment-only and never read from the
//! config file. This module is the single place that names the env vars
//! and built-in defaults; keep it authoritative rather than duplicating
//! them elsewhere.
//!
//! **Crate boundary.** This crate has no dependency on `horizon-config` (or
//! on Horizon) and so cannot parse or locate Horizon's config file itself.
//! The caller translates `[[providers]]` entries into [`NamedProviderConfig`]
//! and passes them to [`AgentConfig::from_env_and_providers`]. Auxiliary AI
//! configuration is resolved separately, independent of the conversation
//! default. Every other former
//! `[agent]`/`[provider]` file knob (tool caps, turn-loop guard
//! thresholds, stream-flush cadence, history/instructions budgets,
//! `max_tokens`) is now a fixed built-in constant -- see each `DEFAULT_*`
//! constant below. `max_tokens` is [`DEFAULT_AGENT_MAX_OUTPUT_TOKENS`],
//! sent explicitly on every agent completion request as of a 2026-07-27
//! audit (`docs/research/agent-ceiling-death-autopsy-2026-07-26.md`):
//! before that audit this sentence's claim was false for `max_tokens` --
//! nothing was sent at all, not even a fixed value, and the retired
//! `[provider] max_tokens` config key's removal had silently become "no
//! `max_tokens` control of any kind" rather than "a fixed built-in one".
//! `temperature`/`top_p` remain that way today: this crate still sends
//! neither on agent completions (both stay unset on the request the same
//! way `max_tokens` used to), so the provider's own default applies --
//! there is no Horizon-side constant standing in for the retired
//! `[provider] temperature` key, and the same audit found no vendor
//! guidance strong enough to justify adding one. `sessions_dir`/
//! `state_db_path` similarly lost their file keys; `HORIZON_AGENT_SESSIONS_DIR`/
//! `HORIZON_AGENT_STATE_DB` plus the XDG-based built-in default remain the
//! only override path.

mod reasoning;
mod selection;
mod vendor;
pub use reasoning::ReasoningLevel;
pub use selection::{ResolvedModelSelection, resolve_model_selection};
pub use vendor::{Vendor, Wire};

/// The vendor an entry names when it names none. Mirrors
/// `horizon_config::DEFAULT_VENDOR` (this crate has no dependency on
/// `horizon-config` -- the two literals must agree).
pub const DEFAULT_VENDOR: &str = "openai";

use std::path::PathBuf;

/// Presence gates the rig completion path (see
/// [`RigAgentConfig::api_key_present`]). The **value** of this variable is
/// read directly by `providers::rig::completion` when it builds the provider
/// client for a turn (never from the config file — see the module doc).
/// Horizon only checks whether it is set here, so the session can decide up
/// front whether to attempt the provider path at all or fall back to a
/// deterministic in-process responder (useful offline and in tests).
///
/// With `[[providers]]` this is the *default* variable name for the
/// openai-compatible kind: an entry's `api_key_env` (the variable's name,
/// never a value) overrides it, and the same check runs against that name
/// — the multi-provider generalization of the same rule.
pub(crate) const OPENAI_API_KEY_VAR: &str = "OPENAI_API_KEY";
pub(crate) const EXA_API_KEY_VAR: &str = "EXA_API_KEY";

/// Overrides the directory of the agent's session logs (one JSONL file per
/// session). Falls back to `$XDG_DATA_HOME/horizon/sessions` (see
/// [`default_sessions_dir_from`]). A leading `~/` is expanded against
/// `$HOME`.
const SESSIONS_DIR_VAR: &str = "HORIZON_AGENT_SESSIONS_DIR";

/// Overrides the path of the DuckDB projection database used to replay
/// per-session rig history. The projection always runs now (see
/// [`default_state_db_path_from`]) -- there is no "unset = disabled"
/// state to opt into; setting this just relocates the file. A leading
/// `~/` is expanded against `$HOME`, same as `sessions_dir` above.
const STATE_DB_PATH_VAR: &str = "HORIZON_AGENT_STATE_DB";

/// Overrides the Tier 1 history-clearing trigger percentage (see
/// [`DEFAULT_CLEARING_TRIGGER_PCT`]), clamped to `1..=100`. Env-only, the
/// same no-file-key treatment `HORIZON_AGENT_SESSIONS_DIR`/
/// `HORIZON_AGENT_STATE_DB` get: it exists to force clearing to fire in a
/// measurement run (`docs/agent-compaction-design.md`'s "計測スイッチ"),
/// not as a user-facing knob. A value that isn't a number in range is
/// ignored, leaving the built-in default in place.
const CLEARING_THRESHOLD_PCT_VAR: &str = "HORIZON_AGENT_CLEARING_THRESHOLD_PCT";

/// `$HOME`, read once per resolution call to expand a leading `~/` in a
/// path-typed env value (`HORIZON_AGENT_SESSIONS_DIR`/`HORIZON_AGENT_STATE_DB`)
/// and, absent `$XDG_DATA_HOME`, to build the event log's and DuckDB
/// projection's default paths — see [`default_sessions_dir_from`] and
/// [`default_state_db_path_from`].
const HOME_VAR: &str = "HOME";

/// XDG base-directory spec's data-home var, used for both the event log's
/// and the DuckDB projection's built-in default paths — see
/// [`default_sessions_dir_from`] and [`default_state_db_path_from`].
const XDG_DATA_HOME_VAR: &str = "XDG_DATA_HOME";

/// Names the data home for Horizon's own data alone, ahead of
/// `XDG_DATA_HOME`: a second instance kept apart from the first sets it
/// without moving the data home of every program it starts (the board's
/// log and the wiki resolve theirs the same way).
const HORIZON_DATA_HOME_VAR: &str = "HORIZON_DATA_HOME";

/// The data home the environment names: `HORIZON_DATA_HOME` if set and
/// not empty, else `XDG_DATA_HOME`.
fn named_data_home() -> Option<String> {
    (std::env::var(HORIZON_DATA_HOME_VAR).ok())
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var(XDG_DATA_HOME_VAR).ok())
}

// --- built-in defaults for the former `[agent]` tuning knobs ---------------
//
// These used to be file-configurable (a `[agent]` section in Horizon's
// config file); the 2026-07-18 config-narrowing wave retired that whole
// section (see the module doc), so every one of them is now a fixed
// built-in constant with no override path at all except the two explicitly
// noted otherwise (`sessions_dir`/`state_db_path`, still env-overridable
// via `HORIZON_AGENT_SESSIONS_DIR`/`HORIZON_AGENT_STATE_DB`) — see
// `config.example.toml` at the repo root for the user-facing summary of
// what's still configurable at all.
//
// The two traversal caps keep the `cfg(test)` shrink they already had
// (see the `agent-tools-design.md` traversal cap tests) as a *separate*,
// always-compiled pair of constants: `default_fs_grep_max_bytes`/
// `default_fs_traversal_max_files` pick the test-shrunk value under
// `cfg(test)` so the existing cap-tripping tests keep exercising the cap
// without creating tens of thousands of files, while the *_PRODUCTION_DEFAULT
// constants stay the real numbers regardless of `cfg(test)`.
pub(crate) const DEFAULT_BASH_TIMEOUT_DEFAULT_SECS: u64 = 300;
pub(crate) const DEFAULT_BASH_TIMEOUT_MAX_SECS: u64 = 1_800;
pub(crate) const DEFAULT_BASH_OUTPUT_CAP_CHARS: usize = 30_000;
pub(crate) const DEFAULT_BASH_DRAIN_GRACE_SECS: u64 = 2;
/// Default `fs_read` window when the caller does not choose one. The tool
/// accepts an explicit window up to 2,000 lines, but the smaller default keeps
/// an exploratory read from turning into a whole-file context dump.
pub(crate) const DEFAULT_FS_READ_LINE_CAP: usize = 500;
/// Default number of matches `fs_grep` returns when a call doesn't pass its
/// own `limit`. Was `fs::grep`'s `DEFAULT_LIMIT`.
pub(crate) const DEFAULT_FS_GREP_RESULT_LIMIT: usize = 100;
/// Same idea as [`DEFAULT_FS_GREP_RESULT_LIMIT`], for `fs_glob`. Was
/// `fs::glob`'s `DEFAULT_LIMIT`.
pub(crate) const DEFAULT_FS_GLOB_RESULT_LIMIT: usize = 200;
/// The uncached input tokens a run of provider rounds may spend without a
/// person in between before the turn pauses (`providers::rig::guards`):
/// just above the 99th percentile of the owner's recorded turns (820,700 of
/// 948 turns, 2026-11-24). `pub` so the shell can say it in a paused
/// turn's receipt.
pub const DEFAULT_TURN_TOKEN_BUDGET: u64 = 1_000_000;
/// Was `providers::rig::stream`'s `STREAM_FLUSH_INTERVAL`.
pub(crate) const DEFAULT_STREAM_FLUSH_INTERVAL_MS: u64 = 100;
/// Was `providers::rig::stream`'s `STREAM_FLUSH_CHARS`.
pub(crate) const DEFAULT_STREAM_FLUSH_CHARS: usize = 320;
/// Character cap on the composed "Repository instructions" system-prompt
/// section built by `instructions::extra_sections` from `AGENTS.md`/
/// `CLAUDE.md` files found while walking from the session's working
/// directory up to the repository root. 24,000 characters is roughly
/// 4x the size of this repository's own `AGENTS.md` (~6KB at the time this
/// default was chosen), generous enough for a normal single-file repo
/// instruction set while still bounding a worst case (a deep monorepo with
/// an instruction file at every level) -- at a roughly 4-characters-per-token
/// rule of thumb this is ~6,000 tokens. The section is part of every
/// request's fixed preamble, so this cap bounds a cost paid once per turn
/// for the whole session.
pub(crate) const DEFAULT_REPOSITORY_INSTRUCTIONS_CAP_CHARS: usize = 24_000;
/// Explicit `max_tokens` sent on every agent completion request (`rig_core`'s
/// `CompletionRequestBuilder::max_tokens`, wired in
/// `providers::rig::completion::rig_provider_turn_streaming`). Before the
/// 2026-07-27 audit this was left unset entirely, which on an
/// OpenAI-compatible backend means "let the backend pick" rather than
/// "unbounded" -- and the backend Horizon has been dogfooding against
/// (synthetic.new) turned out to pick expensively. Its own
/// `GET /openai/v1/models` response declares `context_length: 262144` and
/// `max_output_length: 65536` for both models exercised in the campaign
/// (`hf:moonshotai/Kimi-K2.7-Code` and `hf:MiniMaxAI/MiniMax-M3`, verified
/// live 2026-07-27), and five independent agent-session deaths in that
/// campaign all hit a provider 400 within about 1% of exactly
/// `262144 - 65536 = 196608` input tokens -- consistent with (not proven
/// to be) the backend reserving the model's full declared max output
/// whenever `max_tokens` is omitted. See
/// `docs/research/agent-ceiling-death-autopsy-2026-07-26.md`'s 2026-07-27
/// section for the full audit, including why `temperature`/`top_p` are
/// deliberately NOT given the same treatment.
///
/// 32,768 is chosen from the same campaign's own shape: per-round output
/// there was <=~3k tokens except for rare larger file-writes, so this
/// leaves ample headroom for any single turn while reclaiming roughly half
/// of the previously-reserved-but-unused 65,536-token budget (~33k tokens)
/// as input runway. It also happens to match Moonshot's own hosted API's
/// documented default for this exact model ("Default to be 32k aka
/// 32768", `platform.kimi.ai`'s Kimi K2.7 Code quickstart, 2026-07-27) --
/// notable corroboration, though Horizon talks to synthetic.new (a
/// third-party vLLM/SGLang-style host), not Moonshot's own endpoint, so
/// that match isn't taken as a guarantee of synthetic.new's actual
/// default-selection behavior.
pub(crate) const DEFAULT_AGENT_MAX_OUTPUT_TOKENS: u64 = 32_768;

// --- Tier 1 compaction (reversible tool-result clearing) -------------------
//
// `docs/agent-compaction-design.md`, "閾値と数値" — every one of these is an
// initial value the design doc itself flags as unmeasured, to be adjusted
// once a real session's clearing behavior has been observed. They live here
// beside the other agent defaults rather than in `providers::rig::clearing`
// so the whole tunable surface of this crate stays in one file.

/// Tier 1 clearing fires once the provider's own most recently reported
/// input token count reaches this percentage of the effective window
/// (`context_length − max_output_tokens`). 60% per the design doc's
/// threshold table. Overridable for measurement only, via
/// [`CLEARING_THRESHOLD_PCT_VAR`].
pub(crate) const DEFAULT_CLEARING_TRIGGER_PCT: u32 = 60;

/// A clearing pass only runs when it would recover at least this many
/// tokens' worth of tool-result text. The design doc's recovery floor
/// (16k), borrowed from OpenCode's `PRUNE_MINIMUM`: clearing invalidates
/// the provider's prompt cache from the first cleared message onward, so
/// the loss is worth paying rarely and in bulk, never in a trickle.
pub(crate) const CLEARING_RECOVERY_FLOOR_TOKENS: u64 = 16_384;

/// The most recent tool results are kept verbatim until their combined
/// size reaches this budget; a pass walks oldest-first and stops there.
/// Measured in rounds' worth of text rather than a turn count, per the
/// design doc ("往復単位で遡る（turn 非依存）").
pub(crate) const CLEARING_TAIL_BUDGET_TOKENS: u64 = 16_384;

/// The characters-per-token estimate both the recovery floor and the tail
/// budget are measured with. Deliberately the crude 4:1 rule of thumb: the
/// exact tokenizer is provider- and model-specific, and both budgets are
/// coarse thresholds where a ±30% estimate changes nothing that matters.
pub(crate) const CLEARING_CHARS_PER_TOKEN: u64 = 4;

// Production defaults for fs tool caps; unused under cfg(test), where the
// cfg(test) accessors below select the shrunk *_TEST_DEFAULT values instead.
#[cfg_attr(test, expect(dead_code))]
pub(crate) const FS_GREP_MAX_BYTES_PRODUCTION_DEFAULT: u64 = 64 * 1024 * 1024;
pub(crate) const FS_TRAVERSAL_MAX_FILES_PRODUCTION_DEFAULT: usize = 20_000;
#[cfg(test)]
const FS_GREP_MAX_BYTES_TEST_DEFAULT: u64 = 1024;
#[cfg(test)]
const FS_TRAVERSAL_MAX_FILES_TEST_DEFAULT: usize = 20;

#[cfg(not(test))]
fn default_fs_grep_max_bytes() -> u64 {
    FS_GREP_MAX_BYTES_PRODUCTION_DEFAULT
}
#[cfg(test)]
fn default_fs_grep_max_bytes() -> u64 {
    FS_GREP_MAX_BYTES_TEST_DEFAULT
}

#[cfg(not(test))]
fn default_fs_traversal_max_files() -> usize {
    FS_TRAVERSAL_MAX_FILES_PRODUCTION_DEFAULT
}
#[cfg(test)]
fn default_fs_traversal_max_files() -> usize {
    FS_TRAVERSAL_MAX_FILES_TEST_DEFAULT
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentConfig {
    /// The `small_model` connection: titles, and approval judgments when no
    /// decision model is available.
    pub auxiliary: Option<crate::auxiliary::AuxiliaryConfig>,
    /// The `decision_model` connection (System One), when that pair resolves.
    pub decision: Option<crate::decision::DecisionConfig>,
    pub rig: RigAgentConfig,
    /// The whole effective provider surface ([`ProvidersTable`]). The
    /// default entry's resolved view is what `rig` carries, so everything
    /// that reads `rig` keeps reading the default provider unchanged.
    pub providers: ProvidersTable,
    pub persistence: AgentPersistenceConfig,
    pub tools: AgentToolsConfig,
}

impl AgentConfig {
    /// Build provider sessions from named entries already resolved by the file
    /// loader, applying environment precedence once for the accepted catalog.
    pub fn from_env_and_providers(
        entries: Vec<NamedProviderConfig>,
        default_model: Option<ModelPair>,
    ) -> Self {
        // Availability resolves once, here — the one env-read point for the
        // whole surface (callers construct entries from file values only;
        // a mid-session switch re-reads its own target, which is the "a key
        // appearing in the environment is honored at the switch" rule).
        let entries = entries
            .into_iter()
            .map(|mut entry| {
                entry.api_key_present = std::env::var_os(&entry.api_key_env).is_some();
                entry
            })
            .collect();
        let providers = ProvidersTable {
            entries,
            default_model,
        };
        // No resolvable `default_model` leaves the model empty: sessions on
        // the default provider start without one (`RigAgentConfig::model_in_play`).
        let mut rig = providers
            .default_entry()
            .map(|(entry, model)| {
                let mut config = entry.resolved();
                config.model = model.to_string();
                config
            })
            .unwrap_or_default();
        if let Some(effort) = (providers.default_model.as_ref()).and_then(|pair| pair.effort) {
            rig.reasoning = effort;
        }
        Self {
            auxiliary: None,
            decision: None,
            rig,
            providers,
            persistence: AgentPersistenceConfig::from_env(),
            tools: AgentToolsConfig::default(),
        }
    }
}

/// One resolved `[[providers]]` entry as the caller (`horizon-agent-acp`'s
/// `main` / `AgentHostState::reload_provider_config`) translates it from
/// `horizon_config`'s own resolution. Secrets stay out: the
/// config file records at most the environment variable's **name**
/// ([`Self::api_key_env`]) — never a value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamedProviderConfig {
    pub name: String,
    /// The rig vendor the entry is reached as ([`Vendor`]).
    pub vendor: Vendor,
    /// The file's `base_url`, if any; `None` leaves the vendor's own
    /// endpoint.
    pub base_url: Option<String>,
    /// The environment variable **name** the entry's API key is read from
    /// (never a value — see [`NamedProviderConfig`]'s doc).
    pub api_key_env: String,
    /// Resolved once by [`AgentConfig::from_env_and_providers`] — the one
    /// env-read point for the whole surface: whether this entry's key
    /// variable was set at build time. `false` means the entry registers
    /// but is unavailable (deterministic fallback turns, "grayed out, not
    /// hidden" to `list_providers`); a mid-session environment change is
    /// honored by a *switch* (`Command::SetSessionModel` re-reads its
    /// target), not by this value.
    pub api_key_present: bool,
}

impl Default for NamedProviderConfig {
    fn default() -> Self {
        Self {
            name: DEFAULT_PROVIDER_NAME.into(),
            vendor: Vendor::openai(),
            base_url: None,
            api_key_env: OPENAI_API_KEY_VAR.into(),
            api_key_present: false,
        }
    }
}

/// A `{ provider, model }` pair naming a [`NamedProviderConfig`] entry and a
/// model id — the config file's top-level `default_model`, translated by
/// the caller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelPair {
    pub provider: String,
    pub model: String,
    /// The reasoning effort a session starts with; `None` is
    /// [`ReasoningLevel::default`].
    pub effort: Option<ReasoningLevel>,
}

impl NamedProviderConfig {
    /// The provider's own live model listing (`GET {base_url}/models`), for
    /// the picker's discovery (`_horizon/list_provider_models`).
    /// Resolves this entry the same way [`Self::resolved`] resolves its
    /// base URL and key name — the entry's `base_url`, then the vendor's own
    /// endpoint — so an Anthropic
    /// entry with no `base_url` asks `api.anthropic.com`, not rig's OpenAI
    /// default. An unavailable entry (no key variable set) or a provider
    /// that answers no listing yields an empty list. Never an error: this
    /// augments the picker, it never blocks a pick.
    pub async fn list_model_ids(&self) -> Vec<String> {
        if !self.api_key_present {
            return Vec::new();
        }
        let api_key = std::env::var(&self.api_key_env).unwrap_or_default();
        crate::providers::rig::list_model_ids(self.vendor, &self.discovery_base_url(), &api_key)
            .await
    }

    /// Where this entry's `/models` discovery request goes: the entry's
    /// `base_url`, else the vendor's own endpoint (the same endpoint
    /// `completion_client` would talk to for this entry).
    fn discovery_base_url(&self) -> String {
        (self.base_url.clone()).unwrap_or_else(|| self.vendor.default_base_url())
    }
}

impl NamedProviderConfig {
    /// The resolved, per-turn rig view of this entry: the entry's own
    /// API-key variable (by *name*, [`Self::api_key_env`]) decides
    /// [`RigAgentConfig::api_key_present`] and the entry's `base_url` is the
    /// URL. The model is left empty: an entry carries no model, so the
    /// caller sets the one it selected (`default_model` or a switch).
    pub(crate) fn resolved(&self) -> RigAgentConfig {
        RigAgentConfig {
            packages: Default::default(),
            api_key_present: self.api_key_present,
            model: String::new(),
            base_url: self.base_url.clone(),
            vendor: self.vendor,
            api_key_env: self.api_key_env.clone(),
            clearing_threshold_pct: resolve_clearing_threshold_pct(
                std::env::var(CLEARING_THRESHOLD_PCT_VAR).ok(),
            ),
            ..RigAgentConfig::default()
        }
    }
}

/// The whole effective provider surface: one entry per resolved
/// `[[providers]]` entry (or the built-in default), plus the conversation
/// default model. Mirrors `horizon_config`'s `ProvidersResolution` shape
/// without depending on that crate.
#[derive(Clone, Debug, PartialEq)]
pub struct ProvidersTable {
    pub entries: Vec<NamedProviderConfig>,
    /// The file's `default_model` pair. `None` when it is absent or names no
    /// entry: sessions on the default provider then start without a model.
    pub default_model: Option<ModelPair>,
}

impl ProvidersTable {
    /// The entry the default model pair names, with the model id. `None`
    /// when there is no pair, or it names no entry of this table.
    pub(crate) fn default_entry(&self) -> Option<(&NamedProviderConfig, &str)> {
        let pair = self.default_model.as_ref()?;
        let entry = self.entry(&pair.provider)?;
        Some((entry, pair.model.as_str()))
    }

    /// The provider name of the default model pair, when it resolves.
    pub fn default_provider_name(&self) -> Option<&str> {
        self.default_entry().map(|(entry, _)| entry.name.as_str())
    }

    /// Finds an entry by name — a mid-session switch target's lookup
    /// (`Command::SetSessionModel`). An absent name is a validation error.
    pub fn entry(&self, name: &str) -> Option<&NamedProviderConfig> {
        self.entries.iter().find(|entry| entry.name == name)
    }
}

/// The no-file default provider name. Mirrors
/// `horizon_config::DEFAULT_PROVIDER_NAME` (this crate has no dependency on
/// `horizon-config` — the two literals must agree).
pub(crate) const DEFAULT_PROVIDER_NAME: &str = "default";

/// Rig provider configuration: model/base-URL selection (`[[providers]]`, plus
/// the env vars above), the turn-loop guard's token budget (always
/// [`DEFAULT_TURN_TOKEN_BUDGET`] -- see `providers::rig::guards`) — and the
/// streamed-delta coalescing cadence (always [`DEFAULT_STREAM_FLUSH_INTERVAL_MS`]/
/// [`DEFAULT_STREAM_FLUSH_CHARS`]) used by `providers::rig::stream`.
#[derive(Clone, Debug, PartialEq)]
pub struct RigAgentConfig {
    /// The roles, skills and tools packages add (`crate::packages`), set on
    /// every provider's config by the registry that builds it.
    pub packages: crate::packages::Packages,
    /// Whether this entry's API-key variable (see [`Self::api_key_env`])
    /// is set. When `false`, the rig provider answers with a deterministic
    /// fallback responder instead of calling the provider (see
    /// `providers::rig::completion::complete_rig_turn`). Renamed from
    /// `api_key_present` with `[[providers]]`: which *variable* decides it
    /// is now per-entry, so the name had to stop claiming OpenAI.
    pub api_key_present: bool,
    /// The rig vendor the turn's requests go through (`[[providers]]`'s
    /// `vendor`, [`Vendor`]): the dialect they are spelled in and the
    /// catalog vendor the model's facts are read under.
    pub vendor: Vendor,
    /// The environment variable **name** this config's API key is read
    /// from (never a value — the module doc's secrets-stay-out rule). The
    /// default variable is [`OPENAI_API_KEY_VAR`]; a `[[providers]]`
    /// entry's is its own `api_key_env`.
    pub api_key_env: String,
    /// Completion model id passed to the provider client. Empty means no
    /// model is configured (see [`Self::model_in_play`]).
    pub model: String,
    /// The reasoning effort the session wants. What a request sends is this
    /// fitted to the levels the model takes ([`ReasoningLevel::fit`]), so
    /// a model switch keeps the wanted level rather than the fitted one.
    pub reasoning: ReasoningLevel,
    /// The entry's base URL, if any. `None` means the vendor's own endpoint
    /// ([`Vendor::connection`]).
    pub base_url: Option<String>,
    /// The turn loop's token budget ([`DEFAULT_TURN_TOKEN_BUDGET`]); a
    /// field so tests can drive the guard with a small one. `None` is no
    /// budget.
    pub turn_token_budget: Option<u64>,
    /// How often, in milliseconds, streamed deltas are coalesced into an
    /// emitted event. Was `providers::rig::stream`'s
    /// `STREAM_FLUSH_INTERVAL`. Always [`DEFAULT_STREAM_FLUSH_INTERVAL_MS`].
    pub stream_flush_interval_ms: u64,
    /// Character count that forces an early flush ahead of the interval
    /// above. Was `providers::rig::stream`'s `STREAM_FLUSH_CHARS`. Always
    /// [`DEFAULT_STREAM_FLUSH_CHARS`].
    pub stream_flush_chars: usize,
    /// Character cap applied to the composed "Repository instructions"
    /// system-prompt section -- see
    /// [`DEFAULT_REPOSITORY_INSTRUCTIONS_CAP_CHARS`] for why 24,000 was
    /// chosen. Always that constant. Read by `providers::rig::session::
    /// spawn_rig_session` when it builds that section via
    /// `instructions::extra_sections`.
    pub repository_instructions_cap_chars: usize,
    /// The most `max_tokens` an agent completion request sends -- see
    /// [`DEFAULT_AGENT_MAX_OUTPUT_TOKENS`] for why this exists and how
    /// 32,768 was chosen. Always that constant; a model that declares less
    /// is asked for less ([`Self::output_cap`]).
    pub max_output_tokens: u64,
    /// The most output the session's current model declares it produces
    /// (the model catalog's `limit.output`), once its limits are
    /// discovered; `None` until then and for a model the catalog does not
    /// know. Requests ask for no more than this ([`Self::output_cap`]): a
    /// model that cannot produce [`Self::max_output_tokens`] must not be
    /// asked to, nor have that much of its window held back for it.
    pub model_output_tokens: Option<u64>,
    /// Percentage of the effective context window at which Tier 1 history
    /// clearing fires (`providers::rig::clearing`). Always
    /// [`DEFAULT_CLEARING_TRIGGER_PCT`] unless
    /// [`CLEARING_THRESHOLD_PCT_VAR`] overrides it for a measurement run --
    /// kept as a field (rather than reading the constant at the use site)
    /// for the same reason `iteration_cap` is: so a test can construct a
    /// config that trips the threshold without simulating a real window.
    pub clearing_threshold_pct: u32,
    /// Restricts which tool ids `providers::rig::completion::
    /// rig_tool_definitions` advertises to the provider. `None` (the only
    /// value [`AgentConfig::from_env_and_providers`] itself ever produces -- this
    /// field is process-wide config, not per-session) means "no
    /// restriction, every tool in `tools::definitions()`" -- current
    /// behavior, unchanged. This back-compatible extension point
    /// (`docs/research/agent-prompting.md` Part 2.5) now has its first
    /// consumer: `providers::rig::Provider::start_session` derives a
    /// per-session `RigAgentConfig` with `Some(..)` here when the session
    /// has a role that restricts tools (`roles::RoleDefinition::
    /// allowed_tool_ids`).
    pub allowed_tool_ids: Option<Vec<String>>,
    /// Whether this session's project root is in the user's
    /// `trusted_projects` list — threaded in from
    /// `StartSession::trusted_project` by `spawn_rig_session` so
    /// `rig_tool_definitions` can filter the knowledge tools
    /// (`knowledge_read`/`knowledge_write`) out of the advertised
    /// catalog for untrusted sessions. Defaults to `false`
    /// (fail-closed), matching `StartSession::trusted_project`'s own
    /// `#[serde(default)]`.
    pub trusted_project: bool,
    /// Instructions the session's client gave it (ACP's `systemPrompt`,
    /// appended): the last section of its system prompt.
    pub client_instructions: Option<String>,
    /// The session's client chose built-in tools that change nothing
    /// ([`crate::tools::READ_ONLY_TOOL_IDS`]); the tools its client handed
    /// it stay.
    pub read_only_tools: bool,
    /// The `decision_model` connection the session's turn-continuation
    /// check asks (`docs/agent-decision-model-design.md`). Copied from
    /// [`AgentConfig::decision`] onto every provider's config when the
    /// registry is built, so a session captures it at spawn. `None` leaves
    /// the check off.
    pub decision: Option<crate::decision::DecisionConfig>,
    /// Horizon's data home, where the knowledge store is kept
    /// (`<data-home>/horizon/knowledge`); copied from
    /// [`AgentPersistenceConfig::data_home`] onto every provider's config
    /// when the registry is built. `None`: no knowledge store.
    pub data_home: Option<PathBuf>,
}

impl Default for RigAgentConfig {
    fn default() -> Self {
        Self {
            packages: Default::default(),
            api_key_present: false,
            vendor: Vendor::openai(),
            api_key_env: OPENAI_API_KEY_VAR.to_string(),
            model: String::new(),
            reasoning: ReasoningLevel::default(),
            base_url: None,
            turn_token_budget: Some(DEFAULT_TURN_TOKEN_BUDGET),
            stream_flush_interval_ms: DEFAULT_STREAM_FLUSH_INTERVAL_MS,
            stream_flush_chars: DEFAULT_STREAM_FLUSH_CHARS,
            repository_instructions_cap_chars: DEFAULT_REPOSITORY_INSTRUCTIONS_CAP_CHARS,
            max_output_tokens: DEFAULT_AGENT_MAX_OUTPUT_TOKENS,
            model_output_tokens: None,
            clearing_threshold_pct: DEFAULT_CLEARING_TRIGGER_PCT,
            allowed_tool_ids: None,
            trusted_project: false,
            client_instructions: None,
            read_only_tools: false,
            decision: None,
            data_home: None,
        }
    }
}

impl RigAgentConfig {
    /// The `max_tokens` a request sends: [`Self::max_output_tokens`], or the
    /// model's own declared maximum when that is smaller.
    pub fn output_cap(&self) -> u64 {
        self.model_output_tokens
            .map_or(self.max_output_tokens, |model| {
                model.min(self.max_output_tokens)
            })
    }

    /// Whether a turn calls the provider at all: the key variable is set
    /// and a model is configured. Otherwise the deterministic fallback
    /// responder answers and no request is made.
    pub(crate) fn model_in_play(&self) -> bool {
        self.api_key_present && !self.model.is_empty()
    }
}

/// Points `config` at one `[[providers]]` entry running `model`: the
/// provider bits (vendor, key variable, base URL, key presence) plus the model
/// id. Used by the plain provider switch ([`ResolvedModelSelection::apply`]).
/// Key presence is re-read from the environment here, the same rule a
/// switch has always followed.
pub(crate) fn apply_provider_entry(
    config: &mut RigAgentConfig,
    entry: &NamedProviderConfig,
    model: &str,
) {
    config.vendor = entry.vendor;
    config.api_key_env = entry.api_key_env.clone();
    config.base_url = entry.base_url.clone();
    config.api_key_present = std::env::var_os(&entry.api_key_env).is_some();
    config.model = model.to_string();
    config.model_output_tokens = None;
}

/// Pure resolution for the Tier 1 clearing trigger percentage: a parseable
/// env value clamped into `1..=100` wins, anything else (absent, empty,
/// non-numeric, zero) leaves [`DEFAULT_CLEARING_TRIGGER_PCT`] in place.
/// Kept free of I/O (the env read happens at the call site) so it is
/// unit-testable without mutating process environment, which would race
/// every other test reading the same variable.
///
/// Zero is deliberately rejected rather than clamped up: "0%" would read as
/// "clear on every request", which is not a measurement mode this design
/// supports (a pass is meant to be rare and bulk -- see
/// [`CLEARING_RECOVERY_FLOOR_TOKENS`]).
pub(crate) fn resolve_clearing_threshold_pct(env_value: Option<String>) -> u32 {
    env_value
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|pct| (1..=100).contains(pct))
        .unwrap_or(DEFAULT_CLEARING_TRIGGER_PCT)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPersistenceConfig {
    /// The directory of the session logs, one file per session.
    pub sessions_dir: PathBuf,
    /// The single log every session shared before the logs were split, at
    /// the default place; `None` when the sessions directory is named
    /// explicitly. The host splits it into `sessions_dir` once.
    pub legacy_event_log: Option<PathBuf>,
    pub duckdb_path: Option<PathBuf>,
    /// Horizon's data home: `$HORIZON_DATA_HOME`, else `$XDG_DATA_HOME`,
    /// else `~/.local/share`. The knowledge store is kept under it.
    pub data_home: PathBuf,
}

impl AgentPersistenceConfig {
    /// No file input any more (see the module doc): `sessions_dir`/
    /// `state_db_path` lost their `[agent]` file keys in the 2026-07-18
    /// config-narrowing wave, leaving `HORIZON_AGENT_SESSIONS_DIR`/
    /// `HORIZON_AGENT_STATE_DB` plus the XDG-based built-in default as the
    /// only override path.
    pub fn from_env() -> Self {
        let home = std::env::var(HOME_VAR).ok();
        let xdg_data_home = named_data_home();
        let sessions_dir_value = std::env::var(SESSIONS_DIR_VAR).ok();
        Self {
            data_home: agent_data_home_from(xdg_data_home.clone(), home.clone()),
            legacy_event_log: sessions_dir_value.is_none().then(|| {
                agent_data_home_from(xdg_data_home.clone(), home.clone())
                    .join("horizon")
                    .join("agent-events.jsonl")
            }),
            sessions_dir: resolve_sessions_dir(
                sessions_dir_value,
                xdg_data_home.clone(),
                home.clone(),
            ),
            duckdb_path: resolve_state_db_path(
                std::env::var(STATE_DB_PATH_VAR).ok(),
                xdg_data_home,
                home,
            ),
        }
    }
}

/// Pure precedence resolution for the event log path: `HORIZON_AGENT_SESSIONS_DIR`
/// wins, then [`default_sessions_dir_from`]'s XDG-based built-in default.
/// An env value gets a leading `~/` expanded against `home` (see
/// [`expand_tilde`]). Kept free of I/O (the env read happens at the call
/// site) for the same testability reason as
/// [`resolve_clearing_threshold_pct`].
pub(crate) fn resolve_sessions_dir(
    env_value: Option<String>,
    xdg_data_home: Option<String>,
    home: Option<String>,
) -> PathBuf {
    env_value
        .map(|value| expand_tilde(&value, home.as_deref()))
        .unwrap_or_else(|| default_sessions_dir_from(xdg_data_home, home))
}

/// Resolves the `horizon` data directory shared by the event log's and the
/// DuckDB projection's built-in defaults: `$XDG_DATA_HOME`, falling back
/// to `~/.local/share` when `XDG_DATA_HOME` is unset or empty, and further
/// to the OS temp dir if even `$HOME` is unset. Factored out of
/// [`default_sessions_dir_from`] so [`default_state_db_path_from`]
/// mirrors its exact resolution shape instead of duplicating it.
pub(crate) fn agent_data_home_from(xdg_data_home: Option<String>, home: Option<String>) -> PathBuf {
    let non_empty = |value: Option<String>| value.filter(|value| !value.is_empty());
    match non_empty(xdg_data_home) {
        Some(dir) => PathBuf::from(dir),
        None => match non_empty(home) {
            Some(home) => PathBuf::from(home).join(".local").join("share"),
            None => std::env::temp_dir(),
        },
    }
}

/// The session logs' built-in default when `HORIZON_AGENT_SESSIONS_DIR`
/// doesn't set a path: `$XDG_DATA_HOME/horizon/sessions`, falling back
/// to `~/.local/share/horizon/sessions` when `XDG_DATA_HOME` is
/// unset or empty, and further to the OS temp dir (namespaced under a
/// `horizon` subdirectory, so it doesn't collide with unrelated temp
/// files) if even `$HOME` is unset. Durable across reboots in the common
/// case — unlike the OS temp dir this replaced, which contradicted the
/// event log's role as the source of truth for agent session history (see
/// `persistence`). The writer (`persistence::event_log::writer`) already
/// creates the path's parent directories on first write, so this can name
/// a path that doesn't exist yet.
pub(crate) fn default_sessions_dir_from(
    xdg_data_home: Option<String>,
    home: Option<String>,
) -> PathBuf {
    agent_data_home_from(xdg_data_home, home)
        .join("horizon")
        .join("sessions")
}

/// The DuckDB projection's built-in default when `HORIZON_AGENT_STATE_DB`
/// doesn't set a path: `$XDG_DATA_HOME/horizon/agent-state.duckdb`,
/// mirroring [`default_sessions_dir_from`]'s exact fallback chain (same
/// `$XDG_DATA_HOME` > `~/.local/share` > OS temp dir chain via
/// [`agent_data_home_from`]), just under a different filename. The
/// projection has no "unset = disabled" state any more: it is a
/// rebuildable, non-authoritative derived view of the JSONL log (see
/// `docs/agent-duckdb-state-design.md` and the `agent-inspect` skill), so
/// there is no meaningful reason to leave it off by default. `Store::open`
/// (`persistence::projection::duckdb`) creates the path's parent
/// directories on first use, same as the event log's writer.
pub(crate) fn default_state_db_path_from(
    xdg_data_home: Option<String>,
    home: Option<String>,
) -> PathBuf {
    agent_data_home_from(xdg_data_home, home)
        .join("horizon")
        .join("agent-state.duckdb")
}

/// Same precedence as [`resolve_sessions_dir`], for the DuckDB state
/// path: `HORIZON_AGENT_STATE_DB` wins, then [`default_state_db_path_from`]'s
/// XDG-based built-in default. Same tilde-expansion treatment as
/// `resolve_sessions_dir`. Keeps returning `Option<PathBuf>` (it now
/// always resolves to `Some` in practice) rather than switching to a bare
/// `PathBuf`, so [`AgentPersistenceConfig::duckdb_path`]'s existing
/// `Option<PathBuf>` shape -- and every `if let Some(duckdb_path) = ...`
/// built on it (e.g. `horizon-agent-host`'s startup rebuild) -- doesn't need
/// to change shape along with this default.
pub(crate) fn resolve_state_db_path(
    env_value: Option<String>,
    xdg_data_home: Option<String>,
    home: Option<String>,
) -> Option<PathBuf> {
    Some(
        env_value
            .map(|value| expand_tilde(&value, home.as_deref()))
            .unwrap_or_else(|| default_state_db_path_from(xdg_data_home, home)),
    )
}

/// Expands a leading `~/` in a path-typed env value against `home`,
/// mirroring shell tilde-expansion for the common case
/// (`HORIZON_AGENT_SESSIONS_DIR`/`HORIZON_AGENT_STATE_DB` above). A value
/// without a leading `~/` (including a bare `~`) passes through unchanged,
/// as does a `~/`-prefixed value when `home` is `None` or empty — there
/// being nothing to expand it against. Takes `home` as a parameter rather
/// than reading `$HOME` itself so callers stay unit-testable without
/// mutating process environment — see [`resolve_clearing_threshold_pct`]'s
/// doc comment for why. A duplicate of Horizon's own `crate::config::expand_tilde` (this
/// crate can't depend on that module — see the module doc); kept in sync
/// by inspection since it's a small, stable helper.
fn expand_tilde(value: &str, home: Option<&str>) -> PathBuf {
    match value.strip_prefix("~/") {
        Some(rest) => match home.filter(|home| !home.is_empty()) {
            Some(home) => PathBuf::from(home).join(rest),
            None => PathBuf::from(value),
        },
        None => PathBuf::from(value),
    }
}

/// Former `[agent]` tuning for the bash and fs tools, now built entirely
/// from fixed constants (see the module doc) -- see each field's doc
/// comment for the tool module it replaces a hardcoded constant in.
/// `Copy` because it's cheap and gets stored on `tools::state::
/// ToolSessionState` and threaded onto the bash background thread
/// (`tools::bash::spawn`) alongside the `Send`-only cwd handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgentToolsConfig {
    pub bash: BashToolConfig,
    pub fs: FsToolConfig,
}

impl Default for BashToolConfig {
    fn default() -> Self {
        AgentToolsConfig::default().bash
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BashToolConfig {
    /// In-context output cap, in characters. Was `bash::output`'s
    /// `IN_CONTEXT_CAP_CHARS`.
    pub output_cap_chars: usize,
    /// Post-exit pipe-drain grace period, in seconds. Was `bash::exec`'s
    /// `DRAIN_GRACE`.
    pub drain_grace_secs: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FsToolConfig {
    /// Maximum total bytes `fs_grep` reads in one traversal. Was
    /// `fs::grep`'s `MAX_GREP_BYTES`.
    pub grep_max_bytes: u64,
    /// Maximum files a single `fs_glob`/`fs_grep` traversal visits. Was
    /// `fs::traverse`'s `MAX_VISITED_FILES`.
    pub traversal_max_files: usize,
}

impl Default for AgentToolsConfig {
    fn default() -> Self {
        Self {
            bash: BashToolConfig {
                output_cap_chars: DEFAULT_BASH_OUTPUT_CAP_CHARS,
                drain_grace_secs: DEFAULT_BASH_DRAIN_GRACE_SECS,
            },
            fs: FsToolConfig {
                grep_max_bytes: default_fs_grep_max_bytes(),
                traversal_max_files: default_fs_traversal_max_files(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entry's `base_url` is the URL as written: no environment variable
    /// redirects it, and `None` leaves rig's own default.
    #[test]
    fn the_entrys_base_url_is_used_as_written() {
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("OPENAI_BASE_URL", "https://env.invalid") };
        let entry = NamedProviderConfig {
            base_url: Some("https://provider.invalid".to_string()),
            ..NamedProviderConfig::default()
        };
        assert_eq!(
            entry.resolved().base_url.as_deref(),
            Some("https://provider.invalid")
        );
        assert_eq!(entry.discovery_base_url(), "https://provider.invalid");
        assert_eq!(NamedProviderConfig::default().resolved().base_url, None);
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("OPENAI_BASE_URL") };
    }

    #[test]
    fn rig_agent_config_falls_back_to_built_in_defaults_when_provider_values_are_none() {
        let config =
            AgentConfig::from_env_and_providers(vec![NamedProviderConfig::default()], None);

        // No default_model pair: no model, so no provider call.
        assert_eq!(config.rig.model, "");
        assert!(!config.rig.model_in_play());
        assert_eq!(
            config.rig.turn_token_budget,
            Some(DEFAULT_TURN_TOKEN_BUDGET)
        );
        assert_eq!(config.rig.base_url, None);
        assert_eq!(
            config.rig.stream_flush_interval_ms,
            DEFAULT_STREAM_FLUSH_INTERVAL_MS
        );
        assert_eq!(config.rig.stream_flush_chars, DEFAULT_STREAM_FLUSH_CHARS);
        assert_eq!(
            config.rig.repository_instructions_cap_chars,
            DEFAULT_REPOSITORY_INSTRUCTIONS_CAP_CHARS
        );
        assert_eq!(
            config.rig.max_output_tokens,
            DEFAULT_AGENT_MAX_OUTPUT_TOKENS
        );
        assert_eq!(config.rig.allowed_tool_ids, None);
        // The file loader supplies one built-in entry for an empty file.
        assert_eq!(config.providers.entries.len(), 1);
    }

    #[test]
    fn rig_agent_config_reads_model_and_base_url_from_the_default_model_pair() {
        let config = AgentConfig::from_env_and_providers(
            vec![
                NamedProviderConfig {
                    name: "other".into(),
                    ..Default::default()
                },
                NamedProviderConfig {
                    base_url: Some("https://provider.invalid".into()),
                    ..Default::default()
                },
            ],
            Some(ModelPair {
                provider: DEFAULT_PROVIDER_NAME.into(),
                model: "provider-model".into(),
                effort: None,
            }),
        );

        assert_eq!(config.rig.model, "provider-model");
        assert_eq!(
            config.rig.base_url,
            Some("https://provider.invalid".to_string())
        );
    }

    #[test]
    fn a_default_model_pair_naming_no_entry_leaves_no_model() {
        let config = AgentConfig::from_env_and_providers(
            vec![NamedProviderConfig::default()],
            Some(ModelPair {
                provider: "missing".into(),
                model: "m".into(),
                effort: None,
            }),
        );
        assert_eq!(config.rig.model, "");
        assert_eq!(config.providers.default_provider_name(), None);
    }

    #[test]
    fn sessions_dir_prefers_env_over_default() {
        assert_eq!(
            resolve_sessions_dir(
                Some("/env/log.jsonl".to_string()),
                Some("/xdg/data".to_string()),
                Some("/home/user".to_string()),
            ),
            PathBuf::from("/env/log.jsonl")
        );
        assert_eq!(
            resolve_sessions_dir(None, Some("/xdg/data".to_string()), None),
            PathBuf::from("/xdg/data/horizon/sessions")
        );
    }

    #[test]
    fn sessions_dir_defaults_to_xdg_data_home_when_env_is_unset() {
        assert_eq!(
            default_sessions_dir_from(
                Some("/xdg/data".to_string()),
                Some("/home/user".to_string())
            ),
            PathBuf::from("/xdg/data/horizon/sessions")
        );
    }

    #[test]
    fn sessions_dir_falls_back_to_home_dot_local_share_without_xdg_data_home() {
        assert_eq!(
            default_sessions_dir_from(None, Some("/home/user".to_string())),
            PathBuf::from("/home/user/.local/share/horizon/sessions")
        );
        // An empty (but present) XDG_DATA_HOME is treated the same as unset.
        assert_eq!(
            default_sessions_dir_from(Some(String::new()), Some("/home/user".to_string())),
            PathBuf::from("/home/user/.local/share/horizon/sessions")
        );
    }

    #[test]
    fn sessions_dir_falls_back_to_temp_dir_when_home_and_xdg_data_home_are_both_unset() {
        assert_eq!(
            default_sessions_dir_from(None, None),
            std::env::temp_dir().join("horizon").join("sessions")
        );
    }

    #[test]
    fn sessions_dir_expands_leading_tilde_from_env_source() {
        assert_eq!(
            resolve_sessions_dir(
                Some("~/logs/sessions".to_string()),
                None,
                Some("/home/user".to_string()),
            ),
            PathBuf::from("/home/user/logs/sessions"),
            "HORIZON_AGENT_SESSIONS_DIR must expand a leading ~/ against HOME"
        );
    }

    #[test]
    fn state_db_path_prefers_env_over_default() {
        assert_eq!(
            resolve_state_db_path(
                Some("/env/state.duckdb".to_string()),
                Some("/xdg/data".to_string()),
                Some("/home/user".to_string()),
            ),
            Some(PathBuf::from("/env/state.duckdb"))
        );
        assert_eq!(
            resolve_state_db_path(None, Some("/xdg/data".to_string()), None),
            Some(PathBuf::from("/xdg/data/horizon/agent-state.duckdb"))
        );
    }

    #[test]
    fn state_db_path_defaults_to_xdg_data_home_when_env_is_unset() {
        assert_eq!(
            default_state_db_path_from(
                Some("/xdg/data".to_string()),
                Some("/home/user".to_string())
            ),
            PathBuf::from("/xdg/data/horizon/agent-state.duckdb")
        );
    }

    #[test]
    fn state_db_path_falls_back_to_home_dot_local_share_without_xdg_data_home() {
        assert_eq!(
            default_state_db_path_from(None, Some("/home/user".to_string())),
            PathBuf::from("/home/user/.local/share/horizon/agent-state.duckdb")
        );
        // An empty (but present) XDG_DATA_HOME is treated the same as unset.
        assert_eq!(
            default_state_db_path_from(Some(String::new()), Some("/home/user".to_string())),
            PathBuf::from("/home/user/.local/share/horizon/agent-state.duckdb")
        );
    }

    #[test]
    fn state_db_path_falls_back_to_temp_dir_when_home_and_xdg_data_home_are_both_unset() {
        assert_eq!(
            default_state_db_path_from(None, None),
            std::env::temp_dir()
                .join("horizon")
                .join("agent-state.duckdb")
        );
    }

    #[test]
    fn state_db_path_expands_leading_tilde_from_env_source() {
        assert_eq!(
            resolve_state_db_path(
                Some("~/state/agent.duckdb".to_string()),
                None,
                Some("/home/user".to_string()),
            ),
            Some(PathBuf::from("/home/user/state/agent.duckdb"))
        );
    }

    #[test]
    fn agent_tools_config_default_uses_built_in_constants() {
        let config = AgentToolsConfig::default();

        assert_eq!(config.bash.output_cap_chars, DEFAULT_BASH_OUTPUT_CAP_CHARS);
        assert_eq!(config.bash.drain_grace_secs, DEFAULT_BASH_DRAIN_GRACE_SECS);
    }

    /// An Anthropic entry with no `base_url` discovers against the vendor's
    /// own endpoint, never rig's OpenAI endpoint.
    #[test]
    fn discovery_base_url_falls_back_to_the_vendors_own_endpoint() {
        let entry = NamedProviderConfig {
            name: "claude".to_string(),
            vendor: Vendor::resolve("anthropic").unwrap(),
            base_url: None,
            api_key_env: "ANTHROPIC_API_KEY".to_string(),
            api_key_present: true,
        };
        assert_eq!(entry.discovery_base_url(), "https://api.anthropic.com");
    }

    #[test]
    fn a_request_asks_for_no_more_output_than_the_model_declares() {
        let mut config = RigAgentConfig::default();
        assert_eq!(config.output_cap(), DEFAULT_AGENT_MAX_OUTPUT_TOKENS);
        config.model_output_tokens = Some(8_192);
        assert_eq!(config.output_cap(), 8_192);
        config.model_output_tokens = Some(131_072);
        assert_eq!(config.output_cap(), DEFAULT_AGENT_MAX_OUTPUT_TOKENS);
        let entry = NamedProviderConfig {
            name: "other".into(),
            vendor: Vendor::resolve("ollama").unwrap(),
            base_url: None,
            api_key_env: "UNSET_FOR_THIS_TEST".into(),
            api_key_present: false,
        };
        apply_provider_entry(&mut config, &entry, "another-model");
        assert_eq!(
            config.model_output_tokens, None,
            "a new model's limit is not known yet"
        );
    }
}
