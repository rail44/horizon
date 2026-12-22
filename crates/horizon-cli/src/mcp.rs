//! `horizon mcp board --dir <dir>`, `horizon mcp wiki --dir <dir>`,
//! `horizon mcp flows --dir <dir>` and `horizon mcp ui --dir <dir>`: the
//! board, or the wiki, of the project `dir` is in, the flows to start
//! there, or the surfaces an agent shows, as an MCP server over standard
//! input and output, for an agent session a client names it for
//! (`docs/agent-sessions-on-demand-design.md`). `horizon mcp flows` takes
//! a `--token <token>` too, what the agent extension knows the session by:
//! a flow started tells that session how it goes. A board comment's author
//! is the session in `HORIZON_SESSION_ID`, which the agent sets for the
//! servers it starts.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use horizon_board::Store;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;

const USAGE: &str = "usage: horizon mcp board|wiki|ui --dir <dir>\n\
       horizon mcp flows --dir <dir> [--token <token>]";

/// Runs `horizon mcp ...` when `args` names it; `None` otherwise.
pub fn try_run(args: &[String], stderr: &mut impl Write) -> Option<u8> {
    if args.first().map(String::as_str) != Some("mcp") {
        return None;
    }
    let (server, dir, token) = match &args[1..] {
        [server, flag, dir] if flag == "--dir" => (server.as_str(), PathBuf::from(dir), None),
        [server, flag, dir, also, token]
            if server == "flows" && flag == "--dir" && also == "--token" =>
        {
            (server.as_str(), PathBuf::from(dir), Some(token.clone()))
        }
        _ => return Some(usage(stderr)),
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
        "flows" => Some(serve(
            FlowsServer {
                socket: crate::flows::socket(),
                dir,
                token,
            },
            stderr,
        )),
        horizon_a2ui::tools::SERVER => Some(serve(UiServer::default(), stderr)),
        "wiki" => {
            let store = horizon_wiki::Store::for_dir(&dir);
            // Where its threads' agent sessions are to work.
            if let (Some(store), Some(root)) = (&store, horizon_project::project_root(&dir)) {
                let _ = store.remember_project(&root);
            }
            Some(serve(WikiServer { store }, stderr))
        }
        _ => Some(usage(stderr)),
    }
}

/// Says how to run the servers, and gives the exit code a usage error ends
/// with.
fn usage(stderr: &mut impl Write) -> u8 {
    let _ = writeln!(stderr, "{USAGE}");
    2
}

/// Serves `server` over standard input and output until the client goes.
fn serve(server: impl ServerHandler, stderr: &mut impl Write) -> u8 {
    let served = match crate::block_on(async {
        let running = server
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|error| error.to_string())?;
        running.waiting().await.map_err(|error| error.to_string())
    }) {
        Ok(served) => served,
        Err(error) => return crate::error_exit(stderr, error),
    };
    match served {
        Ok(_) => 0,
        Err(error) => crate::error_exit(stderr, error),
    }
}

struct WikiServer {
    store: Option<horizon_wiki::Store>,
}

/// What this server says of itself to a client: its `name`, this build's
/// version, and that it offers tools.
fn server_info(name: &str) -> InitializeResult {
    InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
        .with_server_info(Implementation::new(name, env!("CARGO_PKG_VERSION")))
}

/// The tools this server offers a session: `tools`, or none when it has
/// nothing to serve.
fn served_tools<T>(store: &Option<T>, tools: impl FnOnce() -> Vec<Tool>) -> ListToolsResult {
    match store {
        Some(_) => ListToolsResult::with_all_items(tools()),
        None => ListToolsResult::with_all_items(Vec::new()),
    }
}

/// `value` as a JSON object, or an empty one: a tool's schema.
fn object(value: Value) -> serde_json::Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Default::default(),
    }
}

/// A tool call's outcome as MCP answers it: `succeeded` with what the tool
/// made, or the failure's message as the call's error.
fn answered(
    result: Result<Value, String>,
    succeeded: impl FnOnce(Value) -> CallToolResult,
) -> CallToolResponse {
    match result {
        Ok(value) => succeeded(value),
        Err(message) => CallToolResult::error(vec![ContentBlock::text(message)]),
    }
    .into()
}

impl ServerHandler for WikiServer {
    fn get_info(&self) -> InitializeResult {
        server_info("horizon-wiki")
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(served_tools(&self.store, || {
            horizon_wiki::agent::tool_definitions()
                .into_iter()
                .map(|tool| {
                    let read_only = tool.read_only;
                    let mut output = object(tool.output_schema);
                    output
                        .entry("title")
                        .or_insert_with(|| Value::String(tool.output_type.to_string()));
                    Tool::new(
                        tool.id,
                        tool.description,
                        Arc::new(object(tool.input_schema)),
                    )
                    .with_title(tool.title)
                    .with_raw_output_schema(Arc::new(output))
                    .annotate(ToolAnnotations::new().read_only(read_only))
                })
                .collect()
        }))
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
        Ok(answered(result, CallToolResult::structured))
    }
}

/// The flows an agent session starts in the directory it works in, through
/// the running Horizon at `socket`.
struct FlowsServer {
    socket: PathBuf,
    dir: PathBuf,
    /// What the agent extension knows the session by.
    token: Option<String>,
}

impl ServerHandler for FlowsServer {
    fn get_info(&self) -> InitializeResult {
        server_info("horizon-flows")
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = (crate::flows::tools().into_iter())
            .map(|(name, title, description, schema, read_only)| {
                Tool::new(name, description, Arc::new(object(schema)))
                    .with_title(title)
                    .annotate(ToolAnnotations::new().read_only(read_only))
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let input = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let (socket, dir, name) = (self.socket.clone(), self.dir.clone(), request.name);
        let token = self.token.clone();
        // (It waits on the running Horizon, off the server's own thread.)
        let result = tokio::task::spawn_blocking(move || {
            crate::flows::call(&socket, &dir, token.as_deref(), &name, &input)
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
        Ok(answered(result, |value| {
            CallToolResult::success(vec![ContentBlock::text(value.to_string())])
        }))
    }
}

/// The surfaces an agent's session shows a person
/// (`docs/a2ui-design.md`). It only checks them: the agent extension draws
/// each from the call the session's record has.
#[derive(Default)]
struct UiServer {
    shown: Mutex<horizon_a2ui::tools::Server>,
}

impl ServerHandler for UiServer {
    fn get_info(&self) -> InitializeResult {
        server_info("horizon-ui")
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = (horizon_a2ui::tools::tools().into_iter())
            .map(|tool| {
                // (Nothing but what a person sees changes, so no client
                // need ask one whether to.)
                Tool::new(
                    tool.name,
                    tool.description,
                    Arc::new(object(tool.input_schema)),
                )
                .with_title(tool.title)
                .annotate(ToolAnnotations::new().read_only(true))
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let input = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let result = shown.call(&request.name, &input).map(Value::String);
        Ok(answered(result, |said| {
            let said = said.as_str().unwrap_or_default();
            CallToolResult::success(vec![ContentBlock::text(said)])
        }))
    }
}

struct BoardServer {
    store: Option<Store>,
    author: String,
}

impl ServerHandler for BoardServer {
    fn get_info(&self) -> InitializeResult {
        server_info("horizon-board")
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(served_tools(&self.store, || {
            horizon_board::tools::tools()
                .into_iter()
                .map(|tool| {
                    let schema = object(tool.input_schema);
                    Tool::new(tool.name, tool.description, Arc::new(schema))
                        .with_title(tool.title)
                        .annotate(ToolAnnotations::new().read_only(tool.read_only))
                })
                .collect()
        }))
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
        Ok(answered(result, |value| {
            CallToolResult::success(vec![ContentBlock::text(value.to_string())])
        }))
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

    /// The flows' tools as an agent's MCP client sees them; with no Horizon
    /// running, a call says it is none to carry it out.
    #[tokio::test]
    async fn an_agent_sees_the_flows_tools_and_is_told_where_no_horizon_runs() {
        let dir = tempfile::tempdir().unwrap();
        let server = FlowsServer {
            socket: dir.path().join("no-horizon.sock"),
            dir: dir.path().to_path_buf(),
            token: None,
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
                ("flow_list".to_string(), Some(true)),
                ("flow_start".to_string(), Some(false)),
                ("flow_status".to_string(), Some(true)),
                ("flow_answer".to_string(), Some(false)),
            ]
        );
        let arguments = serde_json::json!({"flow": "reviewed", "request": "add a flag"});
        let Value::Object(arguments) = arguments else {
            unreachable!()
        };
        let result = client
            .call_tool(CallToolRequestParams::new("flow_start").with_arguments(arguments))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        let said = &result.content[0].as_text().unwrap().text;
        assert!(said.contains("none answers at"), "{said}");
    }

    /// A surface shown and then changed, over MCP; one that is wrong is
    /// answered with what is wrong, as the call's error.
    #[tokio::test]
    async fn an_agent_shows_a_surface_and_is_told_what_is_wrong_with_one() {
        let (client_side, server_side) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let running = UiServer::default().serve(server_side).await.unwrap();
            let _ = running.waiting().await;
        });
        let client = ().serve(client_side).await.unwrap();
        let tools = client.list_all_tools().await.unwrap();
        assert_eq!(tools.len(), 2);
        assert!(tools.iter().all(|tool| {
            (tool.annotations.as_ref()).is_some_and(|hints| hints.read_only_hint == Some(true))
        }));
        let call = async |tool: &'static str, arguments: Value| {
            let Value::Object(arguments) = arguments else {
                unreachable!()
            };
            let call = CallToolRequestParams::new(tool).with_arguments(arguments);
            let result = client.call_tool(call).await.unwrap();
            let said = result.content[0].as_text().unwrap().text.clone();
            (result.is_error, said)
        };
        let text = |component: &str| {
            serde_json::json!({ "surface": "s", "components": [
                { "id": "root", "component": component, "text": { "@path": "/said" } }] })
        };
        let (failed, said) = call("show_ui", text("Txt")).await;
        assert_eq!(failed, Some(true));
        assert!(said.contains("Txt"), "{said}");
        let change = serde_json::json!({ "surface": "s", "data": [
            { "path": "/said", "value": "Hello" }] });
        assert_eq!(call("update_ui", change.clone()).await.0, Some(true));
        assert_eq!(call("show_ui", text("Text")).await.0, Some(false));
        let (failed, said) = call("update_ui", change).await;
        assert_eq!(failed, Some(false), "{said}");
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
