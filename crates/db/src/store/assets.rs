//! Reference lookups for on-disk assets (e.g. generated images) so diagnostics such as
//! `+doctor` can tell orphaned files apart from files a conversation still points to.

use super::Store;
use anyhow::Result;
use std::collections::HashSet;

/// Every free-text column that may embed an asset path. Conversations store generated images
/// as Markdown (`![caption](/abs/path)`) inside JSON, but scanning memories, interactions and
/// input history too keeps the check conservative: a false "orphan" would delete user data.
const REFERENCE_QUERY: &str = "
    SELECT
        EXISTS(SELECT 1 FROM sessions WHERE instr(history_json, ?1) > 0)
        OR EXISTS(SELECT 1 FROM claw_events WHERE instr(event_json, ?1) > 0)
        OR EXISTS(SELECT 1 FROM interactions WHERE instr(content, ?1) > 0 OR instr(metadata, ?1) > 0)
        OR EXISTS(SELECT 1 FROM memories WHERE instr(content, ?1) > 0)
        OR EXISTS(SELECT 1 FROM msgbar_history WHERE instr(text, ?1) > 0 OR instr(attachments_json, ?1) > 0)
";

impl Store<'_> {
    /// Returns the subset of `names` that appear verbatim anywhere in persisted conversation
    /// data.
    ///
    /// Callers should pass bare file names rather than full paths: generated image names are
    /// unique (timestamp + UUID) and ASCII-only, so they match regardless of how the absolute
    /// path was spelled when it was written (Flatpak prefixes, `~`, duplicate separators).
    /// Empty names are never reported as referenced.
    pub async fn find_referenced_names(&self, names: &[String]) -> Result<HashSet<String>> {
        let mut referenced = HashSet::new();
        if names.is_empty() {
            return Ok(referenced);
        }

        // Reuse one connection for the whole batch instead of checking one out per name.
        let mut conn = self.pool.acquire().await?;
        for name in names {
            if name.is_empty() || referenced.contains(name) {
                continue;
            }
            let found: bool = sqlx::query_scalar(REFERENCE_QUERY)
                .bind(name)
                .fetch_one(&mut *conn)
                .await?;
            if found {
                referenced.insert(name.clone());
            }
        }
        Ok(referenced)
    }
}

#[cfg(test)]
mod tests {
    use crate::Db;
    use crate::store::Store;

    const IN_SESSION: &str = "20260101_120000_cat_on_sofa_aaaa1111.png";
    const IN_EVENT: &str = "20260101_120100_mountain_bbbb2222.png";
    const IN_MEMORY: &str = "20260101_120200_logo_cccc3333.png";
    const IN_INTERACTION: &str = "20260101_120300_banner_dddd4444.png";
    const IN_MSGBAR: &str = "20260101_120400_sketch_eeee5555.png";
    const ORPHAN: &str = "20260101_120500_unused_ffff6666.png";

    fn markdown_image(name: &str) -> String {
        format!("![preview](config/boxxyclaw/generated/{name})")
    }

    async fn seed_session(store: &Store<'_>, id: &str, history_json: &str) {
        store
            .upsert_session_state(
                id,
                "Session",
                "char-1",
                "Character",
                "Title",
                history_json,
                "[]",
                "agent",
                "workspace",
                "model",
                false,
                0,
                0,
                0.0,
            )
            .await
            .unwrap();
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[tokio::test]
    async fn finds_names_referenced_in_any_conversation_table() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        let history = serde_json::json!([{ "content": markdown_image(IN_SESSION) }]).to_string();
        seed_session(&store, "sess_1", &history).await;

        let event = serde_json::json!({ "markdown": markdown_image(IN_EVENT) }).to_string();
        store.add_claw_event("sess_1", &event).await.unwrap();

        store
            .add_memory("logo", None, &markdown_image(IN_MEMORY), None, false, false)
            .await
            .unwrap();
        store
            .add_interaction("sess_1", None, &markdown_image(IN_INTERACTION), None, None)
            .await
            .unwrap();
        store
            .insert_msgbar_history(&format!("look at {IN_MSGBAR}"), "[]")
            .await
            .unwrap();

        let candidates = names(&[
            IN_SESSION,
            IN_EVENT,
            IN_MEMORY,
            IN_INTERACTION,
            IN_MSGBAR,
            ORPHAN,
        ]);
        let referenced = store.find_referenced_names(&candidates).await.unwrap();

        for name in [IN_SESSION, IN_EVENT, IN_MEMORY, IN_INTERACTION, IN_MSGBAR] {
            assert!(referenced.contains(name), "{name} should be referenced");
        }
        assert!(
            !referenced.contains(ORPHAN),
            "unreferenced file must be reported as orphan"
        );
    }

    #[tokio::test]
    async fn names_from_a_deleted_session_become_unreferenced() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        let history = serde_json::json!([{ "content": markdown_image(IN_SESSION) }]).to_string();
        seed_session(&store, "sess_gone", &history).await;
        let event = serde_json::json!({ "markdown": markdown_image(IN_EVENT) }).to_string();
        store.add_claw_event("sess_gone", &event).await.unwrap();

        let candidates = names(&[IN_SESSION, IN_EVENT]);
        assert_eq!(
            store
                .find_referenced_names(&candidates)
                .await
                .unwrap()
                .len(),
            2
        );

        // Deleting from the sidebar cascades to `claw_events`, orphaning both images.
        store.delete_session("sess_gone").await.unwrap();
        assert!(
            store
                .find_referenced_names(&candidates)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn similar_names_and_empty_input_are_not_matched() {
        let db = Db::new_in_memory().await.unwrap();
        let store = Store::new(db.pool());

        let history = serde_json::json!([{ "content": markdown_image(IN_SESSION) }]).to_string();
        seed_session(&store, "sess_1", &history).await;

        // Same prefix, different UUID suffix: must not be treated as the referenced file.
        let lookalike = "20260101_120000_cat_on_sofa_aaaa9999.png".to_string();
        let referenced = store
            .find_referenced_names(&[lookalike.clone(), String::new()])
            .await
            .unwrap();
        assert!(!referenced.contains(&lookalike));
        assert!(!referenced.contains(""));

        assert!(store.find_referenced_names(&[]).await.unwrap().is_empty());
    }
}
