//! Unrecognized-key (probable-typo) warnings for the top-level keys and
//! every top-level section except `[theme]`/`[theme.ansi]` (validated app-side, in the shell
//! crate's `theme::warnings` -- see that module's doc comment; unaffected
//! by this one) and `[keybindings]` (a chord-to-command-id map validated
//! by the shell crate's `keymap`, not schema-shaped here). This project
//! carries no retired-key compatibility warnings: an old key from a since-removed section (e.g. `[agent]`,
//! `[provider] temperature`) is just another unrecognized key now, the
//! same probable-typo treatment as any misspelling.
//!
//! Runs against the raw parsed [`toml::Value`] rather than [`RawConfig`]
//! (`super::RawConfig`): serde silently drops an unrecognized key, so
//! there is nothing left in the typed struct to inspect it from -- this
//! module re-parses the same file text into a generic table and walks it
//! by name instead. Called once per successful parse from
//! [`super::warn_about`], covering both [`super::load_from_path`]
//! (startup) and [`super::reload_from_path`] (`Reload Config`) through
//! that one shared call site.

/// One config-file top-level section this module validates.
struct Section {
    name: &'static str,
    /// Keys some section's typed `Raw*Config` still reads. Anything else in
    /// this section's table is a probable typo.
    known_keys: &'static [&'static str],
}

const SECTIONS: &[Section] = &[
    Section {
        name: "terminal",
        known_keys: &["font_size"],
    },
    Section {
        name: "ui",
        known_keys: &["font_family", "animation_every_nth_refresh"],
    },
    Section {
        name: "grants",
        known_keys: &["project", "extension"],
    },
    Section {
        name: "sandbox",
        known_keys: &["fence"],
    },
    Section {
        name: "context",
        known_keys: &["clearing", "compaction"],
    },
];

/// Keys a single `[[grants.project]]` entry recognizes. Checked separately
/// from [`SECTIONS`], which only walks a top-level table's own keys and so
/// can't see inside an array of tables.
const PROJECT_GRANT_KEYS: &[&str] = &["root", "trees", "network"];

/// Keys a single `[grants.extension.<name>]` entry recognizes.
const EXTENSION_GRANT_KEYS: &[&str] = &["fetch", "start"];

/// Keys a single `[agents.<name>]` entry recognizes: checked apart, as
/// `SECTIONS` walks only a section's own keys, here the agents' names.
const AGENT_ENTRY_KEYS: &[&str] = &["command", "registry"];

/// Every top-level key [`super::RawConfig`] reads. Anything else at the top
/// level (including a removed key such as `default_provider` or
/// `auxiliary_provider`) is a probable typo.
const TOP_LEVEL_KEYS: &[&str] = &[
    "providers",
    "default_model",
    "small_model",
    "decision_model",
    "terminal",
    "ui",
    "keybindings",
    "theme",
    "grants",
    "sandbox",
    "agents",
    "context",
    "trusted_projects",
    "extensions",
    "layouts",
    "startup_layout",
];

/// The top-level `{ provider, model }` pair keys, and the keys of their
/// inline tables.
const MODEL_PAIR_TOP_LEVEL_KEYS: &[&str] = &[
    super::DEFAULT_MODEL_KEY,
    super::SMALL_MODEL_KEY,
    super::DECISION_MODEL_KEY,
];
const MODEL_PAIR_KEYS: &[&str] = &["provider", "model"];
/// `default_model` also takes the effort a session starts with and the
/// model's context window.
const DEFAULT_MODEL_PAIR_KEYS: &[&str] = &["provider", "model", "effort", "context_window"];

/// Keys a single `[[providers]]` entry recognizes — checked the same way
/// [`PROJECT_GRANT_KEYS`] is: `SECTIONS` can't see inside an array of
/// tables.
const PROVIDER_ENTRY_KEYS: &[&str] = &["name", "vendor", "base_url", "api_key_env", "decision_url"];

/// Pure collection of warning strings for `contents`, sorted -- so tests
/// can assert on the returned strings instead of capturing stderr, mirroring
/// `theme::warnings`' own `theme_color_warnings`/`theme_ansi_warnings` split.
pub(crate) fn collect_warnings(contents: &str) -> Vec<String> {
    let Ok(root) = toml::from_str::<toml::Table>(contents) else {
        // Defensive only: every caller already confirmed `contents` parses
        // as `RawConfig` before reaching this function.
        return Vec::new();
    };
    let mut warnings = top_level_key_warnings(&root);
    warnings.extend(model_pair_warnings(&root));
    warnings.extend(section_key_warnings(&root));
    warnings.extend(project_grant_warnings(&root));
    warnings.extend(extension_grant_warnings(&root));
    warnings.extend(provider_entry_warnings(&root));
    warnings.extend(agent_entry_warnings(&root));
    warnings.sort();
    warnings
}

/// The keys of `table` that `known` does not name.
fn unrecognized_keys<'a>(
    table: &'a toml::Table,
    known: &'a [&'a str],
) -> impl Iterator<Item = &'a str> + 'a {
    table
        .keys()
        .map(String::as_str)
        .filter(move |key| !known.contains(key))
}

/// Pushes the probable-typo warning for every key of `table` that `known`
/// does not name, each said of `at` (a table as a diagnostic names it).
fn push_unrecognized_keys(
    warnings: &mut Vec<String>,
    table: &toml::Table,
    known: &[&str],
    at: &str,
) {
    for key in unrecognized_keys(table, known) {
        warnings.push(format!(
            "{at}: unrecognized key {key:?}, ignoring (see config.example.toml for the recognized names)"
        ));
    }
}

/// The top-level keys nothing reads.
fn top_level_key_warnings(root: &toml::Table) -> Vec<String> {
    unrecognized_keys(root, TOP_LEVEL_KEYS)
        .map(|key| {
            format!(
                "unrecognized top-level key {key:?}, ignoring (see config.example.toml for the recognized names)"
            )
        })
        .collect()
}

/// The keys of each [`SECTIONS`] table that its typed config does not read.
fn section_key_warnings(root: &toml::Table) -> Vec<String> {
    let mut warnings = Vec::new();
    for section in SECTIONS {
        let Some(toml::Value::Table(table)) = root.get(section.name) else {
            continue;
        };
        push_unrecognized_keys(
            &mut warnings,
            table,
            section.known_keys,
            &format!("[{}]", section.name),
        );
    }
    warnings
}

/// Shape warnings for the top-level model pairs: the value must be an
/// inline table with exactly `provider` and `model`. A non-table value is
/// dropped by the lenient deserializer, so it is named here.
fn model_pair_warnings(root: &toml::Table) -> Vec<String> {
    let mut warnings = Vec::new();
    for key in MODEL_PAIR_TOP_LEVEL_KEYS {
        match root.get(*key) {
            None => {}
            Some(toml::Value::Table(table)) => {
                let known = match *key {
                    super::DEFAULT_MODEL_KEY => DEFAULT_MODEL_PAIR_KEYS,
                    _ => MODEL_PAIR_KEYS,
                };
                for inner in unrecognized_keys(table, known) {
                    warnings.push(format!(
                        "{key}: unrecognized key {inner:?}, ignoring (expected only {})",
                        known.join(", ")
                    ));
                }
            }
            Some(_) => warnings.push(format!(
                "{key}: expected an inline table {{ provider = \"...\", model = \"...\" }}, \
                 ignoring this value"
            )),
        }
    }
    warnings
}

/// Probable-typo warnings for keys inside each `[[providers]]` entry — same
/// rationale as [`project_grant_warnings`]: serde's `#[serde(default)]`
/// would otherwise turn a misspelled `api_key_env = ...` into a silently
/// defaulted variable name.
fn provider_entry_warnings(root: &toml::Table) -> Vec<String> {
    let Some(toml::Value::Array(entries)) = root.get("providers") else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let toml::Value::Table(table) = entry else {
            continue;
        };
        for key in unrecognized_keys(table, PROVIDER_ENTRY_KEYS) {
            warnings.push(format!(
                "[[providers]]: entry {index} unrecognized key {key:?}, ignoring (see config.example.toml for the recognized names)"
            ));
        }
    }
    warnings
}

/// Probable-typo warnings for each `[agents.<name>]` entry: a key it does
/// not read, or an entry that is not a table.
fn agent_entry_warnings(root: &toml::Table) -> Vec<String> {
    let Some(toml::Value::Table(agents)) = root.get("agents") else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (name, entry) in agents {
        let toml::Value::Table(table) = entry else {
            warnings.push(format!(
                "[agents.{name}]: expected a table with `command`, ignoring this value"
            ));
            continue;
        };
        push_unrecognized_keys(
            &mut warnings,
            table,
            AGENT_ENTRY_KEYS,
            &format!("[agents.{name}]"),
        );
    }
    warnings
}

/// Probable-typo warnings for keys inside each `[[grants.project]]` entry.
/// A typo here is worth naming for the same reason it is in a plain
/// section: serde's `#[serde(default)]` would otherwise turn a misspelled
/// `tree = [...]` into a silently empty grant list.
fn project_grant_warnings(root: &toml::Table) -> Vec<String> {
    let Some(toml::Value::Table(grants)) = root.get("grants") else {
        return Vec::new();
    };
    let Some(toml::Value::Array(entries)) = grants.get("project") else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for entry in entries {
        let toml::Value::Table(entry) = entry else {
            continue;
        };
        push_unrecognized_keys(
            &mut warnings,
            entry,
            PROJECT_GRANT_KEYS,
            "[[grants.project]]",
        );
    }
    warnings
}

/// Probable-typo warnings for keys inside each `[grants.extension.<name>]`
/// entry.
fn extension_grant_warnings(root: &toml::Table) -> Vec<String> {
    let Some(toml::Value::Table(grants)) = root.get("grants") else {
        return Vec::new();
    };
    let Some(toml::Value::Table(entries)) = grants.get("extension") else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (name, entry) in entries {
        let toml::Value::Table(entry) = entry else {
            continue;
        };
        let section = format!("[grants.extension.{name}]");
        push_unrecognized_keys(&mut warnings, entry, EXTENSION_GRANT_KEYS, &section);
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    // Capture the field names serde's derived deserializer actually accepts.
    // This independently checks the diagnostic allowlists, including renames
    // and aliases, without adding reflection to production config loading.
    fn accepted_fields<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
        struct Fields<'a>(&'a std::cell::Cell<&'static [&'static str]>);
        impl<'de> serde::Deserializer<'de> for Fields<'_> {
            type Error = serde::de::value::Error;

            fn deserialize_any<V: serde::de::Visitor<'de>>(
                self,
                _visitor: V,
            ) -> Result<V::Value, Self::Error> {
                Err(serde::de::Error::custom("expected a derived struct"))
            }

            fn deserialize_struct<V: serde::de::Visitor<'de>>(
                self,
                _name: &'static str,
                fields: &'static [&'static str],
                _visitor: V,
            ) -> Result<V::Value, Self::Error> {
                self.0.set(fields);
                Err(serde::de::Error::custom("field capture complete"))
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string
                bytes byte_buf option unit unit_struct newtype_struct seq
                tuple tuple_struct map enum identifier ignored_any
            }
        }
        let fields = std::cell::Cell::new(&[][..]);
        let _ = T::deserialize(Fields(&fields));
        assert!(!fields.get().is_empty(), "expected struct fields");
        fields.get()
    }

    #[test]
    fn warning_allowlists_match_deserialized_fields() {
        use crate::{
            RawAgentConfig, RawConfig, RawContextConfig, RawExtensionGrant, RawGrantsConfig,
            RawModelPair, RawNamedProviderConfig, RawProjectGrant, RawSandboxConfig,
            RawTerminalConfig, RawUiConfig,
        };
        for (section, accepted) in [
            ("terminal", accepted_fields::<RawTerminalConfig>()),
            ("ui", accepted_fields::<RawUiConfig>()),
            ("grants", accepted_fields::<RawGrantsConfig>()),
            ("sandbox", accepted_fields::<RawSandboxConfig>()),
            ("context", accepted_fields::<RawContextConfig>()),
        ] {
            let warning = SECTIONS.iter().find(|entry| entry.name == section).unwrap();
            assert_same_keys(section, warning.known_keys, accepted);
        }
        for (section, warning, accepted) in [
            ("top level", TOP_LEVEL_KEYS, accepted_fields::<RawConfig>()),
            (
                "model pair",
                DEFAULT_MODEL_PAIR_KEYS,
                accepted_fields::<RawModelPair>(),
            ),
            (
                "grants.project",
                PROJECT_GRANT_KEYS,
                accepted_fields::<RawProjectGrant>(),
            ),
            (
                "grants.extension",
                EXTENSION_GRANT_KEYS,
                accepted_fields::<RawExtensionGrant>(),
            ),
            (
                "agents",
                AGENT_ENTRY_KEYS,
                accepted_fields::<RawAgentConfig>(),
            ),
            (
                "providers",
                PROVIDER_ENTRY_KEYS,
                accepted_fields::<RawNamedProviderConfig>(),
            ),
        ] {
            assert_same_keys(section, warning, accepted);
        }
    }

    fn assert_same_keys(section: &str, warning: &[&str], accepted: &[&str]) {
        use std::collections::BTreeSet;
        assert_eq!(
            warning.iter().collect::<BTreeSet<_>>(),
            accepted.iter().collect::<BTreeSet<_>>(),
            "[{section}] warnings must recognize exactly the deserialized keys",
        );
    }

    #[test]
    fn an_agent_entry_warns_of_a_key_it_does_not_read_and_of_a_value_not_a_table() {
        let warnings = collect_warnings(
            "[agents.claude]\ncommand = [\"claude-agent-acp\"]\n\
             [agents.codex]\ncomand = [\"codex-acp\"]\n",
        );
        assert_eq!(
            warnings,
            vec![
                "[agents.codex]: unrecognized key \"comand\", ignoring (see config.example.toml for the recognized names)"
                    .to_string()
            ]
        );
        let warnings = collect_warnings("[agents]\nclaude = \"claude-agent-acp\"\n");
        assert_eq!(
            warnings,
            vec![
                "[agents.claude]: expected a table with `command`, ignoring this value".to_string()
            ]
        );
    }

    #[test]
    fn provider_known_keys_warn_about_nothing() {
        let warnings = collect_warnings(
            "default_model = { provider = \"default\", model = \"m\" }\n\
             small_model = { provider = \"default\", model = \"s\" }\n\
             decision_model = { provider = \"default\", model = \"d\" }\n\
             [[providers]]\nname = \"default\"\napi_key_env = \"KEY\"\nbase_url = \"https://example.invalid\"\n\
             decision_url = \"https://example.invalid/systemone\"\n",
        );
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
    }

    #[test]
    fn removed_model_selection_keys_warn_as_probable_typos() {
        let warnings = collect_warnings(
            "default_provider = \"x\"\nauxiliary_provider = \"x\"\n\
             [[providers]]\nname = \"x\"\ndefault_model = \"m\"\n",
        );
        assert_eq!(warnings.len(), 3, "warnings = {warnings:?}");
        for key in ["default_provider", "auxiliary_provider", "default_model"] {
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("unrecognized") && w.contains(&format!("{key:?}"))),
                "{key} must warn: {warnings:?}"
            );
        }
    }

    #[test]
    fn a_model_pair_with_an_extra_key_or_a_non_table_value_warns() {
        let warnings = collect_warnings(
            "default_model = \"m\"\nsmall_model = { provider = \"p\", model = \"s\", effort = 1 }\n",
        );
        assert_eq!(warnings.len(), 2, "warnings = {warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|w| w.starts_with("default_model:") && w.contains("inline table"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.starts_with("small_model:") && w.contains("\"effort\""))
        );
    }

    #[test]
    fn providers_entry_unrecognized_key_warns_as_a_probable_typo() {
        // Same probable-typo treatment inside [[providers]] entries as
        // everywhere else: serde would silently default a misspelled key.
        let warnings = collect_warnings("[[providers]]\nname = \"x\"\napi_key = \"leak\"\n");
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("unrecognized key \"api_key\""))
        );
    }

    #[test]
    fn provider_unrecognized_key_warns_as_a_probable_typo() {
        let warnings =
            collect_warnings("[[providers]]\nname = \"default\"\napi_key_evn = \"typo\"\n");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("api_key_evn"));
        assert!(warnings[0].contains("unrecognized"));
    }

    #[test]
    fn terminal_font_size_warns_about_nothing() {
        let warnings = collect_warnings("[terminal]\nfont_size = 14.0\n");
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
    }

    #[test]
    fn ui_font_family_warns_about_nothing() {
        let warnings = collect_warnings("[ui]\nfont_family = \"monospace\"\n");
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
    }

    #[test]
    fn an_empty_file_warns_about_nothing() {
        assert!(collect_warnings("").is_empty());
    }

    #[test]
    fn a_well_formed_grants_section_warns_about_nothing() {
        let warnings = collect_warnings(
            "[[grants.project]]\nroot = \"/src/project\"\ntrees = [\"/src/cache\"]\n",
        );
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
    }

    #[test]
    fn a_grants_section_with_network_warns_about_nothing() {
        let warnings = collect_warnings(
            "[[grants.project]]\nroot = \"/src/project\"\n\
             network = [\"127.0.0.1:4226\", \"build-cache.internal\"]\n",
        );
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
    }

    #[test]
    fn an_unrecognized_key_inside_grants_warns_as_a_probable_typo() {
        let warnings = collect_warnings("[grants]\nprojects = []\n");
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("projects"));
        assert!(warnings[0].contains("unrecognized"));
    }

    #[test]
    fn an_unrecognized_key_inside_a_project_entry_warns_as_a_probable_typo() {
        let warnings = collect_warnings(
            "[[grants.project]]\nroot = \"/src/project\"\ntree = [\"/src/cache\"]\n",
        );
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("tree"));
        assert!(warnings[0].contains("unrecognized"));
    }

    #[test]
    fn theme_and_keybindings_are_not_this_modules_concern() {
        // `[theme]`/`[theme.ansi]` stay validated app-side (`theme::warnings`
        // in the shell crate); `[keybindings]` is a free-form chord map --
        // neither should ever produce a warning from this module, however
        // unusual their contents.
        let warnings = collect_warnings(
            "[theme]\nnot_a_real_role = \"#ffffff\"\n\n\
             [keybindings]\n\"ctrl+z\" = \"not-a-real-command\"\n",
        );
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
    }
}
