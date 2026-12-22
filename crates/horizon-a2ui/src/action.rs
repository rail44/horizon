//! A press of a surface's button, as the message it is sent to the agent
//! as: a line a person reads in the conversation, what the button sends,
//! and at the end A2UI's own `action` message for the agent.

use serde_json::{Map, Value, json};

use crate::evaluate::{self, Scope};

/// What the `action` message is between, at the end of the text.
pub const TAG: &str = "a2ui-action";

/// A press as it is sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Pressed {
    pub surface: String,
    /// What the surface is called to the person.
    pub title: String,
    /// The button's id among the surface's components.
    pub component: String,
    /// What it says on the button.
    pub label: String,
    /// When, in milliseconds since the Unix epoch: what this press is known
    /// from others by.
    pub at_ms: u64,
}

/// The text a press of a button whose action is `event` is sent as, what
/// it sends read in `scope`.
pub fn message(pressed: &Pressed, event: &Value, scope: &Scope) -> Result<String, String> {
    let name = event
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let context = match event.get("context") {
        Some(context) => scope.value(context)?,
        None => json!({}),
    };
    let own = event.get("userMessage").map(|said| scope.text(said));
    let first = own
        .clone()
        .filter(|said| !said.trim().is_empty())
        .unwrap_or_else(|| format!("Pressed “{}” in {}", pressed.label, pressed.title));
    let mut action = json!({
        "name": name,
        "surfaceId": pressed.surface,
        "sourceComponentId": pressed.component,
        "timestamp": timestamp(pressed.at_ms),
        "context": context,
    });
    if let Some(own) = own {
        action["userMessage"] = Value::String(own);
    }
    let mut lines = vec![first];
    let none = Map::new();
    for (key, value) in context.as_object().unwrap_or(&none) {
        lines.push(format!("{key}: {}", evaluate::text(value)));
    }
    // (What a person typed may hold what ends the message: as JSON may
    // write any character, it is written another way.)
    let written = json!({ "version": "1.0", "action": action }).to_string();
    let written = written.replace('<', "\\u003c");
    Ok(format!("{}\n\n<{TAG}>{written}</{TAG}>", lines.join("\n")))
}

fn timestamp(at_ms: u64) -> String {
    crate::format::Moment::of_epoch_ms(at_ms as f64)
        .map(|moment| moment.written("ISO"))
        .unwrap_or_default()
}

/// What a person reads of `message`, one a press was sent as: all but the
/// `action` at its end. None for a message that is no press.
pub fn shown(message: &str) -> Option<&str> {
    let (shown, action) = message.rsplit_once(&format!("<{TAG}>"))?;
    action.trim_end().strip_suffix(&format!("</{TAG}>"))?;
    Some(shown.trim_end())
}

/// Whether `message` is what the press of `surface` at `at_ms` was sent as.
pub fn is_of(message: &str, surface: &str, at_ms: u64) -> bool {
    let written = message
        .rsplit_once(&format!("<{TAG}>"))
        .map(|(_, action)| action);
    let action = written
        .and_then(|action| action.trim_end().strip_suffix(&format!("</{TAG}>")))
        .and_then(|action| serde_json::from_str::<Value>(action).ok());
    action.is_some_and(|message| {
        message["action"]["surfaceId"] == surface
            && message["action"]["timestamp"] == timestamp(at_ms).as_str()
    })
}
