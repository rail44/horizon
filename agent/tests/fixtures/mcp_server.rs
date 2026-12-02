//! A stdio MCP server the agent's tests hand a session: `look`, which says
//! it only reads, and `change`, which does not. Given `fail`, it ends at
//! once, a server that does not start.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("fail") {
        std::process::exit(1);
    }
    let session = std::env::var("HORIZON_SESSION_ID").unwrap_or_default();
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": params["protocolVersion"],
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "fixture", "version": "0" },
            }),
            "tools/list" => json!({ "tools": [
                {
                    "name": "look",
                    "description": "Looks.",
                    "inputSchema": { "type": "object", "properties": {} },
                    "annotations": { "readOnlyHint": true },
                },
                {
                    "name": "change",
                    "description": "Changes.",
                    "inputSchema": { "type": "object", "properties": {} },
                },
            ] }),
            "tools/call" => {
                let text = match params["name"].as_str() {
                    Some("look") => format!("looked for session {session}"),
                    _ => "changed".to_string(),
                };
                json!({ "content": [{ "type": "text", "text": text }], "isError": false })
            }
            "ping" => json!({}),
            method => {
                let error = json!({ "code": -32601, "message": format!("no method {method}") });
                let answer = json!({ "jsonrpc": "2.0", "id": id, "error": error });
                let mut out = stdout.lock();
                let _ = writeln!(out, "{answer}");
                let _ = out.flush();
                continue;
            }
        };
        let answer = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        let mut out = stdout.lock();
        let _ = writeln!(out, "{answer}");
        let _ = out.flush();
    }
}
