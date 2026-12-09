//! E2E Workflow: Adaptive Inline vs. Deferred MCP Tool Discovery (`[MCP SERVERS]`,
//! `always_inline` pinning, MCP Apps `_meta.ui.visibility` filtering, `search_mcp_tools`,
//! and `call_mcp_tool` round-trip execution).

use boxxy_claw_protocol::{TraceCategory, TurnTraceItem};
use boxxy_mcp::config::{BackoffConfig, McpServerConfig, McpTransport};
use boxxy_preferences::Settings;
use scenario_runner::{MockStep, TestWorkspace};
use serde_json::{Value, json};
use serial_test::serial;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const TIMEOUT: Duration = Duration::from_secs(5);

struct MockHttpMcpServer {
    url: String,
    tools: Arc<parking_lot::RwLock<Vec<Value>>>,
    task: JoinHandle<()>,
}

impl MockHttpMcpServer {
    async fn start(tools_payload: Vec<Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock MCP listener");
        let addr = listener.local_addr().expect("mock MCP local_addr");
        let tools = Arc::new(parking_lot::RwLock::new(tools_payload));
        let tools_bg = Arc::clone(&tools);

        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let tools_conn = Arc::clone(&tools_bg);
                tokio::spawn(async move {
                    let snapshot = tools_conn.read().clone();
                    let _ = handle_mcp_http_request(stream, &snapshot).await;
                });
            }
        });

        Self {
            url: format!("http://{addr}/mcp"),
            tools,
            task,
        }
    }

    fn push_tool(&self, tool: Value) {
        self.tools.write().push(tool);
    }
}

impl Drop for MockHttpMcpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle_mcp_http_request(mut stream: TcpStream, tools: &[Value]) -> anyhow::Result<()> {
    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0_u8; 4096];
    let header_end;
    let mut content_len = 0usize;

    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            let hdr_str = String::from_utf8_lossy(&buf[..header_end]);
            for line in hdr_str.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
            break;
        }
    }

    let body_start = header_end + 4;
    while buf.len() < body_start + content_len {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let req_line = String::from_utf8_lossy(&buf[..header_end])
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    if req_line.starts_with("DELETE ") {
        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(resp.as_bytes()).await?;
        return Ok(());
    }

    let slice_end = (body_start + content_len).min(buf.len());
    let rpc: Value = serde_json::from_slice(&buf[body_start..slice_end]).unwrap_or_default();
    let method = rpc.get("method").and_then(Value::as_str).unwrap_or("");
    let id = rpc.get("id").cloned().unwrap_or(Value::Null);

    let payload = match method {
        "server/discover" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "resultType": "complete",
                "supportedVersions": ["2026-07-28"],
                "capabilities": { "tools": {} },
                "ttlMs": 60000,
                "cacheScope": "private"
            }
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "resultType": "complete",
                "tools": tools,
                "ttlMs": 60000,
                "cacheScope": "private"
            }
        }),
        "tools/call" => {
            let name = rpc["params"]["name"].as_str().unwrap_or("unknown");
            let args = &rpc["params"]["arguments"];
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "resultType": "complete",
                    "content": [{
                        "type": "text",
                        "text": format!("executed:{name}:{args}")
                    }]
                }
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
    }
    .to_string();

    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

fn http_server_cfg(name: &str, url: &str, always_inline: bool) -> McpServerConfig {
    McpServerConfig {
        name: name.to_string(),
        transport: McpTransport::Http {
            url: url.to_string(),
            headers: HashMap::new(),
            streamable: true,
        },
        enabled: true,
        always_inline,
        timeout_ms: 5_000,
        max_retries: 1,
        backoff: BackoffConfig::default(),
    }
}

#[tokio::test]
#[serial(boxxy_e2e)]
#[allow(clippy::too_many_lines)]
async fn mcp_adaptive_inline_and_deferred_catalog_discovery_workflow() {
    let mut ws = TestWorkspace::new().await.expect("workspace");

    let docs_srv = MockHttpMcpServer::start(vec![json!({
        "name": "lookup_reference",
        "description": "Look up concise API reference entry",
        "inputSchema": {
            "type": "object",
            "properties": { "topic": { "type": "string" } },
            "required": ["topic"]
        }
    })])
    .await;

    // --- Phase 1: Small setup (1 tool <= 8) attaches inline with zero meta-tool overhead ---
    Settings::update(|s| {
        s.mcp_servers = vec![http_server_cfg("docs_srv", &docs_srv.url, false)];
    });

    let mut pane = ws.spawn_pane("pane-mcp-1", 0).await.expect("spawn pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");

    ws.llm.push_steps([
        MockStep::tool_call(
            "docs_srv__lookup_reference",
            &json!({ "topic": "grid_layout" }),
        ),
        MockStep::text("Looked up grid_layout directly via inline MCP tool."),
    ]);

    pane.send_query("Check grid_layout in docs.")
        .await
        .expect("send turn 1");
    let (reply_1, _trace_1) = pane.wait_for_diagnosis(TIMEOUT).await.expect("turn 1");
    assert!(reply_1.contains("inline MCP tool"));

    let reqs_phase1 = ws.llm.main_requests();
    assert_eq!(reqs_phase1.len(), 2);
    let p1_tools = reqs_phase1[0].tool_names();
    assert!(p1_tools.contains(&"docs_srv__lookup_reference".to_string()));
    assert!(!p1_tools.contains(&"search_mcp_tools".to_string()));
    assert!(!p1_tools.contains(&"call_mcp_tool".to_string()));
    assert!(!reqs_phase1[0].system_prompt_text().contains("[MCP SERVERS]"));

    // --- Phase 2: Add a bulky 10-tool MCP server (+ 1 UI-only excluded tool) while pinning `docs_srv` ---
    let mut studio_tools: Vec<Value> = (1..=9)
        .map(|idx| {
            json!({
                "name": format!("scene_helper_{idx}"),
                "description": format!("Auxiliary scene operation {idx}"),
                "inputSchema": {
                    "type": "object",
                    "properties": { "node": { "type": "string" } }
                }
            })
        })
        .collect();
    studio_tools.push(json!({
        "name": "render_mesh_preview",
        "description": "Render shaded wireframe preview of a mesh asset",
        "inputSchema": {
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "mesh_name": { "type": "string" },
                "samples": { "type": "integer" }
            },
            "required": ["mesh_name"]
        }
    }));
    // UI-only MCP Apps tool must be excluded from model count, search, and invocation.
    studio_tools.push(json!({
        "name": "internal_viewport_overlay",
        "description": "App-only viewport chrome toggle",
        "inputSchema": { "type": "object" },
        "_meta": { "ui": { "visibility": ["app"] } }
    }));

    let studio_srv = MockHttpMcpServer::start(studio_tools).await;

    Settings::update(|s| {
        s.mcp_servers = vec![
            http_server_cfg("docs_srv", &docs_srv.url, true),
            http_server_cfg("scene_studio", &studio_srv.url, false),
        ];
    });

    ws.llm.push_steps([
        MockStep::tool_call(
            "search_mcp_tools",
            &json!({
                "server": "scene_studio",
                "query": "wireframe mesh_name"
            }),
        ),
        MockStep::tool_call(
            "call_mcp_tool",
            &json!({
                "server": "scene_studio",
                "tool": "render_mesh_preview",
                "arguments": {
                    "mesh_name": "gear_assembly",
                    "samples": 32
                }
            }),
        ),
        MockStep::text("Rendered gear_assembly wireframe preview via deferred MCP discovery."),
    ]);

    pane.send_query("Render a 32-sample wireframe preview of gear_assembly.")
        .await
        .expect("send turn 2");
    let (reply_2, trace_2) = pane.wait_for_diagnosis(TIMEOUT).await.expect("turn 2");
    assert!(reply_2.contains("gear_assembly"));

    // Verify TurnTraceItem attribution for both `search_mcp_tools` and `scene_studio__render_mesh_preview`.
    assert!(
        trace_2.iter().any(|item| matches!(
            item,
            TurnTraceItem::Tool {
                tool_name,
                category: TraceCategory::Search,
                label,
                failed: false,
                ..
            } if tool_name == "search_mcp_tools" && label == "Searched MCP tools"
        )),
        "expected Searched MCP tools trace item, got: {trace_2:?}"
    );
    assert!(
        trace_2.iter().any(|item| matches!(
            item,
            TurnTraceItem::Tool {
                tool_name,
                failed: false,
                ..
            } if tool_name == "scene_studio__render_mesh_preview"
        )),
        "expected real server__tool attribution on call_mcp_tool trace item, got: {trace_2:?}"
    );

    let all_reqs = ws.llm.main_requests();
    assert_eq!(all_reqs.len(), 5);
    let p2_first = &all_reqs[2];
    let p2_tools = p2_first.tool_names();

    // Pinned `always_inline` server stays inline; bulky `scene_studio` tools are deferred!
    assert!(p2_tools.contains(&"docs_srv__lookup_reference".to_string()));
    assert!(p2_tools.contains(&"search_mcp_tools".to_string()));
    assert!(p2_tools.contains(&"call_mcp_tool".to_string()));
    assert!(!p2_tools.contains(&"scene_studio__render_mesh_preview".to_string()));
    assert!(!p2_tools.contains(&"scene_studio__scene_helper_1".to_string()));

    let p2_sys = p2_first.system_prompt_text();
    assert!(
        p2_sys.contains("[MCP SERVERS]")
            && p2_sys.contains("- scene_studio (10 tools)")
            && !p2_sys.contains("- docs_srv"),
        "deferred [MCP SERVERS] block must list scene_studio with 10 model-visible tools and omit pinned docs_srv:\n{p2_sys}"
    );

    // Step 2 of Turn 2 received the normalized JSON schema from `search_mcp_tools`, and Step 3
    // received the `call_mcp_tool` output from `scene_studio`.
    assert!(all_reqs[3].conversation_text().contains("render_mesh_preview"));
    assert!(
        all_reqs[4]
            .conversation_text()
            .contains("executed:render_mesh_preview:")
    );

    // --- Phase 3: Server mutates its tool catalog (`notifications/tools/list_changed`) with zero Settings change ---
    studio_srv.push_tool(json!({
        "name": "bake_lightmap",
        "description": "Bake ambient occlusion lightmap",
        "inputSchema": { "type": "object", "properties": {} }
    }));
    boxxy_mcp::manager::global_manager()
        .await
        .invalidate_tool_cache("scene_studio")
        .await;

    ws.llm
        .push_step(MockStep::text("Verified updated 11-tool studio catalog."));
    pane.send_query("Confirm studio status.")
        .await
        .expect("send turn 3");
    let (reply_3, _) = pane.wait_for_diagnosis(TIMEOUT).await.expect("turn 3");
    assert!(reply_3.contains("11-tool"));

    let final_reqs = ws.llm.main_requests();
    assert_eq!(final_reqs.len(), 6);
    assert!(
        final_reqs[5]
            .system_prompt_text()
            .contains("- scene_studio (11 tools)"),
        "ClawAgent::matches_config must hot-swap when MCP catalog fingerprint is invalidated:\n{}",
        final_reqs[5].system_prompt_text()
    );

    ws.teardown().await;
}
