//! A turn of an agent session, as whoever prompted it reads it from what
//! the agent sent (`horizon-ext:agent/sessions`' `messages`, ACP JSON):
//! whether the prompt is in the session, and what the agent said last
//! once the turn after it has ended.

use serde_json::Value;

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
