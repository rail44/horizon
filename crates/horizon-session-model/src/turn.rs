//! A turn of an agent session, as whoever prompted it reads it from what
//! the agent sent (`horizon-ext:agent/sessions`' `messages`, ACP JSON):
//! whether the prompt is in the session, and what the agent said last
//! once the turn after it has ended.

use agent_client_protocol_schema::v2;
use serde_json::Value;

use crate::agent_model::Permission;

/// What a session has made of a prompt.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Turn {
    /// The prompt is in the session.
    pub asked: bool,
    /// The turn after it has ended: the agent's last message in it, empty
    /// when it gave none.
    pub said: Option<String>,
}

/// The [`Turn`] of the prompt that carries `marker`, from `messages` (a
/// session's, in order): the turn after the last user message with the
/// marker in it.
pub fn after(messages: &[Value], marker: &str) -> Turn {
    let updates: Vec<&Value> = (messages.iter())
        .filter(|message| message["method"] == "session/update")
        .map(|message| &message["params"]["update"])
        .collect();
    let mut users = Vec::new();
    read_messages(&mut users, &updates, "user");
    let Some(asked_at) = users
        .iter()
        .rev()
        .find(|message| message.text.contains(marker))
        .map(|message| message.at)
    else {
        return Turn::default();
    };
    let turn = &updates[asked_at..];
    let ended = turn.iter().position(|update| is_idle(update));
    let mut said = Vec::new();
    read_messages(&mut said, &turn[..ended.unwrap_or(turn.len())], "agent");
    Turn {
        asked: true,
        said: ended.map(|_| {
            said.last()
                .map(|message| message.text.clone())
                .unwrap_or_default()
        }),
    }
}

/// A turn that has ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    /// The user message it began with.
    pub asked: String,
    /// The agent's last message in it, empty when it gave none.
    pub said: String,
}

/// The turn `nth` of the session whose
/// `messages` these are (in order), once it has ended. A turn begins with a user message, and the turns
/// are counted from the one of the last user message with `marker` in
/// it, which is turn 0. A turn has ended where the session went idle
/// after it began, or another began.
pub fn nth(messages: &[Value], marker: &str, nth: usize) -> Option<Ended> {
    let updates: Vec<&Value> = (messages.iter())
        .filter(|message| message["method"] == "session/update")
        .map(|message| &message["params"]["update"])
        .collect();
    let mut users = Vec::new();
    read_messages(&mut users, &updates, "user");
    let first = users
        .iter()
        .rposition(|message| message.text.contains(marker))?;
    let Message {
        at: begins,
        text: asked,
        ..
    } = users.get(first + nth)?;
    let next = users.get(first + nth + 1).map(|message| message.at);
    let turn = &updates[*begins..next.unwrap_or(updates.len())];
    let ended = match turn.iter().position(|update| is_idle(update)) {
        Some(ended) => ended,
        None => next.map(|_| turn.len())?,
    };
    let mut said = Vec::new();
    read_messages(&mut said, &turn[..ended], "agent");
    Some(Ended {
        asked: asked.clone(),
        said: (said.pop()).map(|message| message.text).unwrap_or_default(),
    })
}

/// Whether the session whose `messages` these are has been asked anything.
pub fn begun(messages: &[Value]) -> bool {
    (messages.iter())
        .filter(|message| message["method"] == "session/update")
        .filter_map(|message| message["params"]["update"]["sessionUpdate"].as_str())
        .any(|kind| matches!(kind, "user_message" | "user_message_chunk"))
}

/// Whether the session rests after `message` (one of its own), no turn of
/// it being under way, where the message says either.
pub fn rests(message: &Value) -> Option<bool> {
    let update = &message["params"]["update"];
    (message["method"] == "session/update" && update["sessionUpdate"] == "state_update")
        .then(|| is_idle(update))
}

/// What `message` (one of a session's) says of an approval the session
/// waits for.
#[derive(Debug, PartialEq, Eq)]
pub enum Approval {
    /// It asks for one (a `session/request_permission`), known by this
    /// from here.
    Asked(String),
    /// The one known by this was answered, or given up
    /// (`horizon/permission-resolved`).
    Answered(String),
}

/// What `message` says of an approval, where it says anything of one.
pub fn approval(message: &Value) -> Option<Approval> {
    let params = &message["params"];
    match message["method"].as_str()? {
        "session/request_permission" => {
            let request: v2::RequestPermissionRequest =
                serde_json::from_value(params.clone()).ok()?;
            let asked = Permission::from_request(&request, &request.session_id, &message["id"])?;
            Some(Approval::Asked(asked.identity.occurrence_id))
        }
        "horizon/permission-resolved" => Some(Approval::Answered(
            params["toolCallId"].as_str()?.to_string(),
        )),
        _ => None,
    }
}

/// One of a session's messages, as its updates build it.
struct Message {
    /// The message's id in the session.
    id: String,
    /// The message's text so far.
    text: String,
    /// The index of the update that first carried the message.
    at: usize,
}

/// Folds into `messages` the `role` ("user" or "agent") messages among
/// `updates`: a chunk appends to the message of its id, and a whole message
/// replaces that message's text. A message joins `messages` where it first
/// appears.
fn read_messages(messages: &mut Vec<Message>, updates: &[&Value], role: &str) {
    for (at, update) in updates.iter().enumerate() {
        let Some(part) = update["sessionUpdate"]
            .as_str()
            .and_then(|kind| kind.strip_prefix(role))
        else {
            continue;
        };
        let text = match part {
            "_message_chunk" => chunk_text(&update["content"]),
            "_message" => blocks_text(&update["content"]),
            _ => continue,
        };
        let id = update["messageId"].as_str().unwrap_or_default();
        let append = part == "_message_chunk";
        match messages.iter_mut().find(|message| message.id == id) {
            Some(message) if append => message.text.push_str(&text),
            Some(message) => message.text = text,
            None => messages.push(Message {
                id: id.to_string(),
                text,
                at,
            }),
        }
    }
}

/// Whether `update` ends the session's turn.
fn is_idle(update: &Value) -> bool {
    update["sessionUpdate"] == "state_update" && update["state"] == "idle"
}

/// A content block's text; nothing for one that is not text.
fn chunk_text(block: &Value) -> String {
    match block["type"].as_str() {
        Some("text") => block["text"].as_str().unwrap_or_default().to_string(),
        _ => String::new(),
    }
}

fn blocks_text(blocks: &Value) -> String {
    (blocks.as_array().into_iter().flatten())
        .map(chunk_text)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn update(update: Value) -> Value {
        json!({ "method": "session/update", "params": { "update": update } })
    }

    fn says(role: &str, id: &str, text: &str) -> Value {
        update(json!({
            "sessionUpdate": format!("{role}_message_chunk"), "messageId": id,
            "content": { "type": "text", "text": text },
        }))
    }

    fn idle() -> Value {
        update(json!({ "sessionUpdate": "state_update", "state": "idle" }))
    }

    fn turn(asked: &str, said: &str) -> Option<Ended> {
        Some(Ended {
            asked: asked.to_string(),
            said: said.to_string(),
        })
    }

    #[test]
    fn a_sessions_turns_are_counted_from_the_marked_prompts() {
        let mut messages = vec![
            says("user", "u0", "before"),
            says("agent", "a0", "earlier"),
            idle(),
            says("user", "u1", "do it (mark)"),
            says("agent", "a1", "which "),
            says("agent", "a1", "branch?"),
            idle(),
        ];
        assert_eq!(
            nth(&messages, "(mark)", 0),
            turn("do it (mark)", "which branch?")
        );
        // The turn after has not begun.
        assert_eq!(nth(&messages, "(mark)", 1), None);
        messages.push(says("user", "u2", "main"));
        messages.push(says("agent", "a2", "done on main"));
        // Begun, it has not ended.
        assert_eq!(nth(&messages, "(mark)", 1), None);
        messages.push(idle());
        assert_eq!(nth(&messages, "(mark)", 1), turn("main", "done on main"));
        assert_eq!(
            nth(&messages, "(mark)", 0),
            turn("do it (mark)", "which branch?")
        );
        assert_eq!(nth(&messages, "(none)", 0), None);
    }

    #[test]
    fn a_session_has_begun_once_it_was_asked() {
        assert!(!begun(&[idle()]));
        assert!(!begun(&[idle(), says("agent", "a1", "hello")]));
        assert!(begun(&[idle(), says("user", "u1", "do it")]));
    }

    #[test]
    fn a_session_rests_where_it_says_it_is_idle() {
        let running = update(json!({ "sessionUpdate": "state_update", "state": "running" }));
        assert_eq!(rests(&idle()), Some(true));
        assert_eq!(rests(&running), Some(false));
        assert_eq!(rests(&says("agent", "a1", "idle")), None);
    }

    #[test]
    fn a_turn_another_follows_has_ended() {
        // (A history that tells of no idle between its turns.)
        let messages = [
            says("user", "u1", "do it (mark)"),
            says("agent", "a1", "which branch?"),
            says("user", "u2", "main"),
        ];
        assert_eq!(
            nth(&messages, "(mark)", 0),
            turn("do it (mark)", "which branch?")
        );
        assert_eq!(nth(&messages, "(mark)", 1), None);
    }
}
