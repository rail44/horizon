//! What is refused of the components an agent wrote, said so that it can
//! put them right: where, what is wrong, and what is meant instead.
//!
//! Beyond A2UI's own rules, Horizon refuses what would be drawn and do
//! nothing (an input whose value is no path, a function only an agent
//! could carry out) and a password field: what a person puts in a surface
//! goes to the model and into the session's record.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde_json::{Map, Value};

use crate::catalog::{self, Component, ICONS, Kind, Property};
use crate::{evaluate, pattern, pointer, template};

/// How deep a component may be in others.
const DEPTH: usize = 50;
/// How many refusals are told at once.
const TOLD: usize = 12;

/// A surface's components by their ids.
pub type Components = BTreeMap<String, Value>;

/// One thing wrong with what was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// Where, as a JSON Pointer into the call's arguments.
    pub path: String,
    pub message: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// `refusals` as an agent is told them.
pub fn told(refusals: &[Refusal]) -> String {
    let mut said: Vec<String> = (refusals.iter().take(TOLD))
        .map(|refusal| format!("- {refusal}"))
        .collect();
    if refusals.len() > TOLD {
        said.push(format!("- and {} more", refusals.len() - TOLD));
    }
    said.join("\n")
}

/// The components a surface has once `written` are put over `before`, those
/// it had, or everything wrong with them.
pub fn merged(before: &Components, written: &[Value]) -> Result<Components, Vec<Refusal>> {
    let mut check = Check::default();
    let mut merged = before.clone();
    let mut places = BTreeMap::new();
    for (index, component) in written.iter().enumerate() {
        let path = format!("/components/{index}");
        let Some(id) = check.component(component, &path) else {
            continue;
        };
        if places.insert(id.clone(), index).is_some() {
            check.refuse(&path, format!("Duplicate component ID `{id}`"));
        }
        merged.insert(id, component.clone());
    }
    // (What holds what is said of components that are each well written.)
    if check.refusals.is_empty() {
        check.tree(&merged, &places);
    }
    match check.refusals.is_empty() {
        true => Ok(merged),
        false => Err(check.refusals),
    }
}

/// The components `component` holds, each with where it is named and
/// whether it is made once for each item of a list.
pub fn held(component: &Value) -> Vec<(String, String, bool)> {
    let kind = component.get("component").and_then(Value::as_str);
    let Some(known) = kind.and_then(catalog::component) else {
        return Vec::new();
    };
    let mut held = Vec::new();
    for property in known.properties {
        let Some(value) = component.get(property.name) else {
            continue;
        };
        let name = property.name;
        let id = |value: &Value| value.as_str().map(str::to_string);
        match (property.kind, value) {
            (Kind::Child, value) => {
                held.extend(id(value).map(|id| (id, name.to_string(), false)));
            }
            (Kind::Children, Value::Array(ids)) => {
                held.extend(ids.iter().enumerate().filter_map(|(index, value)| {
                    Some((id(value)?, format!("{name}[{index}]"), false))
                }));
            }
            (Kind::Children, template) => {
                let named = template.get("componentId").and_then(id);
                held.extend(named.map(|id| (id, format!("{name}.componentId"), true)));
            }
            (Kind::Tabs, Value::Array(tabs)) => {
                held.extend(tabs.iter().enumerate().filter_map(|(index, tab)| {
                    let named = tab.get("child").and_then(id)?;
                    Some((named, format!("{name}[{index}].child"), false))
                }));
            }
            _ => {}
        }
    }
    held
}

#[derive(Default)]
struct Check {
    refusals: Vec<Refusal>,
}

impl Check {
    fn refuse(&mut self, path: &str, message: impl Into<String>) {
        self.refusals.push(Refusal {
            path: path.to_string(),
            message: message.into(),
        });
    }

    /// Reads one component by itself, and says its id.
    fn component(&mut self, component: &Value, path: &str) -> Option<String> {
        let Value::Object(map) = component else {
            self.refuse(path, "A component is an object with `id` and `component`");
            return None;
        };
        let id = (map.get("id").and_then(Value::as_str)).filter(|id| !id.is_empty());
        let Some(id) = id else {
            self.refuse(&format!("{path}/id"), "A component needs an `id`, text");
            return None;
        };
        let name = map.get("component").and_then(Value::as_str);
        let Some(known) = name.and_then(catalog::component) else {
            let there: Vec<&str> = (catalog::BASICS.iter().chain(catalog::OWN))
                .map(|component| component.name)
                .collect();
            let message = match name {
                Some(name) => format!(
                    "There is no component `{name}`; there are {}",
                    there.join(", ")
                ),
                None => format!(
                    "`component` is to name one of {}, its properties beside it",
                    there.join(", ")
                ),
            };
            self.refuse(&format!("{path}/component"), message);
            return Some(id.to_string());
        };
        self.properties(map, known, path);
        Some(id.to_string())
    }

    fn properties(&mut self, map: &Map<String, Value>, known: &Component, path: &str) {
        for property in known.properties.iter().filter(|property| property.required) {
            if !map.contains_key(property.name) {
                self.refuse(path, format!("A {} needs `{}`", known.name, property.name));
            }
        }
        for (name, value) in map {
            let at = format!("{path}/{}", name.replace('~', "~0").replace('/', "~1"));
            match name.as_str() {
                "id" | "component" | "@accessibility" | "@metadata" => {}
                "@catalogId" => {
                    let is_known = [catalog::BASIC, catalog::HORIZON].map(Value::from);
                    if !is_known.contains(value) {
                        self.refuse(&at, "Leave `@catalogId` out: every component here is known");
                    }
                }
                "@checks" if known.checked => self.checks(value, &at),
                "@checks" => self.refuse(
                    &at,
                    format!("A {} takes no `@checks`: buttons and inputs do", known.name),
                ),
                name => match known.property(name) {
                    Some(property) => self.kind(property.kind, value, &at),
                    None => {
                        let there: Vec<&str> = (known.properties.iter())
                            .map(|property| property.name)
                            .chain(known.checked.then_some("@checks"))
                            .collect();
                        self.refuse(
                            &at,
                            format!(
                                "A {} has no `{name}`; it has {}",
                                known.name,
                                there.join(", ")
                            ),
                        );
                    }
                },
            }
        }
        if known.is_input()
            && let Some(value) = map.get("value")
            && value.get("@path").is_none()
        {
            self.refuse(
                &format!("{path}/value"),
                "An input's `value` is to be {\"@path\": \"/...\"}, where what the person puts in \
                 is kept: give what it starts with in `data`, and send it in a button's `context`",
            );
        }
        if map.get("variant").and_then(Value::as_str) == Some("obscured") {
            self.refuse(
                &format!("{path}/variant"),
                "Horizon has no password field: what is typed here goes to you and into the \
                 session's record. Ask for a secret to be put where the program that needs it \
                 reads it",
            );
        }
    }

    fn checks(&mut self, checks: &Value, path: &str) {
        let Value::Array(checks) = checks else {
            return self.refuse(path, "`@checks` is a list of {condition, message}");
        };
        for (index, check) in checks.iter().enumerate() {
            let at = format!("{path}/{index}");
            let condition = check.get("condition");
            match condition.filter(|condition| is_bound(condition)) {
                Some(condition) => self.kind(Kind::Bool, condition, &format!("{at}/condition")),
                None => self.refuse(
                    &at,
                    "A check needs a `condition`: {\"@call\": ...} or {\"@path\": ...}",
                ),
            }
            if check
                .get("message")
                .is_some_and(|message| !message.is_string())
            {
                self.refuse(&format!("{at}/message"), "`message` is text");
            }
        }
    }

    /// Checks that `value` is of `kind`, or comes to it.
    fn kind(&mut self, kind: Kind, value: &Value, path: &str) {
        let takes_bound = matches!(
            kind,
            Kind::Text | Kind::Number | Kind::Bool | Kind::Strings | Kind::Any | Kind::Icon
        );
        if takes_bound && is_bound(value) {
            return self.bound(value, path);
        }
        let expected = match kind {
            Kind::Text if value.is_string() => return,
            Kind::Text => "text, {\"@path\": ...} or {\"@call\": ...}",
            Kind::Number if value.is_number() => return,
            Kind::Number => "a number, {\"@path\": ...} or {\"@call\": ...}",
            Kind::Bool if value.is_boolean() => return,
            Kind::Bool => "true, false, {\"@path\": ...} or {\"@call\": ...}",
            Kind::Strings if is_list(value, Value::is_string) => return,
            Kind::Strings => "a list of strings, or {\"@path\": ...} to one",
            Kind::Any => return self.within(value, path),
            Kind::Bools => match value {
                Value::Array(values) if values.len() >= 2 => {
                    for (index, value) in values.iter().enumerate() {
                        self.kind(Kind::Bool, value, &format!("{path}/{index}"));
                    }
                    return;
                }
                _ => "a list of at least two true or false values",
            },
            Kind::Literal if value.is_string() => return,
            Kind::Literal => "text as it is, no binding",
            Kind::LiteralNumber if value.is_number() => return,
            Kind::LiteralNumber => "a number as it is, no binding",
            Kind::Flag if value.is_boolean() => return,
            Kind::Flag => "true or false as it is, no binding",
            Kind::OneOf(all) => {
                if value.as_str().is_some_and(|value| all.contains(&value)) {
                    return;
                }
                return self.refuse(path, format!("This is one of {}", all.join(", ")));
            }
            Kind::Icon => {
                if value.as_str().is_some_and(|value| ICONS.contains(&value)) {
                    return;
                }
                return self.refuse(path, format!("An icon is one of {}", ICONS.join(", ")));
            }
            Kind::Rows if value.get("@path").is_some() => return self.bound(value, path),
            Kind::Rows => "{\"@path\": ...} to a list in `data`",
            Kind::Child if value.is_string() => return,
            Kind::Child => "the `id` of one other component, written beside this one",
            Kind::Children => return self.children(value, path),
            Kind::Action => return self.action(value, path),
            Kind::Tabs => {
                const TAB: &[Property] = &[
                    property("title", Kind::Text, true),
                    property("child", Kind::Child, true),
                ];
                return self.items(value, TAB, path);
            }
            Kind::Options => {
                const OPTION: &[Property] = &[
                    property("label", Kind::Text, true),
                    property("value", Kind::Literal, true),
                ];
                return self.items(value, OPTION, path);
            }
            Kind::Columns => {
                const COLUMN: &[Property] = &[
                    property("label", Kind::Text, true),
                    property("value", Kind::Any, true),
                    property("align", Kind::OneOf(&["start", "end"]), false),
                ];
                self.items(value, COLUMN, path);
                // (Text here would be the same in every row: a model that
                // writes it means the name of what each row has.)
                for (index, column) in value.as_array().into_iter().flatten().enumerate() {
                    if let Value::String(written) = &column["value"] {
                        let at = format!("{path}/{index}/value");
                        self.refuse(
                            &at,
                            format!(
                                "This is read in each row: {{\"@path\": \"{written}\"}}, not text"
                            ),
                        );
                    }
                }
                return;
            }
        };
        // (What earlier drafts of A2UI wrote, which models still do.)
        let meant = match value {
            Value::Object(map) if map.contains_key("path") => "; write `@path`, not `path`",
            Value::Object(map) if map.contains_key("call") => "; write `@call`, not `call`",
            _ => "",
        };
        self.refuse(path, format!("This is to be {expected}{meant}"));
    }

    /// Checks each of a list of objects with `properties`.
    fn items(&mut self, value: &Value, properties: &[Property], path: &str) {
        let names: Vec<&str> = properties.iter().map(|property| property.name).collect();
        let names = names.join(", ");
        let Value::Array(items) = value else {
            return self.refuse(path, format!("This is to be a list of {{{names}}}"));
        };
        for (index, item) in items.iter().enumerate() {
            let at = format!("{path}/{index}");
            let Value::Object(map) = item else {
                self.refuse(&at, format!("This is to be {{{names}}}"));
                continue;
            };
            self.named(map, properties, &at, &names);
        }
    }

    /// Checks `map` against the names and kinds of `properties`.
    fn named(
        &mut self,
        map: &Map<String, Value>,
        properties: &[Property],
        path: &str,
        names: &str,
    ) {
        for property in properties {
            match map.get(property.name) {
                Some(value) => {
                    self.kind(property.kind, value, &format!("{path}/{}", property.name));
                }
                None if property.required => {
                    self.refuse(path, format!("`{}` is missing", property.name));
                }
                None => {}
            }
        }
        for name in map.keys() {
            if !properties.iter().any(|property| property.name == name) {
                self.refuse(path, format!("There is no `{name}` here; there is {names}"));
            }
        }
    }

    fn children(&mut self, value: &Value, path: &str) {
        match value {
            value if is_list(value, Value::is_string) => {}
            Value::Object(map)
                if map.len() == 2
                    && map.get("componentId").is_some_and(Value::is_string)
                    && map.get("path").is_some_and(Value::is_string) =>
            {
                self.path(&map["path"], &format!("{path}/path"));
            }
            _ => self.refuse(
                path,
                "This is to be a list of the ids of other components, or {\"componentId\": \
                 \"...\", \"path\": \"/...\"} for one of a component for each item of a list in \
                 `data`",
            ),
        }
    }

    fn action(&mut self, value: &Value, path: &str) {
        let known = (value.as_object()).filter(|map| map.len() == 1);
        let action = known.and_then(|map| map.iter().next());
        match action.map(|(kind, action)| (kind.as_str(), action)) {
            Some(("event", Value::Object(event))) => {
                const EVENT: &[Property] = &[
                    property("name", Kind::Literal, true),
                    property("userMessage", Kind::Text, false),
                    property("context", Kind::Any, false),
                ];
                let at = format!("{path}/event");
                self.named(event, EVENT, &at, "name, userMessage, context");
                if event
                    .get("context")
                    .is_some_and(|context| !context.is_object())
                {
                    self.refuse(&format!("{at}/context"), "`context` is an object");
                }
            }
            Some(("functionCall", call)) => {
                let at = format!("{path}/functionCall");
                match call.get("@call").and_then(Value::as_str) {
                    Some("openUrl") => self.call(call, &at),
                    _ => self.refuse(
                        &at,
                        "The only function a press can run is openUrl; to have you do something, \
                         use {\"event\": {\"name\": ..., \"context\": {...}}}",
                    ),
                }
            }
            _ => self.refuse(
                path,
                "An action is {\"event\": {\"name\": ..., \"context\": {...}}} or \
                 {\"functionCall\": {\"@call\": \"openUrl\", \"args\": {\"url\": ...}}}",
            ),
        }
    }

    /// Checks a binding or a call.
    fn bound(&mut self, value: &Value, path: &str) {
        if let Some(bound) = value.get("@path") {
            self.path(bound, &format!("{path}/@path"));
            if value.as_object().is_some_and(|map| map.len() > 1) {
                self.refuse(path, "A binding has `@path` and nothing else");
            }
            return;
        }
        if value.get("@call").and_then(Value::as_str) == Some("openUrl") {
            return self.refuse(path, "openUrl runs only as a button's `functionCall`");
        }
        self.call(value, path);
    }

    fn call(&mut self, call: &Value, path: &str) {
        let name = call
            .get("@call")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(function) = catalog::function(name) else {
            let there: Vec<&str> = (catalog::FUNCTIONS.iter())
                .map(|function| function.name)
                .collect();
            return self.refuse(
                &format!("{path}/@call"),
                format!(
                    "There is no function `{name}`, and none is carried out by the agent; there \
                     are {}",
                    there.join(", ")
                ),
            );
        };
        let at = format!("{path}/args");
        let none = Map::new();
        let args = match call.get("args") {
            Some(Value::Object(args)) => args,
            None => &none,
            Some(_) => return self.refuse(&at, "`args` is an object of named arguments"),
        };
        let names: Vec<&str> = (function.arguments.iter())
            .map(|property| property.name)
            .collect();
        self.named(args, function.arguments, &at, &names.join(", "));
        match (name, args.get("value"), args.get("pattern")) {
            ("regex", _, Some(Value::String(written))) => {
                if let Err(error) = pattern::read(written) {
                    self.refuse(&format!("{at}/pattern"), error);
                }
            }
            ("formatString", Some(Value::String(written)), _) => match template::parsed(written) {
                Ok(parts) => {
                    for part in parts.iter().filter(|part| is_bound(part)) {
                        self.bound(part, &format!("{at}/value"));
                    }
                }
                Err(error) => self.refuse(&format!("{at}/value"), error),
            },
            ("openUrl", _, _) => {
                let url = args.get("url").and_then(Value::as_str);
                if url.is_some_and(|url| !evaluate::can_be_opened(url)) {
                    self.refuse(
                        &format!("{at}/url"),
                        "Only http, https and mailto URLs are opened",
                    );
                }
            }
            _ => {}
        }
    }

    /// Checks the bindings and the calls anywhere in `value`.
    fn within(&mut self, value: &Value, path: &str) {
        match value {
            value if is_bound(value) => self.bound(value, path),
            Value::Object(map) => {
                for (name, value) in map {
                    self.within(value, &format!("{path}/{name}"));
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    self.within(value, &format!("{path}/{index}"));
                }
            }
            _ => {}
        }
    }

    fn path(&mut self, written: &Value, path: &str) {
        match written.as_str() {
            Some(written) if pointer::is_written_well(written) => {}
            _ => self.refuse(
                path,
                "Invalid path syntax: a path is a JSON Pointer such as `/form/name`",
            ),
        }
    }

    /// Checks how `components` hold one another, saying of those written
    /// now where they are by `places`.
    fn tree(&mut self, components: &Components, places: &BTreeMap<String, usize>) {
        if !components.contains_key("root") {
            return self.refuse(
                "/components",
                "Missing root component: one component is to have the id `root`, and hold the \
                 others by their ids",
            );
        }
        let mut walk = Walk {
            check: self,
            components,
            places,
            over: Vec::new(),
            reached: HashSet::new(),
        };
        walk.enter("root", false);
        let reached = walk.reached;
        for (id, index) in places {
            if !reached.contains(&(id.clone(), false)) && !reached.contains(&(id.clone(), true)) {
                self.refuse(
                    &format!("/components/{index}"),
                    format!("`{id}` is not reachable from `root`: no component there holds it"),
                );
            }
        }
    }
}

/// A walk from a surface's root through what each component holds.
struct Walk<'a> {
    check: &'a mut Check,
    components: &'a Components,
    places: &'a BTreeMap<String, usize>,
    /// The components it is in now.
    over: Vec<String>,
    /// Those it has been in, and whether under a list's template.
    reached: HashSet<(String, bool)>,
}

impl Walk<'_> {
    /// Where `id` is written, for what is wrong with it.
    fn place(&self, id: &str) -> String {
        match self.places.get(id) {
            Some(index) => format!("/components/{index}"),
            None => "/components".to_string(),
        }
    }

    fn enter(&mut self, id: &str, in_list: bool) {
        if !self.reached.insert((id.to_string(), in_list)) {
            return;
        }
        let Some(component) = self.components.get(id) else {
            return;
        };
        let place = self.place(id);
        if self.over.len() > DEPTH {
            let message = format!(
                "Global recursion limit exceeded: components are nested more than {DEPTH} deep"
            );
            return self.check.refuse(&place, message);
        }
        // (A table's columns are read in the items of its rows.)
        let calls_index = component.as_object().is_some_and(|properties| {
            (properties.iter()).any(|(name, value)| name != "columns" && calls_index(value))
        });
        if !in_list && calls_index {
            self.check.refuse(
                &place,
                format!(
                    "`{id}` calls @index, which has a value only under the template of a \
                     Row, Column or List whose `children` has a `path`"
                ),
            );
        }
        self.over.push(id.to_string());
        for (held, field, is_template) in held(component) {
            let wrong = if held == id {
                Some(format!(
                    "Self-reference detected: `{id}` holds itself in `{field}`"
                ))
            } else if self.over.contains(&held) {
                Some(format!(
                    "Circular reference detected: `{id}` holds `{held}` in `{field}`, which it \
                     is in"
                ))
            } else if !self.components.contains_key(&held) {
                Some(format!(
                    "Dangling reference: `{id}` references non-existent component '{held}' in \
                     field '{field}'"
                ))
            } else {
                None
            };
            match wrong {
                Some(wrong) => self.check.refuse(&place, wrong),
                None => self.enter(&held, in_list || is_template),
            }
        }
        self.over.pop();
    }
}

fn calls_index(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            map.get("@call").and_then(Value::as_str) == Some("@index")
                || map.values().any(calls_index)
        }
        Value::Array(items) => items.iter().any(calls_index),
        _ => false,
    }
}

const fn property(name: &'static str, kind: Kind, required: bool) -> Property {
    Property {
        name,
        kind,
        required,
    }
}

/// Whether `value` is a binding or a call.
fn is_bound(value: &Value) -> bool {
    value.get("@path").is_some() || value.get("@call").is_some()
}

fn is_list(value: &Value, is: impl Fn(&Value) -> bool) -> bool {
    value.as_array().is_some_and(|items| items.iter().all(is))
}
