use std::path::PathBuf;

use super::*;

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| {
        (pairs.iter())
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_string())
    }
}

/// A file of the test's own, named for what the test is about.
fn written(about: &str, contents: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "rad-agent-config-{about}-{}.toml",
        std::process::id()
    ));
    std::fs::write(&path, contents).unwrap();
    path
}

#[test]
fn the_file_is_the_named_one_or_the_one_of_the_agents_config_directory() {
    assert_eq!(
        path(env(&[
            (PATH_VAR, "/custom/agent.toml"),
            ("HOME", "/home/a")
        ])),
        Some(PathBuf::from("/custom/agent.toml"))
    );
    assert_eq!(
        path(env(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/home/a")])),
        Some(PathBuf::from("/xdg/rad-agent/config.toml"))
    );
    assert_eq!(
        path(env(&[(PATH_VAR, ""), ("HOME", "/home/a")])),
        Some(PathBuf::from("/home/a/.config/rad-agent/config.toml"))
    );
    assert_eq!(path(env(&[])), None);
}

#[test]
fn a_file_that_is_not_there_or_does_not_parse_is_the_defaults() {
    assert_eq!(read(None), Config::default());
    assert_eq!(
        read(Some(std::path::Path::new("/nowhere/config.toml"))),
        Config::default()
    );
    let broken = written("broken", "default_model = {\n");
    assert_eq!(read(Some(&broken)), Config::default());
    std::fs::remove_file(broken).unwrap();
}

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
        Ok(&RawModelPair {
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
    assert!(pair_warnings(&config).is_empty());
}

#[test]
fn default_models_effort_and_context_window_are_read_as_written() {
    let config = parse(
        "default_model = { provider = \"x\", model = \"m\", effort = \"high\", \
         context_window = 131072 }\n",
    )
    .unwrap();
    let pair = config.resolved_default_model().unwrap();
    assert_eq!(pair.effort.as_deref(), Some("high"));
    assert_eq!(pair.context_window, Some(131072));
}

#[test]
fn a_non_table_model_pair_is_dropped_without_failing_the_parse() {
    let text = "default_model = \"m\"\nsmall_model = { provider = \"p\", model = \"s\" }\n";
    let config = parse(text).unwrap();
    assert_eq!(config.default_model, None);
    assert_eq!(config.resolved_small_model().unwrap().model, "s");
    let warnings = key_warnings(text);
    assert!(
        (warnings.iter()).any(|w| w.starts_with("default_model:") && w.contains("inline table")),
        "{warnings:?}"
    );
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
            (pair.unwrap_err(), pair_warnings(&config))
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
fn clearing_and_compaction_are_on_unless_the_file_turns_them_off() {
    assert_eq!(parse("").unwrap().context, Context::default());
    assert!(Context::default().clearing && Context::default().compaction);
    let context = parse("[context]\ncompaction = false\n").unwrap().context;
    assert!(context.clearing && !context.compaction);
}

#[test]
fn the_project_grants_of_a_file_are_those_it_writes_that_are_not_refused() {
    let path = written(
        "grants",
        "[[grants.project]]\nroot = \"/src/project\"\n\
         trees = [\"/src/caches/one\", \"/\", \"/src/caches/two\"]\n\n\
         [[grants.project]]\nroot = \"/src/other\"\ntrees = [\"/src/caches/other\"]\n",
    );
    let config = read(Some(&path));
    assert_eq!(config.grants.project.len(), 2);
    let home = std::path::Path::new("/home/a");
    assert_eq!(
        grants::trees_for_project(
            &project_grants(&config, Some(home)),
            std::path::Path::new("/src/project")
        ),
        vec![
            PathBuf::from("/src/caches/one"),
            PathBuf::from("/src/caches/two"),
        ]
    );
    assert!(project_grants(&parse("").unwrap(), Some(home)).is_empty());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_trusted_projects_are_the_absolute_paths_the_file_names_once_each() {
    let config = Config {
        trusted_projects: vec![
            "/src/project".to_string(),
            "relative/path".to_string(),
            "/src/project".to_string(),
            "~/other".to_string(),
        ],
        ..Config::default()
    };
    let home = PathBuf::from("/home/a");
    let (trusted, warnings) = resolve_trusted(&config, Some(&home));
    assert_eq!(
        trusted,
        vec![
            PathBuf::from("/src/project"),
            PathBuf::from("/home/a/other")
        ]
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("relative/path"), "{warnings:?}");
    assert!(trusted_projects(&Config::default(), Some(&home)).is_empty());
}

#[test]
fn a_key_nothing_reads_is_warned_of_where_it_is() {
    let warnings = key_warnings(
        "default_modle = { provider = \"x\", model = \"m\" }\n\
         small_model = { provider = \"x\", model = \"s\", effort = \"high\" }\n\
         [context]\ncompacting = false\n\
         [grants]\nprojects = []\n\
         [[grants.project]]\nroot = \"/src/project\"\ntree = [\"/src/cache\"]\n\
         [terminal]\nfont_size = 14.0\n",
    );
    for (place, key) in [
        ("top level", "default_modle"),
        ("top level", "terminal"),
        ("small_model", "effort"),
        ("[context]", "compacting"),
        ("[grants]", "projects"),
        ("[[grants.project]]", "tree"),
    ] {
        assert!(
            (warnings.iter()).any(|w| w.starts_with(place) && w.contains(&format!("{key:?}"))),
            "no warning of {key} at {place}: {warnings:?}"
        );
    }
    assert_eq!(warnings.len(), 6, "{warnings:?}");
}

/// The example file shows every key and sets none: a copy of it changes
/// nothing, and hands no project anything.
#[test]
fn the_example_file_sets_nothing_and_shows_every_key() {
    let contents = include_str!("../../config.example.toml");
    assert_eq!(parse(contents), Ok(Config::default()));
    assert!(key_warnings(contents).is_empty());
    let shown = |key: &str| contents.lines().any(|line| line.starts_with(key));
    for key in TOP_LEVEL_KEYS {
        assert!(
            shown(&format!("# {key}"))
                || shown(&format!("# [{key}"))
                || shown(&format!("# [[{key}")),
            "config.example.toml does not show `{key}`"
        );
    }
}

// Capture the field names serde's derived deserializer actually accepts.
// This independently checks the warning allowlists, including renames and
// aliases, without adding reflection to production config loading.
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

fn assert_same_keys(section: &str, warning: &[&str], accepted: &[&str]) {
    use std::collections::BTreeSet;
    assert_eq!(
        warning.iter().collect::<BTreeSet<_>>(),
        accepted.iter().collect::<BTreeSet<_>>(),
        "[{section}] warnings must recognize exactly the deserialized keys",
    );
}

#[test]
fn warning_allowlists_match_deserialized_fields() {
    assert_same_keys("top level", TOP_LEVEL_KEYS, accepted_fields::<Config>());
    for &(section, known) in SECTION_KEYS {
        let accepted = match section {
            "context" => accepted_fields::<Context>(),
            "sandbox" => accepted_fields::<Sandbox>(),
            "grants" => accepted_fields::<RawGrantsConfig>(),
            other => panic!("no struct to check `{other}` against"),
        };
        assert_same_keys(section, known, accepted);
    }
    assert_same_keys(
        "default_model",
        PAIR_KEYS,
        accepted_fields::<RawModelPair>(),
    );
    // The small and decision models read the pair's first two keys only.
    assert_eq!(&PAIR_KEYS[..2], &["provider", "model"][..]);
    assert_same_keys(
        "[[grants.project]]",
        PROJECT_GRANT_KEYS,
        accepted_fields::<RawProjectGrant>(),
    );
}
