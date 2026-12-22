//! Horizon's single configuration file.
//!
//! See `config.example.toml` at the repo root for every knob with its
//! default. This module owns locating and parsing the TOML file into a
//! [`RawConfig`]; the shell applies it through `apply_config`
//! (`src/workspace/mod.rs`), which reads `[theme]` with
//! `horizon_theme_css::Theme::from_config` (whose unset defaults come from
//! `horizon_theme::spec`) and `[keybindings]` with `Keymap::from_config`
//! (`src/workspace/keymap.rs`).
//!
//! What `rad-agent` reads is in a file of its own
//! (`agent/config.example.toml`).
//! A missing file uses defaults. Invalid files warn at startup; reload errors
//! retain the previously applied configuration.

pub mod grants;
pub mod layouts;
mod warnings;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

pub use grants::{RawExtensionGrant, RawGrantsConfig};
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
    pub terminal: RawTerminalConfig,
    pub ui: RawUiConfig,
    /// Key chord string (e.g. `"ctrl+shift+t"`) to `CommandId` string (e.g.
    /// `"new-tab"`) — parsed by `Keymap::from_config`
    /// (`src/workspace/keymap.rs`), which looks the command name up when the
    /// chord is pressed. Also accepts the reserved pseudo-command
    /// `"open-palette"` (not a real `CommandId`), which overrides the chord
    /// that opens the command palette itself.
    pub keybindings: HashMap<String, String>,
    /// `[theme]`: the app's one color scheme. See [`RawThemeConfig`].
    pub theme: RawThemeConfig,
    /// `[grants]`: what each extension is permitted. See the [`grants`]
    /// module.
    pub grants: RawGrantsConfig,
    /// `[extension.<name>]`: each extension's own settings, a table only
    /// that extension reads and writes, its keys in the file's order
    /// (`docs/extension-boundary-design.md`, "An extension's own
    /// settings").
    pub extension: BTreeMap<String, toml::Table>,
    /// `extensions`: the directories of the extension packages panes can
    /// show, each holding a `plugin.toml` and the component it names. Read
    /// at startup.
    pub extensions: Vec<String>,
    /// `disabled_extensions`: the extensions, by name, that are read and
    /// not run, those Horizon comes with too.
    pub disabled_extensions: Vec<String>,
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
pub const OWN_AGENT: &str = "rad-agent";

/// `[terminal]`: cell rendering metrics for the spawned shell. See
/// `horizon_theme::spec::DEFAULT_FONT_SIZE` (which
/// `horizon_theme_css::Theme::from_config` applies) for the built-in
/// default `font_size` falls back to when unset here. `line_height`/`term`/
/// `shell`/`shell_args`/`scrollback_lines` were retired in the 2026-07-18
/// config-narrowing wave (see the module doc) — each is now a fixed
/// built-in default or formula in the shell crate.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawTerminalConfig {
    pub font_size: Option<f32>,
}

/// `[theme]`: the app's one color scheme — the seed's keys (flattened into
/// this struct's `colors` map: `"surface_base"` and `"accent"`) plus the
/// nested `[theme.ansi]` table for the six normal-hue ANSI slots. Both are
/// read by `horizon_theme_css::written` (`colors`: only the seed's two keys
/// are recognized, others are warned about) and `horizon_theme::scheme`
/// (`ansi`, field by field). Keeping `ansi` a named field alongside the
/// flattened map — rather than putting everything in one flat namespace —
/// leaves room for a future named-scheme layer (e.g.
/// `[theme.schemes.dracula]`) to nest in the same way without reshaping
/// either table's keys.
///
/// The theme is read as this struct and converted to the theme crate's
/// `Written` seed (`horizon-theme-css`'s `written`), which the scheme
/// resolver consumes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawThemeConfig {
    pub ansi: RawThemeAnsiConfig,
    /// The WCAG contrast-ratio target for `text_primary` against
    /// `surface_base`, feeding `horizon_theme::scheme`'s seed derivation
    /// (`docs/theme-design.md`). Clamped to `[4.5, 21.0]` and defaulted
    /// (both by `horizon_theme::scheme`, not here) when absent or unparsable.
    /// Deserialized leniently via [`deserialize_lenient_f64`] rather than
    /// as a plain `Option<f64>`: a plain typed field would fail *the whole
    /// config file's* parse on a type mismatch (e.g. a quoted string),
    /// whereas every other `[theme]` value (the hex-string roles below,
    /// `ansi`'s slots) only ever drops that *one* entry to its built-in
    /// default -- see that function's doc for the mechanism.
    #[serde(deserialize_with = "deserialize_lenient_f64")]
    pub text_contrast: Option<f64>,
    /// Seed key (e.g. `"surface_base"` or `"accent"`) to a `#rrggbb`/`#rgb`
    /// hex string. Flattened so this and `ansi` above share the same
    /// `[theme]` table in TOML.
    #[serde(flatten)]
    pub colors: HashMap<String, String>,
}

/// Deserializes an optional TOML value into `Option<f64>`, accepting both
/// TOML integers and floats and silently discarding (`None`, not a parse
/// error) any other type -- unlike `#[serde(default)]` on a plain
/// `Option<f64>` field, which errors the *entire file's* parse on a type
/// mismatch. Mirrors the "warn and skip, never fail startup" policy
/// `horizon_theme` already applies per-entry to hex-string `[theme]` values
/// (an unparsable one falls back to that role's built-in default, not a
/// startup failure) -- this is the same policy applied at the TOML-type
/// level instead of the hex-string level, since `text_contrast` is a bare
/// number rather than a string `horizon_theme` parses itself.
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
/// longer configurable). See `horizon_theme::scheme`'s `ANSI16_DEFAULT` for
/// the built-in defaults each falls back to when unset here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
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
/// transcript, and workspace agent controls. See
/// `horizon_theme::spec::DEFAULT_FONT_FAMILY` (which
/// `horizon_theme_css::Theme::from_config` applies) for the built-in
/// default this falls back to when unset here. `window_width`/`window_height`
/// were retired in the 2026-07-18 config-narrowing wave (see the module
/// doc) — the window now always opens at a fixed built-in size (`main.rs`,
/// the shell crate).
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
/// `crates/horizon-config/src/tests.rs`) or read `config.example.toml` by
/// path (the example-file drift guard in `crates/horizon-config/src/tests.rs`).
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
/// that needs to write to or name the same file those read from — the
/// theme settings view's Save action, extension settings, and the
/// config-relative paths lent to extensions. `None` means the same thing
/// it means for [`load`]: no `HOME`/`XDG_CONFIG_HOME` to fall back to.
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

/// `value` with a leading `~/` expanded against `$HOME`: as written when it
/// has no `~/`, or when there is no `$HOME` to expand it against.
pub fn expand_home(value: &str) -> PathBuf {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    match (value.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(value),
    }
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
            warn_about(&contents);
            ConfigRead::Parsed(Box::new(config))
        }
        Err(error) => {
            ConfigRead::ParseError(format!("could not parse {}: {error}", path.display()))
        }
    }
}

/// Says on stderr what a file gets wrong: keys nothing reads.
/// Called once per successful parse, so both [`load_from_path`] (startup) and
/// [`reload_from_path`] (`Reload Config`) get them through this one call
/// site.
fn warn_about(contents: &str) {
    for warning in warnings::collect_warnings(contents) {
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
/// `CommandId::ReloadConfig` arm in `src/workspace/commands.rs`).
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
/// there is nothing left to exercise here once `reload_from_path` (this
/// module's tests) and the apply path it feeds (`apply_config` in
/// `src/workspace/mod.rs`, with `horizon_theme_css::Theme::from_config` and
/// `Keymap::from_config` in `src/workspace/keymap.rs`) are covered on their
/// own.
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
    toml::Value::Table(root)
        .try_into()
        .map_err(|error: toml::de::Error| error.to_string())
}

#[cfg(test)]
mod tests;
