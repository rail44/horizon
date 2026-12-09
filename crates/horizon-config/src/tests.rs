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
            default_model = { provider = "openai", model = "gpt-test" }
            small_model = { provider = "openai", model = "small-test" }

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
        loaded.default_model,
        Some(RawModelPair {
            provider: "openai".into(),
            model: "gpt-test".into(),
            effort: None,
            context_window: None,
        })
    );
    assert_eq!(loaded.resolved_small_model().unwrap().model, "small-test");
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
    assert_eq!(loaded.default_model, None);
    assert_eq!(loaded.ui, crate::RawUiConfig::default());
    assert!(loaded.keybindings.is_empty());
    assert_eq!(loaded.theme, crate::RawThemeConfig::default());

    let _ = std::fs::remove_file(&path);
}

// --- [grants]: project-scoped tree grants -------------------------------

#[test]
fn load_from_path_parses_project_grants() {
    let path = temp_config_path("grants");
    std::fs::write(
        &path,
        r##"
            [[grants.project]]
            root = "/src/project"
            trees = ["/src/caches/one", "/src/caches/two"]

            [[grants.project]]
            root = "/src/other"
            trees = ["/src/caches/other"]
        "##,
    )
    .unwrap();

    let loaded = load_from_path(Some(&path));

    assert_eq!(loaded.grants.project.len(), 2);
    assert_eq!(loaded.grants.project[0].root, "/src/project");
    assert_eq!(
        loaded.grants.project[0].trees,
        vec!["/src/caches/one".to_string(), "/src/caches/two".to_string()]
    );
    assert_eq!(
        crate::grants::trees_for_project(
            &project_grants(&loaded),
            std::path::Path::new("/src/project")
        ),
        vec![
            PathBuf::from("/src/caches/one"),
            PathBuf::from("/src/caches/two"),
        ]
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_overbroad_tree_is_dropped_at_load_rather_than_failing_the_file() {
    let path = temp_config_path("grants-overbroad");
    std::fs::write(
        &path,
        r##"
            [[grants.project]]
            root = "/src/project"
            trees = ["/", "/usr", "/src/caches/one"]
        "##,
    )
    .unwrap();

    let loaded = load_from_path(Some(&path));

    assert_eq!(
        crate::grants::trees_for_project(
            &project_grants(&loaded),
            std::path::Path::new("/src/project")
        ),
        vec![PathBuf::from("/src/caches/one")],
        "the refused trees drop out; the file still loads"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_file_without_a_grants_section_grants_nothing() {
    let loaded = load_from_path(None);
    assert!(loaded.grants.project.is_empty());
    assert!(project_grants(&loaded).is_empty());
}

/// Drift guard for `config.example.toml` (repo root): the example file must
/// stay default-locked, so every `[grants]` line it shows has to be
/// commented out -- an active `[[grants.project]]` there would hand a real
/// grant to anyone who copied the file verbatim. Companion to
/// `src/theme/scheme.rs`'s `config_example_toml_matches_its_documented_defaults`.
#[test]
fn config_example_toml_documents_grants_without_activating_any() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("config.example.toml");
    let contents = std::fs::read_to_string(&path).expect("config.example.toml must be readable");
    assert!(
        contents.contains("[[grants.project]]"),
        "the example file must document the section"
    );

    let parsed =
        toml::from_str::<toml::Table>(&contents).expect("config.example.toml must be valid TOML");
    let grants = parsed.get("grants");
    assert!(
        grants.is_none(),
        "config.example.toml must not activate any grant, found {grants:?}"
    );
}

// --- trusted_projects: repository-trust gate resolution -----------------

#[test]
fn trusted_projects_resolves_absolute_paths() {
    let config = RawConfig {
        trusted_projects: vec!["/src/project".to_string(), "/src/other".to_string()],
        ..Default::default()
    };
    assert_eq!(
        trusted_projects(&config),
        vec![
            std::path::PathBuf::from("/src/project"),
            std::path::PathBuf::from("/src/other"),
        ]
    );
}

#[test]
fn trusted_projects_refuses_relative_entries() {
    let config = RawConfig {
        trusted_projects: vec!["relative/path".to_string()],
        ..Default::default()
    };
    assert!(trusted_projects(&config).is_empty());
}

#[test]
fn trusted_projects_deduplicates() {
    let config = RawConfig {
        trusted_projects: vec!["/src/project".to_string(), "/src/project".to_string()],
        ..Default::default()
    };
    assert_eq!(
        trusted_projects(&config),
        vec![std::path::PathBuf::from("/src/project")]
    );
}

#[test]
fn trusted_projects_is_empty_by_default() {
    assert!(trusted_projects(&RawConfig::default()).is_empty());
}

#[test]
fn trusted_projects_parses_from_a_config_file() {
    let path = temp_config_path("trusted");
    std::fs::write(
        &path,
        "trusted_projects = [\"/src/project\", \"/src/other\"]\n",
    )
    .unwrap();
    let loaded = load_from_path(Some(&path));
    assert_eq!(
        trusted_projects(&loaded),
        vec![
            std::path::PathBuf::from("/src/project"),
            std::path::PathBuf::from("/src/other"),
        ]
    );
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

// --- The model pairs ----------------------------
//
// All pure: driven through `parse` and `provider_config_warnings`, never
// through `load`/`reload` (which are test-gated to built-in defaults and
// never resolve the developer's real file).

#[test]
fn a_model_pair_names_a_provider_and_a_model() {
    let config = parse(
        "default_model = { provider = \"anthropic\", model = \"claude-opus-4-6\" }\n\
         small_model = { provider = \"helper\", model = \"small\" }\n\
         decision_model = { provider = \"decider\", model = \"clef:cloud\" }\n",
    )
    .unwrap();
    assert_eq!(
        config.resolved_default_model(),
        Ok(ResolvedModelPair {
            provider: "anthropic".into(),
            model: "claude-opus-4-6".into(),
            effort: None,
            context_window: None,
        })
    );
    let small = config.resolved_small_model().unwrap();
    assert_eq!(
        (small.provider.as_str(), small.model.as_str()),
        ("helper", "small")
    );
    let decision = config.resolved_decision_model().unwrap();
    assert_eq!(
        (decision.provider.as_str(), decision.model.as_str()),
        ("decider", "clef:cloud")
    );
    assert!(provider_config_warnings(&config).is_empty());
}

#[test]
fn a_missing_default_model_warns_naming_the_key_and_resolves_no_model() {
    let config = RawConfig::default();
    assert!(config.resolved_default_model().is_err());
    assert!(
        provider_config_warnings(&config)
            .iter()
            .any(|warning| warning.starts_with("default_model: not set"))
    );
}

#[test]
fn a_non_table_model_pair_is_dropped_without_failing_the_parse() {
    let config = parse(
        "default_model = \"m\"\n\
         small_model = { provider = \"synthetic\", model = \"s\" }\n",
    )
    .unwrap();
    assert_eq!(config.default_model, None);
    assert_eq!(config.resolved_small_model().unwrap().model, "s");
}

#[test]
fn the_retired_provider_tables_do_not_fail_the_file() {
    // They are keys the file no longer reads, warned about as any other.
    let config = parse(
        "default_model = { provider = \"x\", model = \"m\" }\n\
         [provider]\nmodel = \"old\"\n[[providers]]\nname = \"x\"\n",
    )
    .unwrap();
    assert_eq!(config.resolved_default_model().unwrap().model, "m");
}

#[test]
fn a_pair_without_a_provider_or_a_model_is_refused_naming_what_stops() {
    for (key, consequence) in [
        (DEFAULT_MODEL_KEY, "sessions start without a model"),
        (SMALL_MODEL_KEY, "titles are disabled"),
        (
            DECISION_MODEL_KEY,
            "approval judgments and turn-continuation checks are disabled: calls are put to a person",
        ),
    ] {
        let read = |text: &str| {
            let config = parse(text).unwrap();
            let pair = match key {
                DEFAULT_MODEL_KEY => config.resolved_default_model(),
                SMALL_MODEL_KEY => config.resolved_small_model(),
                _ => config.resolved_decision_model(),
            };
            (pair.unwrap_err(), provider_config_warnings(&config))
        };
        let (absent, warnings) = read("");
        assert!(absent.starts_with(&format!("{key}: not set")), "{absent}");
        assert!(absent.contains(consequence), "{absent}");
        assert!(warnings.contains(&absent));
        let (modelless, _) = read(&format!("{key} = {{ provider = \"x\" }}\n"));
        assert!(
            modelless.starts_with(&format!("{key}: has no model id")),
            "{modelless}"
        );
        let (providerless, _) = read(&format!("{key} = {{ model = \"m\" }}\n"));
        assert!(
            providerless.starts_with(&format!("{key}: names no provider")),
            "{providerless}"
        );
    }
}

#[test]
fn default_models_effort_is_read_as_written() {
    let config =
        parse("default_model = { provider = \"x\", model = \"m\", effort = \"high\" }\n").unwrap();
    assert_eq!(
        config.resolved_default_model().unwrap().effort.as_deref(),
        Some("high")
    );
}

#[test]
fn default_models_context_window_is_read_as_written() {
    let config =
        parse("default_model = { provider = \"x\", model = \"m\", context_window = 131072 }\n")
            .unwrap();
    assert_eq!(
        config.resolved_default_model().unwrap().context_window,
        Some(131_072)
    );
}

/// `[agents.<name>] command` names a program Horizon can start as an ACP
/// agent, then its arguments. The agents are Horizon's own first, then the
/// file's in its order; one with no command is left out, and one named
/// `horizon` starts Horizon's own from its command.
#[test]
fn the_agents_are_horizons_own_then_the_files_in_order() {
    let own = PathBuf::from("/opt/horizon/horizon-agent");
    let agent = |name: &str, program: &str, args: &[&str]| {
        let args = args.iter().map(|arg| arg.to_string()).collect();
        ConfiguredAgent::command(name, PathBuf::from(program), args)
    };
    let config = parse(
        "[agents.zeta]\ncommand = [\"/opt/acp/zeta\", \"--acp\", \"-v\"]\n\
         [agents.alpha]\ncommand = [\"pnpm\", \"dlx\", \"alpha@1.0.0\"]\n\
         [agents.listed]\nregistry = \"claude-acp\"\n\
         [agents.empty]\ncommand = []\n",
    )
    .unwrap();
    assert_eq!(
        config.agents.agents(own.clone()),
        vec![
            agent("horizon", "/opt/horizon/horizon-agent", &[]),
            agent("zeta", "/opt/acp/zeta", &["--acp", "-v"]),
            agent("alpha", "pnpm", &["dlx", "alpha@1.0.0"]),
            ConfiguredAgent {
                name: "listed".to_string(),
                start: AgentStart::Registry("claude-acp".to_string()),
            },
        ]
    );
    assert_eq!(
        parse("").unwrap().agents.agents(own.clone()),
        vec![agent("horizon", "/opt/horizon/horizon-agent", &[])]
    );
    assert_eq!(
        parse("[agents.horizon]\ncommand = [\"/opt/other\"]\n")
            .unwrap()
            .agents
            .agents(own),
        vec![agent("horizon", "/opt/other", &[])]
    );
}

#[test]
fn clearing_and_compaction_are_on_unless_the_file_turns_them_off() {
    assert_eq!(parse("").unwrap().context, RawContextConfig::default());
    assert!(RawContextConfig::default().clearing && RawContextConfig::default().compaction);
    let context = parse("[context]\ncompaction = false\n").unwrap().context;
    assert!(context.clearing && !context.compaction);
}
