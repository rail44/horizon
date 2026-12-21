use std::path::PathBuf;

use super::*;

/// A config file path in the temp directory that no other test's file has,
/// named for what the test is about.
fn temp_config_path(about: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "horizon-config-test-{about}-{}.toml",
        uuid::Uuid::new_v4()
    ))
}

// --- config path resolution ------------------------------------------------
//
// Tested against `resolve_config_path_from` (not `resolve_config_path`
// itself) so these never touch real process environment variables: cargo
// runs tests in parallel within one process, and mutating `std::env` from a
// test would race every other test that happens to read the same variable.

#[test]
fn horizon_config_env_wins_over_everything() {
    let path = resolve_config_path_from(
        Some("/custom/horizon.toml".to_string()),
        Some("/xdg".to_string()),
        Some("/home/user".to_string()),
    );
    assert_eq!(path, Some(PathBuf::from("/custom/horizon.toml")));
}

#[test]
fn xdg_config_home_is_used_when_horizon_config_is_unset() {
    let path = resolve_config_path_from(
        None,
        Some("/xdg".to_string()),
        Some("/home/user".to_string()),
    );
    assert_eq!(path, Some(PathBuf::from("/xdg/horizon/config.toml")));
}

#[test]
fn falls_back_to_home_dot_config_without_xdg_config_home() {
    let path = resolve_config_path_from(None, None, Some("/home/user".to_string()));
    assert_eq!(
        path,
        Some(PathBuf::from("/home/user/.config/horizon/config.toml"))
    );
}

#[test]
fn empty_env_values_are_treated_as_unset() {
    let path = resolve_config_path_from(
        Some(String::new()),
        Some(String::new()),
        Some("/home/user".to_string()),
    );
    assert_eq!(
        path,
        Some(PathBuf::from("/home/user/.config/horizon/config.toml"))
    );
}

#[test]
fn no_path_can_be_resolved_without_any_of_the_three_vars() {
    assert_eq!(resolve_config_path_from(None, None, None), None);
}

// --- file loading ------------------------------------------------------

#[test]
fn load_from_path_returns_defaults_when_file_is_missing() {
    let missing = temp_config_path("missing");
    assert_eq!(load_from_path(Some(&missing)), RawConfig::default());
}

#[test]
fn load_from_path_returns_defaults_without_a_path_at_all() {
    assert_eq!(load_from_path(None), RawConfig::default());
}

#[test]
fn load_from_path_falls_back_to_defaults_on_unparsable_toml() {
    let path = temp_config_path("invalid");
    std::fs::write(&path, "this is not [ valid toml").unwrap();

    let loaded = load_from_path(Some(&path));

    assert_eq!(
        loaded,
        RawConfig::default(),
        "an unparsable file must fall back to defaults rather than fail startup"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn load_from_path_parses_a_well_formed_file() {
    let path = temp_config_path("valid");
    std::fs::write(
        &path,
        r##"
            [terminal]
            font_size = 14.0

            [keybindings]
            "ctrl+shift+t" = "new-tab"

            [theme]
            accent = "#ff00ff"
        "##,
    )
    .unwrap();

    let loaded = load_from_path(Some(&path));

    assert_eq!(loaded.terminal.font_size, Some(14.0));
    assert_eq!(
        loaded.keybindings.get("ctrl+shift+t").map(String::as_str),
        Some("new-tab")
    );
    assert_eq!(
        loaded.theme.colors.get("accent").map(String::as_str),
        Some("#ff00ff")
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn theme_colors_accepts_arbitrary_role_keys_with_no_schema_change() {
    // `[theme].colors` is a flattened `HashMap<String, String>` (see
    // `RawThemeConfig`), so adding a new named role -- e.g. the
    // agent-pane roles `src/theme/scheme.rs` resolves (`danger`, `warning`,
    // `diff_added_text`, ...) -- never needs a loader change here; this
    // guards that assumption stays true.
    let path = temp_config_path("theme-roles");
    std::fs::write(
        &path,
        r##"
            [theme]
            accent = "#84dcc6"
            danger = "#e06c75"
            diff_added_surface = "#1e2b22"
            diff_added_text = "#98c379"
        "##,
    )
    .unwrap();

    let loaded = load_from_path(Some(&path));

    assert_eq!(
        loaded.theme.colors.get("danger").map(String::as_str),
        Some("#e06c75")
    );
    assert_eq!(
        loaded
            .theme
            .colors
            .get("diff_added_surface")
            .map(String::as_str),
        Some("#1e2b22")
    );
    assert_eq!(
        loaded
            .theme
            .colors
            .get("diff_added_text")
            .map(String::as_str),
        Some("#98c379")
    );

    let _ = std::fs::remove_file(&path);
}

// --- reload_from_path: Reload Config's fresh re-parse -------------------
//
// Unlike `load_from_path` above (folds every non-success case into
// `RawConfig::default()`), `reload_from_path` must let the caller tell a
// missing file (a legitimate "reset to defaults" reload outcome) apart from
// a read/parse error (which must leave the currently applied config
// untouched -- see the function's doc comment).

#[test]
fn reload_from_path_returns_ok_defaults_when_file_is_missing() {
    let missing = temp_config_path("reload-missing");
    assert_eq!(reload_from_path(Some(&missing)), Ok(RawConfig::default()));
}

#[test]
fn reload_from_path_returns_ok_defaults_without_a_path_at_all() {
    assert_eq!(reload_from_path(None), Ok(RawConfig::default()));
}

#[test]
fn reload_from_path_errs_on_unparsable_toml_instead_of_falling_back_to_defaults() {
    let path = temp_config_path("reload-invalid");
    std::fs::write(&path, "this is not [ valid toml").unwrap();

    let reloaded = reload_from_path(Some(&path));

    assert!(
        reloaded.is_err(),
        "a reload must not silently reset a working theme/keymap to defaults over a typo"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn reload_from_path_parses_a_well_formed_file() {
    let path = temp_config_path("reload-valid");
    std::fs::write(
        &path,
        r##"
            [theme]
            accent = "#ff00ff"

            [keybindings]
            "ctrl+shift+z" = "split-right"
        "##,
    )
    .unwrap();

    let reloaded = reload_from_path(Some(&path)).expect("well-formed file must parse");

    assert_eq!(
        reloaded.theme.colors.get("accent").map(String::as_str),
        Some("#ff00ff")
    );
    assert_eq!(
        reloaded.keybindings.get("ctrl+shift+z").map(String::as_str),
        Some("split-right")
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_file_with_only_some_knobs_set_leaves_the_rest_none() {
    let path = temp_config_path("partial");
    std::fs::write(&path, "[terminal]\nfont_size = 14.0\n").unwrap();

    let loaded = load_from_path(Some(&path));

    assert_eq!(loaded.terminal.font_size, Some(14.0));
    assert_eq!(loaded.ui, crate::RawUiConfig::default());
    assert!(loaded.keybindings.is_empty());
    assert_eq!(loaded.theme, crate::RawThemeConfig::default());

    let _ = std::fs::remove_file(&path);
}

// --- [theme] text_contrast: lenient number parsing ----------------------

#[test]
fn text_contrast_parses_an_integer_or_float_toml_literal() {
    assert_eq!(
        parse("[theme]\ntext_contrast = 15\n")
            .unwrap()
            .theme
            .text_contrast,
        Some(15.0)
    );
    assert_eq!(
        parse("[theme]\ntext_contrast = 12.5\n")
            .unwrap()
            .theme
            .text_contrast,
        Some(12.5)
    );
}

#[test]
fn text_contrast_absent_is_none_not_an_error() {
    assert_eq!(
        parse("[theme]\naccent = \"#ff00ff\"\n")
            .unwrap()
            .theme
            .text_contrast,
        None
    );
}

#[test]
fn text_contrast_wrong_type_falls_back_to_none_without_failing_the_whole_file() {
    // A quoted string (wrong TOML type for this key) must not fail the
    // entire config parse -- only this one entry drops to `None`, matching
    // `[theme]`'s existing per-key "warn and skip" policy for hex-string
    // roles rather than the whole-file failure a plain typed `Option<f64>`
    // field would produce on a type mismatch.
    let parsed = parse("[theme]\ntext_contrast = \"bogus\"\naccent = \"#ff00ff\"\n").unwrap();
    assert_eq!(parsed.theme.text_contrast, None);
    assert_eq!(
        parsed.theme.colors.get("accent").map(String::as_str),
        Some("#ff00ff")
    );
}

// --- config.example.toml: the example matches what the loader reads -----

/// Whether `contents` mentions `name` as a whole token, not inside a
/// longer identifier (a kebab-case command name or a snake_case key).
fn names(contents: &str, name: &str) -> bool {
    contents.match_indices(name).any(|(at, _)| {
        let before = contents[..at].chars().next_back();
        let after = contents[at + name.len()..].chars().next();
        let boundary = |c: Option<char>| {
            c.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        };
        boundary(before) && boundary(after)
    })
}

/// `config.example.toml` is what the diagnostics point at for the
/// recognized names: it must parse as the config, and name every section,
/// top-level key, extension grant key and core command id the code accepts.
#[test]
fn config_example_parses_and_names_every_recognized_key_and_core_command() {
    let path =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
            .join("../../config.example.toml");
    let contents = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));

    parse(&contents).expect("config.example.toml must parse as the config");
    let warnings = warnings::collect_warnings(&contents);
    assert!(
        warnings.is_empty(),
        "config.example.toml must not set an unrecognized key: {warnings:?}"
    );

    for command in horizon_workspace::commands::core_commands() {
        assert!(
            names(&contents, command.name),
            "config.example.toml does not name core command `{}`",
            command.name
        );
    }
    for key in warnings::TOP_LEVEL_KEYS {
        assert!(
            names(&contents, key),
            "config.example.toml does not name top-level key `{key}`"
        );
    }
    for section in warnings::SECTIONS {
        assert!(
            names(&contents, section.name),
            "config.example.toml does not name section `{}`",
            section.name
        );
        for key in section.known_keys {
            assert!(
                names(&contents, key),
                "config.example.toml does not name key `{key}` of section `{}`",
                section.name
            );
        }
    }
    for key in warnings::EXTENSION_GRANT_KEYS {
        assert!(
            names(&contents, key),
            "config.example.toml does not name extension grant key `{key}`"
        );
    }
}

/// `[extension.<name>]` is an extension's own settings: a table kept as
/// it is written, its keys in the file's order.
#[test]
fn an_extensions_settings_are_its_table_in_the_files_order() {
    let config = parse(
        "[extension.agent.agents.zeta]\ncommand = [\"/opt/acp/zeta\"]\n\
         [extension.agent.agents.alpha]\nregistry = \"claude-acp\"\n",
    )
    .unwrap();
    let agents = config.extension["agent"]["agents"].as_table().unwrap();
    assert_eq!(agents.keys().collect::<Vec<_>>(), ["zeta", "alpha"]);
    assert_eq!(
        agents["alpha"]["registry"].as_str(),
        Some("claude-acp"),
        "the table is kept as written"
    );
    assert!(parse("").unwrap().extension.is_empty());
}
