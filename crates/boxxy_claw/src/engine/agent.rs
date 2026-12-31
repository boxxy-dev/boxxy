use crate::engine::agent_config::AgentConfig;
use crate::engine::session::SessionState;
use crate::engine::tools::set_state::SetAgentStateTool;
use crate::engine::tools::skills::ActivateSkillTool;
use crate::engine::tools::summon_headless::SummonHeadlessWorkerTool;
use crate::engine::tools::tasks::{CancelTaskTool, ListTasksTool, ScheduleTaskTool};
use crate::engine::tools::terminal::TerminalCommandTool;
use crate::engine::tools::workspace::{
    AbortAgentTaskTool, CloseAgentTool, DelegateTaskAsyncTool, DelegateTaskTool,
    ListActiveAgentsTool, ReadPaneTool, RestoreBackgroundShellTool, SendKeystrokesTool,
    SetGlobalIntentTool, SpawnAgentTool,
};
use crate::engine::tools::{ClawApprovalHandler, StopCommandTool, SysShellTool};
use crate::engine::{ClawEngineEvent, ClawEnvironment};
use crate::utils::load_prompt_fallback;
use boxxy_ai_core::{ModelContextHook, build_provider_model, configure_agent_builder};
use boxxy_core_toolbox::{
    FileDeleteTool, FileReadTool, FileWriteTool, GetClipboardTool, GetSystemInfoTool,
    GlobSearchTool, GrepSearchTool, HttpFetchTool, KillProcessTool, ListDirectoryTool,
    ListProcessesTool, ReplaceInFileTool, RunBackgroundCommandTool, SetClipboardTool,
};
use rig::agent::Agent;
use rig::agent::hook::{
    AgentHook, CompletionCallAction, CompletionCallEvent, DispatchAction, DispatchEvent,
    HookContext, ModelTurnAction, ModelTurnFinished,
};
use rig::message::Message;
use rig::tool::server::ToolServer;
use rig::wasm_compat::WasmCompatSend;
use std::future::Future;
use std::sync::Arc;

const BTW_STREAM_INTERVAL: std::time::Duration = std::time::Duration::from_millis(45);

/// Captures the exact committed `Arc<Message>` transcript and per-step billed `Usage`
/// across an active `chat_streaming` turn so concurrent `/btw` side queries see settled
/// tool results and aborted/rejected turns salvage already-billed model steps cleanly.
#[derive(Clone)]
struct InFlightTranscriptHook {
    slot: Arc<std::sync::Mutex<crate::engine::session::InFlightSnapshot>>,
    turn_start_idx: usize,
    model: Option<boxxy_models::ModelProvider>,
    endpoints: Vec<boxxy_models::OpenAiCompatibleEndpoint>,
}

impl AgentHook for InFlightTranscriptHook {
    fn on_completion_call(
        &self,
        _ctx: &HookContext,
        event: CompletionCallEvent<'_>,
    ) -> impl Future<Output = CompletionCallAction> + WasmCompatSend {
        let mut committed = Vec::with_capacity(event.history.len() + 1);
        committed.extend(event.history.iter().cloned());
        committed.push(Arc::new(event.prompt.clone()));
        {
            let mut guard = self
                .slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.messages = Some(committed);
            guard.turn_start_idx = self.turn_start_idx;
            guard.active_status = Some("Thinking…".to_string());
        }
        async { CompletionCallAction::Continue }
    }

    fn on_model_turn_finished(
        &self,
        _ctx: &HookContext,
        event: ModelTurnFinished<'_>,
    ) -> impl Future<Output = ModelTurnAction> + WasmCompatSend {
        if event.usage.is_reported() {
            let enriched = boxxy_ai_core::enrich_usage_with_endpoints_cost(
                event.usage,
                &self.model,
                &self.endpoints,
            );
            let wrapper = boxxy_claw_protocol::UsageWrapper::from(enriched);
            let step_total = wrapper.total_tokens();
            let step_ctx = wrapper.effective_context_tokens();
            let step_cost = wrapper
                .cost_usd
                .filter(|&c| c.is_finite() && c > 0.0)
                .unwrap_or(0.0);
            if step_total > 0 || step_ctx > 0 || step_cost > 0.0 {
                let mut guard = self
                    .slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.settled_tokens = guard.settled_tokens.saturating_add(step_total);
                if step_ctx > 0 {
                    guard.settled_context_tokens = step_ctx;
                }
                guard.settled_cost_usd += step_cost;
            }
        }
        async { ModelTurnAction::Continue }
    }
}

/// Hard-blocks any tool execution during an ephemeral `/btw` side query (defense-in-depth
/// for local or multi-upstream gateways such as Ollama, `OpenRouter`, and OpenAI-compatible
/// proxies that reject or ignore wire-level `ToolChoice::None`).
#[derive(Clone, Copy)]
struct ForbidToolsHook;

impl AgentHook for ForbidToolsHook {
    fn on_dispatch(
        &self,
        _ctx: &HookContext,
        event: DispatchEvent<'_>,
    ) -> impl Future<Output = DispatchAction> + WasmCompatSend {
        let is_tool = event.tool_name().is_some();
        async move {
            if is_tool {
                DispatchAction::skip(
                    "Tools are disabled in /btw side questions. Answer directly in markdown from existing session context.",
                )
            } else {
                DispatchAction::Proceed
            }
        }
    }
}

pub struct TurnStreamContext {
    pub tx_ui: async_channel::Sender<ClawEngineEvent>,
    pub state: Arc<tokio::sync::Mutex<SessionState>>,
    pub in_flight_snapshot: Arc<std::sync::Mutex<crate::engine::session::InFlightSnapshot>>,
    pub agent_name: String,
    pub character_id: String,
}

#[derive(Clone)]
pub struct ClawAgent {
    agent: Agent,
    provider_name: String,
    model_name: String,
    pane_id: String,
    session_id: String,
    pub(crate) config: AgentConfig,
    mcp_manager: Arc<boxxy_mcp::manager::McpClientManager>,
    mcp_statuses: Vec<(String, bool)>,
    mcp_catalog_fingerprint: u64,
}

impl ClawAgent {
    #[must_use]
    pub fn matches_config(&self, candidate: &AgentConfig) -> bool {
        &self.config == candidate
            && **boxxy_claw_protocol::characters::MCP_STATUS_CACHE.load() == self.mcp_statuses
            && self.mcp_manager.cached_plan_fingerprint() == Some(self.mcp_catalog_fingerprint)
    }

    #[must_use]
    pub fn matches_session(
        &self,
        candidate: &AgentConfig,
        pane_id: &str,
        session_id: &str,
    ) -> bool {
        self.pane_id == pane_id && self.session_id == session_id && self.matches_config(candidate)
    }

    #[must_use]
    pub fn display_model_label(&self) -> String {
        self.config.model.as_ref().map_or_else(
            || self.model_name.clone(),
            boxxy_models::ModelProvider::display_model_name,
        )
    }

    /// Runs an ephemeral single-answer `/btw` side query against the session's warm prefix
    /// with tool execution strictly disabled (`ToolChoice::None` + `ForbidToolsHook`),
    /// streaming reasoning titles and prose deltas to `BtwProgress`.
    #[allow(clippy::too_many_lines, clippy::result_large_err)]
    pub async fn generate_side_answer<P: Into<Message> + Send>(
        &self,
        prompt: P,
        history: Vec<Message>,
        request_id: uuid::Uuid,
        agent_name: &str,
        character_id: &str,
        tx_ui: &async_channel::Sender<ClawEngineEvent>,
    ) -> Result<(String, Option<boxxy_claw_protocol::UsageWrapper>), rig::completion::PromptError>
    {
        use futures_util::StreamExt as _;

        let start = std::time::Instant::now();
        let msg = prompt.into();
        let supports_wire_tool_choice_none = !matches!(
            self.config.model,
            Some(
                boxxy_models::ModelProvider::Ollama(_)
                    | boxxy_models::ModelProvider::LlamaCpp(_)
                    | boxxy_models::ModelProvider::OpenRouter(_)
                    | boxxy_models::ModelProvider::OpenAiCompatible { .. }
            )
        );

        let mut runner = self
            .agent
            .prompt(msg)
            .history(history)
            .add_hook(ForbidToolsHook);
        if supports_wire_tool_choice_none {
            runner = runner
                .tool_choice(rig::message::ToolChoice::None)
                .max_turns(1);
        } else {
            runner = runner.max_turns(2);
        }

        let mut stream = runner.stream();
        let mut reasoning_parts: std::collections::HashMap<usize, (String, Option<String>)> =
            std::collections::HashMap::new();
        let mut text_buf = String::new();
        let mut dirty_text = false;
        let mut last_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(100))
            .unwrap_or_else(std::time::Instant::now);
        let mut final_res: Option<rig::agent::PromptResponse> = None;

        while let Some(item_res) = stream.next().await {
            match item_res {
                Ok(rig::agent::MultiTurnStreamItem::StreamAssistantItem(
                    rig::streaming::Item::Event(ev),
                )) => match ev {
                    rig::streaming::StreamEvent::Start {
                        part,
                        kind: rig::streaming::PartKind::Reasoning,
                        ..
                    } => {
                        reasoning_parts.insert(part.index(), (String::new(), None));
                        let _ = tx_ui.try_send(ClawEngineEvent::BtwProgress {
                            request_id,
                            agent_name: agent_name.to_string(),
                            character_id: character_id.to_string(),
                            active_status: Some("Thinking…".to_string()),
                            text_delta: None,
                        });
                    }
                    rig::streaming::StreamEvent::Reasoning { part, text } => {
                        let (buf, last_title) = reasoning_parts
                            .entry(part.index())
                            .or_insert_with(|| (String::new(), None));
                        buf.push_str(&text);
                        if let Some(title) = boxxy_claw_protocol::live_reasoning_title(buf)
                            && last_title.as_deref() != Some(title.as_str())
                        {
                            *last_title = Some(title.clone());
                            let _ = tx_ui.try_send(ClawEngineEvent::BtwProgress {
                                request_id,
                                agent_name: agent_name.to_string(),
                                character_id: character_id.to_string(),
                                active_status: Some(format!("Thinking: {title}…")),
                                text_delta: None,
                            });
                        }
                    }
                    rig::streaming::StreamEvent::Text { text, .. } => {
                        text_buf.push_str(&text);
                        dirty_text = true;
                        if last_emit.elapsed() >= BTW_STREAM_INTERVAL {
                            last_emit = std::time::Instant::now();
                            dirty_text = false;
                            let _ = tx_ui.try_send(ClawEngineEvent::BtwProgress {
                                request_id,
                                agent_name: agent_name.to_string(),
                                character_id: character_id.to_string(),
                                active_status: None,
                                text_delta: Some(text_buf.clone()),
                            });
                        }
                    }
                    _ => {}
                },
                Ok(rig::agent::MultiTurnStreamItem::ModelTurnRetried { .. }) => {
                    reasoning_parts.clear();
                    text_buf.clear();
                    dirty_text = false;
                }
                Ok(rig::agent::MultiTurnStreamItem::FinalResponse(res)) => {
                    final_res = Some(res);
                }
                Ok(_) => {}
                Err(e) => {
                    if boxxy_sys_utils::env::debug_context() {
                        log::info!(
                            target: "model-context",
                            "\n=== BTW MODEL ERROR ===\n{e:?}\n=======================\n"
                        );
                    }
                    return Err(e);
                }
            }
        }

        if dirty_text {
            let _ = tx_ui.try_send(ClawEngineEvent::BtwProgress {
                request_id,
                agent_name: agent_name.to_string(),
                character_id: character_id.to_string(),
                active_status: None,
                text_delta: Some(text_buf),
            });
        }

        let res = final_res.ok_or_else(|| {
            rig::completion::PromptError::Provider(rig::error::ProviderError::Provider(
                "BTW stream terminated before FinalResponse".to_string(),
            ))
        })?;

        let duration = start.elapsed();
        let raw_output = res.output();
        let output = boxxy_ai_core::append_citations_to_output(&res.messages, &raw_output);
        let endpoints = &self.config.openai_compatible_endpoints;
        let context_window =
            boxxy_ai_core::model_context_window_with_endpoints(&self.config.model, endpoints);
        let usage =
            boxxy_ai_core::enrich_prompt_response_usage(&res, &self.config.model, endpoints);

        boxxy_telemetry::track_ai_turn(
            &self.provider_name,
            &self.model_name,
            "claw_btw",
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
            usage.input_tokens.unwrap_or(0),
            usage.output_tokens.unwrap_or(0),
        )
        .await;

        let mut wrapper = boxxy_claw_protocol::UsageWrapper::from(usage);
        wrapper.context_window = context_window;
        Ok((output, Some(wrapper)))
    }

    #[allow(clippy::result_large_err)]
    pub async fn chat<P: Into<Message> + Send>(
        &self,
        prompt: P,
        history: Vec<Message>,
    ) -> Result<
        (
            String,
            Option<boxxy_claw_protocol::UsageWrapper>,
            Option<Vec<Message>>,
        ),
        rig::completion::PromptError,
    > {
        self.chat_streaming(prompt, history, None).await
    }

    #[allow(clippy::too_many_lines, clippy::result_large_err)]
    pub async fn chat_streaming<P: Into<Message> + Send>(
        &self,
        prompt: P,
        history: Vec<Message>,
        stream_ctx: Option<TurnStreamContext>,
    ) -> Result<
        (
            String,
            Option<boxxy_claw_protocol::UsageWrapper>,
            Option<Vec<Message>>,
        ),
        rig::completion::PromptError,
    > {
        use futures_util::StreamExt as _;

        let start = std::time::Instant::now();
        let msg = prompt.into();

        let res_result: Result<rig::agent::PromptResponse, rig::completion::PromptError> =
            if let Some(sctx) = stream_ctx {
                let set_in_flight_status = |status: String| {
                    sctx.in_flight_snapshot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .active_status = Some(status);
                };
                set_in_flight_status("Thinking…".to_string());

                let turn_start_idx = history.len();
                let mut stream = self
                    .agent
                    .prompt(msg)
                    .history(history)
                    .add_hook(InFlightTranscriptHook {
                        slot: sctx.in_flight_snapshot.clone(),
                        turn_start_idx,
                        model: self.config.model.clone(),
                        endpoints: self.config.openai_compatible_endpoints.clone(),
                    })
                    .tool_concurrency(4)
                    .ordered_by_footprint(true)
                    .max_consecutive_malformed_tool_calls(Some(4))
                    .stream();

                let mut reasoning_parts: std::collections::HashMap<
                    usize,
                    (std::time::Instant, String, Option<String>),
                > = std::collections::HashMap::new();
                // Visible prose is never streamed chunk-by-chunk outside `/drama` typewriter mode;
                // the full response appears at once when the turn completes (`DiagnosisComplete`).
                // We only track whether the model has started composing text so any prior tool
                // status label resets cleanly to `"Thinking…"` once per text step.
                let mut composing_reply = false;
                let mut final_res: Option<rig::agent::PromptResponse> = None;

                while let Some(item_res) = stream.next().await {
                    match item_res {
                        Ok(rig::agent::MultiTurnStreamItem::StreamAssistantItem(
                            rig::streaming::Item::Event(ev),
                        )) => match ev {
                            rig::streaming::StreamEvent::Start {
                                part,
                                kind: rig::streaming::PartKind::Reasoning,
                                ..
                            } => {
                                composing_reply = false;
                                reasoning_parts.insert(
                                    part.index(),
                                    (std::time::Instant::now(), String::new(), None),
                                );
                                set_in_flight_status("Thinking…".to_string());
                                let _ = sctx
                                    .tx_ui
                                    .send(ClawEngineEvent::TurnTraceProgress {
                                        agent_name: sctx.agent_name.clone(),
                                        character_id: sctx.character_id.clone(),
                                        item: None,
                                        active_status: Some("Thinking…".to_string()),
                                    })
                                    .await;
                            }
                            rig::streaming::StreamEvent::Reasoning { part, text } => {
                                if let Some((_, buf, last_title)) =
                                    reasoning_parts.get_mut(&part.index())
                                {
                                    buf.push_str(&text);
                                    if let Some(title) =
                                        boxxy_claw_protocol::live_reasoning_title(buf)
                                        && last_title.as_deref() != Some(title.as_str())
                                    {
                                        *last_title = Some(title.clone());
                                        let status_str = format!("Thinking: {title}…");
                                        set_in_flight_status(status_str.clone());
                                        let _ = sctx
                                            .tx_ui
                                            .send(ClawEngineEvent::TurnTraceProgress {
                                                agent_name: sctx.agent_name.clone(),
                                                character_id: sctx.character_id.clone(),
                                                item: None,
                                                active_status: Some(status_str),
                                            })
                                            .await;
                                    }
                                }
                            }
                            rig::streaming::StreamEvent::End {
                                part,
                                content: rig::message::AssistantContent::Reasoning(r),
                            } => {
                                let duration_ms =
                                    reasoning_parts.remove(&part.index()).map(|(t0, _, _)| {
                                        u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX)
                                    });
                                if let Some((summary, clean_body)) =
                                    boxxy_claw_protocol::extract_reasoning_summary(&r.text)
                                {
                                    let thought = boxxy_claw_protocol::TurnTraceItem::Thought {
                                        summary,
                                        content: clean_body,
                                        duration_ms,
                                    };
                                    sctx.state
                                        .lock()
                                        .await
                                        .current_turn_trace
                                        .push(thought.clone());
                                    let _ = sctx
                                        .tx_ui
                                        .send(ClawEngineEvent::TurnTraceProgress {
                                            agent_name: sctx.agent_name.clone(),
                                            character_id: sctx.character_id.clone(),
                                            item: Some(thought),
                                            active_status: None,
                                        })
                                        .await;
                                }
                            }
                            rig::streaming::StreamEvent::Start {
                                kind: rig::streaming::PartKind::ToolCall,
                                name: Some(tool_name),
                                ..
                            } => {
                                composing_reply = false;
                                let status_str =
                                    boxxy_claw_protocol::busy_tool_label(tool_name.as_str(), true);
                                set_in_flight_status(status_str.clone());
                                let _ = sctx
                                    .tx_ui
                                    .send(ClawEngineEvent::TurnTraceProgress {
                                        agent_name: sctx.agent_name.clone(),
                                        character_id: sctx.character_id.clone(),
                                        item: None,
                                        active_status: Some(status_str),
                                    })
                                    .await;
                            }
                            rig::streaming::StreamEvent::Start {
                                kind: rig::streaming::PartKind::Text,
                                ..
                            }
                            | rig::streaming::StreamEvent::Text { .. }
                                if !composing_reply =>
                            {
                                composing_reply = true;
                                set_in_flight_status("Composing reply…".to_string());
                                let _ = sctx
                                    .tx_ui
                                    .send(ClawEngineEvent::TurnTraceProgress {
                                        agent_name: sctx.agent_name.clone(),
                                        character_id: sctx.character_id.clone(),
                                        item: None,
                                        active_status: Some("Thinking…".to_string()),
                                    })
                                    .await;
                            }
                            _ => {}
                        },
                        Ok(rig::agent::MultiTurnStreamItem::ToolExecutionStarted { tool_call }) => {
                            composing_reply = false;
                            let status_str = boxxy_claw_protocol::busy_tool_label(
                                tool_call.function.name.as_str(),
                                false,
                            );
                            set_in_flight_status(status_str.clone());
                            let _ = sctx
                                .tx_ui
                                .send(ClawEngineEvent::TurnTraceProgress {
                                    agent_name: sctx.agent_name.clone(),
                                    character_id: sctx.character_id.clone(),
                                    item: None,
                                    active_status: Some(status_str),
                                })
                                .await;
                        }
                        Ok(rig::agent::MultiTurnStreamItem::ToolResult { .. }) => {
                            composing_reply = false;
                            set_in_flight_status("Thinking…".to_string());
                            let _ = sctx
                                .tx_ui
                                .send(ClawEngineEvent::TurnTraceProgress {
                                    agent_name: sctx.agent_name.clone(),
                                    character_id: sctx.character_id.clone(),
                                    item: None,
                                    active_status: Some("Thinking…".to_string()),
                                })
                                .await;
                        }
                        Ok(
                            rig::agent::MultiTurnStreamItem::ModelTurnRetried { .. }
                            | rig::agent::MultiTurnStreamItem::ToolCall { .. },
                        ) => {
                            composing_reply = false;
                        }
                        Ok(rig::agent::MultiTurnStreamItem::FinalResponse(res)) => {
                            final_res = Some(res);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            return {
                                if boxxy_sys_utils::env::debug_context() {
                                    log::info!(
                                        target: "model-context",
                                        "\n=== MODEL ERROR ===\n{e:?}\n===================\n"
                                    );
                                }
                                Err(e)
                            };
                        }
                    }
                }

                final_res.ok_or_else(|| {
                    rig::completion::PromptError::Provider(rig::error::ProviderError::Provider(
                        "Agent stream terminated before FinalResponse".to_string(),
                    ))
                })
            } else {
                self.agent
                    .prompt(msg)
                    .history(history)
                    .tool_concurrency(4)
                    .ordered_by_footprint(true)
                    .max_consecutive_malformed_tool_calls(Some(4))
                    .await
            };

        let duration = start.elapsed();

        match res_result {
            Ok(res) => {
                let raw_output = res.output();
                let output = boxxy_ai_core::append_citations_to_output(&res.messages, &raw_output);
                let context_tokens = boxxy_ai_core::extract_response_context_tokens(&res);
                let endpoints = &self.config.openai_compatible_endpoints;
                let context_window = boxxy_ai_core::model_context_window_with_endpoints(
                    &self.config.model,
                    endpoints,
                );
                let usage = boxxy_ai_core::enrich_prompt_response_usage(
                    &res,
                    &self.config.model,
                    endpoints,
                );

                // Record invocation, latency, and input/output tokens in a single journal transaction
                boxxy_telemetry::track_ai_turn(
                    &self.provider_name,
                    &self.model_name,
                    "claw",
                    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
                    usage.input_tokens.unwrap_or(0),
                    usage.output_tokens.unwrap_or(0),
                )
                .await;

                let is_explicit = boxxy_sys_utils::env::debug_context();

                if is_explicit {
                    log::info!(
                        target: "model-context",
                        "\n=== MODEL RESPONSE ===\n{output}\n\nUSAGE OF ALL REQUESTS: {} input ({} cached), {} output\n======================\n",
                        usage.input_tokens.unwrap_or(0),
                        usage.cached_input_tokens.unwrap_or(0),
                        usage.output_tokens.unwrap_or(0),
                    );
                }

                let mut wrapper = boxxy_claw_protocol::UsageWrapper::from(usage);
                wrapper.prompt_cache = boxxy_ai_core::last_call_usage(&res).and_then(|last| {
                    boxxy_claw_protocol::PromptCache::new(
                        last.input_tokens.unwrap_or(0),
                        last.cached_input_tokens.unwrap_or(0),
                        boxxy_ai_core::supports_prompt_caching(&self.config.model),
                    )
                });
                if context_tokens > 0 {
                    wrapper.context_tokens = Some(context_tokens);
                }
                wrapper.context_window = context_window;

                Ok((output, Some(wrapper), Some(res.messages)))
            }
            Err(e) => {
                let is_explicit = boxxy_sys_utils::env::debug_context();

                if is_explicit {
                    log::info!(
                        target: "model-context",
                        "\n=== MODEL ERROR ===\n{e:?}\n===================\n"
                    );
                }
                Err(e)
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub async fn create_claw_agent(
    config: &AgentConfig,
    env: &Arc<dyn ClawEnvironment>,
    current_dir: &str,
    tx_ui: async_channel::Sender<ClawEngineEvent>,
    state: std::sync::Arc<tokio::sync::Mutex<SessionState>>,
    db: std::sync::Arc<tokio::sync::Mutex<Option<boxxy_db::Db>>>,
    session_id: String,
    pane_id: String,
    mcp_handle: Option<std::sync::Arc<boxxy_mcp::manager::McpClientManager>>,
) -> anyhow::Result<ClawAgent> {
    let Some(provider) = &config.model else {
        return Err(anyhow::anyhow!(
            "No Claw model selected. Please configure your models in Settings -> APIs -> Models Selection."
        ));
    };

    let (ipc_keys, ipc_ollama_url) = {
        let state_lock = state.lock().await;
        let keys = state_lock.api_keys.read().await.clone();
        let url = state_lock.ollama_url.read().await.clone();
        (keys, url)
    };

    // Merge on-disk/env credentials with any IPC-pushed session keys so per-character
    // overrides and guest roundtable speakers always see every configured provider key.
    let settings_snapshot = boxxy_settings::Settings::load();
    let creds = crate::engine::agent_config::merge_session_credentials(
        &settings_snapshot,
        &ipc_keys,
        &ipc_ollama_url,
    );

    let approval_handler = std::sync::Arc::new(ClawApprovalHandler {
        tx_ui: tx_ui.clone(),
        state: state.clone(),
        db: db.clone(),
        session_id: session_id.clone(),
        pane_id: pane_id.clone(),
    });

    let mut tool_server = ToolServer::new()
        .tool(crate::memories::MemoryStoreTool {
            db: db.clone(),
            current_dir: current_dir.to_string(),
            approval: approval_handler.clone(),
        })
        .tool(crate::memories::MemoryDeleteTool {
            db: db.clone(),
            current_dir: current_dir.to_string(),
            approval: approval_handler.clone(),
        })
        .tool(crate::memories::ConversationSearchTool {
            db: db.clone(),
            approval: approval_handler.clone(),
        })
        .tool(ActivateSkillTool {
            pane_id: pane_id.clone(),
            approval: approval_handler.clone(),
        })
        .tool(ListActiveAgentsTool {
            tx_ui: tx_ui.clone(),
            state: state.clone(),
            approval: approval_handler.clone(),
        })
        .tool(ReadPaneTool {
            tx_ui: tx_ui.clone(),
            state: state.clone(),
            approval: approval_handler.clone(),
        })
        .tool(RestoreBackgroundShellTool {
            env: (*env).clone(),
            tx_ui: tx_ui.clone(),
            approval: approval_handler.clone(),
        })
        .tool(ScheduleTaskTool {
            state: state.clone(),
            tx_ui: tx_ui.clone(),
            approval: approval_handler.clone(),
        })
        .tool(ListTasksTool {
            state: state.clone(),
            tx_ui: tx_ui.clone(),
            approval: approval_handler.clone(),
        })
        .tool(CancelTaskTool {
            state: state.clone(),
            tx_ui: tx_ui.clone(),
            approval: approval_handler.clone(),
        })
        .tool(SetGlobalIntentTool {
            approval: approval_handler.clone(),
        })
        .tool(SummonHeadlessWorkerTool {
            state: state.clone(),
            env: (*env).clone(),
            tx_ui: tx_ui.clone(),
            approval: approval_handler.clone(),
        });

    if !config.companion_mode {
        tool_server = tool_server
            .tool(SysShellTool {
                env: (*env).clone(),
                current_dir: current_dir.to_string(),
                approval: approval_handler.clone(),
            })
            .tool(StopCommandTool {
                env: (*env).clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::scrollback::ReadScrollbackTool {
                tx_ui: tx_ui.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(TerminalCommandTool {
                tx_ui: tx_ui.clone(),
                state: state.clone(),
                db: db.clone(),
                session_id: session_id.clone(),
                pane_id: pane_id.clone(),
            })
            .tool(DelegateTaskTool {
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(SpawnAgentTool {
                tx_ui: tx_ui.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(CloseAgentTool {
                tx_ui: tx_ui.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(AbortAgentTaskTool {
                tx_ui: tx_ui.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(SendKeystrokesTool {
                tx_ui: tx_ui.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::SubscribeToPaneTool {
                pane_id: pane_id.clone(),
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::AcquireLockTool {
                pane_id: pane_id.clone(),
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::ReleaseLockTool {
                pane_id: pane_id.clone(),
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::PublishEventTool {
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::AwaitTasksTool {
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(DelegateTaskAsyncTool {
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(SetAgentStateTool {
                state: state.clone(),
                tx_ui: tx_ui.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::OrchestrateAgentTool {
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::RequestAssistanceTool {
                pane_id: pane_id.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
            })
            .tool(crate::engine::tools::orchestration::InviteCharacterTool {
                pane_id: pane_id.clone(),
                state: state.clone(),
                approval: approval_handler.clone(),
                self_supports_images: provider.supports_image_generation(),
                image_capable_peers: config.image_capable_peers.clone(),
            });
    }

    if provider.supports_image_generation() {
        tool_server = tool_server.tool(crate::engine::tools::image::GenerateImageTool {
            provider: provider.clone(),
            creds: creds.clone(),
            current_dir: current_dir.to_string(),
            state: state.clone(),
            approval: approval_handler.clone(),
            base_url_override: None,
            generated_dir_override: None,
        });
    }

    if config.character_creator_enabled && !config.companion_mode {
        tool_server = tool_server.tool(
            crate::engine::tools::character_creator::PrepareCharacterAssetsTool {
                current_dir: current_dir.to_string(),
                state: state.clone(),
                approval: approval_handler.clone(),
                characters_dir_override: None,
            },
        );
    }

    let env_tools = (*env).clone();
    let approval = approval_handler.clone();
    tool_server = tool_server
        .tool(FileReadTool {
            env: env_tools.clone(),
            current_dir: current_dir.to_string(),
            approval: approval.clone(),
        })
        .tool(ListDirectoryTool {
            env: env_tools.clone(),
            current_dir: current_dir.to_string(),
            approval: approval.clone(),
        })
        .tool(GlobSearchTool {
            current_dir: current_dir.to_string(),
            approval: approval.clone(),
        })
        .tool(GrepSearchTool {
            current_dir: current_dir.to_string(),
            approval: approval.clone(),
        })
        .tool(GetSystemInfoTool {
            env: env_tools.clone(),
            approval: approval.clone(),
        })
        .tool(ListProcessesTool {
            env: env_tools.clone(),
            approval: approval.clone(),
        })
        .tool(HttpFetchTool {
            approval: approval.clone(),
        });

    if !config.companion_mode {
        tool_server = tool_server
            .tool(FileWriteTool {
                env: env_tools.clone(),
                current_dir: current_dir.to_string(),
                approval: approval.clone(),
            })
            .tool(ReplaceInFileTool {
                env: env_tools.clone(),
                current_dir: current_dir.to_string(),
                approval: approval.clone(),
            })
            .tool(FileDeleteTool {
                env: env_tools.clone(),
                current_dir: current_dir.to_string(),
                approval: approval.clone(),
            })
            .tool(KillProcessTool {
                env: env_tools.clone(),
                approval: approval.clone(),
            })
            .tool(RunBackgroundCommandTool {
                env: env_tools.clone(),
                approval: approval.clone(),
            })
            .tool(GetClipboardTool {
                env: env_tools.clone(),
                approval: approval.clone(),
            })
            .tool(SetClipboardTool {
                env: env_tools,
                approval,
            });
    }

    let use_native_search = config.web_search_local_enabled
        && config.web_search_master_enabled
        && config.use_native_search
        && provider.supports_native_search();

    if config.web_search_local_enabled && config.web_search_master_enabled && !use_native_search {
        let tavily_key = creds.api_keys.get("Tavily").cloned().unwrap_or_default();
        if !tavily_key.is_empty() {
            tool_server = tool_server.tool(boxxy_core_toolbox::WebSearchTool {
                provider: Box::new(boxxy_core_toolbox::TavilyProvider::new(tavily_key)),
                approval: approval_handler.clone(),
            });
        }
    }

    // --- Inject MCP Tools ---
    let mcp_manager = if let Some(mcp) = mcp_handle {
        mcp
    } else {
        boxxy_mcp::manager::global_manager().await
    };
    // Always sync the latest configs before building tools
    mcp_manager.update_configs(config.mcp_servers.clone()).await;
    mcp_manager
        .set_status_listener_if_unset(Arc::new(|statuses| {
            boxxy_claw_protocol::characters::update_mcp_status_cache(statuses);
        }))
        .await;
    // Assembles the catalog plan without blocking Turn 1 on cold servers already cached in SQLite
    // (while still probing loopback HTTP ports in < 1 ms to evict stopped local servers or clear
    // recovered transient circuit breakers).
    let mcp_plan = mcp_manager
        .build_catalog_plan(Some(approval_handler.clone()))
        .await;
    let mcp_statuses = mcp_manager.cached_server_statuses().await;
    boxxy_claw_protocol::characters::update_mcp_status_cache(mcp_statuses.clone());
    let mcp_debug_summary = mcp_plan.debug_summary();
    let (tool_server, mcp_preamble_section, mcp_catalog_fingerprint) =
        mcp_plan.into_parts(tool_server);

    let tool_handle = tool_server.run();
    let tools_summary = boxxy_sys_utils::env::debug_context()
        .then(|| boxxy_ai_core::summarize_tool_definitions(tool_handle.snapshot().definitions()));

    // --- Load Base Prompt ---
    let mut final_preamble =
        load_prompt_fallback("/dev/boxxy/BoxxyTerminal/prompts/claw.md", "claw.md");

    crate::engine::turn::append_preamble_section(&mut final_preamble, &config.preamble);
    crate::engine::turn::append_preamble_section(&mut final_preamble, &mcp_preamble_section);

    // --- Inject User Name ---
    if let Some(user_name) = &config.user_name {
        crate::engine::turn::append_preamble_section(
            &mut final_preamble,
            &format!(
                "[USER INFO]\nThe user's name is: {user_name}.\nYou should address them by this name when appropriate."
            ),
        );
    }

    // --- Inject Location Context (Static Across Turns for Prefix Caching) ---
    // Exact local time is injected per-turn in `## CURRENT TURN CONTEXT` in the user message,
    // keeping `final_preamble` byte-stable across turns and panes.
    if settings_snapshot.enable_os_context {
        boxxy_sys_utils::fetch_location_context().await;

        if let Some(loc) = boxxy_sys_utils::get_location_context() {
            crate::engine::turn::append_preamble_section(
                &mut final_preamble,
                &format!(
                    "[ENVIRONMENT CONTEXT]\nLocation: {}, {}\nTimezone: {}",
                    loc.city, loc.country, loc.timezone
                ),
            );
        }
    } else {
        let policy = load_prompt_fallback(
            "/dev/boxxy/BoxxyTerminal/prompts/privacy_policy.md",
            "privacy_policy.md",
        );
        crate::engine::turn::append_preamble_section(&mut final_preamble, &policy);
    }

    if !provider.supports_image_generation() {
        if config.image_capable_peers.is_empty() {
            crate::engine::turn::append_preamble_section(
                &mut final_preamble,
                "[IMAGE GENERATION AVAILABILITY]\n\
                Neither your current model nor any other character in the catalog is currently assigned an image-capable provider. \
                If the user asks to generate, draw, or edit an image, clearly explain that they can assign any character to Gemini, OpenAI, xAI, MiniMax, or OpenRouter in **Models Selection -> Character Overrides**, and do NOT substitute unsolicited ASCII art or SVG/script workarounds unless the user specifically asked for SVG or code.",
            );
        } else {
            let peers: Vec<String> = config
                .image_capable_peers
                .iter()
                .map(|(name, slug, prov)| format!("{name} (`@{slug}`, {prov})"))
                .collect();
            crate::engine::turn::append_preamble_section(
                &mut final_preamble,
                &format!(
                    "[IMAGE GENERATION AVAILABILITY]\n\
                    Your current model cannot generate images directly, but these characters have image generation enabled: {}. \
                    When the user asks to generate, draw, or edit an image, call `invite_character(character=\"...\", topic=\"...\", debate=false)` with a rich visual prompt in `topic` so they can step into the overlay for 1 turn and generate it.",
                    peers.join(", ")
                ),
            );
        }
    }

    // Last, so panes in different projects still share the cached prefix before it.
    if let Some(project) = &config.project_instructions {
        crate::engine::turn::append_preamble_section(&mut final_preamble, &project.render());
    }

    let (model, provider_name, model_name, reasoning) = build_provider_model(provider, &creds);

    let mut builder = model
        .into_agent_builder()
        .preamble(&final_preamble)
        .default_max_turns(100)
        .add_hook(
            ModelContextHook::new(&final_preamble)
                .with_conversation(format!(
                    "{} {model_name}",
                    session_id.get(..8).unwrap_or(&session_id)
                ))
                .with_mcp_plan_summary(mcp_debug_summary)
                .with_tools_summary(tools_summary),
        )
        .tool_server_handle(tool_handle);

    builder = configure_agent_builder(
        builder,
        provider,
        reasoning,
        &creds.openai_compatible_endpoints,
        Some(&session_id),
        false,
    );

    if use_native_search {
        builder = boxxy_ai_core::attach_native_search(builder, provider);
    }

    let agent = builder.build();

    Ok(ClawAgent {
        agent,
        provider_name,
        model_name,
        pane_id,
        session_id,
        config: config.clone(),
        mcp_manager,
        mcp_statuses,
        mcp_catalog_fingerprint,
    })
}
