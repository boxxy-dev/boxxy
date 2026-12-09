use crate::models::McpToolCacheRecord;
use crate::store::Store;
use anyhow::Result;

impl Store<'_> {
    /// Loads a persisted MCP tool catalog for `server_name` if and only if its stored
    /// `config_fingerprint` matches the current secret-free SHA-256 server fingerprint.
    pub async fn get_mcp_tool_cache(
        &self,
        server_name: &str,
        config_fingerprint: &str,
    ) -> Result<Option<McpToolCacheRecord>> {
        let row = sqlx::query_as::<_, McpToolCacheRecord>(
            r"
            SELECT server_name, config_fingerprint, tools_json, fetched_at_ms, expires_at_ms
            FROM mcp_tool_cache
            WHERE server_name = ? AND config_fingerprint = ?
            LIMIT 1
            ",
        )
        .bind(server_name)
        .bind(config_fingerprint)
        .fetch_optional(self.pool)
        .await?;

        Ok(row)
    }

    /// Atomically inserts or updates the persisted MCP tool catalog for `server_name`.
    pub async fn upsert_mcp_tool_cache(
        &self,
        server_name: &str,
        config_fingerprint: &str,
        tools_json: &str,
        fetched_at_ms: i64,
        expires_at_ms: Option<i64>,
    ) -> Result<()> {
        sqlx::query(
            r"
            INSERT INTO mcp_tool_cache (
                server_name,
                config_fingerprint,
                tools_json,
                fetched_at_ms,
                expires_at_ms
            )
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(server_name) DO UPDATE SET
                config_fingerprint = excluded.config_fingerprint,
                tools_json = excluded.tools_json,
                fetched_at_ms = excluded.fetched_at_ms,
                expires_at_ms = excluded.expires_at_ms
            ",
        )
        .bind(server_name)
        .bind(config_fingerprint)
        .bind(tools_json)
        .bind(fetched_at_ms)
        .bind(expires_at_ms)
        .execute(self.pool)
        .await?;

        Ok(())
    }

    /// Removes any persisted MCP tool catalog entry for `server_name`.
    pub async fn delete_mcp_tool_cache(&self, server_name: &str) -> Result<u64> {
        let res = sqlx::query("DELETE FROM mcp_tool_cache WHERE server_name = ?")
            .bind(server_name)
            .execute(self.pool)
            .await?;

        Ok(res.rows_affected())
    }

    /// Prunes persisted MCP tool catalog rows whose explicit `expires_at_ms` has passed
    /// or whose `fetched_at_ms` is older than `max_age_ms` (`> 0`).
    pub async fn prune_expired_mcp_tool_cache(&self, now_ms: i64, max_age_ms: i64) -> Result<u64> {
        let res = if max_age_ms > 0 {
            let stale_cutoff = now_ms.saturating_sub(max_age_ms);
            sqlx::query(
                r"
                DELETE FROM mcp_tool_cache
                WHERE (expires_at_ms IS NOT NULL AND expires_at_ms <= ?)
                   OR fetched_at_ms <= ?
                ",
            )
            .bind(now_ms)
            .bind(stale_cutoff)
            .execute(self.pool)
            .await?
        } else {
            sqlx::query(
                r"
                DELETE FROM mcp_tool_cache
                WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= ?
                ",
            )
            .bind(now_ms)
            .execute(self.pool)
            .await?
        };

        Ok(res.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use crate::Db;
    use crate::store::Store;

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn mcp_tool_cache_crud_fingerprint_isolation_and_pruning() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        // Initial upsert & exact fingerprint match
        store
            .upsert_mcp_tool_cache(
                "docs_srv",
                "fp_alpha_v1",
                r#"[{"name":"lookup"}]"#,
                1_000_000,
                Some(1_060_000),
            )
            .await
            .unwrap();

        let hit = store
            .get_mcp_tool_cache("docs_srv", "fp_alpha_v1")
            .await
            .unwrap()
            .expect("exact fingerprint hit");
        assert_eq!(hit.server_name, "docs_srv");
        assert_eq!(hit.config_fingerprint, "fp_alpha_v1");
        assert_eq!(hit.tools_json, r#"[{"name":"lookup"}]"#);
        assert_eq!(hit.fetched_at_ms, 1_000_000);
        assert_eq!(hit.expires_at_ms, Some(1_060_000));

        // Mismatched fingerprint returns None
        assert!(
            store
                .get_mcp_tool_cache("docs_srv", "fp_alpha_v2")
                .await
                .unwrap()
                .is_none()
        );

        // Upsert overwrites existing row in-place on `server_name` conflict
        store
            .upsert_mcp_tool_cache(
                "docs_srv",
                "fp_alpha_v2",
                r#"[{"name":"lookup_v2"}]"#,
                1_010_000,
                None,
            )
            .await
            .unwrap();
        assert!(
            store
                .get_mcp_tool_cache("docs_srv", "fp_alpha_v1")
                .await
                .unwrap()
                .is_none()
        );
        let updated = store
            .get_mcp_tool_cache("docs_srv", "fp_alpha_v2")
            .await
            .unwrap()
            .expect("updated fingerprint hit");
        assert_eq!(updated.tools_json, r#"[{"name":"lookup_v2"}]"#);
        assert_eq!(updated.expires_at_ms, None);

        // Seed additional rows to exercise explicit TTL expiry and max_age staleness pruning
        store
            .upsert_mcp_tool_cache(
                "ttl_expired_srv",
                "fp_ttl",
                "[]",
                1_020_000,
                Some(1_050_000),
            )
            .await
            .unwrap();
        store
            .upsert_mcp_tool_cache("stale_24h_srv", "fp_stale", "[]", 100_000, None)
            .await
            .unwrap();
        store
            .upsert_mcp_tool_cache(
                "fresh_ttl_srv",
                "fp_fresh",
                "[]",
                1_030_000,
                Some(1_200_000),
            )
            .await
            .unwrap();

        // At now_ms = 1_050_000 with max_age_ms = 500_000 (cutoff = 550_000):
        // - `ttl_expired_srv` (expires_at_ms == 1_050_000 <= now_ms) is pruned
        // - `stale_24h_srv` (fetched_at_ms == 100_000 <= 550_000) is pruned
        // - `docs_srv` (fetched_at_ms == 1_010_000, expires_at_ms == None) survives
        // - `fresh_ttl_srv` (expires_at_ms == 1_200_000 > now_ms) survives
        let pruned = store
            .prune_expired_mcp_tool_cache(1_050_000, 500_000)
            .await
            .unwrap();
        assert_eq!(pruned, 2);

        assert!(
            store
                .get_mcp_tool_cache("ttl_expired_srv", "fp_ttl")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get_mcp_tool_cache("stale_24h_srv", "fp_stale")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get_mcp_tool_cache("docs_srv", "fp_alpha_v2")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .get_mcp_tool_cache("fresh_ttl_srv", "fp_fresh")
                .await
                .unwrap()
                .is_some()
        );

        // Explicit delete affects only the targeted server
        let deleted = store.delete_mcp_tool_cache("docs_srv").await.unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(store.delete_mcp_tool_cache("docs_srv").await.unwrap(), 0);
        assert!(
            store
                .get_mcp_tool_cache("fresh_ttl_srv", "fp_fresh")
                .await
                .unwrap()
                .is_some()
        );
    }
}
