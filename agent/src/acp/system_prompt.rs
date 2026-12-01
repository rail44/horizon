//! A client's system prompt for a session (`session/new`'s `systemPrompt`).
//! ACP v2 of the schema this agent is built with (1.9.1) has no such field,
//! so it is read from the request's JSON as later schemas spell it:
//! `{ "mode": "append" | "override", "content": [ContentBlock, ...] }`.
//! An agent that advertises it takes `append` and text blocks, and refuses
//! the session for anything it cannot apply.

use serde_json::Value;

use super::rpc::RpcError;

/// Where `initialize` says the agent takes a system prompt
/// (`session.systemPrompt`), added to the answer the schema builds.
pub(crate) fn advertise(answer: &mut Value) {
    if let Some(session) = answer.pointer_mut("/capabilities/session")
        && let Some(session) = session.as_object_mut()
    {
        session.insert("systemPrompt".into(), serde_json::json!({}));
    }
}

/// The text `params` ask to add to the agent's instructions; `None` when it
/// asks for none.
pub(crate) fn read(params: &Value) -> Result<Option<String>, RpcError> {
    let Some(prompt) = params
        .get("systemPrompt")
        .filter(|prompt| !prompt.is_null())
    else {
        return Ok(None);
    };
    let mode = prompt
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("append");
    if mode != "append" {
        return Err(RpcError::invalid_params(format!(
            "this agent takes a system prompt in the `append` mode only, not `{mode}`"
        )));
    }
    let blocks = (prompt.get("content").and_then(Value::as_array))
        .filter(|blocks| !blocks.is_empty())
        .ok_or_else(|| {
            RpcError::invalid_params("a system prompt's content is a non-empty array")
        })?;
    let texts = (blocks.iter())
        .map(
            |block| match (block.get("type").and_then(Value::as_str), block.get("text")) {
                (Some("text"), Some(Value::String(text))) => Ok(text.as_str()),
                _ => Err(RpcError::invalid_params(
                    "this agent takes text blocks only in a system prompt",
                )),
            },
        )
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(texts.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn appended_text_is_read_and_its_absence_is_none() {
        let params = json!({ "systemPrompt": { "mode": "append", "content": [
            { "type": "text", "text": "one" }, { "type": "text", "text": "two" },
        ] } });
        assert_eq!(read(&params).unwrap().as_deref(), Some("one\n\ntwo"));
        assert_eq!(read(&json!({ "cwd": "/" })).unwrap(), None);
        assert_eq!(read(&json!({ "systemPrompt": null })).unwrap(), None);
    }

    #[test]
    fn what_this_agent_cannot_apply_is_refused() {
        let refused = |prompt: Value| read(&json!({ "systemPrompt": prompt })).unwrap_err().code;
        assert_eq!(
            refused(json!({ "mode": "override", "content": [{ "type": "text", "text": "x" }] })),
            -32602
        );
        assert_eq!(refused(json!({ "mode": "append", "content": [] })), -32602);
        assert_eq!(
            refused(json!({ "mode": "append", "content": [{ "type": "image", "data": "" }] })),
            -32602
        );
    }

    #[test]
    fn initialize_says_the_agent_takes_a_system_prompt() {
        let mut answer = json!({ "capabilities": { "session": {} } });
        advertise(&mut answer);
        assert_eq!(answer["capabilities"]["session"]["systemPrompt"], json!({}));
    }
}
