//! SQLite-backed [`McpCatalogStore`] adapter bridging `boxxy-mcp` to `boxxy-db`.

use std::time::{SystemTime, UNIX_EPOCH};

use boxxy_db::Db;
use boxxy_db::store::Store;
use boxxy_mcp::manager::{
    MAX_PERSISTED_DISCOVERY_AGE_MS, McpCatalogStore, PersistedToolList,
};
use log::warn;

/// Persists discovered MCP tool catalogs in `boxxy.db` (`mcp_tool_cache`) so cold daemon
/// startups assemble `ClawAgent` toolsets in `< 1 ms` without blocking Turn 1 on spawning
/// `npx`/`uvx` child processes or remote HTTP `tools/list` handshakes.
#[derive(Clone)]
pub struct DbMcpCatalogStore {
    db: Db,
}

impl DbMcpCatalogStore {
    #[must_use]
    pub const fn new(db: Db) -> Self {
        Self { db }
    }
}

#[async_trait::async_trait]
impl McpCatalogStore for DbMcpCatalogStore {
    async fn load(&self, server_name: &str, config_fingerprint: &str) -> Option<PersistedToolList> {
        let store = Store::new(self.db.pool());
        match store
            .get_mcp_tool_cache(server_name, config_fingerprint)
            .await
        {
            Ok(Some(row)) => Some(PersistedToolList {
                tools_json: row.tools_json,
                fetched_at_ms: row.fetched_at_ms,
                expires_at_ms: row.expires_at_ms,
            }),
            Ok(None) => None,
            Err(err) => {
                warn!("MCP cache load failed for '{server_name}': {err}");
                None
            }
        }
    }

    async fn save(&self, server_name: &str, config_fingerprint: &str, entry: PersistedToolList) {
        let store = Store::new(self.db.pool());
        if let Err(err) = store
            .upsert_mcp_tool_cache(
                server_name,
                config_fingerprint,
                &entry.tools_json,
                entry.fetched_at_ms,
                entry.expires_at_ms,
            )
            .await
        {
            warn!("MCP cache save failed for '{server_name}': {err}");
        }
    }

    async fn invalidate(&self, server_name: &str) {
        let store = Store::new(self.db.pool());
        if let Err(err) = store.delete_mcp_tool_cache(server_name).await {
            warn!("MCP cache invalidation failed for '{server_name}': {err}");
        }
    }
}

/// Prunes expired or `> 24h` stale persisted MCP tool catalogs from `mcp_tool_cache`.
pub async fn prune_expired_mcp_cache(db: &Db) {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    let store = Store::new(db.pool());
    if let Err(err) = store
        .prune_expired_mcp_tool_cache(now_ms, MAX_PERSISTED_DISCOVERY_AGE_MS)
        .await
    {
        warn!("MCP cache maintenance prune failed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use boxxy_mcp::config::{BackoffConfig, McpServerConfig, McpTransport};
    use boxxy_mcp::manager::{McpCatalogStore, PersistedToolList, server_config_fingerprint};

    use super::*;

    #[tokio::test]
    async fn db_mcp_catalog_store_roundtrips_and_prunes_via_sqlite() {
        let db = Db::new_in_memory().await.expect("in-memory db");
        let store = Arc::new(DbMcpCatalogStore::new(db.clone()));

        let mut headers = HashMap::new();
        headers.insert(
            "Authorization".to_string(),
            "Bearer sk-synthetic-token-abc".to_string(),
        );
        let cfg = McpServerConfig {
            name: "remote_docs".to_string(),
            transport: McpTransport::Http {
                url: "https://example.com/mcp".to_string(),
                headers,
                streamable: true,
            },
            enabled: true,
            always_inline: false,
            timeout_ms: 30_000,
            max_retries: 2,
            backoff: BackoffConfig::default(),
        };
        let fp = server_config_fingerprint(&cfg);
        assert!(!fp.contains("sk-synthetic-token-abc"));

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));

        store
            .save(
                "remote_docs",
                &fp,
                PersistedToolList {
                    tools_json: r#"[{"name":"search_api","inputSchema":{"type":"object"}}]"#
                        .to_string(),
                    fetched_at_ms: now_ms,
                    expires_at_ms: Some(now_ms + 60_000),
                },
            )
            .await;

        // Also seed an expired entry that `prune_expired_mcp_cache` must clean up.
        store
            .save(
                "expired_srv",
                "fp_old",
                PersistedToolList {
                    tools_json: "[]".to_string(),
                    fetched_at_ms: now_ms - 10_000,
                    expires_at_ms: Some(now_ms - 1),
                },
            )
            .await;

        prune_expired_mcp_cache(&db).await;

        assert!(store.load("expired_srv", "fp_old").await.is_none());
        let loaded = store
            .load("remote_docs", &fp)
            .await
            .expect("fresh entry preserved");
        assert!(loaded.tools_json.contains("search_api"));

        store.invalidate("remote_docs").await;
        assert!(store.load("remote_docs", &fp).await.is_none());
    }
}
