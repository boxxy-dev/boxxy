//! E2E Workflow: Pre-Flight Inline Image Validation & Self-Healing Media/Payload Recovery
//! - Corrupt or non-image inline base64 attachments are omitted pre-flight with a clear text note
//!   instead of masquerading as `image/png` and triggering HTTP 400 provider failures.
//! - Multi-image user bursts hitting `too_many_images` (`at most 1 image`) self-heal via a single
//!   transparent retry (retaining the newest image) and persist the learned cap in `SessionState`
//!   for zero-retry proactive trimming on subsequent turns.
//! - Multi-step MCP screenshot loops hitting HTTP `413 Payload Too Large` mid-turn salvage
//!   completed tool steps & usage, strip the oldest `ToolResultContent::Image` first while keeping
//!   `ToolResult` call-ID pairing and the newest screenshot intact, and complete cleanly.

use base64::Engine as _;
use boxxy_claw_protocol::{ClawEngineEvent, ImageAttachmentMeta};
use boxxy_mcp::config::{BackoffConfig, McpServerConfig, McpTransport};
use boxxy_settings::Settings;
use image::{ImageFormat, Rgb, RgbImage};
use scenario_runner::{MockStep, TestWorkspace};
use serde_json::{Value, json};
use serial_test::serial;
use std::collections::HashMap;
use std::io::Cursor;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const TIMEOUT: Duration = Duration::from_secs(5);

fn encode_synthetic_image(format: ImageFormat, width: u32, height: u32, rgb: [u8; 3]) -> String {
    let img = RgbImage::from_pixel(width, height, Rgb(rgb));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, format)
        .expect("encode synthetic image");
    base64::engine::general_purpose::STANDARD.encode(buf.into_inner())
}

struct MockScreenshotMcpServer {
    url: String,
    task: JoinHandle<()>,
}

impl MockScreenshotMcpServer {
    async fn start(frame_b64: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock screenshot MCP listener");
        let addr = listener.local_addr().expect("local_addr");

        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let frame = frame_b64.clone();
                tokio::spawn(async move {
                    let _ = handle_screenshot_mcp_request(stream, &frame).await;
                });
            }
        });

        Self {
            url: format!("http://{addr}/mcp"),
            task,
        }
    }
}

impl Drop for MockScreenshotMcpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn build_screenshot_rpc_reply(rpc: &Value, frame_b64: &str) -> String {
    let method = rpc.get("method").and_then(Value::as_str).unwrap_or("");
    let id = rpc.get("id").cloned().unwrap_or(Value::Null);
    match method {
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
                "tools": [{
                    "name": "capture_viewport",
                    "description": "Captures a synthetic viewport screenshot.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "frame": { "type": "integer" } },
                        "required": ["frame"]
                    }
                }],
                "ttlMs": 60000,
                "cacheScope": "private"
            }
        }),
        "tools/call" => {
            let frame_idx = rpc["params"]["arguments"]["frame"].as_i64().unwrap_or(0);
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "resultType": "complete",
                    "content": [
                        { "type": "text", "text": format!("Captured synthetic frame {frame_idx}") },
                        { "type": "image", "data": frame_b64, "mimeType": "image/png" }
                    ]
                }
            })
        }
        _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
    }
    .to_string()
}

async fn handle_screenshot_mcp_request(
    mut stream: TcpStream,
    frame_b64: &str,
) -> anyhow::Result<()> {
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
            for line in String::from_utf8_lossy(&buf[..header_end]).lines().skip(1) {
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

    if String::from_utf8_lossy(&buf[..header_end]).starts_with("DELETE ") {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }

    let slice_end = (body_start + content_len).min(buf.len());
    let rpc: Value = serde_json::from_slice(&buf[body_start..slice_end]).unwrap_or_default();
    let payload = build_screenshot_rpc_reply(&rpc, frame_b64);
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn preflight_corrupt_image_guard_and_too_many_images_single_retry_with_learned_session_cap() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut pane = ws
        .spawn_pane("pane-media-cap", 0)
        .await
        .expect("spawn pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");

    let valid_png = encode_synthetic_image(ImageFormat::Png, 4, 4, [30, 140, 220]);
    let valid_webp = encode_synthetic_image(ImageFormat::WebP, 4, 4, [220, 100, 40]);
    let corrupt_b64 = "%%%not-valid-base64-payload%%%".to_string();

    // Turn 1:
    // - Attempt 1 carries 2 valid images (corrupt Image 1 already stripped pre-flight!) and gets 400 `at most 1 image`.
    // - Transparent Retry trims older Image 2 and sends only newest Image 3, succeeding!
    // Turn 2:
    // - Sends 2 valid images; learned session cap (`max_images = 1`) proactively trims to 1 image with ZERO 400 retries!
    ws.llm.push_steps([
        MockStep::http_error(
            400,
            "InvalidRequestError: too_many_images: At most 1 image(s) may be provided in one request.",
        ),
        MockStep::text("Analyzed newest WebP chart after automatic media trim."),
        MockStep::text("Analyzed Turn 2 newest chart on first attempt using learned budget."),
    ]);

    pane.send_query_with_images(
        "Compare [Image 1 · corrupt.png], [Image 2 · first.png], and [Image 3 · latest.webp].",
        vec![corrupt_b64, valid_png.clone(), valid_webp.clone()],
        vec![
            ImageAttachmentMeta {
                token: "[Image 1 · corrupt.png]".to_string(),
                label: "corrupt.png".to_string(),
            },
            ImageAttachmentMeta {
                token: "[Image 2 · first.png]".to_string(),
                label: "first.png".to_string(),
            },
            ImageAttachmentMeta {
                token: "[Image 3 · latest.webp]".to_string(),
                label: "latest.webp".to_string(),
            },
        ],
    )
    .await
    .expect("send turn 1");

    let (reply_1, _) = pane
        .wait_for_diagnosis(TIMEOUT)
        .await
        .expect("turn 1 self-healed diagnosis");
    assert_eq!(
        reply_1,
        "Analyzed newest WebP chart after automatic media trim."
    );

    let reqs_after_t1 = ws.llm.main_requests();
    assert_eq!(reqs_after_t1.len(), 2, "Turn 1 must retry exactly once");

    // Attempt 1 must have omitted corrupt Image 1 pre-flight (sending only the 2 valid images).
    assert_eq!(reqs_after_t1[0].image_part_count(), 2);
    assert!(
        reqs_after_t1[0]
            .conversation_text()
            .contains("[Image 1 omitted: corrupted or unsupported image data]"),
        "corrupt base64 must be replaced pre-flight with omission note"
    );

    // Retry Attempt 2 must have trimmed older Image 2 and kept ONLY newest Image 3 (WebP).
    assert_eq!(reqs_after_t1[1].image_part_count(), 1);
    assert!(
        reqs_after_t1[1]
            .conversation_text()
            .contains("[Earlier attached image omitted to stay within provider media limit]")
    );
    let retry_wire = serde_json::to_string(&reqs_after_t1[1].messages).unwrap();
    assert!(
        retry_wire.contains("data:image/webp;base64,"),
        "newest WebP attachment must be preserved on retry"
    );

    // Turn 2: send 2 valid images; learned cap must trim proactively on the FIRST call (0 retries).
    pane.send_query_with_images(
        "Now inspect [Image 1 · old.png] and [Image 2 · fresh.webp].",
        vec![valid_png, valid_webp],
        vec![
            ImageAttachmentMeta {
                token: "[Image 1 · old.png]".to_string(),
                label: "old.png".to_string(),
            },
            ImageAttachmentMeta {
                token: "[Image 2 · fresh.webp]".to_string(),
                label: "fresh.webp".to_string(),
            },
        ],
    )
    .await
    .expect("send turn 2");

    let (reply_2, _) = pane
        .wait_for_diagnosis(TIMEOUT)
        .await
        .expect("turn 2 diagnosis");
    assert!(reply_2.contains("learned budget"));

    let reqs_after_t2 = ws.llm.main_requests();
    assert_eq!(
        reqs_after_t2.len(),
        3,
        "Turn 2 must succeed in 1 request without triggering another 400 error"
    );
    assert_eq!(reqs_after_t2[2].image_part_count(), 1);

    pane.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn mid_turn_mcp_screenshot_loop_recovers_from_http_413_by_stripping_oldest_tool_image() {
    let mut ws = TestWorkspace::new().await.expect("workspace");

    let frame_b64 = encode_synthetic_image(ImageFormat::Png, 8, 8, [90, 180, 120]);
    let mcp_srv = MockScreenshotMcpServer::start(frame_b64).await;

    {
        let mut settings = (*Settings::load()).clone();
        settings.mcp_servers = vec![McpServerConfig {
            name: "viewport_srv".to_string(),
            transport: McpTransport::Http {
                url: mcp_srv.url.clone(),
                headers: HashMap::new(),
                streamable: true,
            },
            enabled: true,
            always_inline: true,
            timeout_ms: 5_000,
            max_retries: 1,
            backoff: BackoffConfig::default(),
        }];
        settings.save();
        Settings::reload();
    }

    let mut pane = ws.spawn_pane("pane-mcp-413", 0).await.expect("spawn pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");

    // Step 1: call `viewport_srv__capture_viewport({"frame": 1})` (200 tokens)
    // Step 2: call `viewport_srv__capture_viewport({"frame": 2})` (250 tokens)
    // Step 3a: carries 2 screenshot images -> Mock LLM rejects with HTTP 413 Payload Too Large!
    // Step 3b (Transparent Retry): oldest tool image (frame 1) stripped -> carries 1 screenshot (frame 2) -> succeeds (300 tokens)!
    ws.llm.push_steps([
        MockStep::tool_call("viewport_srv__capture_viewport", &json!({ "frame": 1 }))
            .with_usage(150, 50),
        MockStep::tool_call("viewport_srv__capture_viewport", &json!({ "frame": 2 }))
            .with_usage(200, 50),
        MockStep::http_error(413, "Request Entity Too Large"),
        MockStep::text("Viewport comparison complete from latest frame.").with_usage(240, 60),
    ]);

    pane.send_query("Capture frames 1 and 2 and compare them.")
        .await
        .expect("send mcp screenshot turn");

    let (reply, _) = pane
        .wait_for_diagnosis(TIMEOUT)
        .await
        .expect("self-healed 413 diagnosis");
    assert_eq!(reply, "Viewport comparison complete from latest frame.");

    let reqs = ws.llm.main_requests();
    assert_eq!(
        reqs.len(),
        4,
        "expected Step 1, Step 2, failed Step 3 (413), and retried Step 3"
    );
    assert_eq!(reqs[1].image_part_count(), 1, "Step 2 has 1 screenshot");
    assert_eq!(
        reqs[2].image_part_count(),
        2,
        "Step 3 initial attempt had 2 screenshots before HTTP 413"
    );
    assert_eq!(
        reqs[3].image_part_count(),
        1,
        "Step 3 retry must strip oldest tool image and retain newest screenshot"
    );
    assert!(
        reqs[3]
            .conversation_text()
            .contains("[Older tool image omitted to stay within provider media limit]"),
        "oldest tool result must retain its call_id wrapper with omission text"
    );
    assert!(
        reqs[3]
            .conversation_text()
            .contains("Captured synthetic frame 1")
            && reqs[3]
                .conversation_text()
                .contains("Captured synthetic frame 2"),
        "both tool results' text outputs must remain intact across mid-turn 413 salvage & retry"
    );

    // Cumulative token accounting must reflect Step 1 (200) + Step 2 (250) + retried Step 3 (300) = 750!
    let latest_total_tokens = pane
        .events_since(0)
        .into_iter()
        .rev()
        .find_map(|ev| match ev {
            ClawEngineEvent::UsageUpdated { total_tokens, .. } => Some(total_tokens),
            _ => None,
        })
        .expect("UsageUpdated emitted");
    assert_eq!(
        latest_total_tokens, 750,
        "salvaged pre-413 steps (450) + post-retry step (300) must sum to 750 without loss or double-counting"
    );

    pane.shutdown().await;
    ws.teardown().await;
}
