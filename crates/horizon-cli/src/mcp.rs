//! `horizon mcp board --dir <dir>` and `horizon mcp wiki --dir <dir>`: the
//! board, or the wiki, of the project `dir` is in, as an MCP server over
//! standard input and output, for an agent session a client names it for
//! (`docs/agent-sessions-on-demand-design.md`). A board comment's author
//! is the session in `HORIZON_SESSION_ID`, which the agent sets for the
//! servers it starts.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use horizon_board::Store;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;

const USAGE: &str = "usage: horizon mcp board|wiki --dir <dir>";

/// Runs `horizon mcp ...` when `args` names it; `None` otherwise.
pub fn try_run(args: &[String], stderr: &mut impl Write) -> Option<u8> {
    if args.first().map(String::as_str) != Some("mcp") {
        return None;
    }
    let (server, dir) = match &args[1..] {
        [server, flag, dir] if flag == "--dir" => (server.as_str(), PathBuf::from(dir)),
        _ => {
            let _ = writeln!(stderr, "{USAGE}");
            return Some(2);
        }
    };
    // A directory with no board or wiki (outside a git repository) gets a
    // server that offers no tools, so a session there still starts.
    match server {
        "board" => {
            let socket =
                crate::cli::resolve_socket_path(None, std::env::var("HORIZON_SOCKET").ok());
            let store = crate::board::through::store_for(&dir, &socket).ok();
            let author = std::env::var("HORIZON_SESSION_ID")
                .map(|id| format!("session:{id}"))
                .unwrap_or_else(|_| "agent".to_string());
            Some(serve(BoardServer { store, author }, stderr))
        }
        "wiki" => {
            let store = horizon_wiki::Store::for_dir(&dir);
            // Where its threads' agent sessions are to work.
            if let (Some(store), Some(root)) = (&store, horizon_project::project_root(&dir)) {
                let _ = store.remember_project(&root);
            }
            Some(serve(WikiServer { store }, stderr))
        }
        _ => {
            let _ = writeln!(stderr, "{USAGE}");
            Some(2)
        }
    }
}

/// Serves `server` over standard input and output until the client goes.
fn serve(server: impl ServerHandler, stderr: &mut impl Write) -> u8 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(stderr, "error: {error}");
            return 1;
        }
    };
    let served = runtime.block_on(async {
        let running = server
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|error| error.to_string())?;
        running.waiting().await.map_err(|error| error.to_string())
    });
    match served {
        Ok(_) => 0,
        Err(error) => {
            let _ = writeln!(stderr, "error: {error}");
            1
        }
    }
}

struct WikiServer {
    store: Option<horizon_wiki::Store>,
}

impl ServerHandler for WikiServer {
    fn get_info(&self) -> InitializeResult {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "horizon-wiki",
                env!("CARGO_PKG_VERSION"),
            ))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if self.store.is_none() {
            return Ok(ListToolsResult::with_all_items(Vec::new()));
        }
        let object = |value: Value| match value {
            Value::Object(object) => object,
            _ => Default::default(),
        };
        Ok(ListToolsResult::with_all_items(
            horizon_wiki::agent::tool_definitions()
                .into_iter()
                .map(|tool| {
                    let mut output = object(tool.output_schema);
                    output
                        .entry("title")
                        .or_insert_with(|| Value::String(tool.output_type.to_string()));
                    let read_only = matches!(tool.id, "wiki_list" | "wiki_read");
                    Tool::new(
                        tool.id,
                        tool.description,
                        Arc::new(object(tool.input_schema)),
                    )
                    .with_title(tool.title)
                    .with_raw_output_schema(Arc::new(output))
                    .annotate(ToolAnnotations::new().read_only(read_only))
                })
                .collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let input = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let result = match &self.store {
            Some(store) => horizon_wiki::agent::run_tool(store, &request.name, &input),
            None => Err("this session's directory has no wiki".to_string()),
        };
        Ok(match result {
            Ok(value) => CallToolResult::structured(value),
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        }
        .into())
    }
}

struct BoardServer {
    store: Option<Store>,
    author: String,
}

impl ServerHandler for BoardServer {
    fn get_info(&self) -> InitializeResult {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "horizon-board",
                env!("CARGO_PKG_VERSION"),
            ))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if self.store.is_none() {
            return Ok(ListToolsResult::with_all_items(Vec::new()));
        }
        Ok(ListToolsResult::with_all_items(
            horizon_board::tools::tools()
                .into_iter()
                .map(|tool| {
                    let schema = match tool.input_schema {
                        Value::Object(schema) => schema,
                        _ => Default::default(),
                    };
                    Tool::new(tool.name, tool.description, Arc::new(schema))
                        .with_title(tool.title)
                        .annotate(ToolAnnotations::new().read_only(tool.read_only))
                })
                .collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let input = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let result = match &self.store {
            Some(store) => {
                horizon_board::tools::call(store, &self.author, &request.name, &input).await
            }
            None => Err("this session's directory has no board".to_string()),
        };
        Ok(match result {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(value.to_string())]),
            Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The board's tools as an agent's MCP client sees them, over an
    /// in-memory pipe: listed with which only reads, and an empty board
    /// read as an empty list.
    #[tokio::test]
    async fn an_agent_sees_the_boards_tools_and_reads_the_board() {
        let dir = tempfile::tempdir().unwrap();
        let server = BoardServer {
            store: Some(Store::own(dir.path().join("events.jsonl"))),
            author: "agent".into(),
        };
        let (client_side, server_side) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let running = server.serve(server_side).await.unwrap();
            let _ = running.waiting().await;
        });
        let client = ().serve(client_side).await.unwrap();
        let tools = client.list_all_tools().await.unwrap();
        let read_only: Vec<_> = tools
            .iter()
            .map(|tool| {
                let hint = tool.annotations.as_ref().and_then(|a| a.read_only_hint);
                (tool.name.to_string(), hint)
            })
            .collect();
        assert_eq!(
            read_only,
            [
                ("board_read".to_string(), Some(true)),
                ("board_comment".to_string(), Some(false)),
                ("board_update".to_string(), Some(false)),
            ]
        );
        let result = client
            .call_tool(CallToolRequestParams::new("board_read"))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(false));
        assert_eq!(result.content[0].as_text().unwrap().text, "[]");
    }

    /// Outside a git repository there is no board: the server still serves,
    /// with no tools, so the session it is named for starts.
    #[tokio::test]
    async fn outside_a_repository_the_server_serves_no_tools() {
        let server = BoardServer {
            store: None,
            author: "agent".into(),
        };
        let (client_side, server_side) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let running = server.serve(server_side).await.unwrap();
            let _ = running.waiting().await;
        });
        let client = ().serve(client_side).await.unwrap();
        assert!(client.list_all_tools().await.unwrap().is_empty());
    }

    /// The wiki's page tools over MCP: which only read, the result's
    /// schema for the agent's field legend, and a page written then read.
    #[tokio::test]
    async fn an_agent_writes_and_reads_a_wiki_page() {
        let dir = tempfile::tempdir().unwrap();
        let server = WikiServer {
            store: Some(horizon_wiki::Store::at(dir.path())),
        };
        let (client_side, server_side) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let running = server.serve(server_side).await.unwrap();
            let _ = running.waiting().await;
        });
        let client = ().serve(client_side).await.unwrap();
        let tools = client.list_all_tools().await.unwrap();
        let read_only: Vec<_> = (tools.iter())
            .map(|tool| {
                let hint = tool.annotations.as_ref().and_then(|a| a.read_only_hint);
                (tool.name.to_string(), hint)
            })
            .collect();
        assert_eq!(
            read_only,
            [
                ("wiki_list".to_string(), Some(true)),
                ("wiki_read".to_string(), Some(true)),
                ("wiki_write".to_string(), Some(false)),
                ("wiki_edit".to_string(), Some(false)),
            ]
        );
        assert!(tools.iter().all(|tool| {
            (tool.output_schema.as_ref()).is_some_and(|schema| schema.contains_key("title"))
        }));
        let arguments = |value: Value| match value {
            Value::Object(object) => object,
            _ => unreachable!(),
        };
        let written = client
            .call_tool(
                CallToolRequestParams::new("wiki_write").with_arguments(arguments(
                    serde_json::json!({"page": "overview", "text": "---\ntitle: Overview\n---\n\nHello.\n"}),
                )),
            )
            .await
            .unwrap();
        assert_eq!(written.is_error, Some(false), "{written:?}");
        let read = client
            .call_tool(
                CallToolRequestParams::new("wiki_read")
                    .with_arguments(arguments(serde_json::json!({"page": "overview"}))),
            )
            .await
            .unwrap();
        assert!(
            read.structured_content
                .unwrap()
                .to_string()
                .contains("Hello."),
            "the page reads back"
        );
    }
}
