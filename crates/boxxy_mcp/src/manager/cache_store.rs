use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rmcp::model::Tool as McpToolDefinition;
use rmcp::service::MAX_CLIENT_CACHE_TTL;
use sha2::{Digest, Sha256};

use super::StdioBinaryStamp;
use crate::config::{McpServerConfig, McpTransport};

/// Maximum staleness window (`24 hours`) for cold-start hydration of a persisted MCP tool
/// catalog before requiring a live handshake on Turn 1.
pub const MAX_PERSISTED_DISCOVERY_AGE_MS: i64 = 24 * 60 * 60 * 1_000;

/// Clock-skew tolerance (`60 seconds`) for `fetched_at_ms` across wall-clock adjustments.
const CLOCK_SKEW_TOLERANCE_MS: i64 = 60_000;

/// Serialized MCP server tool catalog persisted across daemon restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedToolList {
    pub tools_json: String,
    pub fetched_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

/// Optional persistence port allowing `boxxy-agent` to cache MCP tool catalogs in SQLite
/// without introducing any `boxxy-db` or `sqlx` dependency into `boxxy-mcp`.
#[async_trait::async_trait]
pub trait McpCatalogStore: Send + Sync {
    async fn load(&self, server_name: &str, config_fingerprint: &str) -> Option<PersistedToolList>;
    async fn save(&self, server_name: &str, config_fingerprint: &str, entry: PersistedToolList);
    async fn invalidate(&self, server_name: &str);
}

pub(super) enum HydratedPayload {
    Valid {
        tools: Vec<McpToolDefinition>,
        remaining_ttl: Duration,
    },
    Stale,
    Corrupt,
}

pub(super) fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn hash_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Computes a deterministic, secret-free 64-character SHA-256 hex fingerprint over an MCP
/// server's transport identity (`Stdio` command, args, on-disk binary stamp, and sorted env
/// keys + hashed values; or `Http` URL and sorted header keys + hashed values).
///
/// Raw environment values, URLs, and authorization headers are **never** present in the output.
#[must_use]
pub(super) fn compute_config_fingerprint(
    config: &McpServerConfig,
    stdio_stamp: Option<&StdioBinaryStamp>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"boxxy-mcp-catalog-fp-v1\0");
    hash_len_prefixed(&mut hasher, config.name.as_bytes());

    match &config.transport {
        McpTransport::Stdio { command, args, env } => {
            hasher.update(b"stdio\0");
            hash_len_prefixed(&mut hasher, command.trim().as_bytes());

            hasher.update((args.len() as u64).to_le_bytes());
            for arg in args {
                hash_len_prefixed(&mut hasher, arg.as_bytes());
            }

            match stdio_stamp {
                Some(stamp) => {
                    hasher.update([1u8]);
                    hasher.update(stamp.len.to_le_bytes());
                    let (secs, nanos) = stamp
                        .modified
                        .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
                        .map_or((0u64, 0u32), |d| (d.as_secs(), d.subsec_nanos()));
                    hasher.update(secs.to_le_bytes());
                    hasher.update(nanos.to_le_bytes());
                    #[cfg(unix)]
                    hasher.update(stamp.ino.to_le_bytes());
                }
                None => {
                    hasher.update([0u8]);
                }
            }

            let mut pairs: Vec<(&str, &str)> =
                env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            pairs.sort_unstable_by_key(|(k, _)| *k);
            hasher.update((pairs.len() as u64).to_le_bytes());
            for (k, v) in pairs {
                hash_len_prefixed(&mut hasher, k.as_bytes());
                let val_digest = Sha256::digest(v.as_bytes());
                hasher.update(val_digest);
            }
        }
        McpTransport::Http { url, headers, .. } => {
            hasher.update(b"http\0");
            hash_len_prefixed(&mut hasher, url.trim().as_bytes());

            let mut pairs: Vec<(String, &str, &str)> = headers
                .iter()
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), k.as_str(), v.as_str()))
                .collect();
            pairs.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            hasher.update((pairs.len() as u64).to_le_bytes());
            for (canon_key, _, v) in pairs {
                hash_len_prefixed(&mut hasher, canon_key.as_bytes());
                let val_digest = Sha256::digest(v.as_bytes());
                hasher.update(val_digest);
            }
        }
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Computes the secret-free SHA-256 catalog fingerprint for `config`, probing the on-disk
/// executable metadata when `config.transport` is `McpTransport::Stdio`.
#[must_use]
pub fn server_config_fingerprint(config: &McpServerConfig) -> String {
    let stamp = match &config.transport {
        McpTransport::Stdio { command, .. } => StdioBinaryStamp::probe(command),
        McpTransport::Http { .. } => None,
    };
    compute_config_fingerprint(config, stamp.as_ref())
}

pub(super) fn validate_and_parse_persisted(
    entry: &PersistedToolList,
    now_ms: i64,
) -> HydratedPayload {
    if entry.fetched_at_ms > now_ms.saturating_add(CLOCK_SKEW_TOLERANCE_MS) {
        return HydratedPayload::Stale;
    }

    let age_ms = now_ms.saturating_sub(entry.fetched_at_ms).max(0);
    if age_ms >= MAX_PERSISTED_DISCOVERY_AGE_MS {
        return HydratedPayload::Stale;
    }
    let max_age_remaining_ms = MAX_PERSISTED_DISCOVERY_AGE_MS.saturating_sub(age_ms);

    let remaining_ms = match entry.expires_at_ms {
        Some(exp_ms) => {
            if now_ms >= exp_ms {
                return HydratedPayload::Stale;
            }
            (exp_ms - now_ms).min(max_age_remaining_ms)
        }
        None => max_age_remaining_ms,
    };

    let Ok(tools) = serde_json::from_str::<Vec<McpToolDefinition>>(&entry.tools_json) else {
        return HydratedPayload::Corrupt;
    };

    let ttl_ms = u64::try_from(remaining_ms.max(1)).unwrap_or(1);
    let remaining_ttl = Duration::from_millis(ttl_ms).min(MAX_CLIENT_CACHE_TTL);

    HydratedPayload::Valid {
        tools,
        remaining_ttl,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;

    use super::*;
    use crate::config::BackoffConfig;

    fn http_cfg(url: &str, headers: &[(&str, &str)], always_inline: bool) -> McpServerConfig {
        McpServerConfig {
            name: "remote_api".to_string(),
            transport: McpTransport::Http {
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
                streamable: true,
            },
            enabled: true,
            always_inline,
            timeout_ms: 60_000,
            max_retries: 3,
            backoff: BackoffConfig::default(),
        }
    }

    #[test]
    fn config_fingerprint_hashes_secrets_and_is_order_and_policy_invariant() {
        let secret_token = "Bearer sk-synthetic-top-secret-value-998877";
        let cfg_a = http_cfg(
            "https://example.com/mcp",
            &[("Authorization", secret_token), ("X-Workspace", "alpha")],
            false,
        );
        let cfg_b = http_cfg(
            "https://example.com/mcp",
            &[("X-Workspace", "alpha"), ("authorization", secret_token)],
            true,
        );

        let fp_a = compute_config_fingerprint(&cfg_a, None);
        let fp_b = compute_config_fingerprint(&cfg_b, None);

        assert_eq!(fp_a.len(), 64);
        assert!(fp_a.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!fp_a.contains("secret"));
        assert!(!fp_a.contains("example.com"));
        // Header map insertion order, header-name casing, and `always_inline` policy must not alter remote catalog identity.
        assert_eq!(fp_a, fp_b);

        // Rotating the secret value MUST produce a different fingerprint.
        let cfg_rotated = http_cfg(
            "https://example.com/mcp",
            &[
                ("Authorization", "Bearer sk-synthetic-rotated-value-112233"),
                ("X-Workspace", "alpha"),
            ],
            false,
        );
        assert_ne!(fp_a, compute_config_fingerprint(&cfg_rotated, None));
    }

    #[test]
    fn config_fingerprint_tracks_stdio_args_env_and_binary_stamp() {
        let mut env = HashMap::new();
        env.insert("API_TOKEN".to_string(), "tok_synthetic_1".to_string());
        let cfg = McpServerConfig {
            name: "local_tool".to_string(),
            transport: McpTransport::Stdio {
                command: "npx".to_string(),
                args: vec!["-y".to_string(), "@example/mcp-server".to_string()],
                env,
            },
            enabled: true,
            always_inline: false,
            timeout_ms: 30_000,
            max_retries: 2,
            backoff: BackoffConfig::default(),
        };

        let stamp_v1 = StdioBinaryStamp {
            len: 4096,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            #[cfg(unix)]
            ino: 101,
        };
        let stamp_v2 = StdioBinaryStamp {
            len: 8192,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_500)),
            #[cfg(unix)]
            ino: 102,
        };

        let fp_v1 = compute_config_fingerprint(&cfg, Some(&stamp_v1));
        let fp_v2 = compute_config_fingerprint(&cfg, Some(&stamp_v2));
        assert_ne!(
            fp_v1, fp_v2,
            "binary upgrade on disk must rotate fingerprint"
        );
        assert!(!fp_v1.contains("tok_synthetic_1"));
    }

    #[test]
    fn persisted_payload_enforces_ttl_24h_cap_and_preserves_tool_meta() {
        let tools_val = json!([
            {
                "name": "query_docs",
                "description": "Search reference documentation",
                "inputSchema": {
                    "type": "object",
                    "properties": { "q": { "type": "string" } },
                    "required": ["q"]
                },
                "annotations": { "readOnlyHint": true },
                "_meta": { "ui": { "visibility": ["model", "app"] } }
            },
            {
                "name": "hidden_ui_panel",
                "description": "UI-only helper",
                "inputSchema": { "type": "object" },
                "_meta": { "ui": { "visibility": ["app"] } }
            }
        ]);

        let now_ms = 10_000_000_000_i64;
        let valid_entry = PersistedToolList {
            tools_json: tools_val.to_string(),
            fetched_at_ms: now_ms - 5_000,
            expires_at_ms: Some(now_ms + 45_000),
        };

        match validate_and_parse_persisted(&valid_entry, now_ms) {
            HydratedPayload::Valid {
                tools,
                remaining_ttl,
            } => {
                assert_eq!(tools.len(), 2);
                assert_eq!(remaining_ttl, Duration::from_secs(45));
                assert_eq!(
                    tools[0].annotations.as_ref().and_then(|a| a.read_only_hint),
                    Some(true)
                );
                assert!(crate::catalog::is_model_visible_tool(&tools[0]));
                assert!(!crate::catalog::is_model_visible_tool(&tools[1]));
            }
            _ => panic!("expected valid hydrated payload"),
        }

        // Expired `expires_at_ms` -> Stale
        let expired = PersistedToolList {
            tools_json: "[]".to_string(),
            fetched_at_ms: now_ms - 10_000,
            expires_at_ms: Some(now_ms),
        };
        assert!(matches!(
            validate_and_parse_persisted(&expired, now_ms),
            HydratedPayload::Stale
        ));

        // Older than 24h even with `expires_at_ms: None` -> Stale
        let too_old = PersistedToolList {
            tools_json: "[]".to_string(),
            fetched_at_ms: now_ms - MAX_PERSISTED_DISCOVERY_AGE_MS,
            expires_at_ms: None,
        };
        assert!(matches!(
            validate_and_parse_persisted(&too_old, now_ms),
            HydratedPayload::Stale
        ));

        // Corrupt JSON -> Corrupt
        let corrupt = PersistedToolList {
            tools_json: "{not_a_tool_array".to_string(),
            fetched_at_ms: now_ms - 1_000,
            expires_at_ms: None,
        };
        assert!(matches!(
            validate_and_parse_persisted(&corrupt, now_ms),
            HydratedPayload::Corrupt
        ));
    }

    #[derive(Default)]
    struct InMemoryCatalogStore {
        rows: parking_lot::Mutex<HashMap<String, (String, PersistedToolList)>>,
    }

    impl InMemoryCatalogStore {
        fn contains(&self, server_name: &str) -> bool {
            self.rows.lock().contains_key(server_name)
        }
    }

    #[async_trait::async_trait]
    impl McpCatalogStore for InMemoryCatalogStore {
        async fn load(
            &self,
            server_name: &str,
            config_fingerprint: &str,
        ) -> Option<PersistedToolList> {
            self.rows
                .lock()
                .get(server_name)
                .and_then(|(fp, entry)| (fp == config_fingerprint).then(|| entry.clone()))
        }

        async fn save(
            &self,
            server_name: &str,
            config_fingerprint: &str,
            entry: PersistedToolList,
        ) {
            self.rows.lock().insert(
                server_name.to_string(),
                (config_fingerprint.to_string(), entry),
            );
        }

        async fn invalidate(&self, server_name: &str) {
            self.rows.lock().remove(server_name);
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn spawn_controllable_http_mcp(
        tools: Arc<parking_lot::RwLock<Vec<serde_json::Value>>>,
        ttl_ms: Arc<std::sync::atomic::AtomicI64>,
        handshake_delay_ms: Arc<std::sync::atomic::AtomicU64>,
        require_auth: Arc<std::sync::atomic::AtomicBool>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use std::sync::atomic::Ordering;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let tools_c = tools.clone();
                let ttl_c = ttl_ms.clone();
                let delay_c = handshake_delay_ms.clone();
                let auth_c = require_auth.clone();

                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut chunk = [0u8; 2048];
                    let header_end;
                    let mut content_len = 0usize;
                    loop {
                        let Ok(n) = stream.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos;
                            let hdr = String::from_utf8_lossy(&buf[..header_end]);
                            for line in hdr.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                            break;
                        }
                    }
                    let body_start = header_end + 4;
                    while buf.len() < body_start + content_len {
                        let Ok(n) = stream.read(&mut chunk).await else {
                            break;
                        };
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
                        let _ = stream
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    }

                    let delay = delay_c.load(Ordering::SeqCst);
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }

                    if auth_c.load(Ordering::SeqCst) {
                        let _ = stream
                            .write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer realm=\"mcp\", error=\"invalid_token\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }

                    let end = (body_start + content_len).min(buf.len());
                    let rpc: serde_json::Value =
                        serde_json::from_slice(&buf[body_start..end]).unwrap_or_default();
                    let method = rpc.get("method").and_then(|v| v.as_str()).unwrap_or("");
                    let id = rpc.get("id").cloned().unwrap_or(serde_json::Value::Null);
                    let ttl_val = ttl_c.load(Ordering::SeqCst);

                    let payload = match method {
                        "server/discover" => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "resultType": "complete",
                                "supportedVersions": ["2026-07-28"],
                                "capabilities": { "tools": { "listChanged": true } },
                                "ttlMs": 60000,
                                "cacheScope": "private"
                            }
                        }),
                        "tools/list" => {
                            let mut res = json!({
                                "resultType": "complete",
                                "tools": tools_c.read().clone(),
                                "cacheScope": "private"
                            });
                            if ttl_val >= 0 {
                                res["ttlMs"] = json!(ttl_val);
                            }
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": res
                            })
                        }
                        _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
                    }
                    .to_string();

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        (format!("http://{addr}/mcp"), task)
    }

    #[tokio::test]
    async fn cold_start_hydrates_instantly_warms_in_background_and_suppresses_offline_loopback() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
        use std::time::Instant;

        let store = Arc::new(InMemoryCatalogStore::default());
        let tools = Arc::new(parking_lot::RwLock::new(vec![json!({
            "name": "lookup_symbol",
            "description": "Look up symbol definition",
            "inputSchema": {
                "type": "object",
                "properties": { "symbol": { "type": "string" } }
            }
        })]));
        let ttl_ms = Arc::new(AtomicI64::new(60_000));
        let delay_ms = Arc::new(AtomicU64::new(0));
        let require_auth = Arc::new(AtomicBool::new(false));

        let (url, srv_task) = spawn_controllable_http_mcp(
            tools.clone(),
            ttl_ms.clone(),
            delay_ms.clone(),
            require_auth.clone(),
        )
        .await;

        let cfg = McpServerConfig {
            name: "fast_docs".to_string(),
            transport: McpTransport::Http {
                url: url.clone(),
                headers: HashMap::new(),
                streamable: true,
            },
            enabled: true,
            always_inline: false,
            timeout_ms: 5_000,
            max_retries: 1,
            backoff: BackoffConfig::default(),
        };

        // 1. Daemon Run 1: populates `InMemoryCatalogStore`.
        let mgr_run1 = super::super::McpClientManager::new();
        mgr_run1.set_catalog_store(Some(store.clone())).await;
        mgr_run1.update_configs(vec![cfg.clone()]).await;
        let plan_run1 = mgr_run1.build_catalog_plan(None).await;
        assert_eq!(plan_run1.inline_tools.len(), 1);
        assert!(store.contains("fast_docs"));

        // 2. Daemon Run 2 (Cold Start): server now takes 450 ms per RPC, yet `build_catalog_plan`
        //    hydrates from `store` in < 80 ms without blocking Turn 1!
        delay_ms.store(450, Ordering::SeqCst);
        let mgr_run2 = super::super::McpClientManager::new();
        mgr_run2.set_catalog_store(Some(store.clone())).await;
        mgr_run2.update_configs(vec![cfg.clone()]).await;

        let t0 = Instant::now();
        let plan_cold = mgr_run2.build_catalog_plan(None).await;
        let cold_elapsed = t0.elapsed();
        assert_eq!(plan_cold.inline_tools.len(), 1);
        assert_eq!(plan_cold.fingerprint, plan_run1.fingerprint);
        assert_eq!(
            mgr_run2.cached_server_statuses().await,
            vec![("fast_docs".to_string(), true)]
        );
        assert!(
            cold_elapsed < Duration::from_millis(150),
            "Cold start should hydrate without awaiting 450ms+450ms MCP RPCs (elapsed: {cold_elapsed:?})"
        );

        // Background warm-refresh completes and preserves `cached_plan_fingerprint()` when tools match!
        for _ in 0..40 {
            let verified = mgr_run2
                .tool_cache
                .read()
                .await
                .get("fast_docs")
                .is_some_and(|c| !c.hydrated_from_store);
            if verified {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            mgr_run2
                .tool_cache
                .read()
                .await
                .get("fast_docs")
                .is_some_and(|c| !c.hydrated_from_store),
            "background warm refresh should verify live catalog"
        );
        assert_eq!(
            mgr_run2.cached_plan_fingerprint(),
            Some(plan_cold.fingerprint),
            "unchanged live catalog must preserve plan fingerprint without spurious hot-swaps"
        );

        // 3. Offline loopback safety: stop the local TCP server and simulate Daemon Run 3.
        //    Even though `store` still has the persisted entry, `probe_loopback_http_port` fails
        //    and MUST NOT falsely advertise stale tools!
        srv_task.abort();
        let _ = srv_task.await;

        let mgr_run3 = super::super::McpClientManager::new();
        mgr_run3.set_catalog_store(Some(store.clone())).await;
        mgr_run3.update_configs(vec![cfg]).await;

        let plan_offline = mgr_run3.build_catalog_plan(None).await;
        assert!(
            plan_offline.inline_tools.is_empty() && plan_offline.deferred_servers.is_empty(),
            "stopped loopback MCP server must never be falsely advertised from persisted cache"
        );
        assert_eq!(
            mgr_run3.cached_server_statuses().await,
            vec![("fast_docs".to_string(), false)]
        );
    }

    #[tokio::test]
    async fn ttl_zero_bypass_and_invalidation_on_list_changed_config_change_and_401() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

        let store = Arc::new(InMemoryCatalogStore::default());
        let tools = Arc::new(parking_lot::RwLock::new(vec![json!({
            "name": "ephemeral_op",
            "description": "Dynamic operation",
            "inputSchema": { "type": "object" }
        })]));
        let ttl_ms = Arc::new(AtomicI64::new(0));
        let delay_ms = Arc::new(AtomicU64::new(0));
        let require_auth = Arc::new(AtomicBool::new(false));

        let (url, srv_task) = spawn_controllable_http_mcp(
            tools.clone(),
            ttl_ms.clone(),
            delay_ms,
            require_auth.clone(),
        )
        .await;

        let cfg = McpServerConfig {
            name: "dyn_srv".to_string(),
            transport: McpTransport::Http {
                url: url.clone(),
                headers: HashMap::new(),
                streamable: true,
            },
            enabled: true,
            always_inline: false,
            timeout_ms: 5_000,
            max_retries: 1,
            backoff: BackoffConfig::default(),
        };

        let mgr = super::super::McpClientManager::new();
        mgr.set_catalog_store(Some(store.clone())).await;
        mgr.update_configs(vec![cfg.clone()]).await;

        // 1. SEP-2549 `ttlMs: 0` MUST NEVER persist to `McpCatalogStore`.
        let fetched_zero = mgr.get_tools("dyn_srv").await.expect("ttl=0 fetch");
        assert_eq!(fetched_zero.len(), 1);
        assert!(
            !store.contains("dyn_srv"),
            "SEP-2549 ttlMs=0 catalogs must never be persisted"
        );

        // 2. Positive `ttlMs` persists, and `invalidate_tool_cache` (`notifications/tools/list_changed`) purges it.
        ttl_ms.store(60_000, Ordering::SeqCst);
        let _ = mgr.get_tools("dyn_srv").await.expect("ttl=60s fetch");
        assert!(store.contains("dyn_srv"));

        mgr.invalidate_tool_cache("dyn_srv").await;
        assert!(
            !store.contains("dyn_srv"),
            "invalidate_tool_cache must purge persisted store entry"
        );

        // 3. Re-populate with a short 30ms TTL, wait for TTL expiry, then trigger a 401 auth challenge
        //    -> live refresh hits 401, does NOT re-hydrate from store, and purges persisted store entry!
        ttl_ms.store(30, Ordering::SeqCst);
        let _ = mgr.get_tools("dyn_srv").await.expect("repopulate 30ms ttl");
        assert!(store.contains("dyn_srv"));
        tokio::time::sleep(Duration::from_millis(60)).await;
        require_auth.store(true, Ordering::SeqCst);
        assert!(mgr.get_tools("dyn_srv").await.is_none());
        assert!(
            !store.contains("dyn_srv"),
            "401 authorization challenge on TTL refresh must purge persisted store entry"
        );

        // 4. Reset auth, re-populate with 60s TTL, simulate cold restart while server revokes auth (401)
        //    -> cold start hydrates once, then background warm-refresh hits 401 and purges store + tool_cache!
        require_auth.store(false, Ordering::SeqCst);
        ttl_ms.store(60_000, Ordering::SeqCst);
        let mut cfg_v2 = cfg.clone();
        cfg_v2.timeout_ms = 6_000;
        mgr.update_configs(vec![cfg_v2.clone()]).await;
        let _ = mgr.get_tools("dyn_srv").await.expect("repopulate v2");
        assert!(store.contains("dyn_srv"));

        mgr.drop_in_memory_sessions().await;
        require_auth.store(true, Ordering::SeqCst);
        let hydrated_once = mgr
            .get_tools("dyn_srv")
            .await
            .expect("optimistic cold hydration");
        assert_eq!(hydrated_once.len(), 1);
        for _ in 0..40 {
            if !store.contains("dyn_srv") && !mgr.tool_cache.read().await.contains_key("dyn_srv") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !store.contains("dyn_srv") && !mgr.tool_cache.read().await.contains_key("dyn_srv"),
            "background warm connect hitting 401 must purge both persisted store and optimistic tool_cache"
        );

        // 5. Reset auth, re-populate, then remove server in `update_configs` -> purges store entry!
        require_auth.store(false, Ordering::SeqCst);
        cfg_v2.timeout_ms = 7_000;
        mgr.update_configs(vec![cfg_v2]).await;
        let _ = mgr.get_tools("dyn_srv").await.expect("repopulate v3");
        assert!(store.contains("dyn_srv"));

        mgr.update_configs(Vec::new()).await;
        assert!(
            !store.contains("dyn_srv"),
            "removing or disabling a server in update_configs must purge persisted store entry"
        );

        srv_task.abort();
    }
}
