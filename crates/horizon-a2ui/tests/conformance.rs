//! A2UI's own conformance suites and its basic catalog, as its repository
//! has them (`conformance/README.md`), run against this crate.
//!
//! What a suite asks of another protocol version, or of a part Horizon has
//! not, is left out here by name with why ([`LEFT_OUT`]); every other case
//! is run.

use horizon_a2ui::catalog::{self, Kind};
use horizon_a2ui::evaluate::{self, Scope};
use horizon_a2ui::validate::{self, Components};
use horizon_a2ui::{pattern, pointer, template};
use serde_json::{Value, json};

/// This crate's directory, as cargo says it when the test runs.
fn package() -> std::path::PathBuf {
    std::env::var("CARGO_MANIFEST_DIR")
        .expect("cargo sets CARGO_MANIFEST_DIR")
        .into()
}

/// The cases not run, each beginning of a name with why.
const LEFT_OUT: &[(&str, &str)] = &[
    // A pattern refused by its shape is for an engine with no bound of its
    // own (`src/pattern.rs`).
    (
        "test_evaluate_function_regex_v10_rejects_nested_quantifier",
        "bounded",
    ),
    (
        "test_evaluate_function_regex_v10_rejects_overlapping",
        "bounded",
    ),
    (
        "test_evaluate_function_regex_v10_rejects_adjacent",
        "bounded",
    ),
    ("test_evaluate_function_regex_v09_rejects_nested", "bounded"),
    // JavaScript's own names on an object.
    ("test_data_model_rejects_forbidden", "JavaScript"),
    // There is one catalog here, and no call names another.
    (
        "test_evaluate_function_v10_without_catalog_id",
        "one catalog",
    ),
    (
        "test_evaluate_function_v10_unknown_catalog_id",
        "one catalog",
    ),
    ("test_evaluate_function_v10_catalog_of_other", "one catalog"),
    (
        "test_evaluate_function_v10_nested_call_does_not",
        "one catalog",
    ),
    // A function or a component of the suite's own catalog.
    ("test_evaluate_function_v10_agent_only", "its own catalog"),
    ("test_custom_catalog_1_0", "its own catalog"),
    ("test_v10_topology_component_id_array", "its own catalog"),
    ("test_v10_uax31_astral_plane_identifier", "its own catalog"),
    ("test_v10_agent_only_function_in_action", "its own catalog"),
    // What a message has around its components: a tool's arguments are in
    // its place here.
    ("test_validator_1_0", "no message"),
    ("test_v10_multiple_action_envelope", "no message"),
    (
        "test_v10_validate_component_metadata",
        "no extension reads it",
    ),
    // An id is any text here: models write `save-button`.
    ("test_v10_uax31_invalid_identifier", "an id is any text"),
    // JSON nested this deep is not read at all.
    (
        "test_v10_data_model_nesting_depth_limit",
        "serde_json's limit",
    ),
    ("test_v10_nested_function_calls_past", "serde_json's limit"),
    // An input whose value is no path takes nothing: Horizon refuses it.
    (
        "test_v10_validate_at_prefixed_component",
        "Horizon's own rule",
    ),
];

fn cases(suite: &str) -> Vec<Value> {
    let path = package().join("tests/conformance").join(suite);
    let written = std::fs::read_to_string(&path).unwrap();
    let cases: Vec<Value> = serde_yaml_ng::from_str(&written).unwrap();
    (cases.into_iter())
        .filter(|case| {
            let name = case["name"].as_str().unwrap();
            !LEFT_OUT
                .iter()
                .any(|(left_out, _)| name.starts_with(left_out))
        })
        .collect()
}

/// Runs each case of `suite` for the action `action` through `run`, which
/// says what is wrong; every one that is wrong is told at once.
fn each(suite: &str, action: &str, run: impl Fn(&Value) -> Result<(), String>) {
    let cases = cases(suite);
    let mut wrong = Vec::new();
    let mut ran = 0;
    for case in cases.iter().filter(|case| case["action"] == action) {
        ran += 1;
        if let Err(why) = run(case) {
            wrong.push(format!("{}: {why}", case["name"].as_str().unwrap()));
        }
    }
    assert!(ran > 0, "{suite} has no case of {action}");
    assert!(
        wrong.is_empty(),
        "{} of {ran}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Whether two values are the same, `1` and `1.0` being so.
fn same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Number(one), Value::Number(other)) => one.as_f64() == other.as_f64(),
        (Value::Array(one), Value::Array(other)) => {
            one.len() == other.len() && one.iter().zip(other).all(|(one, other)| same(one, other))
        }
        (Value::Object(one), Value::Object(other)) => {
            one.len() == other.len()
                && (one.iter())
                    .all(|(key, one)| other.get(key).is_some_and(|other| same(one, other)))
        }
        (one, other) => one == other,
    }
}

fn expected(want: &Value, got: Result<Value, String>) -> Result<(), String> {
    match got {
        Ok(got) if same(&got, want) => Ok(()),
        got => Err(format!("wanted {want}, got {got:?}")),
    }
}

/// An error the case wants, by what its message is to hold.
fn refused(want: &Value, got: Result<Value, String>) -> Result<(), String> {
    let message = want["message"]
        .as_str()
        .or(want.as_str())
        .unwrap_or_default();
    match got {
        Err(got) if got.contains(message) => Ok(()),
        got => Err(format!("wanted an error of {want}, got {got:?}")),
    }
}

/// A part of a template in the suite's own form.
fn as_parsed(part: &Value) -> Value {
    if let Some(path) = part.get("@path") {
        return json!({ "path": path });
    }
    let Some(call) = part.get("@call") else {
        return part.clone();
    };
    let args = part["args"].as_object().unwrap();
    let args: serde_json::Map<String, Value> = args
        .iter()
        .map(|(name, value)| (name.clone(), as_parsed(value)))
        .collect();
    json!({ "call": call, "args": args, "returnType": "any" })
}

#[test]
fn templates_are_parsed() {
    each("expressions.yaml", "parse_expression_template", |case| {
        let got = template::parsed(case["input"].as_str().unwrap());
        if let Some(want) = case.get("expect_error") {
            return refused(want, got.map(Value::from));
        }
        // (Literals side by side are one, and nothing is said of null.)
        let mut parts: Vec<Value> = Vec::new();
        for part in got? {
            match (parts.last_mut(), as_parsed(&part)) {
                (_, Value::Null) => {}
                (Some(Value::String(last)), Value::String(next)) => last.push_str(&next),
                (_, part) => parts.push(part),
            }
        }
        expected(&case["expect"], Ok(Value::from(parts)))
    });
}

#[test]
fn functions_come_to_what_they_are_to() {
    each("functions.yaml", "evaluate_function", |case| {
        let data = case.get("dataModel").cloned().unwrap_or(json!({}));
        // (An earlier version writes a binding as `path`.)
        let args = case["args"].to_string().replace("\"path\":", "\"@path\":");
        let args: Value = serde_json::from_str(&args).unwrap();
        let call = json!({ "@call": case["function"], "args": args });
        let scope = Scope::root(&data);
        let got = match case["function"] == "openUrl" {
            true => evaluate::url_opened(&call, &scope).map(|_| Value::Null),
            false => scope.value(&call),
        };
        if let Some(want) = case.get("expectError") {
            return refused(want, got);
        }
        // What a check finds is compared by whether it holds: an earlier
        // version has that alone.
        let want = &case["expect"];
        match (want.get("valid"), got) {
            (Some(valid), Ok(got)) => expected(valid, Ok(got["valid"].clone())),
            (None, Ok(got)) if want.is_boolean() && got.is_object() => {
                expected(want, Ok(got["valid"].clone()))
            }
            (_, got) => expected(want, got),
        }
    });
}

#[test]
fn paths_are_resolved_where_they_are_written() {
    each("data_context.yaml", "resolve_path", |case| {
        let args = &case["args"];
        let scope = args
            .get("contextPath")
            .and_then(Value::as_str)
            .unwrap_or("/");
        let got = pointer::resolved(args["path"].as_str().unwrap(), scope);
        expected(&case["expect"], Ok(Value::from(got)))
    });
}

#[test]
fn data_is_read_and_written_by_its_paths() {
    each("data_model.yaml", "data_model", |case| {
        // (Who is told of a change is the signals' to say, and a value
        // changed after it was given is no other's in Rust.)
        let mut data = case.get("initial").cloned().unwrap_or(json!({}));
        for step in case["steps"].as_array().unwrap() {
            let path = pointer::normalized(step["path"].as_str().unwrap_or("/"));
            match step["op"].as_str().unwrap() {
                "get" => {
                    let got = pointer::get(&data, &path).filter(|got| !got.is_null());
                    if step.get("expect_absent").is_some() {
                        if let Some(got) = got {
                            return Err(format!("wanted nothing at {path}, got {got}"));
                        }
                    } else if let Some(kind) = step.get("expect_type") {
                        let is_list = got.is_some_and(Value::is_array);
                        if is_list != (kind == "list") {
                            return Err(format!("wanted a {kind} at {path}, got {got:?}"));
                        }
                    } else {
                        let got = got.cloned().unwrap_or_default();
                        expected(&step["expect"], Ok(got))?;
                    }
                }
                "set" => {
                    let set = pointer::set(&mut data, &path, step["value"].clone());
                    match step.get("expect_error") {
                        Some(want) => refused(want, set.map(|()| Value::Null))?,
                        None => set?,
                    }
                }
                "delete" => pointer::remove(&mut data, &path),
                "dispose" => return Ok(()),
                "mutate_input" => {}
                other => return Err(format!("what is `{other}`?")),
            }
        }
        Ok(())
    });
}

/// The surfaces of a case, by its messages: each one's components and its
/// data. The first error ends it.
#[derive(Default)]
struct Surfaces(std::collections::BTreeMap<String, (Components, Value)>);

impl Surfaces {
    fn take(&mut self, message: &Value) -> Result<(), String> {
        let told = |refusals: Vec<validate::Refusal>| validate::told(&refusals);
        if let Some(create) = message.get("createSurface") {
            let id = create["surfaceId"].as_str().ok_or("surfaceId is text")?;
            let data = create.get("dataModel").cloned().unwrap_or(json!({}));
            let components = match create.get("components").and_then(Value::as_array) {
                Some(written) => validate::merged(&Components::new(), written).map_err(told)?,
                None => Components::new(),
            };
            self.0.insert(id.to_string(), (components, data));
        } else if let Some(update) = message.get("updateComponents") {
            let id = update["surfaceId"].as_str().unwrap();
            let surface = self.0.get_mut(id).ok_or("no such surface")?;
            let written = update["components"].as_array().unwrap();
            surface.0 = validate::merged(&surface.0, written).map_err(told)?;
        } else if let Some(update) = message.get("updateDataModel") {
            let id = update["surfaceId"].as_str().unwrap();
            let surface = self.0.get_mut(id).ok_or("no such surface")?;
            let path = update.get("path").and_then(Value::as_str).unwrap_or("/");
            if !pointer::is_written_well(path) {
                return Err("Invalid path syntax".to_string());
            }
            let path = pointer::normalized(path);
            match &update["value"] {
                Value::Null => pointer::remove(&mut surface.1, &path),
                value => pointer::set(&mut surface.1, &path, value.clone())?,
            }
        }
        Ok(())
    }

    fn meet(&self, want: &Value) -> Result<(), String> {
        let none = serde_json::Map::new();
        for (id, want) in want["surfaces"].as_object().unwrap_or(&none) {
            let (components, data) = self.0.get(id).ok_or("no such surface")?;
            if let Some(want) = want.get("dataModel") {
                expected(want, Ok(data.clone()))?;
            }
            for (id, want) in want["components"].as_object().unwrap_or(&none) {
                if let Some(text) = want.get("text") {
                    expected(text, Ok(Value::from(text_of(components, data, id))))?;
                }
            }
            for (id, want) in want["isValid"].as_object().unwrap_or(&none) {
                let failed = Scope::root(data).failed_checks(&components[id]);
                let valid = !failed.iter().any(|failed| failed.blocks);
                expected(want, Ok(Value::from(valid)))?;
            }
            for (id, want) in want["validationErrors"].as_object().unwrap_or(&none) {
                let failed = Scope::root(data).failed_checks(&components[id]);
                let got: Vec<String> = (failed.into_iter())
                    .filter(|failed| failed.blocks)
                    .map(|failed| failed.message)
                    .collect();
                expected(want, Ok(Value::from(got)))?;
            }
        }
        Ok(())
    }
}

/// The text of the component `id`; of its item `n` of the one list there
/// is, for `<id>_<n>`.
fn text_of(components: &Components, data: &Value, id: &str) -> String {
    if let Some(component) = components.get(id) {
        return Scope::root(data).text(&component["text"]);
    }
    let (id, index) = id.rsplit_once('_').unwrap();
    let list = (components.values())
        .find_map(|component| component["children"]["path"].as_str())
        .unwrap();
    let scope = Scope {
        data,
        path: &format!("{list}/{index}"),
        index: index.parse().ok(),
    };
    scope.text(&components[id]["text"])
}

/// Runs a case of messages in steps, each of which may want an error.
fn messages(case: &Value) -> Result<(), String> {
    let mut surfaces = Surfaces::default();
    for step in case["steps"].as_array().unwrap() {
        let sent = (step.get("payload").or(step.get("messages"))).and_then(Value::as_array);
        let took = sent
            .into_iter()
            .flatten()
            .try_for_each(|message| surfaces.take(message));
        match step.get("expectError") {
            // (What the message says is this crate's own to say.)
            Some(_) => {
                return match took {
                    Err(_) => Ok(()),
                    Ok(()) => Err("wanted an error".to_string()),
                };
            }
            None => took?,
        }
        if let Some(want) = step.get("expect") {
            surfaces.meet(want)?;
        }
    }
    match case.get("expect") {
        Some(want) => surfaces.meet(want),
        None => Ok(()),
    }
}

#[test]
fn surfaces_come_to_what_their_messages_say() {
    for suite in [
        "functions.yaml",
        "data_deletion.yaml",
        "data_model_pointers.yaml",
        "index_function.yaml",
        "validation_result.yaml",
    ] {
        each(suite, "validate", messages);
    }
}

#[test]
fn what_is_wrong_with_components_is_refused() {
    each("validator_v1_0.yaml", "validate", messages);
}

/// The basic catalog here is upstream's: its components with their
/// properties and those needed, and its functions with their arguments.
#[test]
fn the_basic_catalog_is_upstreams() {
    let path = package().join("tests/conformance/catalog.json");
    let upstream: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let merged = |definition: &Value| {
        let mut properties = serde_json::Map::new();
        let mut needed = Vec::new();
        let all = definition["allOf"].as_array().cloned().unwrap_or_default();
        for part in std::iter::once(definition).chain(&all) {
            properties.extend(part["properties"].as_object().cloned().unwrap_or_default());
            needed.extend(part["required"].as_array().cloned().unwrap_or_default());
        }
        properties.remove("component");
        needed.retain(|name| name != "component");
        (properties, needed)
    };
    let mut names: Vec<&str> = upstream["components"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut ours: Vec<&str> = catalog::BASICS
        .iter()
        .map(|component| component.name)
        .collect();
    names.sort_unstable();
    ours.sort_unstable();
    assert_eq!(ours, names);
    for component in catalog::BASICS {
        let (properties, needed) = merged(&upstream["components"][component.name]);
        let mut theirs: Vec<&str> = properties.keys().map(String::as_str).collect();
        let mut ours: Vec<&str> = component
            .properties
            .iter()
            .map(|property| property.name)
            .collect();
        theirs.sort_unstable();
        ours.sort_unstable();
        assert_eq!(ours, theirs, "{}", component.name);
        for property in component.properties {
            let is_needed = needed.iter().any(|name| name == property.name);
            assert_eq!(
                property.required, is_needed,
                "{}.{}",
                component.name, property.name
            );
            if let Kind::OneOf(all) = property.kind {
                let mut theirs: Vec<&str> =
                    (properties[property.name]["enum"].as_array().unwrap().iter())
                        .map(|value| value.as_str().unwrap())
                        .collect();
                let mut ours = all.to_vec();
                theirs.sort_unstable();
                ours.sort_unstable();
                assert_eq!(ours, theirs, "{}.{}", component.name, property.name);
            }
        }
    }
    for (name, definition) in upstream["functions"].as_object().unwrap() {
        let ours = catalog::function(name).unwrap_or_else(|| panic!("no function {name}"));
        let args = &definition["properties"]["args"];
        for argument in args["properties"].as_object().unwrap().keys() {
            let has = ours
                .arguments
                .iter()
                .any(|property| property.name == argument);
            assert!(has, "{name} has no {argument}");
        }
    }
}

/// Upstream's examples of its basic catalog are taken, but for those with
/// what Horizon refuses.
#[test]
fn the_catalogs_examples_are_taken() {
    let directory = package().join("tests/conformance/examples");
    let mut refused = Vec::new();
    for file in std::fs::read_dir(directory).unwrap() {
        let path = file.unwrap().path();
        let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let sent = written
            .as_array()
            .or(written["messages"].as_array())
            .unwrap();
        let mut surfaces = Surfaces::default();
        if let Err(why) = sent.iter().try_for_each(|message| surfaces.take(message)) {
            refused.push(format!("{}: {why}", path.file_name().unwrap().display()));
        }
    }
    refused.sort();
    // (Two have a password field, and one a template that comes later.)
    let wants = [
        ("login-form.json", "password"),
        ("scaffold-incremental.json", "restaurant_card"),
        ("scaffold-simple-login-form.json", "password"),
    ];
    let as_wanted = refused.len() == wants.len()
        && (refused.iter().zip(wants))
            .all(|(refused, (file, why))| refused.starts_with(file) && refused.contains(why));
    assert!(as_wanted, "{}", refused.join("\n"));
}

/// A pattern that would backtrack without end gives up.
#[test]
fn a_pattern_that_does_not_end_matches_nothing() {
    let value = format!("{}b", "a".repeat(4000));
    assert_eq!(pattern::matches("^(a|aa)+(?=c)$", &value), Ok(false));
}
