//! A client's system prompt for a session (`session/new`'s `systemPrompt`).
//! An agent that advertises it takes `append` and text blocks, and refuses
//! the session for anything it cannot apply.

use agent_client_protocol::v2::schema as v2;

use super::rpc::RpcError;

/// What `initialize` says of the system prompt the agent takes
/// (`session.systemPrompt`).
pub(crate) fn advertised() -> v2::SessionSystemPromptCapabilities {
    v2::SessionSystemPromptCapabilities::new()
}

/// The text `prompt` asks to add to the agent's instructions; `None` when
/// the client gave none.
pub(crate) fn read(prompt: Option<&v2::SystemPrompt>) -> Result<Option<String>, RpcError> {
    let Some(prompt) = prompt else {
        return Ok(None);
    };
    if prompt.mode != v2::SystemPromptMode::Append {
        return Err(RpcError::invalid_params(
            "this agent takes a system prompt in the `append` mode only",
        ));
    }
    if prompt.content.is_empty() {
        return Err(RpcError::invalid_params(
            "a system prompt's content is a non-empty array",
        ));
    }
    let texts = (prompt.content.iter())
        .map(|block| match block {
            v2::ContentBlock::Text(text) => Ok(text.text.as_str()),
            _ => Err(RpcError::invalid_params(
                "this agent takes text blocks only in a system prompt",
            )),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(texts.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// What `session/new` with `prompt` as its `systemPrompt` is read as.
    fn asked(prompt: Value) -> Result<Option<String>, RpcError> {
        let request: v2::NewSessionRequest =
            serde_json::from_value(json!({ "cwd": "/", "systemPrompt": prompt })).unwrap();
        read(request.system_prompt.as_ref())
    }

    #[test]
    fn appended_text_is_read_and_its_absence_is_none() {
        let prompt = json!({ "mode": "append", "content": [
            { "type": "text", "text": "one" }, { "type": "text", "text": "two" },
        ] });
        assert_eq!(asked(prompt).unwrap().as_deref(), Some("one\n\ntwo"));
        assert_eq!(asked(Value::Null).unwrap(), None);
        assert_eq!(read(None).unwrap(), None);
    }

    #[test]
    fn what_this_agent_cannot_apply_is_refused() {
        let refused = |prompt: Value| asked(prompt).unwrap_err().code;
        assert_eq!(
            refused(json!({ "mode": "override", "content": [{ "type": "text", "text": "x" }] })),
            -32602
        );
        assert_eq!(refused(json!({ "mode": "append", "content": [] })), -32602);
        assert_eq!(
            refused(
                json!({ "mode": "append", "content": [{ "type": "image", "data": "", "mimeType": "image/png" }] })
            ),
            -32602
        );
    }

    #[test]
    fn initialize_says_the_agent_takes_a_system_prompt() {
        assert_eq!(serde_json::to_value(advertised()).unwrap(), json!({}));
    }
}
