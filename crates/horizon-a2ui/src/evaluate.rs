//! What the values a component's properties are given come to: a binding
//! (`{"@path": ...}`) what the data has there, a call (`{"@call": ...}`)
//! what the function makes of its arguments, anything else itself.
//!
//! Nothing here reaches outside the surface's data. The one function that
//! does something, `openUrl`, is only read here ([`url_opened`]), for
//! whoever carries out a press.

use serde_json::{Map, Value, json};

use crate::format::{self, Moment};
use crate::template::number_value;
use crate::{pattern, pointer, template};

/// How deep a value may be in others.
const DEPTH: usize = 100;

/// Where a value is read: the data, what relative paths are relative to,
/// and which item of a list the component is of.
#[derive(Clone, Debug)]
pub struct Scope<'a> {
    pub data: &'a Value,
    /// An absolute path.
    pub path: &'a str,
    pub index: Option<usize>,
}

impl<'a> Scope<'a> {
    /// The scope of what is in no list.
    pub fn root(data: &'a Value) -> Self {
        Self {
            data,
            path: "/",
            index: None,
        }
    }

    /// What `written` comes to: null where the data has nothing there, or
    /// why it comes to nothing.
    pub fn value(&self, written: &Value) -> Result<Value, String> {
        self.value_at(written, 0)
    }

    fn value_at(&self, written: &Value, depth: usize) -> Result<Value, String> {
        if depth > DEPTH {
            return Err(format!("Values are nested more than {DEPTH} deep"));
        }
        match written {
            Value::Object(map) => {
                if let Some(Value::String(path)) = map.get("@path") {
                    let path = pointer::resolved(path, self.path);
                    return Ok(pointer::get(self.data, &path).cloned().unwrap_or_default());
                }
                if let Some(Value::String(name)) = map.get("@call") {
                    return self.called(name, map.get("args"), depth);
                }
                (map.iter())
                    .map(|(key, value)| Ok((key.clone(), self.value_at(value, depth + 1)?)))
                    .collect::<Result<Map<_, _>, String>>()
                    .map(Value::Object)
            }
            Value::Array(items) => (items.iter())
                .map(|item| self.value_at(item, depth + 1))
                .collect::<Result<Vec<_>, String>>()
                .map(Value::Array),
            other => Ok(other.clone()),
        }
    }

    /// What `written` comes to as text: empty where it comes to nothing.
    pub fn text(&self, written: &Value) -> String {
        text(&self.value(written).unwrap_or_default())
    }

    /// What `written` comes to as true or false.
    pub fn truth(&self, written: &Value) -> bool {
        truth(&self.value(written).unwrap_or_default())
    }

    /// The checks of `component` that do not hold.
    pub fn failed_checks(&self, component: &Value) -> Vec<Failed> {
        let Some(Value::Array(checks)) = component.get("@checks") else {
            return Vec::new();
        };
        checks
            .iter()
            .filter_map(|check| self.failed(check))
            .collect()
    }

    fn failed(&self, check: &Value) -> Option<Failed> {
        let condition = check.get("condition")?;
        let said = check.get("message").and_then(Value::as_str);
        let found = match self.value(condition) {
            Ok(found) => found,
            Err(error) => {
                return Some(Failed {
                    message: said.unwrap_or(&error).to_string(),
                    blocks: true,
                });
            }
        };
        if truth(&found) {
            return None;
        }
        let own = found.get("message").and_then(Value::as_str);
        // (What a function says of itself gives way to what the agent says
        // of it; what the data says does not.)
        let message = match condition.get("@call").is_some() {
            true => said.or(own),
            false => own.or(said),
        };
        let severity = found.get("severity").and_then(Value::as_str);
        Some(Failed {
            message: message.unwrap_or_default().to_string(),
            blocks: !matches!(severity, Some("warning" | "info")),
        })
    }

    fn called(&self, name: &str, args: Option<&Value>, depth: usize) -> Result<Value, String> {
        let args = match args {
            Some(args) => self.value_at(args, depth + 1)?,
            None => json!({}),
        };
        let arg = |name: &str| args.get(name).unwrap_or(&Value::Null);
        let places = || match arg("decimals") {
            Value::Null => Ok(None),
            Value::Number(places) => {
                Ok(Some(places.as_f64().unwrap_or_default().max(0.0) as usize))
            }
            other => Err(format!("`decimals` of {name} is a number, not {other}")),
        };
        let grouping = || match arg("grouping") {
            Value::Null => true,
            other => truth(other),
        };
        Ok(match name {
            "@index" => {
                let index = self.index.ok_or(
                    "@index function can only be evaluated inside a collection template \
                     iteration scope.",
                )?;
                let offset = number(arg("offset")).unwrap_or_default();
                number_value(index as f64 + offset)
            }
            "required" => {
                let empty = match arg("value") {
                    Value::Null => true,
                    Value::String(text) => text.is_empty(),
                    Value::Array(items) => items.is_empty(),
                    _ => false,
                };
                checked(!empty, "REQUIRED", "This is required.")
            }
            "regex" => {
                let matches = pattern::matches(
                    arg("pattern").as_str().unwrap_or_default(),
                    &text(arg("value")),
                )?;
                checked(
                    matches,
                    "PATTERN_MISMATCH",
                    "This is not in the form asked for.",
                )
            }
            "email" => checked(
                is_email(&text(arg("value"))),
                "INVALID_EMAIL",
                "Please enter a valid email address (e.g. user@example.com).",
            ),
            "length" => {
                let length = match arg("value") {
                    Value::Array(items) => items.len(),
                    other => text(other).chars().count(),
                };
                let (min, max) = (number(arg("min")), number(arg("max")));
                let message = format!("The length is to be{}.", between(min, max));
                checked(within(length as f64, min, max), "LENGTH", &message)
            }
            "numeric" => {
                let (min, max) = (number(arg("min")), number(arg("max")));
                let holds = number(arg("value")).is_some_and(|value| within(value, min, max));
                let message = format!("This is to be a number{}.", between(min, max));
                checked(holds, "OUT_OF_RANGE", &message)
            }
            "formatString" => {
                let mut said = String::new();
                for part in template::parsed(&text(arg("value")))? {
                    said.push_str(&text(&self.value_at(&part, depth + 1)?));
                }
                Value::String(said)
            }
            "formatNumber" => {
                let places = places()?;
                let written =
                    number(arg("value")).map(|value| format::number(value, places, grouping()));
                Value::String(written.unwrap_or_default())
            }
            "formatCurrency" => {
                let places = places()?;
                let currency = text(arg("currency"));
                let written = number(arg("value"))
                    .map(|value| format::currency(value, &currency, places, grouping()));
                Value::String(written.unwrap_or_default())
            }
            "formatDate" => {
                let moment = match arg("value") {
                    Value::Number(ms) => ms.as_f64().and_then(Moment::of_epoch_ms),
                    other => Moment::read(&text(other)),
                };
                let written = moment.map(|moment| moment.written(&text(arg("format"))));
                Value::String(written.unwrap_or_default())
            }
            "pluralize" => {
                let count = number(arg("value"));
                let form = match count {
                    Some(0.0) => "zero",
                    Some(1.0) => "one",
                    Some(2.0) => "two",
                    _ => "other",
                };
                let said = [arg(form), arg("other")];
                let said = said.into_iter().find(|said| !said.is_null());
                Value::String(text(said.ok_or("pluralize takes `other`")?))
            }
            "and" | "or" => {
                let values = arg("values").as_array().cloned().unwrap_or_default();
                if values.len() < 2 {
                    return Err(format!("`{name}` takes at least two `values`"));
                }
                Value::Bool(match name {
                    "and" => values.iter().all(truth),
                    _ => values.iter().any(truth),
                })
            }
            "not" => Value::Bool(!truth(arg("value"))),
            "openUrl" => {
                return Err("openUrl runs only as a button's action".to_string());
            }
            other => return Err(format!("There is no function `{other}`")),
        })
    }
}

/// A check that does not hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub message: String,
    /// Whether it stops what is checked from being sent, and does not only
    /// advise.
    pub blocks: bool,
}

/// The URL `call`, an action's `functionCall`, opens: one of the web or a
/// mail address, and nothing else.
pub fn url_opened(call: &Value, scope: &Scope) -> Result<String, String> {
    match call.get("@call").and_then(Value::as_str) {
        Some("openUrl") => {}
        other => return Err(format!("{} is not an action", other.unwrap_or_default())),
    }
    let url = call.get("args").and_then(|args| args.get("url"));
    let url = scope.text(url.unwrap_or(&Value::Null));
    match can_be_opened(&url) {
        true => Ok(url),
        false => Err(format!(
            "`{url}` is not opened: only http, https and mailto URLs are"
        )),
    }
}

pub(crate) fn can_be_opened(url: &str) -> bool {
    let scheme = url.split_once(':').map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| {
        ["http", "https", "mailto"].contains(&scheme.to_ascii_lowercase().as_str())
    })
}

/// A value as text: nothing for null, JSON for a list or an object.
pub fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(written) => match written.as_f64() {
            Some(number) => number_value(number).to_string(),
            None => written.to_string(),
        },
        other => other.to_string(),
    }
}

/// A value as true or false: what a check found is whether it is valid.
pub fn truth(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::String(text) => text.eq_ignore_ascii_case("true"),
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::Object(map) => map.get("valid") == Some(&Value::Bool(true)),
        Value::Null | Value::Array(_) => false,
    }
}

/// A value as a number, where it is one or is one written out.
pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(written) => {
            let written = written.trim();
            let decimal = (written.chars()).all(|c| c.is_ascii_digit() || "+-.eE".contains(c));
            decimal
                .then(|| written.parse().ok())
                .flatten()
                .filter(|number: &f64| number.is_finite())
        }
        _ => None,
    }
}

fn checked(valid: bool, code: &str, message: &str) -> Value {
    match valid {
        true => json!({ "valid": true }),
        false => {
            json!({ "valid": false, "code": code, "message": message, "severity": "error" })
        }
    }
}

fn within(value: f64, min: Option<f64>, max: Option<f64>) -> bool {
    min.is_none_or(|min| value >= min) && max.is_none_or(|max| value <= max)
}

fn between(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(min), Some(max)) => format!(" from {min} to {max}"),
        (Some(min), None) => format!(" of at least {min}"),
        (None, Some(max)) => format!(" of at most {max}"),
        (None, None) => String::new(),
    }
}

fn is_email(written: &str) -> bool {
    let Some((name, host)) = written.split_once('@') else {
        return false;
    };
    let Some((domain, last)) = host.rsplit_once('.') else {
        return false;
    };
    let apart = |c: char| c.is_whitespace() || c == '@';
    !name.is_empty()
        && !domain.is_empty()
        && last.chars().count() >= 2
        && !name.contains(apart)
        && !host.contains(apart)
}
