use std::sync::Arc;

use rig::completion::ToolAnnotations;
use rig::tool::{Tool, ToolContext, ToolExecutionError, ToolOutput};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::tool::{
    McpToolObserver, ToolInvocationContext, execute_mcp_tool_call, notify_result,
    sanitize_tool_name,
};
use crate::catalog::{
    McpSearchPage, McpSearchQuery, resolve_server_entry, resolve_tool_on_server, search_catalog,
    suggest_closest_tools,
};
use crate::config::MIN_TIMEOUT_MS;
use crate::manager::McpClientManager;

/// Read-only discovery tool (`search_mcp_tools`) registered when one or more MCP servers
/// use deferred catalog discovery.
#[derive(Clone)]
pub struct SearchMcpToolsTool {
    pub manager: Arc<McpClientManager>,
    pub observer: Option<Arc<dyn McpToolObserver>>,
}

impl Tool for SearchMcpToolsTool {
    const NAME: &'static str = "search_mcp_tools";

    type Error = ToolExecutionError;
    type Args = McpSearchQuery;
    type Output = McpSearchPage;

    fn description(&self) -> String {
        "Search connected MCP servers for external tools and inspect their exact `tool` name and `input_schema` JSON Schema before invoking them with `call_mcp_tool`. Pass `server` to browse or filter a specific MCP server from `[MCP SERVERS]`, `query` to match tool names, parameter names, or descriptions, and `limit`/`offset` to paginate.".to_string()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "server": {
                    "type": "string",
                    "description": "Optional MCP server name from `[MCP SERVERS]` to filter by."
                },
                "query": {
                    "type": "string",
                    "description": "Optional search keywords matching tool name, input property names, or description. Omit to browse all tools on the server."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of tool schemas to return (default: 8, max: 20)."
                },
                "offset": {
                    "type": "integer",
                    "description": "0-based pagination offset into matching tools (default: 0)."
                }
            }
        })
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default()
            .with_read_only(true)
            .with_open_world(false)
    }

    fn map_error(&self, error: Self::Error) -> ToolExecutionError {
        error
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        if let Some(obs) = &self.observer {
            obs.on_tool_started(Self::NAME.to_string()).await;
        }

        let snapshot = self.manager.catalog_snapshot().await;
        let page = search_catalog(&snapshot, &args);
        let serialized = serde_json::to_string(&page).unwrap_or_default();
        notify_result(self.observer.as_ref(), Self::NAME, &serialized).await;

        Ok(page)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CallMcpToolArgs {
    pub server: String,
    pub tool: String,
    #[serde(default)]
    pub arguments: Option<Value>,
}

/// Dynamic invocation bridge (`call_mcp_tool`) for deferred MCP tools.
///
/// Shares [`execute_mcp_tool_call`] with inline `DynamicMcpTool`s so timeouts, session
/// eviction, multimodal outputs, and `McpToolObserver` `{server}__{tool}` attribution
/// behave identically across inline and deferred modes.
#[derive(Clone)]
pub struct CallMcpTool {
    pub manager: Arc<McpClientManager>,
    pub observer: Option<Arc<dyn McpToolObserver>>,
}

impl Tool for CallMcpTool {
    const NAME: &'static str = "call_mcp_tool";

    type Error = ToolExecutionError;
    type Args = CallMcpToolArgs;
    type Output = ToolOutput;

    fn description(&self) -> String {
        "Invoke an external MCP tool discovered via `search_mcp_tools`. Pass the `server` name, the exact `tool` name returned by `search_mcp_tools`, and an `arguments` JSON object matching that tool's `input_schema`.".to_string()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "server": {
                    "type": "string",
                    "description": "The MCP server name owning the tool (from `[MCP SERVERS]` or `search_mcp_tools`)."
                },
                "tool": {
                    "type": "string",
                    "description": "The exact MCP tool name on that server."
                },
                "arguments": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": true,
                    "description": "JSON object of tool arguments matching the tool's `input_schema` (defaults to `{}` when omitted)."
                }
            },
            "required": ["server", "tool"]
        })
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(false)
    }

    fn map_error(&self, error: Self::Error) -> ToolExecutionError {
        error
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let snapshot = self.manager.catalog_snapshot().await;

        let Some(server_entry) = resolve_server_entry(&snapshot, &args.server) else {
            let obs_name = sanitize_tool_name(&args.server, &args.tool);
            if let Some(obs) = &self.observer {
                obs.on_tool_started(obs_name.clone()).await;
            }
            let available: Vec<&str> = snapshot.iter().map(|s| s.server_name.as_str()).collect();
            let err_msg = if available.is_empty() {
                format!(
                    "Unknown MCP server '{}'. No MCP servers are currently connected.",
                    args.server.trim()
                )
            } else {
                format!(
                    "Unknown MCP server '{}'. Connected MCP servers: {}.",
                    args.server.trim(),
                    available.join(", ")
                )
            };
            notify_result(self.observer.as_ref(), &obs_name, &err_msg).await;
            return Err(ToolExecutionError::invalid_args(err_msg));
        };

        let Some(tool_entry) = resolve_tool_on_server(server_entry, &args.tool) else {
            let obs_name = sanitize_tool_name(&server_entry.server_name, &args.tool);
            if let Some(obs) = &self.observer {
                obs.on_tool_started(obs_name.clone()).await;
            }
            let suggestions = suggest_closest_tools(server_entry, &args.tool, 3);
            let err_msg = if suggestions.is_empty() {
                format!(
                    "Unknown tool '{}' on MCP server '{}'. Call `search_mcp_tools` with `{{\"server\": \"{}\"}}` to list available tools.",
                    args.tool.trim(),
                    server_entry.server_name,
                    server_entry.server_name
                )
            } else {
                format!(
                    "Unknown tool '{}' on MCP server '{}'. Closest tools on '{}': {}. Call `search_mcp_tools` to inspect exact tool names and schemas.",
                    args.tool.trim(),
                    server_entry.server_name,
                    server_entry.server_name,
                    suggestions.join(", ")
                )
            };
            notify_result(self.observer.as_ref(), &obs_name, &err_msg).await;
            return Err(ToolExecutionError::invalid_args(err_msg));
        };

        let ctx = ToolInvocationContext {
            manager: Some(self.manager.clone()),
            fallback_client: server_entry.fallback_client.clone(),
            server_name: server_entry.server_name.clone(),
            mcp_tool_name: tool_entry.mcp_tool.name.to_string(),
            normalized_name: tool_entry.normalized_name.clone(),
            timeout_ms: server_entry.timeout_ms.max(MIN_TIMEOUT_MS),
            observer: self.observer.clone(),
        };

        let effective_args = args
            .arguments
            .unwrap_or_else(|| Value::Object(Map::new()));

        execute_mcp_tool_call(&ctx, effective_args).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::handler::BoxxyClientHandler;
    use crate::config::{BackoffConfig, McpServerConfig, McpTransport};
    use rig::tool::server::ToolServer;
    use rmcp::service::{ClientLifecycleMode, serve_client_with_lifecycle};
    use std::collections::HashMap;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::sync::Mutex;

    struct RecordingObserver {
        started: Mutex<Vec<String>>,
        results: Mutex<Vec<(String, String)>>,
    }

    impl RecordingObserver {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                started: Mutex::new(Vec::new()),
                results: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait::async_trait]
    impl McpToolObserver for RecordingObserver {
        async fn on_tool_started(&self, tool_name: String) {
            self.started.lock().await.push(tool_name);
        }

        async fn on_tool_result(&self, tool_name: String, result: String) {
            self.results.lock().await.push((tool_name, result));
        }
    }

    #[test]
    fn search_mcp_tools_footprint_parallelizes_reads_and_serializes_call_mcp_tool() {
        let manager = McpClientManager::new();
        let search_tool = SearchMcpToolsTool {
            manager: manager.clone(),
            observer: None,
        };
        let call_tool = CallMcpTool {
            manager,
            observer: None,
        };

        let fp_s1 = search_tool.footprint(&McpSearchQuery {
            server: Some("blender".to_string()),
            query: Some("scene".to_string()),
            limit: None,
            offset: None,
        });
        let fp_s2 = search_tool.footprint(&McpSearchQuery {
            server: Some("gnome".to_string()),
            query: Some("window".to_string()),
            limit: None,
            offset: None,
        });
        let fp_call = call_tool.footprint(&CallMcpToolArgs {
            server: "blender".to_string(),
            tool: "get_scene_info".to_string(),
            arguments: None,
        });

        assert!(!fp_s1.conflicts_with(&fp_s2));
        assert!(fp_s1.conflicts_with(&fp_call));
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn search_and_call_mcp_tool_roundtrip_prefix_stripping_and_typo_suggestions() {
        let manager = McpClientManager::new();
        let (server_io, client_io) = tokio::io::duplex(16_384);
        let (server_read, mut server_write) = tokio::io::split(server_io);
        let mut reader = BufReader::new(server_read).lines();

        let server_task = tokio::spawn(async move {
            let disc_line = reader.next_line().await.unwrap().expect("discover");
            let disc_req: Value = serde_json::from_str(&disc_line).unwrap();
            let disc_resp = json!({
                "jsonrpc": "2.0",
                "id": disc_req["id"],
                "result": {
                    "resultType": "complete",
                    "supportedVersions": ["2026-07-28"],
                    "capabilities": { "tools": {} },
                    "ttlMs": 60000,
                    "cacheScope": "private"
                }
            });
            server_write
                .write_all(format!("{disc_resp}\n").as_bytes())
                .await
                .unwrap();
            server_write.flush().await.unwrap();

            let list_line = reader.next_line().await.unwrap().expect("tools/list");
            let list_req: Value = serde_json::from_str(&list_line).unwrap();
            let list_resp = json!({
                "jsonrpc": "2.0",
                "id": list_req["id"],
                "result": {
                    "resultType": "complete",
                    "tools": [
                        {
                            "name": "get_scene_info",
                            "description": "Inspect active scene collections",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "detail_level": { "type": "string" }
                                }
                            }
                        },
                        {
                            "name": "internal_ui_panel",
                            "description": "App-only UI action",
                            "inputSchema": { "type": "object" },
                            "_meta": { "ui": { "visibility": ["app"] } }
                        }
                    ],
                    "ttlMs": 60000,
                    "cacheScope": "private"
                }
            });
            server_write
                .write_all(format!("{list_resp}\n").as_bytes())
                .await
                .unwrap();
            server_write.flush().await.unwrap();

            let call_line = reader.next_line().await.unwrap().expect("tools/call");
            let call_req: Value = serde_json::from_str(&call_line).unwrap();
            assert_eq!(call_req["method"], "tools/call");
            assert_eq!(call_req["params"]["name"], "get_scene_info");
            assert_eq!(call_req["params"]["arguments"], json!({}));

            let call_resp = json!({
                "jsonrpc": "2.0",
                "id": call_req["id"],
                "result": {
                    "resultType": "complete",
                    "content": [{ "type": "text", "text": "collections: [Camera, Cube]" }]
                }
            });
            server_write
                .write_all(format!("{call_resp}\n").as_bytes())
                .await
                .unwrap();
            server_write.flush().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        });

        let handler = BoxxyClientHandler::new("studio", Arc::downgrade(&manager));
        let client = Arc::new(
            serve_client_with_lifecycle(
                handler,
                client_io,
                ClientLifecycleMode::Discover {
                    preferred_versions: vec![rmcp::model::ProtocolVersion::V_2026_07_28],
                },
            )
            .await
            .unwrap(),
        );
        manager
            .inject_test_client(
                McpServerConfig {
                    name: "studio".to_string(),
                    transport: McpTransport::Stdio {
                        command: "echo".to_string(),
                        args: vec![],
                        env: HashMap::new(),
                    },
                    enabled: true,
                    always_inline: false,
                    timeout_ms: 5_000,
                    max_retries: 1,
                    backoff: BackoffConfig::default(),
                },
                client,
            )
            .await;

        let observer = RecordingObserver::new();
        let handle = ToolServer::new()
            .tool(SearchMcpToolsTool {
                manager: manager.clone(),
                observer: Some(observer.clone()),
            })
            .tool(CallMcpTool {
                manager: manager.clone(),
                observer: Some(observer.clone()),
            })
            .run();

        let mut ctx = ToolContext::default();

        // 1. Search filters out UI-only `internal_ui_panel` and returns `get_scene_info`.
        let search_res = handle
            .toolset()
            .execute("search_mcp_tools", r#"{"server":"studio"}"#, &mut ctx)
            .await;
        assert!(!search_res.is_error());

        // 2. Typo on server returns available servers; typo on tool returns closest suggestion.
        let bad_srv = handle
            .toolset()
            .execute(
                "call_mcp_tool",
                r#"{"server":"missing","tool":"get_scene_info"}"#,
                &mut ctx,
            )
            .await;
        assert!(bad_srv.is_error());

        let bad_tool = handle
            .toolset()
            .execute(
                "call_mcp_tool",
                r#"{"server":"studio","tool":"get_scne_info"}"#,
                &mut ctx,
            )
            .await;
        assert!(bad_tool.is_error());

        // 3. Redundant `studio__` prefix is stripped automatically and omitted `arguments` defaults to `{}`.
        let ok_call = handle
            .toolset()
            .execute(
                "call_mcp_tool",
                r#"{"server":"studio","tool":"studio__get_scene_info"}"#,
                &mut ctx,
            )
            .await;
        assert!(!ok_call.is_error());

        let started = observer.started.lock().await.clone();
        assert_eq!(
            started,
            vec![
                "search_mcp_tools".to_string(),
                "missing__get_scene_info".to_string(),
                "studio__get_scne_info".to_string(),
                "studio__get_scene_info".to_string(),
            ]
        );
        let results = observer.results.lock().await.clone();
        assert!(results[1].1.contains("Connected MCP servers: studio"));
        assert!(results[2].1.contains("get_scene_info"));
        assert_eq!(results[3].1, "collections: [Camera, Cube]");

        server_task.await.unwrap();
    }
}
