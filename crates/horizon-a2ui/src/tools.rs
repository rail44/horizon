//! The tools an agent shows its surfaces with, `show_ui` and `update_ui`:
//! what it is told of them, a call of one read, and what the MCP server
//! that has them (`horizon mcp ui`) answers.
//!
//! The server draws nothing. Whoever follows the session finds the call in
//! what the agent sends of itself ([`called`]) and draws what it was given.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::action;
use crate::catalog::{self, Component, Kind, Property};
use crate::surface::{Place, Show, Update};
use crate::validate::{self, Components, Refusal};

/// What a session's agent is told the server is called: what its tools'
/// names are made with.
pub const SERVER: &str = "ui";
const SHOW: &str = "show_ui";
const UPDATE: &str = "update_ui";

/// A tool as an agent is told of it. Each only reads, as MCP has it: it
/// changes nothing outside the conversation.
pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: String,
    pub input_schema: Value,
}

/// The tools there are.
pub fn tools() -> [Tool; 2] {
    // (Each component's own properties are left open: a schema that named
    // them would be longer than the description, and one that says nothing
    // of an object has some models send it empty.)
    let components = json!({
        "type": "array",
        "description": "The components, flat: each holds others by their ids. One has the id `root`.",
        "items": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "component": {
                    "type": "string",
                    "enum": names().collect::<Vec<_>>(),
                },
            },
            "required": ["id", "component"],
            "additionalProperties": true,
        },
    });
    let surface = json!({
        "type": "string",
        "description": "A name for this UI, to change it by later.",
    });
    [
        Tool {
            name: SHOW,
            title: "Show UI",
            description: described(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "surface": surface,
                    "title": {
                        "type": "string",
                        "description": "What the UI is, in a few words.",
                    },
                    "place": {
                        "type": "string",
                        "enum": ["conversation", "pane"],
                        "description": "`conversation` (when left out): where you are in the \
                                        conversation. `pane`: also in a pane beside it, for what \
                                        the person keeps open and you go on changing.",
                    },
                    "components": components,
                    "data": {
                        "type": "object",
                        "description": "What the components' paths are read from, and what the \
                                        inputs start with.",
                        "additionalProperties": true,
                    },
                },
                "required": ["surface", "components"],
            }),
        },
        Tool {
            name: UPDATE,
            title: "Update UI",
            description: "Changes a UI shown with show_ui, where it is. Send only what \
                          changes: `data` for values, `components` for components to add or \
                          write over, each whole. What the person has typed stays unless you \
                          write over it."
                .to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "surface": {
                        "type": "string",
                        "description": "The name it was shown with.",
                    },
                    "components": components,
                    "data": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {
                                    "type": "string",
                                    "description": "Where, such as `/tests/0/status`; `/` is all.",
                                },
                                "value": { "description": "What is there now; null takes it away." },
                            },
                            "required": ["path", "value"],
                        },
                    },
                },
                "required": ["surface"],
            }),
        },
    ]
}

fn names() -> impl Iterator<Item = &'static str> {
    (catalog::BASICS.iter().chain(catalog::OWN)).map(|component| component.name)
}

fn described() -> String {
    let kind = |kind: Kind| match kind {
        Kind::Text => "text".to_string(),
        Kind::Number => "number".to_string(),
        Kind::Bool => "true/false".to_string(),
        Kind::Strings => "strings".to_string(),
        Kind::Any => "any".to_string(),
        Kind::Bools => "list of true/false".to_string(),
        Kind::Literal => "text, unbound".to_string(),
        Kind::LiteralNumber => "number, unbound".to_string(),
        Kind::Flag => "true/false, unbound".to_string(),
        Kind::OneOf(all) => all.join("|"),
        Kind::Icon => catalog::ICONS.join("|"),
        Kind::Rows => "{\"@path\"} to a list".to_string(),
        Kind::Child => "id".to_string(),
        Kind::Children => "ids".to_string(),
        Kind::Action => "action".to_string(),
        Kind::Tabs => "[{title, child: id}]".to_string(),
        Kind::Options => "[{label, value: text, unbound}]".to_string(),
        Kind::Columns => {
            "[{label, value: {\"@path\": <name in a row>}, align?: start|end}]".to_string()
        }
    };
    let listed = |properties: &[Property]| {
        (properties.iter())
            // (Said once, for all. A value refused is not offered.)
            .filter(|property| property.name != "weight")
            .map(|property| {
                let optional = if property.required { "" } else { "?" };
                let kind = kind(property.kind).replace("|obscured", "");
                format!("{}{optional}: {kind}", property.name)
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    let component = |component: &Component| {
        format!(
            "- {} {{{}}}: {}",
            component.name,
            listed(component.properties),
            component.says
        )
    };
    let components: Vec<String> = (catalog::BASICS.iter().chain(catalog::OWN))
        .map(component)
        .collect();
    let functions: Vec<String> = (catalog::FUNCTIONS.iter())
        .map(|function| {
            format!(
                "- {}({}): {}",
                function.name,
                listed(function.arguments),
                function.says
            )
        })
        .collect();
    format!(
        r#"Shows the person a UI in Horizon, written in A2UI v1.0: a table, a form, choices, a diff to look through, with buttons that answer you. Use it where a person would rather look, pick or fill in than read and type; plain text is better for an answer in words. Showing one again under the same name puts it in the old one's place; change one with update_ui.

`components` is a flat list; a component names those it holds by their ids, and `root` is the outermost. A value is itself, {{"@path": "/x"}} for what `data` has there, or {{"@call": "name", "args": {{...}}}}. `children` is a list of ids, or {{"componentId": "row", "path": "/items"}} for one `row` for each item, in which a path without a leading slash is the item's.

An input keeps what the person puts in at its `value`'s path. It reaches you only through a button: {{"action": {{"event": {{"name": "save", "context": {{"name": {{"@path": "/form/name"}}}}}}}}}}. A press comes as the person's next message, ending in <{tag}>{{...}}</{tag}> with the name and the context. The call does not wait for one: end your turn when you need it.

Inputs and buttons take "@checks": [{{"condition": {{"@call": "required", "args": {{"value": {{"@path": "/form/name"}}}}}}, "message": "..."}}]; a button whose checks fail cannot be pressed. Everything takes `weight`, its share of a Row's or a Column's room. There is no password field: never ask for a secret here.

Components (`?`: may be left out; "unbound": written as it is):
{components}

Functions:
{functions}

Example: {{"surface": "greet", "components": [{{"id": "root", "component": "Column", "children": ["name", "go"]}}, {{"id": "name", "component": "TextField", "label": "Name", "value": {{"@path": "/name"}}}}, {{"id": "go", "component": "Button", "variant": "primary", "child": "go-label", "action": {{"event": {{"name": "greet", "context": {{"name": {{"@path": "/name"}}}}}}}}}}, {{"id": "go-label", "component": "Text", "text": "Greet"}}], "data": {{"name": ""}}}}"#,
        tag = action::TAG,
        components = components.join("\n"),
        functions = functions.join("\n"),
    )
}

/// A call of one of the tools, read.
#[derive(Clone, Debug, PartialEq)]
pub enum Called {
    Show(Show),
    Update(Update),
}

/// The call an agent's tool call is of these tools, by the `name` it gives
/// the tool and what it says went into it: none for another's, or one that
/// is refused.
///
/// Agents name an MCP server's tool in their own ways: `ui__show_ui`,
/// `mcp__ui__show_ui`, or by nothing but what went in, as `{"server": "ui",
/// "tool": "show_ui", "arguments": {...}}`.
pub fn called(name: &str, input: &Value) -> Option<Called> {
    let (tool, arguments) = named(name, input)?;
    read(tool, arguments).ok()
}

fn named<'a>(name: &'a str, input: &'a Value) -> Option<(&'a str, &'a Value)> {
    if let Some(tool) = (name.strip_prefix("mcp__").unwrap_or(name))
        .strip_prefix(SERVER)
        .and_then(|rest| rest.strip_prefix("__"))
    {
        return Some((tool, input));
    }
    let said = |field: &str| input.get(field).and_then(Value::as_str);
    match (said("server"), said("tool")) {
        (Some(SERVER), Some(tool)) => Some((tool, input.get("arguments")?)),
        _ => None,
    }
}

/// Reads a call of the tool `tool` with `arguments`: everything of it that
/// can be told without the surface it changes.
pub fn read(tool: &str, arguments: &Value) -> Result<Called, String> {
    let Value::Object(arguments) = arguments else {
        return Err("The arguments are to be an object".to_string());
    };
    let surface = match arguments.get("surface").and_then(Value::as_str) {
        Some(surface) if !surface.is_empty() => surface.to_string(),
        _ => return Err("`surface` is to name the UI".to_string()),
    };
    match tool {
        SHOW => {
            only(
                arguments,
                &["surface", "title", "place", "components", "data"],
            )?;
            let place = match arguments.get("place") {
                None | Some(Value::Null) => Place::default(),
                Some(place) => match place.as_str() {
                    Some("conversation") => Place::Conversation,
                    Some("pane") => Place::Pane,
                    _ => return Err("`place` is `conversation` or `pane`".to_string()),
                },
            };
            let components = list(arguments, "components")?;
            let data = match written(arguments.get("data")) {
                Value::Null => json!({}),
                data @ Value::Object(_) => data,
                _ => return Err("`data` is to be an object".to_string()),
            };
            let components = validate::merged(&Components::new(), &components)
                .map_err(|refusals| refused(&refusals))?;
            Ok(Called::Show(Show {
                surface,
                title: (arguments.get("title").and_then(Value::as_str))
                    .filter(|title| !title.trim().is_empty())
                    .map(str::to_string),
                place,
                components: Arc::new(components),
                data,
            }))
        }
        UPDATE => {
            only(arguments, &["surface", "components", "data"])?;
            let components = match arguments.contains_key("components") {
                true => list(arguments, "components")?,
                false => Vec::new(),
            };
            let data = match arguments.contains_key("data") {
                true => list(arguments, "data")?,
                false => Vec::new(),
            };
            let data = (data.iter().enumerate())
                .map(|(index, change)| {
                    let path = change.get("path").and_then(Value::as_str);
                    match (path, change.get("value")) {
                        (Some(path), Some(value)) => Ok((path.to_string(), value.clone())),
                        _ => Err(format!(
                            "/data/{index}: each change is {{\"path\": \"/...\", \"value\": ...}}"
                        )),
                    }
                })
                .collect::<Result<Vec<_>, String>>()?;
            if components.is_empty() && data.is_empty() {
                return Err("Nothing to change: give `components` or `data`".to_string());
            }
            Ok(Called::Update(Update {
                surface,
                components,
                data,
            }))
        }
        other => Err(format!("There is no tool `{other}`")),
    }
}

fn only(arguments: &Map<String, Value>, known: &[&str]) -> Result<(), String> {
    match arguments
        .keys()
        .find(|name| !known.contains(&name.as_str()))
    {
        Some(name) => Err(format!(
            "There is no argument `{name}`; there are {}",
            known.join(", ")
        )),
        None => Ok(()),
    }
}

/// An argument, read once more where it was sent as the text of its JSON,
/// as some models send what is nested.
fn written(argument: Option<&Value>) -> Value {
    let argument = argument.cloned().unwrap_or_default();
    match &argument {
        Value::String(text) => serde_json::from_str(text).unwrap_or(argument),
        _ => argument,
    }
}

fn list(arguments: &Map<String, Value>, name: &str) -> Result<Vec<Value>, String> {
    match written(arguments.get(name)) {
        Value::Array(items) => Ok(items),
        _ => Err(format!("`{name}` is to be a list")),
    }
}

fn refused(refusals: &[Refusal]) -> String {
    format!(
        "Not shown. Put these right and call again:\n{}",
        validate::told(refusals)
    )
}

/// What the MCP server knows of the surfaces it was asked to show: what a
/// change is checked against.
#[derive(Default)]
pub struct Server {
    shown: HashMap<String, (Arc<Components>, Value)>,
}

impl Server {
    /// Answers a call of `tool`: what became of it, or what is wrong with
    /// it.
    pub fn call(&mut self, tool: &str, arguments: &Value) -> Result<String, String> {
        match read(tool, arguments)? {
            Called::Show(show) => {
                let said = format!("Shown as `{}`.", show.surface);
                self.shown
                    .insert(show.surface, (show.components, show.data));
                Ok(said)
            }
            Called::Update(update) => {
                let Some((components, data)) = self.shown.get_mut(&update.surface) else {
                    let mut there: Vec<&str> = self.shown.keys().map(String::as_str).collect();
                    there.sort_unstable();
                    return Err(match there.is_empty() {
                        true => format!(
                            "`{}` was not shown since this session was last started: show it \
                             with show_ui",
                            update.surface
                        ),
                        false => format!(
                            "There is no `{}` to change; there are {}",
                            update.surface,
                            there.join(", ")
                        ),
                    });
                };
                let changed = update
                    .components_over(components)
                    .map_err(|refusals| refused(&refusals))?;
                let mut data_changed = data.clone();
                update
                    .change(&mut data_changed)
                    .map_err(|refusals| refused(&refusals))?;
                (*components, *data) = (changed, data_changed);
                Ok(format!("Updated `{}`.", update.surface))
            }
        }
    }
}
