use crate::engine::{ClawEngineEvent, ClawMessage, session::SessionState};
use boxxy_db::Db;
use serde_json;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct PersistenceContext {
    pub session_id: String,
    pub agent_name: String,
    pub user_query: String,
    pub cwd: String,
    pub settings: boxxy_settings::Settings,
    pub db: Arc<Mutex<Option<Db>>>,
    pub tx_self: async_channel::Sender<ClawMessage>,
    pub tx_ui: async_channel::Sender<ClawEngineEvent>,
}

/// Adds what the title call cost to the session, unless the pane has moved on to another one.
async fn record_title_usage(
    state: &Mutex<SessionState>,
    store: &boxxy_db::store::Store<'_>,
    tx_ui: &async_channel::Sender<ClawEngineEvent>,
    session_id: &str,
    usage: &boxxy_claw_protocol::UsageWrapper,
) {
    let tokens = usage.total_tokens();
    let cost = usage.cost_usd.filter(|c| c.is_finite() && *c > 0.0);
    if tokens == 0 && cost.is_none() {
        return;
    }
    let (total_tokens, context_tokens, context_window, total_cost_usd) = {
        let mut state = state.lock().await;
        if state.session_id != session_id || !state.title_requested {
            return;
        }
        state.total_tokens = state.total_tokens.saturating_add(tokens);
        state.total_cost_usd += cost.unwrap_or(0.0);
        (
            state.total_tokens,
            state.context_tokens,
            state.current_context_window,
            state.total_cost_usd,
        )
    };
    let _ = store
        .update_session_usage_totals(
            session_id,
            i64::try_from(total_tokens).unwrap_or(i64::MAX),
            total_cost_usd,
        )
        .await;
    let _ = tx_ui
        .send(ClawEngineEvent::UsageUpdated {
            total_tokens,
            context_tokens,
            context_window,
            total_cost_usd,
        })
        .await;
}

pub async fn perform_persistence(ctx: PersistenceContext, state: Arc<Mutex<SessionState>>) {
    let mut state_lock = state.lock().await;
    let api_keys_lock = state_lock.api_keys.clone();
    let ollama_url_lock = state_lock.ollama_url.clone();

    // Token-budget & exchange-boundary compaction (OpenCode V2 + rig 0.48 pattern):
    // Measure against the model's `input_limit` (`limit.input` in rig 0.48, falling back to `context_window`)
    // so models with dedicated output reserves (like GPT-6.1's 922k input limit inside its 1.05M window)
    // compact at 75% (or < 16k headroom) before exceeding the API's maximum input limit.
    // Never cut inside a tool-call loop (`find_safe_exchange_cut`), and always retain at least
    // the newest 6 full user exchanges plus a rolling `[SESSION_CHECKPOINT]` pair at index 0..2.
    let host_model = ctx
        .settings
        .resolve_character_model(&state_lock.character_id);
    let input_limit = boxxy_ai_core::model_input_limit_with_endpoints(
        &host_model,
        &ctx.settings.openai_compatible_endpoints,
    );
    let token_budget_exceeded = input_limit.is_some_and(|limit| {
        limit > 0
            && state_lock.context_tokens > 0
            && state_lock.context_tokens >= (limit * 75 / 100).max(1)
    });
    let should_compact = token_budget_exceeded || state_lock.history.len() >= 80;
    let high_pressure = input_limit
        .is_some_and(|limit| limit > 0 && state_lock.context_tokens >= (limit * 85 / 100).max(1))
        || state_lock.history.len() >= 80;
    let safe_cut = if should_compact {
        super::history::find_safe_exchange_cut(&state_lock.history, 6).or_else(|| {
            high_pressure
                .then(|| {
                    super::history::find_safe_exchange_cut(&state_lock.history, 2)
                        .or_else(|| super::history::find_safe_exchange_cut(&state_lock.history, 1))
                })
                .flatten()
        })
    } else {
        None
    };

    let evicted_messages = safe_cut.map_or_else(Vec::new, |cut| {
        let pre_compact_bytes = serde_json::to_string(&state_lock.history).map_or(0, |s| s.len());
        let mut kept = state_lock.history.split_off(cut);
        let demoted = std::mem::take(&mut state_lock.history);
        let demoted_len = demoted.len();
        let already_flushed = state_lock.flushed_watermark.min(demoted_len);
        let mut new_watermark = state_lock.flushed_watermark.saturating_sub(demoted_len);

        if let Some((chk_user, chk_asst)) = super::history::build_checkpoint_pair(&demoted) {
            let mut with_checkpoint = Vec::with_capacity(kept.len() + 2);
            with_checkpoint.push(chk_user);
            with_checkpoint.push(chk_asst);
            with_checkpoint.append(&mut kept);
            kept = with_checkpoint;
            new_watermark += 2;
        }

        state_lock.history = kept;
        state_lock.flushed_watermark = new_watermark;
        state_lock.media_budget.reset();
        if state_lock.context_tokens > 0 && pre_compact_bytes > 0 {
            let post_compact_bytes =
                serde_json::to_string(&state_lock.history).map_or(0, |s| s.len());
            let scaled = u64::try_from(
                u128::from(state_lock.context_tokens) * u128::from(post_compact_bytes as u64)
                    / u128::from(pre_compact_bytes as u64),
            )
            .unwrap_or(u64::MAX);
            let cap = input_limit.map_or(u64::MAX, |l| (l * 60 / 100).max(1));
            state_lock.context_tokens = scaled.min(cap).max(1);
        }
        demoted.into_iter().skip(already_flushed).collect()
    });

    // --- ATOMIC PERSISTENCE ---
    let history_json = super::history::history_to_json(&state_lock.history);
    let pending_tasks_json = serde_json::to_string(&state_lock.pending_tasks).unwrap_or_default();

    let agent_name_for_db = ctx.agent_name.clone();
    let character_id_for_db = state_lock.character_id.clone();
    let character_display_name_for_db = state_lock.character_display_name.clone();
    let session_id_for_db = ctx.session_id.clone();
    let cwd_for_db = ctx.cwd.clone();
    let pinned_for_db = state_lock.pinned;
    let total_tokens_for_db = i64::try_from(state_lock.total_tokens).unwrap_or(i64::MAX);
    let context_tokens_for_db = i64::try_from(state_lock.context_tokens).unwrap_or(i64::MAX);
    let total_cost_for_db = state_lock.total_cost_usd;
    let model_id = host_model
        .as_ref()
        .map_or_else(String::new, boxxy_models::ModelProvider::format_label);

    // Extract the session's first user query from `history` (stripping dynamic context blocks)
    // so that if Turn 1 was interrupted/rejected before completion, the title is still generated
    // from the user's original intent rather than a later follow-up like "thank you".
    let initial_user_query = state_lock
        .history
        .iter()
        .find_map(|m| {
            let rig::message::Message::User { content } = m else {
                return None;
            };
            content
                .iter()
                .filter_map(rig::message::UserContent::as_text)
                .map(|raw| {
                    let flushed =
                        crate::engine::summarization::history::clean_user_text_for_flush(raw);
                    super::extract_user_authored_prompt(flushed).trim()
                })
                .find(|trimmed| {
                    !trimmed.is_empty()
                        && !trimmed.starts_with("[WHILE_YOU_SLEPT]")
                        && !trimmed.starts_with(super::history::SESSION_CHECKPOINT_PREFIX)
                        && !trimmed.starts_with(super::history::UNDO_HISTORY_PREFIX)
                })
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            super::extract_user_authored_prompt(&ctx.user_query)
                .trim()
                .to_string()
        });

    let should_attempt_title = !state_lock.title_requested && !initial_user_query.trim().is_empty();
    if should_attempt_title {
        state_lock.title_requested = true;
    }

    drop(state_lock);

    let ipc_keys = api_keys_lock.read().await.clone();
    let ipc_ollama = ollama_url_lock.read().await.clone();
    let creds = crate::engine::agent_config::merge_session_credentials(
        &ctx.settings,
        &ipc_keys,
        &ipc_ollama,
    );

    if !evicted_messages.is_empty() {
        let extractor = crate::engine::summarization::history::DemotionExtractor {
            db: ctx.db.clone(),
            claw_model: ctx.settings.effective_memory_model(),
            creds: creds.clone(),
            project_path: ctx.cwd.clone(),
        };
        extractor.on_demote(ctx.session_id.as_str(), evicted_messages);
    }

    // Safely extract the Db clone before spawning to prevent race conditions with Deactivate/Evict
    let db_val = ctx.db.lock().await.clone();

    if let Some(db_for_persistence) = db_val {
        let store = boxxy_db::store::Store::new(db_for_persistence.pool());
        // Commit `upsert_session_state` synchronously inside `perform_persistence` (which already
        // executes on `spawn_turn`'s background task) so `sessions.history_json` and token counters
        // are durably committed before `DiagnosisComplete` / `InjectCommand` / `TurnFinished` fires —
        // preventing write-ordering races with immediate `/undo`, `CancelPending`, or `/resume`.
        let _ = store
            .upsert_session_state(
                &session_id_for_db,
                &agent_name_for_db,
                &character_id_for_db,
                &character_display_name_for_db,
                "", // title is updated separately once generated
                &history_json,
                &pending_tasks_json,
                &agent_name_for_db,
                &cwd_for_db,
                &model_id,
                pinned_for_db,
                total_tokens_for_db,
                context_tokens_for_db,
                total_cost_for_db,
            )
            .await;

        if !should_attempt_title {
            return;
        }

        let state_for_title = state;
        let settings_clone = ctx.settings;
        let tx_ui = ctx.tx_ui;

        // Spawn ONLY the slow Turn-1 title LLM call in the background so UI turn completion stays instant.
        tokio::spawn(async move {
            let store = boxxy_db::store::Store::new(db_for_persistence.pool());
            let needs_title = match store.get_session(&session_id_for_db).await {
                Ok(Some(s)) => s.title.as_deref().unwrap_or("").trim().is_empty(),
                _ => false,
            };
            if !needs_title {
                return;
            }

            let title_model = settings_clone
                .effective_memory_model()
                .or_else(|| settings_clone.resolve_character_model(&character_id_for_db));
            let title_agent = boxxy_ai_core::create_agent(
                &title_model,
                &creds,
                "You are a conversation title generator. Summarize the user's prompt in 3 to 6 words. MUST BE UNDER 40 CHARACTERS. Output ONLY the raw title, no quotes, no punctuation. Capitalize it like a title.",
            );

            match title_agent.prompt(&initial_user_query).await {
                Ok((raw_title, usage, _)) => {
                    crate::engine::summarization::report_dreams_model_success();
                    if let Some(usage) = usage {
                        record_title_usage(
                            &state_for_title,
                            &store,
                            &tx_ui,
                            &session_id_for_db,
                            &usage.into(),
                        )
                        .await;
                    }
                    let title = raw_title
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .trim()
                        .to_string();
                    if title.is_empty() {
                        state_for_title.lock().await.title_requested = false;
                    } else {
                        let _ = store.update_session_title(&session_id_for_db, &title).await;
                        log::info!("Generated session title for {session_id_for_db}: {title}");
                        let _ = tx_ui.send(ClawEngineEvent::TitleChanged(title)).await;
                    }
                }
                Err(e) => {
                    crate::engine::summarization::report_dreams_model_failure(
                        "session title",
                        &boxxy_ai_core::describe_prompt_error(&e),
                    );
                    // Allow retry on a subsequent turn if transient network/API failure occurred
                    state_for_title.lock().await.title_requested = false;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_session_needs_title_logic() {
        let db = Db::new_in_memory().await.unwrap();
        let store = boxxy_db::store::Store::new(db.pool());

        let session_id = "test_needs_title_session";

        // 1. Initial upsert with empty title
        store
            .upsert_session_state(
                session_id,
                "dummy-agent",
                "dummy-char-uuid",
                "Dummy Agent",
                "", // empty title initially
                "[]",
                "[]",
                "dummy-agent",
                "/tmp",
                "",
                false,
                0,
                0,
                0.0,
            )
            .await
            .unwrap();

        let s = store.get_session(session_id).await.unwrap().unwrap();
        let needs_title = s.title.as_deref().unwrap_or("").trim().is_empty();
        assert!(needs_title, "Session with empty title should need title");

        // 2. Update title
        store
            .update_session_title(session_id, "Configuring Fish Shell")
            .await
            .unwrap();

        let s_after = store.get_session(session_id).await.unwrap().unwrap();
        let needs_title_after = s_after.title.as_deref().unwrap_or("").trim().is_empty();
        assert!(
            !needs_title_after,
            "Session with title should not need title"
        );
        assert_eq!(s_after.title.as_deref(), Some("Configuring Fish Shell"));

        // 3. Ensure subsequent state upsert preserves existing title
        store
            .upsert_session_state(
                session_id,
                "dummy-agent",
                "dummy-char-uuid",
                "Dummy Agent",
                "", // subsequent turn state doesn't wipe existing title
                "[]",
                "[]",
                "dummy-agent",
                "/tmp",
                "",
                false,
                100,
                80,
                0.01,
            )
            .await
            .unwrap();

        let s_final = store.get_session(session_id).await.unwrap().unwrap();
        assert_eq!(s_final.title.as_deref(), Some("Configuring Fish Shell"));
    }
}
