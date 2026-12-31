use crate::models::{ConversationMatch, Session, SessionUpsert};
use crate::store::Store;
use anyhow::Result;

impl Store<'_> {
    pub async fn create_session(&self, id: &str, name: &str) -> Result<()> {
        sqlx::query("INSERT INTO sessions (id, name) VALUES (?, ?)")
            .bind(id)
            .bind(name)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Saves the state of a session. A new one takes its pin from here; after that only
    /// [`Self::set_session_pinned`] changes it, so that a turn does not undo a pin set elsewhere.
    /// Going on with an archived conversation takes it out of the archive.
    pub async fn upsert_session(&self, session: &SessionUpsert<'_>) -> Result<()> {
        sqlx::query(
            r"
            INSERT INTO sessions (
                id, name, character_id, character_display_name, title,
                history_json, pending_tasks_json, agent_name, last_cwd, model_id,
                pinned, total_tokens, context_tokens, total_cost_usd, updated_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                character_id = excluded.character_id,
                character_display_name = excluded.character_display_name,
                title = CASE WHEN excluded.title != '' THEN excluded.title ELSE sessions.title END,
                history_json = excluded.history_json,
                pending_tasks_json = excluded.pending_tasks_json,
                agent_name = excluded.agent_name,
                last_cwd = excluded.last_cwd,
                model_id = excluded.model_id,
                archived_at = NULL,
                total_tokens = excluded.total_tokens,
                context_tokens = excluded.context_tokens,
                total_cost_usd = excluded.total_cost_usd,
                updated_at = CURRENT_TIMESTAMP
            ",
        )
        .bind(session.id)
        .bind(session.name)
        .bind(session.character_id)
        .bind(session.character_display_name)
        .bind(session.title)
        .bind(session.history_json)
        .bind(session.pending_tasks_json)
        .bind(session.agent_name)
        .bind(session.last_cwd)
        .bind(session.model_id)
        .bind(session.pinned)
        .bind(session.total_tokens)
        .bind(session.context_tokens)
        .bind(session.total_cost_usd)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_session_state(
        &self,
        id: &str,
        name: &str,
        character_id: &str,
        character_display_name: &str,
        title: &str,
        history_json: &str,
        pending_tasks_json: &str,
        agent_name: &str,
        last_cwd: &str,
        model_id: &str,
        pinned: bool,
        total_tokens: i64,
        context_tokens: i64,
        total_cost_usd: f64,
    ) -> Result<()> {
        self.upsert_session(&SessionUpsert {
            id,
            name,
            character_id,
            character_display_name,
            title,
            history_json,
            pending_tasks_json,
            agent_name,
            last_cwd,
            model_id,
            pinned,
            total_tokens,
            context_tokens,
            total_cost_usd,
        })
        .await
    }

    pub async fn get_session(&self, id: &str) -> Result<Option<Session>> {
        let session = sqlx::query_as::<_, Session>(
            r"
            SELECT
                id, name, history_json, pending_tasks_json, agent_name,
                character_id, character_display_name, last_cwd, title, model_id,
                pinned, total_tokens, context_tokens, total_cost_usd,
                last_dream_at, created_at, updated_at,
                0 AS message_count
            FROM sessions
            WHERE id = ?
            ",
        )
        .bind(id)
        .fetch_optional(self.pool)
        .await?;
        Ok(session)
    }

    /// The conversations in which something was said: pinned ones first, then the newest.
    /// `limit` counts those that are not pinned. Archived ones are only among them if asked for.
    pub async fn get_recent_active_sessions(&self, limit: i64) -> Result<Vec<Session>> {
        self.list_conversations(limit, false).await
    }

    /// [`Self::get_recent_active_sessions`], also with the archived ones.
    pub async fn get_all_conversations(&self, limit: i64) -> Result<Vec<Session>> {
        self.list_conversations(limit, true).await
    }

    async fn list_conversations(&self, limit: i64, archived: bool) -> Result<Vec<Session>> {
        if limit <= 0 {
            return Ok(Vec::new());
        }

        // Walk `idx_sessions_pinned_updated` directly in `updated_at DESC` order using `EXISTS`
        // so SQLite stops scanning unpinned sessions as soon as `limit` active rows are found,
        // and do not allocate `history_json`. `message_count` leaves out tool calls and commands:
        // the search index has one `docsize` row for each message, so none has to be parsed.
        let records = sqlx::query_as::<_, Session>(
            r#"
            WITH picked AS (
                SELECT * FROM (
                    SELECT s.id FROM sessions s
                    WHERE s.pinned = true
                      AND s.trashed_at IS NULL
                      AND (?1 OR s.archived_at IS NULL)
                      AND EXISTS (SELECT 1 FROM claw_events e WHERE e.session_id = s.id)
                )
                UNION ALL
                SELECT * FROM (
                    SELECT s.id FROM sessions s
                    WHERE s.pinned = false
                      AND s.trashed_at IS NULL
                      AND (?1 OR s.archived_at IS NULL)
                      AND EXISTS (SELECT 1 FROM claw_events e WHERE e.session_id = s.id)
                    ORDER BY s.updated_at DESC
                    LIMIT ?2
                )
            )
            SELECT
                s.id,
                s.name,
                NULL AS history_json,
                NULL AS pending_tasks_json,
                s.agent_name,
                s.character_id,
                s.character_display_name,
                s.last_cwd,
                s.title,
                s.model_id,
                s.pinned,
                s.total_tokens,
                s.context_tokens,
                s.total_cost_usd,
                s.last_dream_at,
                s.created_at,
                s.updated_at,
                (SELECT COUNT(*) FROM claw_events e
                 JOIN claw_events_fts_docsize m ON m.id = e.id
                 WHERE e.session_id = s.id) AS message_count,
                s.archived_at IS NOT NULL AS archived,
                (SELECT substr(json_extract(e.event_json, '$.User.content'), 1, 200)
                 FROM claw_events e
                 WHERE e.session_id = s.id AND e.event_json LIKE '{"User"%'
                   AND json_valid(e.event_json)
                 ORDER BY e.id DESC LIMIT 1) AS last_prompt
            FROM picked p
            JOIN sessions s ON s.id = p.id
            ORDER BY s.pinned DESC, s.updated_at DESC
            "#,
        )
        .bind(archived)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Conversations in which all words of `text` were said in one message, the newest first.
    /// The last word may be unfinished.
    pub async fn search_conversations(
        &self,
        text: &str,
        limit: i64,
    ) -> Result<Vec<ConversationMatch>> {
        let query = prefix_query(text);
        if query.is_empty() || limit <= 0 {
            return Ok(Vec::new());
        }
        // The bare `excerpt` comes from the row with the highest id, the latest message.
        let mut found = sqlx::query_as::<_, ConversationMatch>(
            r"
            WITH hits AS MATERIALIZED (
                SELECT f.rowid AS id, snippet(claw_events_fts, 0, '', '', '…', 14) AS excerpt
                FROM claw_events_fts f
                WHERE claw_events_fts MATCH ?
                ORDER BY f.rowid DESC
                LIMIT 2000
            ),
            latest AS (
                SELECT e.session_id, MAX(h.id) AS id, h.excerpt
                FROM hits h
                JOIN claw_events e ON e.id = h.id
                GROUP BY e.session_id
            )
            SELECT
                s.id AS session_id, s.title, s.character_display_name, s.last_cwd, s.updated_at,
                l.excerpt
            FROM latest l
            JOIN sessions s ON s.id = l.session_id
            WHERE s.trashed_at IS NULL
            ORDER BY s.updated_at DESC
            LIMIT ?
            ",
        )
        .bind(query)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        for hit in &mut found {
            hit.excerpt = hit.excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        Ok(found)
    }

    /// Returns the most recently updated persisted session for `character_id` that has at least
    /// one recorded visual interaction row in `claw_events`.
    pub async fn get_latest_session_for_character(
        &self,
        character_id: &str,
    ) -> Result<Option<Session>> {
        let cid = character_id.trim();
        if cid.is_empty() {
            return Ok(None);
        }

        let session = sqlx::query_as::<_, Session>(
            r"
            SELECT
                s.id,
                s.name,
                NULL AS history_json,
                NULL AS pending_tasks_json,
                s.agent_name,
                s.character_id,
                s.character_display_name,
                s.last_cwd,
                s.title,
                s.model_id,
                s.pinned,
                s.total_tokens,
                s.context_tokens,
                s.total_cost_usd,
                s.last_dream_at,
                s.created_at,
                s.updated_at,
                (SELECT COUNT(*) FROM claw_events e WHERE e.session_id = s.id) AS message_count
            FROM sessions s
            WHERE s.character_id = ?
              AND s.archived_at IS NULL
              AND s.trashed_at IS NULL
              AND EXISTS (SELECT 1 FROM claw_events e WHERE e.session_id = s.id)
            ORDER BY s.updated_at DESC, s.rowid DESC
            LIMIT 1
            ",
        )
        .bind(cid)
        .fetch_optional(self.pool)
        .await?;
        Ok(session)
    }

    pub async fn add_claw_event(&self, session_id: &str, event_json: &str) -> Result<()> {
        sqlx::query("INSERT INTO claw_events (session_id, event_json) VALUES (?, ?)")
            .bind(session_id)
            .bind(event_json)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_claw_events(&self, session_id: &str) -> Result<Vec<String>> {
        let records: Vec<(String,)> = sqlx::query_as(
            "SELECT event_json FROM claw_events WHERE session_id = ? ORDER BY id ASC",
        )
        .bind(session_id)
        .fetch_all(self.pool)
        .await?;

        Ok(records.into_iter().map(|(json,)| json).collect())
    }

    /// Saves a copy of a session as `branch`, with this title and history and only these events.
    /// What the original cost stays with it.
    pub async fn branch_session(
        &self,
        id: &str,
        branch: &str,
        title: &str,
        history_json: &str,
        events: &[String],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            r"
            INSERT INTO sessions (
                id, name, character_id, character_display_name, title,
                history_json, agent_name, last_cwd, model_id, updated_at
            )
            SELECT ?, name, character_id, character_display_name, ?,
                ?, agent_name, last_cwd, model_id, CURRENT_TIMESTAMP
            FROM sessions WHERE id = ?
            ",
        )
        .bind(branch)
        .bind(title)
        .bind(history_json)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        for event in events {
            sqlx::query("INSERT INTO claw_events (session_id, event_json) VALUES (?, ?)")
                .bind(branch)
                .bind(event)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn clear_claw_events(&self, session_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM claw_events WHERE session_id = ?")
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_session_pinned(&self, session_id: &str, pinned: bool) -> Result<()> {
        sqlx::query("UPDATE sessions SET pinned = ? WHERE id = ?")
            .bind(pinned)
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Puts a conversation into the archive or takes it out, without changing its age.
    pub async fn set_session_archived(&self, session_id: &str, archived: bool) -> Result<()> {
        sqlx::query(
            "UPDATE sessions SET archived_at = CASE WHEN ? THEN CURRENT_TIMESTAMP END WHERE id = ?",
        )
        .bind(archived)
        .bind(session_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Hides a conversation until [`Self::purge_trashed_sessions`] deletes it, or brings it back.
    pub async fn set_session_trashed(&self, session_id: &str, trashed: bool) -> Result<()> {
        sqlx::query(
            "UPDATE sessions SET trashed_at = CASE WHEN ? THEN CURRENT_TIMESTAMP END WHERE id = ?",
        )
        .bind(trashed)
        .bind(session_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Deletes the conversations that were trashed at least `secs` ago.
    pub async fn purge_trashed_sessions(&self, secs: u32) -> Result<u64> {
        let done = sqlx::query(
            "DELETE FROM sessions WHERE trashed_at <= datetime('now', ? || ' seconds')",
        )
        .bind(format!("-{secs}"))
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected())
    }

    pub async fn delete_session(&self, session_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_session_title(&self, session_id: &str, title: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET title = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(title)
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Updates a session's user-chosen title while preserving `updated_at` so relative
    /// conversation age and ordering in Past Conversations / `/resume` remain unchanged.
    pub async fn rename_session_title(&self, session_id: &str, title: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET title = ? WHERE id = ?")
            .bind(title)
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_session_pending_tasks(
        &self,
        session_id: &str,
        pending_tasks_json: &str,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE sessions SET pending_tasks_json = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
        )
        .bind(pending_tasks_json)
        .bind(session_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Persists a character reassignment so orphan fallbacks are only resolved once.
    /// Preserves `updated_at` so relative session age in `/resume` is not altered.
    pub async fn update_session_character(
        &self,
        session_id: &str,
        character_id: &str,
        character_display_name: &str,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE sessions SET character_id = ?, character_display_name = ?, name = ?, agent_name = ? WHERE id = ?",
        )
        .bind(character_id)
        .bind(character_display_name)
        .bind(character_display_name)
        .bind(character_display_name)
        .bind(session_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Atomically migrates all sessions belonging to `old_character_id` to a replacement character,
    /// recording a `Character Switch` system event in `claw_events` for any non-empty session
    /// while preserving all historical message rows and `updated_at` timestamps.
    pub async fn migrate_character_sessions(
        &self,
        old_character_id: &str,
        new_character_id: &str,
        new_display_name: &str,
    ) -> Result<u64> {
        if old_character_id == new_character_id {
            return Ok(0);
        }

        let mut tx = self.pool.begin().await?;

        let affected_sessions: Vec<(String, String, Option<String>, String)> = sqlx::query_as(
            r"
            SELECT s.id, s.character_display_name, s.agent_name, s.name
            FROM sessions s
            WHERE s.character_id = ?
              AND EXISTS (SELECT 1 FROM claw_events e WHERE e.session_id = s.id)
            ",
        )
        .bind(old_character_id)
        .fetch_all(&mut *tx)
        .await?;

        let res = sqlx::query(
            "UPDATE sessions SET character_id = ?, character_display_name = ?, name = ?, agent_name = ? WHERE character_id = ?",
        )
        .bind(new_character_id)
        .bind(new_display_name)
        .bind(new_display_name)
        .bind(new_display_name)
        .bind(old_character_id)
        .execute(&mut *tx)
        .await?;

        let new_pretty = prettify_character_label(new_display_name);
        for (sess_id, char_disp, agent_name, sess_name) in affected_sessions {
            let old_raw = if !char_disp.trim().is_empty() {
                char_disp
            } else if let Some(a) = agent_name.filter(|s| !s.trim().is_empty()) {
                a
            } else if !sess_name.trim().is_empty() {
                sess_name
            } else {
                "Previous Character".to_string()
            };
            let old_pretty = prettify_character_label(&old_raw);
            if !old_pretty.eq_ignore_ascii_case(&new_pretty) {
                let switch_content = format!("Character Switch: {old_pretty} → {new_pretty}");
                let event_json = serde_json::json!({
                    "SystemMessage": {
                        "pane_id": "system",
                        "content": switch_content
                    }
                })
                .to_string();
                sqlx::query("INSERT INTO claw_events (session_id, event_json) VALUES (?, ?)")
                    .bind(&sess_id)
                    .bind(&event_json)
                    .execute(&mut *tx)
                    .await?;
            }
        }

        tx.commit().await?;
        Ok(res.rows_affected())
    }

    /// Returns all distinct `character_id` values currently stored in `sessions`.
    pub async fn get_distinct_session_character_ids(&self) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as("SELECT DISTINCT character_id FROM sessions")
            .fetch_all(self.pool)
            .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Ensures a session row exists with its character identity before Turn 1 visual events
    /// are inserted into `claw_events` (which has a foreign key to `sessions(id)`).
    pub async fn ensure_session_exists(
        &self,
        id: &str,
        character_id: &str,
        character_display_name: &str,
        cwd: &str,
    ) -> Result<()> {
        sqlx::query(
            r"
            INSERT INTO sessions (id, name, character_id, character_display_name, agent_name, last_cwd)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                character_id = CASE WHEN excluded.character_id != '' THEN excluded.character_id ELSE sessions.character_id END,
                character_display_name = CASE WHEN excluded.character_display_name != '' THEN excluded.character_display_name ELSE sessions.character_display_name END,
                agent_name = CASE WHEN excluded.agent_name != '' THEN excluded.agent_name ELSE sessions.agent_name END
            ",
        )
        .bind(id)
        .bind(character_display_name)
        .bind(character_id)
        .bind(character_display_name)
        .bind(character_display_name)
        .bind(cwd)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    pub async fn update_session_dream_timestamp(&self, session_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET last_dream_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Updates cumulative `total_tokens` and `total_cost_usd` for an already-persisted session
    /// (such as after an ephemeral `/btw` side question) without creating a phantom session row
    /// or modifying `context_tokens` / `updated_at`.
    pub async fn update_session_usage_totals(
        &self,
        session_id: &str,
        total_tokens: i64,
        total_cost_usd: f64,
    ) -> Result<()> {
        sqlx::query("UPDATE sessions SET total_tokens = ?, total_cost_usd = ? WHERE id = ?")
            .bind(total_tokens)
            .bind(total_cost_usd)
            .bind(session_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Updates `history_json` and session token/cost metrics for an already-persisted session
    /// (such as after mid-turn step salvage on abort/rejection, `/undo`, or ghost-dismissal)
    /// without creating a phantom row or overwriting `title`.
    pub async fn update_session_history_and_usage(
        &self,
        session_id: &str,
        history_json: &str,
        total_tokens: i64,
        context_tokens: i64,
        total_cost_usd: f64,
    ) -> Result<()> {
        sqlx::query(
            r"
            UPDATE sessions
            SET history_json = ?,
                total_tokens = ?,
                context_tokens = ?,
                total_cost_usd = ?,
                updated_at = CURRENT_TIMESTAMP
            WHERE id = ?
            ",
        )
        .bind(history_json)
        .bind(total_tokens)
        .bind(context_tokens)
        .bind(total_cost_usd)
        .bind(session_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }
}

/// An FTS5 query for messages with all words of `text`, the last one as a prefix.
fn prefix_query(text: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\""))
        .collect();
    if words.is_empty() {
        return String::new();
    }
    format!("{}*", words.join(" "))
}

fn prettify_character_label(raw: &str) -> String {
    raw.split(['-', ' '])
        .filter(|w| !w.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        })
        .collect::<Vec<String>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use crate::Db;
    use crate::store::Store;

    #[tokio::test]
    async fn test_session_operations_and_pending_tasks() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        let session_id = "sess_1";
        let session_name = "Session 1";

        store
            .create_session(session_id, session_name)
            .await
            .unwrap();

        let session = store
            .get_session(session_id)
            .await
            .unwrap()
            .expect("Session should exist");
        assert_eq!(session.id, session_id);
        assert_eq!(session.name, session_name);
        assert_eq!(session.title, None);
        assert!(!session.pinned);

        store
            .upsert_session_state(
                session_id,
                session_name,
                "00000001-0000-4000-8000-000000000001",
                "niko una",
                "Updated Title",
                "[\"history\"]",
                "[\"tasks\"]",
                "Agent X",
                "workspace/app",
                "model_1",
                true,
                42,
                21,
                0.05,
            )
            .await
            .unwrap();

        let updated = store
            .get_session(session_id)
            .await
            .unwrap()
            .expect("Session should exist");
        assert_eq!(updated.title.as_deref(), Some("Updated Title"));
        assert!(
            !updated.pinned,
            "saving a turn must not change the pin of a session that exists"
        );
        assert_eq!(updated.total_tokens, 42);
        assert_eq!(updated.context_tokens, 21);
        assert!((updated.total_cost_usd - 0.05).abs() < 1e-9);

        store
            .update_session_pending_tasks(session_id, "[{\"id\":\"t1\"}]")
            .await
            .unwrap();
        let after_tasks = store.get_session(session_id).await.unwrap().unwrap();
        assert_eq!(
            after_tasks.pending_tasks_json.as_deref(),
            Some("[{\"id\":\"t1\"}]")
        );

        store
            .add_claw_event(session_id, "{\"event\": 1}")
            .await
            .unwrap();
        store
            .add_claw_event(session_id, "{\"event\": 2}")
            .await
            .unwrap();

        let events = store.get_claw_events(session_id).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], "{\"event\": 1}");

        let recent = store.get_recent_active_sessions(10).await.unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, session_id);
        assert_eq!(recent[0].message_count, 0, "nobody said anything");

        store.clear_claw_events(session_id).await.unwrap();
        assert_eq!(
            store.get_claw_events(session_id).await.unwrap(),
            Vec::<String>::new()
        );
    }

    #[tokio::test]
    async fn test_update_session_character() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        let session_id = "sess_char_update";
        store
            .upsert_session_state(
                session_id,
                "Test Session",
                "old-uuid-111",
                "Old Character",
                "",
                "[]",
                "[]",
                "old-character",
                "workspace/app",
                "",
                false,
                0,
                0,
                0.0,
            )
            .await
            .unwrap();

        let before = store.get_session(session_id).await.unwrap().unwrap();
        assert_eq!(before.character_id, "old-uuid-111");
        assert_eq!(before.character_display_name, "Old Character");

        store
            .update_session_character(session_id, "new-uuid-222", "New Character")
            .await
            .unwrap();

        let after = store.get_session(session_id).await.unwrap().unwrap();
        assert_eq!(after.character_id, "new-uuid-222");
        assert_eq!(after.character_display_name, "New Character");
        assert_eq!(after.name, "New Character");
        assert_eq!(after.agent_name.as_deref(), Some("New Character"));
    }

    #[tokio::test]
    async fn test_migrate_character_sessions_and_ensure_session_exists() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        store
            .ensure_session_exists("sess_a", "char-uuid-b", "Character B", "workspace")
            .await
            .unwrap();
        store
            .ensure_session_exists("sess_b", "char-uuid-b", "Character B", "workspace")
            .await
            .unwrap();
        store
            .ensure_session_exists("sess_c", "char-uuid-c", "Character C", "workspace")
            .await
            .unwrap();

        store
            .add_claw_event("sess_a", "{\"type\":\"user\"}")
            .await
            .unwrap();

        let distinct = store.get_distinct_session_character_ids().await.unwrap();
        assert!(distinct.iter().any(|i| i == "char-uuid-b"));
        assert!(distinct.iter().any(|i| i == "char-uuid-c"));

        // Self-migration is a safe no-op
        assert_eq!(
            store
                .migrate_character_sessions("char-uuid-b", "char-uuid-b", "Character B")
                .await
                .unwrap(),
            0
        );

        let migrated = store
            .migrate_character_sessions("char-uuid-b", "char-uuid-c", "Character C")
            .await
            .unwrap();
        assert_eq!(migrated, 2);

        let s_a = store.get_session("sess_a").await.unwrap().unwrap();
        assert_eq!(s_a.character_id, "char-uuid-c");
        assert_eq!(s_a.character_display_name, "Character C");
        assert_eq!(s_a.agent_name.as_deref(), Some("Character C"));
    }

    #[tokio::test]
    async fn test_session_pin_toggle_and_delete() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        for (id, char_id, name, title, tokens) in [
            ("sess_pin_1", "char-1", "niko", "First Session", 10),
            ("sess_pin_2", "char-2", "levi", "Second Session", 20),
        ] {
            store
                .upsert_session_state(
                    id,
                    name,
                    char_id,
                    name,
                    title,
                    "[]",
                    "[]",
                    name,
                    "workspace",
                    "model",
                    false,
                    tokens,
                    tokens,
                    0.0,
                )
                .await
                .unwrap();
            store
                .add_claw_event(id, "{\"type\":\"user\"}")
                .await
                .unwrap();
        }

        store.set_session_pinned("sess_pin_1", true).await.unwrap();
        let recent = store.get_recent_active_sessions(10).await.unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, "sess_pin_1");
        assert!(recent[0].pinned);
        assert!(recent[0].history_json.is_none());
        assert!(recent[0].pending_tasks_json.is_none());

        let full_s1 = store.get_session("sess_pin_1").await.unwrap().unwrap();
        assert_eq!(full_s1.history_json.as_deref(), Some("[]"));
        assert_eq!(full_s1.pending_tasks_json.as_deref(), Some("[]"));

        store.set_session_pinned("sess_pin_1", false).await.unwrap();
        assert!(
            !store
                .get_session("sess_pin_1")
                .await
                .unwrap()
                .unwrap()
                .pinned
        );

        store.delete_session("sess_pin_1").await.unwrap();
        assert!(store.get_session("sess_pin_1").await.unwrap().is_none());
        assert_eq!(
            store.get_claw_events("sess_pin_1").await.unwrap(),
            Vec::<String>::new()
        );

        let remaining = store.get_recent_active_sessions(10).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "sess_pin_2");

        // `update_session_usage_totals` updates cumulative counters without touching context_tokens
        // and never inserts a phantom row for a non-existent session ID.
        store
            .update_session_usage_totals("sess_nonexistent", 500, 0.02)
            .await
            .unwrap();
        assert!(
            store
                .get_session("sess_nonexistent")
                .await
                .unwrap()
                .is_none()
        );

        store
            .update_session_usage_totals("sess_pin_2", 350, 0.04)
            .await
            .unwrap();
        let s2 = store.get_session("sess_pin_2").await.unwrap().unwrap();
        assert_eq!(s2.total_tokens, 350);
        assert_eq!(s2.context_tokens, 20);
        assert!((s2.total_cost_usd - 0.04).abs() < 1e-9);

        // `update_session_history_and_usage` updates `history_json` and usage counters in-place
        // while preserving `title` and never inserting a phantom row for a non-existent session ID.
        store
            .update_session_history_and_usage(
                "sess_nonexistent",
                "[{\"role\":\"user\"}]",
                900,
                450,
                0.09,
            )
            .await
            .unwrap();
        assert!(
            store
                .get_session("sess_nonexistent")
                .await
                .unwrap()
                .is_none()
        );

        store
            .update_session_history_and_usage("sess_pin_2", "[{\"role\":\"user\"}]", 900, 450, 0.09)
            .await
            .unwrap();
        let s2_hist = store.get_session("sess_pin_2").await.unwrap().unwrap();
        assert_eq!(
            s2_hist.history_json.as_deref(),
            Some("[{\"role\":\"user\"}]")
        );
        assert_eq!(s2_hist.total_tokens, 900);
        assert_eq!(s2_hist.context_tokens, 450);
        assert!((s2_hist.total_cost_usd - 0.09).abs() < 1e-9);
        assert_eq!(s2_hist.title.as_deref(), Some("Second Session"));
    }

    #[tokio::test]
    async fn test_migrate_character_sessions_preserves_events_and_appends_switch_banner() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        store
            .upsert_session_state(
                "sess_migrated",
                "custom-hero",
                "char-custom",
                "Custom Hero",
                "Refactor Task",
                "[]",
                "[]",
                "Custom Hero",
                "workspace",
                "model",
                false,
                50,
                50,
                0.01,
            )
            .await
            .unwrap();
        store
            .add_claw_event(
                "sess_migrated",
                "{\"Diagnosis\":{\"pane_id\":\"p1\",\"agent_name\":\"Custom Hero\",\"character_id\":\"char-custom\",\"content\":\"Hello\",\"usage\":null}}",
            )
            .await
            .unwrap();

        let affected = store
            .migrate_character_sessions("char-custom", "char-niko", "Niko Una")
            .await
            .unwrap();
        assert_eq!(affected, 1);

        let updated = store.get_session("sess_migrated").await.unwrap().unwrap();
        assert_eq!(updated.character_id, "char-niko");
        assert_eq!(updated.character_display_name, "Niko Una");

        let events = store.get_claw_events("sess_migrated").await.unwrap();
        assert_eq!(events.len(), 2);
        assert!(events[0].contains("\"agent_name\":\"Custom Hero\""));
        assert!(events[0].contains("\"character_id\":\"char-custom\""));
        assert!(events[1].contains("Character Switch: Custom Hero → Niko Una"));
    }

    #[tokio::test]
    async fn test_rename_session_title_preserves_updated_at() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        store.create_session("sess_rename", "Agent").await.unwrap();
        sqlx::query("UPDATE sessions SET updated_at = '2025-01-01 00:00:00' WHERE id = ?")
            .bind("sess_rename")
            .execute(db.pool())
            .await
            .unwrap();

        store
            .rename_session_title("sess_rename", "Custom Investigation")
            .await
            .unwrap();

        let session = store.get_session("sess_rename").await.unwrap().unwrap();
        assert_eq!(session.title.as_deref(), Some("Custom Investigation"));
        assert_eq!(
            session.updated_at.as_deref(),
            Some("2025-01-01 00:00:00"),
            "renaming a session must not alter updated_at"
        );
    }

    #[tokio::test]
    async fn test_get_latest_session_for_character_picks_newest_non_empty() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        assert!(
            store
                .get_latest_session_for_character("char-alpha")
                .await
                .unwrap()
                .is_none()
        );

        // Empty session without claw_events is ignored
        store
            .ensure_session_exists("sess_empty", "char-alpha", "Alpha", "workspace")
            .await
            .unwrap();
        assert!(
            store
                .get_latest_session_for_character("char-alpha")
                .await
                .unwrap()
                .is_none()
        );

        // Two active sessions for `char-alpha` + one for `char-beta`
        for (sid, cid, name) in [
            ("sess_alpha_1", "char-alpha", "Alpha"),
            ("sess_alpha_2", "char-alpha", "Alpha"),
            ("sess_beta_1", "char-beta", "Beta"),
        ] {
            store
                .ensure_session_exists(sid, cid, name, "workspace")
                .await
                .unwrap();
            store
                .add_claw_event(sid, "{\"User\":{\"pane_id\":\"p1\",\"content\":\"ping\"}}")
                .await
                .unwrap();
        }

        let latest_alpha = store
            .get_latest_session_for_character("char-alpha")
            .await
            .unwrap()
            .expect("latest alpha session");
        assert_eq!(latest_alpha.id, "sess_alpha_2");
        assert_eq!(latest_alpha.message_count, 1);

        let latest_beta = store
            .get_latest_session_for_character("char-beta")
            .await
            .unwrap()
            .expect("latest beta session");
        assert_eq!(latest_beta.id, "sess_beta_1");
    }

    #[tokio::test]
    async fn a_branch_is_a_copy_up_to_a_point() {
        let db = crate::Db::new_in_memory().await.expect("db");
        let store = Store::new(db.pool());
        store
            .ensure_session_exists("a", "kuro", "Kuro", "/work")
            .await
            .expect("session");
        for event in ["{\"n\":1}", "{\"n\":2}"] {
            store.add_claw_event("a", event).await.expect("event");
        }
        let kept = ["{\"n\":1}".to_string()];
        store
            .branch_session("a", "b", "Two", "[]", &kept)
            .await
            .expect("branch");
        let branch = store.get_session("b").await.expect("read").expect("branch");
        assert_eq!(branch.character_id, "kuro");
        assert_eq!(branch.title.as_deref(), Some("Two"));
        assert_eq!(branch.last_cwd.as_deref(), Some("/work"));
        assert_eq!(store.get_claw_events("b").await.expect("events"), kept);
        assert_eq!(store.get_claw_events("a").await.expect("events").len(), 2);
    }

    #[tokio::test]
    async fn conversations_are_archived_trashed_and_brought_back() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());
        for id in ["a", "b"] {
            store
                .ensure_session_exists(id, "kuro", "Kuro", "/work")
                .await
                .unwrap();
            for event in [
                r#"{"User":{"pane_id":"p","content":"Fix it"}}"#,
                r#"{"Diagnosis":{"pane_id":"p","content":"Done"}}"#,
                r#"{"ToolCall":{"pane_id":"p","tool_name":"ls","result":"a"}}"#,
                "broken",
            ] {
                store.add_claw_event(id, event).await.unwrap();
            }
        }
        let ids = async |archived| -> Vec<String> {
            let list = if archived {
                store.get_all_conversations(10).await
            } else {
                store.get_recent_active_sessions(10).await
            };
            list.unwrap().into_iter().map(|s| s.id).collect()
        };

        let list = store.get_recent_active_sessions(10).await.unwrap();
        assert_eq!(list[0].last_prompt.as_deref(), Some("Fix it"));
        assert_eq!(list[0].message_count, 2, "without the tool call");

        store.set_session_archived("a", true).await.unwrap();
        assert_eq!(ids(false).await, ["b"]);
        assert_eq!(ids(true).await.len(), 2);
        let latest = store.get_latest_session_for_character("kuro").await;
        assert_eq!(latest.unwrap().unwrap().id, "b");

        store.set_session_trashed("b", true).await.unwrap();
        assert_eq!(ids(true).await, ["a"]);
        assert_eq!(store.purge_trashed_sessions(60).await.unwrap(), 0);
        store.set_session_trashed("b", false).await.unwrap();
        assert_eq!(ids(false).await, ["b"]);

        store.set_session_trashed("b", true).await.unwrap();
        assert_eq!(store.purge_trashed_sessions(0).await.unwrap(), 1);
        assert!(store.get_session("b").await.unwrap().is_none());
        assert!(store.get_session("a").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn what_was_said_can_be_searched() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());
        let say = async |id: &str, kind: &str, text: &str| {
            store
                .ensure_session_exists(id, "kuro", "Kuro", "/work")
                .await
                .unwrap();
            let event = serde_json::json!({ kind: { "pane_id": "p", "content": text } });
            store.add_claw_event(id, &event.to_string()).await.unwrap();
        };
        say("a", "User", "Why does the borrow checker complain?").await;
        say("a", "Diagnosis", "The checker sees two borrows.\nDrop one.").await;
        say("b", "User", "Rename the branch").await;
        say("b", "SystemMessage", "borrow").await;
        store.add_claw_event("b", "{}").await.unwrap();

        let find = async |text: &str| store.search_conversations(text, 10).await.unwrap();
        let found = find("check").await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].session_id, "a");
        assert_eq!(
            found[0].excerpt, "The checker sees two borrows. Drop one.",
            "the latest message, on one line"
        );
        assert_eq!(find("borrow checker").await.len(), 1);
        assert!(find("checker branch").await.is_empty());
        for odd in ["", "  ", "\"", "NOT", "a* OR (", "-"] {
            let _ = find(odd).await;
        }

        store.set_session_trashed("a", true).await.unwrap();
        assert!(find("checker").await.is_empty());
        store.delete_session("a").await.unwrap();
        store.clear_claw_events("b").await.unwrap();
        for text in ["checker", "branch"] {
            let left: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM claw_events_fts WHERE claw_events_fts MATCH ?",
            )
            .bind(text)
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(left, 0, "deleted messages leave the index");
        }
    }
}
