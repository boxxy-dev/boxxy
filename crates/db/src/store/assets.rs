//! Reference lookups for on-disk assets (e.g. generated images) so diagnostics such as
//! `+doctor` can tell orphaned files apart from files a conversation still points to.

use super::Store;
use anyhow::Result;
use futures_util::TryStreamExt as _;
use memchr::memmem::Finder;
use sqlx::Row as _;
use std::collections::HashSet;

/// Single-column free-text tables that may embed an asset filename (e.g. `![caption](/abs/path)`).
const SINGLE_COLUMN_SCANS: &[&str] = &[
    "SELECT history_json FROM sessions WHERE history_json != ''",
    "SELECT event_json FROM claw_events WHERE event_json != ''",
    "SELECT content FROM memories WHERE content != ''",
];

/// Two-column free-text tables scanned in a single pass per table.
const TWO_COLUMN_SCANS: &[&str] = &[
    "SELECT content, metadata FROM interactions",
    "SELECT text, attachments_json FROM msgbar_history",
];

fn sweep_haystack(
    haystack: &str,
    pending: &mut Vec<(&str, Finder<'_>)>,
    referenced: &mut HashSet<String>,
) {
    if haystack.is_empty() || pending.is_empty() {
        return;
    }
    let bytes = haystack.as_bytes();
    let mut idx = 0;
    while idx < pending.len() {
        if pending[idx].1.find(bytes).is_some() {
            let (matched, _) = pending.swap_remove(idx);
            referenced.insert(matched.to_string());
        } else {
            idx += 1;
        }
    }
}

impl Store<'_> {
    /// Returns the subset of `names` that appear verbatim anywhere in persisted conversation
    /// data, scanning each table at most once via streaming SIMD substring search.
    ///
    /// Callers should pass bare file names rather than full paths: generated image names are
    /// unique (timestamp + UUID) and ASCII-only, so they match regardless of how the absolute
    /// path was spelled when it was written (Flatpak prefixes, `~`, duplicate separators).
    /// Empty names are never reported as referenced.
    pub async fn find_referenced_names(&self, names: &[String]) -> Result<HashSet<String>> {
        let mut referenced = HashSet::new();
        let mut seen_candidates = HashSet::with_capacity(names.len());
        let mut pending: Vec<(&str, Finder<'_>)> = Vec::with_capacity(names.len());

        for name in names {
            if !name.is_empty() && seen_candidates.insert(name.as_str()) {
                pending.push((name.as_str(), Finder::new(name.as_bytes())));
            }
        }
        if pending.is_empty() {
            return Ok(referenced);
        }

        let mut conn = self.pool.acquire().await?;

        for &sql in SINGLE_COLUMN_SCANS {
            if pending.is_empty() {
                break;
            }
            let mut rows = sqlx::query(sql).fetch(&mut *conn);
            while let Some(row) = rows.try_next().await? {
                if let Some(col0) = row.try_get::<Option<&str>, _>(0)? {
                    sweep_haystack(col0, &mut pending, &mut referenced);
                    if pending.is_empty() {
                        break;
                    }
                }
            }
        }

        for &sql in TWO_COLUMN_SCANS {
            if pending.is_empty() {
                break;
            }
            let mut rows = sqlx::query(sql).fetch(&mut *conn);
            while let Some(row) = rows.try_next().await? {
                if let Some(col0) = row.try_get::<Option<&str>, _>(0)? {
                    sweep_haystack(col0, &mut pending, &mut referenced);
                }
                if !pending.is_empty()
                    && let Some(col1) = row.try_get::<Option<&str>, _>(1)?
                {
                    sweep_haystack(col1, &mut pending, &mut referenced);
                }
                if pending.is_empty() {
                    break;
                }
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
    const IN_INTERACTION_META: &str = "20260101_120350_meta_dddd5555.png";
    const IN_MSGBAR: &str = "20260101_120400_sketch_eeee5555.png";
    const IN_MSGBAR_ATTACH: &str = "20260101_120450_attach_eeee6666.png";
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
            .add_interaction(
                "sess_1",
                None,
                &markdown_image(IN_INTERACTION),
                Some(&markdown_image(IN_INTERACTION_META)),
                None,
            )
            .await
            .unwrap();
        store
            .insert_msgbar_history(
                &format!("look at {IN_MSGBAR}"),
                &serde_json::json!([IN_MSGBAR_ATTACH]).to_string(),
            )
            .await
            .unwrap();

        let candidates = names(&[
            IN_SESSION,
            IN_EVENT,
            IN_MEMORY,
            IN_INTERACTION,
            IN_INTERACTION_META,
            IN_MSGBAR,
            IN_MSGBAR_ATTACH,
            IN_SESSION, // duplicate candidate handled cleanly
            ORPHAN,
        ]);
        let referenced = store.find_referenced_names(&candidates).await.unwrap();

        for name in [
            IN_SESSION,
            IN_EVENT,
            IN_MEMORY,
            IN_INTERACTION,
            IN_INTERACTION_META,
            IN_MSGBAR,
            IN_MSGBAR_ATTACH,
        ] {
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
