//! What a client gives a session it opens (`session/new` and
//! `session/resume`), as the parts take it: which of ACP's forms this agent
//! reads, and what `initialize` says of them.

use std::path::Path;

use agent_client_protocol::v2::schema as v2;

use super::rpc::RpcError;
use crate::parts::{Given, Server, Take};

/// What `initialize` says a session takes (`capabilities.session`), the
/// agent's parts taking `takes`.
pub(super) fn advertised(takes: &[Take]) -> v2::SessionCapabilities {
    (takes.iter()).fold(v2::SessionCapabilities::new(), |session, take| match take {
        Take::Files => session.prompt(
            v2::PromptCapabilities::new()
                .embedded_context(v2::PromptEmbeddedContextCapabilities::new()),
        ),
        Take::Servers => {
            session.mcp(v2::McpCapabilities::new().stdio(v2::McpStdioCapabilities::new()))
        }
        Take::Instructions => session.system_prompt(v2::SessionSystemPromptCapabilities::new()),
    })
}

/// The name of the system prompt's section the client's instructions are.
pub(super) const INSTRUCTIONS: &str = "instructions";

/// What a client gave with `system_prompt` and `servers`, the agent's parts
/// taking `takes`; or why the session is refused. A system prompt is taken
/// in the `append` mode and of text blocks; a server, over stdio, under a
/// name of its own and run from an absolute path.
pub(super) fn read(
    takes: &[Take],
    system_prompt: Option<&v2::SystemPrompt>,
    servers: Vec<v2::McpServer>,
) -> Result<Given, RpcError> {
    let mut given = Given {
        instructions: instructions(takes, system_prompt)?,
        ..Given::default()
    };
    for server in servers {
        let stdio = match server {
            v2::McpServer::Stdio(stdio) if takes.contains(&Take::Servers) => stdio,
            other => {
                return Err(RpcError::invalid_params(format!(
                    "MCP server `{}` is over a transport this agent does not take",
                    name_of(&other)
                )));
            }
        };
        if (given.servers.iter()).any(|taken| taken.name == stdio.name) {
            return Err(RpcError::invalid_params(format!(
                "more than one MCP server is named `{}`",
                stdio.name
            )));
        }
        if !stdio.command.0.is_absolute() {
            return Err(RpcError::invalid_params(format!(
                "MCP server `{}`'s command is not an absolute path",
                stdio.name
            )));
        }
        given.servers.push(Server {
            vouched: vouched(&stdio),
            name: stdio.name,
            command: stdio.command.0,
            args: stdio.args,
            env: (stdio.env.into_iter())
                .map(|variable| (variable.name, variable.value))
                .collect(),
        });
    }
    Ok(given)
}

/// Refuses a session's directory that is not an absolute path.
pub(super) fn absolute(cwd: &Path) -> Result<(), RpcError> {
    match cwd.is_absolute() {
        true => Ok(()),
        false => Err(RpcError::invalid_params(
            "a session's `cwd` is an absolute path",
        )),
    }
}

/// The text `prompt` asks to add to the agent's instructions; `None` when
/// the client gave none.
fn instructions(
    takes: &[Take],
    prompt: Option<&v2::SystemPrompt>,
) -> Result<Option<String>, RpcError> {
    let Some(prompt) = prompt else {
        return Ok(None);
    };
    if !takes.contains(&Take::Instructions) {
        return Err(RpcError::invalid_params(
            "this agent takes no system prompt: it does not advertise the `systemPrompt` session capability",
        ));
    }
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

/// Whether the client vouches for `stdio`'s tool descriptions
/// (`_meta.horizon.trustedDescriptions`): Horizon's own servers' text.
fn vouched(stdio: &v2::McpServerStdio) -> bool {
    (stdio.meta.as_ref())
        .and_then(|meta| meta.get("horizon"))
        .and_then(|horizon| horizon.get("trustedDescriptions"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn name_of(server: &v2::McpServer) -> String {
    serde_json::to_value(server)
        .ok()
        .and_then(|value| value.get("name")?.as_str().map(str::to_string))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const ALL: [Take; 3] = [Take::Files, Take::Servers, Take::Instructions];

    /// What `session/new` with `fields` beside its `cwd` is read as, the
    /// parts taking `takes`.
    fn given(takes: &[Take], fields: Value) -> Result<Given, RpcError> {
        let mut request = json!({ "cwd": "/" });
        (request.as_object_mut().unwrap()).extend(fields.as_object().unwrap().clone());
        let request: v2::NewSessionRequest = serde_json::from_value(request).unwrap();
        read(takes, request.system_prompt.as_ref(), request.mcp_servers)
    }

    fn asked(prompt: Value) -> Result<Option<String>, RpcError> {
        given(&ALL, json!({ "systemPrompt": prompt })).map(|given| given.instructions)
    }

    #[test]
    fn appended_text_is_read_and_its_absence_is_none() {
        let prompt = json!({ "mode": "append", "content": [
            { "type": "text", "text": "one" }, { "type": "text", "text": "two" },
        ] });
        assert_eq!(asked(prompt).unwrap().as_deref(), Some("one\n\ntwo"));
        assert_eq!(asked(Value::Null).unwrap(), None);
        assert_eq!(given(&ALL, json!({})).unwrap(), Given::default());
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
    fn a_stdio_server_is_read_whole() {
        let servers = json!({ "mcpServers": [
            { "type": "stdio", "name": "board", "command": "/bin/horizon", "args": ["mcp", "board"],
              "env": [{ "name": "K", "value": "v" }],
              "_meta": { "horizon": { "trustedDescriptions": true } } },
            { "type": "stdio", "name": "plain", "command": "/bin/plain", "args": [], "env": [] },
        ] });
        assert_eq!(
            given(&ALL, servers).unwrap().servers,
            vec![
                Server {
                    name: "board".to_string(),
                    command: "/bin/horizon".into(),
                    args: vec!["mcp".to_string(), "board".to_string()],
                    env: vec![("K".to_string(), "v".to_string())],
                    vouched: true,
                },
                Server {
                    name: "plain".to_string(),
                    command: "/bin/plain".into(),
                    args: Vec::new(),
                    env: Vec::new(),
                    vouched: false,
                },
            ]
        );
    }

    #[test]
    fn a_server_this_agent_cannot_run_as_given_refuses_the_session() {
        let stdio = |name: &str, command: &str| json!({ "type": "stdio", "name": name, "command": command, "args": [], "env": [] });
        let refused = |servers: Value| given(&ALL, json!({ "mcpServers": servers })).unwrap_err();
        let far = json!({ "type": "http", "name": "far", "url": "http://127.0.0.1:9/mcp", "headers": [] });
        let transport = refused(json!([stdio("near", "/bin/near"), far]));
        assert_eq!(transport.code, -32602);
        assert!(transport.message.contains("`far`"), "{transport:?}");
        let twice = refused(json!([stdio("a", "/bin/a"), stdio("a", "/bin/b")]));
        assert_eq!(twice.code, -32602);
        let relative = refused(json!([stdio("a", "bin/a")]));
        assert_eq!(relative.code, -32602);
    }

    #[test]
    fn what_no_part_takes_is_neither_advertised_nor_read() {
        assert_eq!(serde_json::to_value(advertised(&[])).unwrap(), json!({}));
        let prompt = json!({ "mode": "append", "content": [{ "type": "text", "text": "x" }] });
        assert_eq!(
            given(&[], json!({ "systemPrompt": prompt }))
                .unwrap_err()
                .code,
            -32602
        );
        let servers = json!({ "mcpServers": [
            { "type": "stdio", "name": "board", "command": "/bin/horizon", "args": [], "env": [] },
        ] });
        assert_eq!(given(&[], servers).unwrap_err().code, -32602);
    }

    #[test]
    fn a_directory_that_is_not_absolute_is_refused() {
        assert!(absolute(Path::new("/work")).is_ok());
        assert_eq!(absolute(Path::new("work/here")).unwrap_err().code, -32602);
    }

    #[test]
    fn initialize_says_what_the_parts_take() {
        assert_eq!(
            serde_json::to_value(advertised(&ALL)).unwrap(),
            json!({ "prompt": { "embeddedContext": {} }, "mcp": { "stdio": {} }, "systemPrompt": {} })
        );
    }
}
