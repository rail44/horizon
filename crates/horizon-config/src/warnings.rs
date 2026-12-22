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
pub(crate) struct Section {
    pub(crate) name: &'static str,
    /// Keys some section's typed `Raw*Config` still reads. Anything else in
    /// this section's table is a probable typo.
    pub(crate) known_keys: &'static [&'static str],
}

pub(crate) const SECTIONS: &[Section] = &[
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
        known_keys: &["extension"],
    },
];

/// Keys a single `[grants.extension.<name>]` entry recognizes.
pub(crate) const EXTENSION_GRANT_KEYS: &[&str] = &["fetch", "start"];

/// Every top-level key [`super::RawConfig`] reads. Anything else at the top
/// level (including a removed key such as `default_provider` or
/// `auxiliary_provider`) is a probable typo.
pub(crate) const TOP_LEVEL_KEYS: &[&str] = &[
    "terminal",
    "ui",
    "keybindings",
    "theme",
    "grants",
    "extension",
    "extensions",
    "disabled_extensions",
    "layouts",
    "startup_layout",
];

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
    warnings.extend(section_key_warnings(&root));
    warnings.extend(extension_grant_warnings(&root));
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
            RawConfig, RawExtensionGrant, RawGrantsConfig, RawTerminalConfig, RawUiConfig,
        };
        for (section, accepted) in [
            ("terminal", accepted_fields::<RawTerminalConfig>()),
            ("ui", accepted_fields::<RawUiConfig>()),
            ("grants", accepted_fields::<RawGrantsConfig>()),
        ] {
            let warning = SECTIONS.iter().find(|entry| entry.name == section).unwrap();
            assert_same_keys(section, warning.known_keys, accepted);
        }
        for (section, warning, accepted) in [
            ("top level", TOP_LEVEL_KEYS, accepted_fields::<RawConfig>()),
            (
                "grants.extension",
                EXTENSION_GRANT_KEYS,
                accepted_fields::<RawExtensionGrant>(),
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
    fn the_agents_keys_warn_as_probable_typos() {
        let warnings = collect_warnings(
            "default_model = { provider = \"x\", model = \"m\" }\n\
             trusted_projects = []\n\
             [[providers]]\nname = \"x\"\n[context]\nclearing = true\n",
        );
        assert_eq!(warnings.len(), 4, "warnings = {warnings:?}");
        for key in ["default_model", "trusted_projects", "providers", "context"] {
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("unrecognized") && w.contains(&format!("{key:?}"))),
                "{key} must warn: {warnings:?}"
            );
        }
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
    fn an_unrecognized_key_inside_grants_warns_as_a_probable_typo() {
        let warnings = collect_warnings("[grants]\nextensions = {}\n");
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("extensions"));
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
