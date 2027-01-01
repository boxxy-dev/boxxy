//! Unified `BoxxyAgent` wrapper and agent construction factories.

use crate::catalog::enrich_prompt_response_usage;
use crate::credentials::AiCredentials;
use crate::error::provider_failure;
use crate::hook::ModelContextHook;
use crate::providers::{build_provider_model_with_options, configure_agent_builder};
use crate::search::{append_citations_to_output, attach_native_search};
use crate::stream::{ReplyUpdate, log_debug_error, read_reply};
use boxxy_models::{ModelProvider, OpenAiCompatibleEndpoint};
use rig::agent::{Agent, PromptResponse};
use rig::completion::{PromptError, Usage};
use rig::message::Message;
use std::sync::Arc;

/// Tuple returned by [`BoxxyAgent`] turn methods: `(formatted_output, enriched_usage, committed_messages)`.
pub type AgentTurnOutput = (String, Option<Usage>, Option<Vec<Message>>);

enum BoxxyAgentInner {
    Ready(Box<Agent>),
    Error(String),
}

struct BoxxyAgentState {
    inner: BoxxyAgentInner,
    provider: Option<ModelProvider>,
    endpoints: Vec<OpenAiCompatibleEndpoint>,
}

/// Thread-safe, `O(1)`-cloneable AI agent wrapper shared across Boxxy's zero-tool turns,
/// background memory consolidators, session title generators, and script generators.
#[derive(Clone)]
pub struct BoxxyAgent {
    state: Arc<BoxxyAgentState>,
}

impl BoxxyAgent {
    /// Returns `true` if a model was configured and the underlying [`Agent`] is ready.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        matches!(self.state.inner, BoxxyAgentInner::Ready(_))
    }

    /// Returns the [`ModelProvider`] backing this agent, if configured.
    #[must_use]
    pub fn provider(&self) -> Option<&ModelProvider> {
        self.state.provider.as_ref()
    }

    fn ready_agent(&self) -> Result<&Agent, &str> {
        match &self.state.inner {
            BoxxyAgentInner::Ready(agent) => Ok(agent),
            BoxxyAgentInner::Error(msg) => Err(msg.as_str()),
        }
    }

    fn provider_err(msg: &str) -> PromptError {
        provider_failure(msg)
    }

    fn finalize_response(&self, res: PromptResponse) -> AgentTurnOutput {
        let raw_output = res.output();
        let output = append_citations_to_output(&res.messages, &raw_output);
        if boxxy_sys_utils::env::debug_context() {
            log::info!(
                target: "model-context",
                "\n=== MODEL RESPONSE ===\n{output}\n======================\n"
            );
        }
        let usage = enrich_prompt_response_usage(&res, &self.state.provider, &self.state.endpoints);
        (output, Some(usage), Some(res.messages))
    }

    /// Executes a turn with conversation `history`, enriching token cost and URL citations.
    ///
    /// # Errors
    /// Returns [`PromptError`] if no model is configured or if the provider request fails.
    #[expect(
        clippy::result_large_err,
        reason = "PromptError is Rig's canonical error type returned across async turn boundaries"
    )]
    pub async fn chat<P: Into<Message> + Send>(
        &self,
        prompt: P,
        history: Vec<Message>,
    ) -> Result<AgentTurnOutput, PromptError> {
        let agent = self.ready_agent().map_err(Self::provider_err)?;
        let msg = prompt.into();

        match agent.prompt(msg).history(history).await {
            Ok(res) => Ok(self.finalize_response(res)),
            Err(e) => {
                log_debug_error(&e);
                Err(e)
            }
        }
    }

    /// Streams a turn with conversation `history`, invoking `on_reasoning_done(thought, duration_ms)`
    /// as reasoning blocks finish and `on_text_delta(accumulated_text)` at ~45 ms intervals (plus a
    /// guaranteed final flush when streaming completes).
    ///
    /// # Errors
    /// Returns [`PromptError`] if no model is configured, the stream errors, or ends before `FinalResponse`.
    #[expect(
        clippy::result_large_err,
        reason = "PromptError is Rig's canonical error type returned across async turn boundaries"
    )]
    pub async fn chat_streaming<P, FReasoning, FText>(
        &self,
        prompt: P,
        history: Vec<Message>,
        mut on_reasoning_done: FReasoning,
        mut on_text_delta: FText,
    ) -> Result<AgentTurnOutput, PromptError>
    where
        P: Into<Message> + Send,
        FReasoning: FnMut(String, u64) + Send,
        FText: FnMut(&str) + Send,
    {
        let agent = self.ready_agent().map_err(Self::provider_err)?;
        let msg = prompt.into();

        let res = read_reply(
            agent.prompt(msg).history(history).stream(),
            |update| match update {
                ReplyUpdate::ReasoningDone { text, duration_ms } => {
                    on_reasoning_done(text.to_owned(), duration_ms);
                }
                ReplyUpdate::Text(text) => on_text_delta(text),
                ReplyUpdate::ReasoningStarted | ReplyUpdate::Reasoning(_) => {}
            },
        )
        .await?;
        Ok(self.finalize_response(res))
    }

    /// Executes a single stateless prompt with empty conversation history.
    ///
    /// # Errors
    /// Returns [`PromptError`] if no model is configured or if the provider request fails.
    #[expect(
        clippy::result_large_err,
        reason = "PromptError is Rig's canonical error type returned across async turn boundaries"
    )]
    pub async fn prompt(&self, prompt: &str) -> Result<AgentTurnOutput, PromptError> {
        self.chat(prompt, Vec::new()).await
    }
}

/// Configuration options for [`create_agent_with_config`].
#[derive(Debug, Clone, Default)]
pub struct AgentOptions {
    pub enable_native_search: bool,
    pub stateless: bool,
    pub session_cache_key: Option<String>,
}

/// Instantiates a [`BoxxyAgent`] with portable caching and reasoning options (native search disabled).
#[must_use]
pub fn create_agent(
    provider: &Option<ModelProvider>,
    creds: &AiCredentials,
    system_prompt: &str,
) -> BoxxyAgent {
    create_agent_with_options(provider, creds, system_prompt, false)
}

/// Instantiates a [`BoxxyAgent`] with portable caching, reasoning, `ModelContextHook` observability,
/// and optional provider-native web search.
#[must_use]
pub fn create_agent_with_options(
    provider: &Option<ModelProvider>,
    creds: &AiCredentials,
    system_prompt: &str,
    enable_native_search: bool,
) -> BoxxyAgent {
    create_agent_with_config(
        provider,
        creds,
        system_prompt,
        &AgentOptions {
            enable_native_search,
            stateless: false,
            session_cache_key: None,
        },
    )
}

/// Instantiates a [`BoxxyAgent`] with full control over native search, stateless `/incognito`
/// wire configuration (`"store": false` and cache suppression), and session cache routing.
#[must_use]
pub fn create_agent_with_config(
    provider: &Option<ModelProvider>,
    creds: &AiCredentials,
    system_prompt: &str,
    options: &AgentOptions,
) -> BoxxyAgent {
    let Some(p) = provider.as_ref() else {
        return BoxxyAgent {
            state: Arc::new(BoxxyAgentState {
                inner: BoxxyAgentInner::Error(
                    "No AI model selected. Please configure your models in Preferences -> APIs -> Models Selection."
                        .to_owned(),
                ),
                provider: None,
                endpoints: creds.openai_compatible_endpoints.clone(),
            }),
        };
    };

    let (model, _provider_name, _model_name, reasoning) =
        build_provider_model_with_options(p, creds, options.stateless);

    let mut builder = model
        .into_agent_builder()
        .preamble(system_prompt)
        .add_hook(ModelContextHook::new(system_prompt));

    builder = configure_agent_builder(
        builder,
        p,
        reasoning,
        &creds.openai_compatible_endpoints,
        options.session_cache_key.as_deref(),
        options.stateless,
    );

    if options.enable_native_search {
        builder = attach_native_search(builder, p);
    }

    BoxxyAgent {
        state: Arc::new(BoxxyAgentState {
            inner: BoxxyAgentInner::Ready(Box::new(builder.build())),
            provider: Some(p.clone()),
            endpoints: creds.openai_compatible_endpoints.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boxxy_models::{CustomModelConfig, OpenAiApiRoute};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn chat_streaming_flushes_trailing_text_and_tracks_reasoning_and_cost() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            let mut req_buf = [0_u8; 4096];
            let _ = socket.read(&mut req_buf).await;

            // Emit SSE chunks rapidly (< 45 ms apart) with reasoning + split text + usage
            // and `[DONE]` without `finish_reason` to exercise `done_without_finish_reason`.
            let sse_body = concat!(
                "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"Step 1\"}}]}\n\n",
                "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"world!\"}}],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":500,\"total_tokens\":1500}}\n\n",
                "data: [DONE]\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse_body.len(),
                sse_body
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write sse");
        });

        let mut ep = OpenAiCompatibleEndpoint::preset_local_server();
        ep.name = "MockServer".to_string();
        ep.base_url = format!("http://{addr}/v1/");
        ep.zero_cost = false;
        ep.models.push(CustomModelConfig {
            id: "mock-model".to_string(),
            display_name: "Mock Model".to_string(),
            route: OpenAiApiRoute::ChatCompletions,
            context_window: Some(32_768),
            thinking_levels: Vec::new(),
            input_cost_per_1m: Some(2.0),
            output_cost_per_1m: Some(4.0),
        });

        let creds = AiCredentials::default().with_custom_endpoints(vec![ep]);
        let provider = Some(ModelProvider::OpenAiCompatible {
            provider_name: "MockServer".to_string(),
            model_id: "mock-model".to_string(),
            thinking: None,
        });

        let agent = create_agent(&provider, &creds, "Test system prompt");
        assert!(agent.is_ready());

        let mut captured_thoughts = Vec::new();
        let mut last_streamed_text = String::new();

        let (output, usage_opt, messages_opt) = agent
            .chat_streaming(
                "Ping",
                Vec::new(),
                |thought, _dur_ms| captured_thoughts.push(thought),
                |delta_snapshot| {
                    delta_snapshot.clone_into(&mut last_streamed_text);
                },
            )
            .await
            .expect("streaming call succeeds");

        server.await.expect("server task finishes");

        assert_eq!(output, "Hello world!");
        // Trailing "world!" arrived within 45 ms of "Hello " and must still be flushed!
        assert_eq!(last_streamed_text, "Hello world!");
        assert_eq!(captured_thoughts, vec!["Step 1".to_string()]);
        assert!(messages_opt.is_some_and(|m| !m.is_empty()));

        let usage = usage_opt.expect("usage returned");
        assert_eq!(usage.input_tokens, Some(1_000));
        assert_eq!(usage.output_tokens, Some(500));
        // 1,000 * $2/1M ($0.002) + 500 * $4/1M ($0.002) = $0.004
        let total_cost = usage.cost.expect("custom pricing applied").total;
        assert!((total_cost - 0.004).abs() < 1e-9);
    }

    #[tokio::test]
    async fn stateless_responses_agent_sends_store_false_and_scopes_finish_reasons() {
        use crate::providers::needs_relaxed_finish_reasons;
        use boxxy_models::{AnthropicModel, GeminiModel, OpenAiModel};

        assert!(!needs_relaxed_finish_reasons(&ModelProvider::Gemini(
            GeminiModel::Flash3_8,
            None
        )));
        assert!(!needs_relaxed_finish_reasons(&ModelProvider::Anthropic(
            AnthropicModel::ClaudeSonnet5,
            None
        )));
        assert!(!needs_relaxed_finish_reasons(&ModelProvider::OpenAi(
            OpenAiModel::Gpt6Astra,
            None
        )));
        assert!(needs_relaxed_finish_reasons(&ModelProvider::Ollama(
            "qwen3:8b".to_string()
        )));
        assert!(needs_relaxed_finish_reasons(&ModelProvider::LlamaCpp(
            "local-model.gguf".to_string()
        )));
        assert!(needs_relaxed_finish_reasons(&ModelProvider::OpenRouter(
            boxxy_models::OpenRouterConfig::new("anthropic/claude-sonnet-5")
        )));
        assert!(needs_relaxed_finish_reasons(
            &ModelProvider::OpenAiCompatible {
                provider_name: "Local".to_string(),
                model_id: "m".to_string(),
                thinking: None,
            }
        ));

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            let mut req_buf = vec![0_u8; 8192];
            let n = socket.read(&mut req_buf).await.expect("read request");
            let raw_req = String::from_utf8_lossy(&req_buf[..n]).into_owned();

            let json_body = "{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"ephemeral ok\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"total_tokens\":12}}";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                json_body.len(),
                json_body
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            raw_req
        });

        let mut ep = OpenAiCompatibleEndpoint::preset_local_server();
        ep.name = "MockResponses".to_string();
        ep.base_url = format!("http://{addr}/v1");
        ep.models
            .push(CustomModelConfig::new("gpt-6.2-sol").with_route(OpenAiApiRoute::Responses));

        let creds = AiCredentials::default().with_custom_endpoints(vec![ep]);
        let provider = Some(ModelProvider::OpenAiCompatible {
            provider_name: "MockResponses".to_string(),
            model_id: "gpt-6.2-sol".to_string(),
            thinking: None,
        });

        let agent = create_agent_with_config(
            &provider,
            &creds,
            "Incognito instructions",
            &AgentOptions {
                enable_native_search: false,
                stateless: true,
                session_cache_key: Some("must-not-be-sent".to_string()),
            },
        );

        let (reply, _, _) = agent.prompt("Hello").await.expect("stateless prompt");
        assert_eq!(reply, "ephemeral ok");

        let raw_req = server.await.expect("server captured request");
        let (hdr_str, body_str) = raw_req.split_once("\r\n\r\n").expect("HTTP body");
        assert!(
            !hdr_str.to_ascii_lowercase().contains("\nauthorization:"),
            "unauthenticated custom endpoint must omit Authorization header: {hdr_str}"
        );
        let parsed: serde_json::Value = serde_json::from_str(body_str).expect("JSON body");
        assert_eq!(parsed.get("store"), Some(&serde_json::json!(false)));
        assert!(parsed.get("prompt_cache_key").is_none());
    }

    async fn spawn_mock_codex_sse_server() -> (std::net::SocketAddr, tokio::task::JoinHandle<String>)
    {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            let mut req_buf = Vec::with_capacity(8192);
            let mut chunk = [0_u8; 4096];
            loop {
                let n = socket.read(&mut chunk).await.expect("read request");
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&chunk[..n]);
                if let Some(hdr_end) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr_str = String::from_utf8_lossy(&req_buf[..hdr_end]);
                    let content_len = hdr_str
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if req_buf.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            let raw_req = String::from_utf8_lossy(&req_buf).into_owned();

            let sse_body = concat!(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_codex_1\",\"object\":\"response\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
                "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Codex OAuth ok\"}\n\n",
                "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_codex_1\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Codex OAuth ok\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":120,\"output_tokens\":15,\"total_tokens\":135}}}\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse_body.len(),
                sse_body
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write codex sse");
            raw_req
        });

        (addr, server)
    }

    #[tokio::test]
    async fn chatgpt_signed_in_model_streams_codex_sse_with_account_id_and_reasoning() {
        const CHILD_ENV: &str = "BOXXY_TEST_CHATGPT_SIGNED_IN_CHILD";

        if std::env::var_os(CHILD_ENV).is_none() {
            let (addr, server) = spawn_mock_codex_sse_server().await;

            let tmp = tempfile::tempdir().expect("tempdir");
            let auth_dir = tmp.path().join("auth");
            std::fs::create_dir_all(&auth_dir).expect("create auth dir");
            let future_exp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("epoch")
                .as_secs()
                + 3600;
            std::fs::write(
                auth_dir.join("chatgpt.json"),
                serde_json::json!({
                    "access_token": "synthetic-oauth-access-token",
                    "refresh_token": "synthetic-oauth-refresh-token",
                    "account_id": "acct_codex_test",
                    "expires_at": future_exp
                })
                .to_string(),
            )
            .expect("write chatgpt.json");

            let exe = std::env::current_exe().expect("test exe");
            let out = tokio::process::Command::new(exe)
                .args([
                    "--exact",
                    "agent::tests::chatgpt_signed_in_model_streams_codex_sse_with_account_id_and_reasoning",
                    "--nocapture",
                ])
                .env(CHILD_ENV, "1")
                .env("BOXXY_CONFIG_DIR", tmp.path())
                .env("CHATGPT_API_BASE", format!("http://{addr}/backend-api/codex"))
                .output()
                .await
                .expect("run child test");

            assert!(
                out.status.success(),
                "child failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );

            let raw_req = server.await.expect("server request");
            let (headers_str, body_str) = raw_req.split_once("\r\n\r\n").expect("HTTP split");
            let headers_lower = headers_str.to_ascii_lowercase();
            assert!(headers_lower.contains("authorization: bearer synthetic-oauth-access-token"));
            assert!(headers_lower.contains("chatgpt-account-id: acct_codex_test"));
            assert!(headers_lower.contains("session-id: sess-codex-42"));

            let parsed: serde_json::Value = serde_json::from_str(body_str).expect("JSON body");
            assert_eq!(parsed.get("store"), Some(&serde_json::json!(false)));
            assert_eq!(
                parsed.get("prompt_cache_key"),
                Some(&serde_json::json!("sess-codex-42"))
            );
            assert_eq!(
                parsed.get("reasoning"),
                Some(&serde_json::json!({"effort": "high", "summary": "auto"}))
            );
            return;
        }

        let _ = crate::refresh_chatgpt_auth_status();
        let provider = Some(ModelProvider::ChatGpt(
            boxxy_models::ChatGptModel::new("gpt-6.2-sol"),
            Some(boxxy_models::ThinkingLevel::High),
        ));
        let creds = AiCredentials::default();
        let agent = create_agent_with_config(
            &provider,
            &creds,
            "Codex system instructions",
            &AgentOptions {
                enable_native_search: true,
                stateless: false,
                session_cache_key: Some("sess-codex-42".to_string()),
            },
        );

        let mut streamed = String::new();
        let (reply, usage_opt, _) = agent
            .chat_streaming(
                "Ping Codex",
                Vec::new(),
                |_, _| {},
                |delta| delta.clone_into(&mut streamed),
            )
            .await
            .expect("codex chat_streaming");

        assert_eq!(reply, "Codex OAuth ok");
        assert_eq!(streamed, "Codex OAuth ok");
        let usage = usage_opt.expect("usage present");
        assert_eq!(usage.total_tokens, Some(135));
        assert!(usage.cost.is_none());
    }

    #[tokio::test]
    async fn ollama_is_asked_for_a_context_that_fits_the_prompt() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            let body = loop {
                let n = socket.read(&mut chunk).await.expect("read request");
                assert!(n > 0, "incomplete request");
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((_, body)) = text.split_once("\r\n\r\n")
                    && let Ok(json) = serde_json::from_str::<serde_json::Value>(body)
                {
                    break json;
                }
            };
            let reply = r#"{"model":"qwen3:8b","created_at":"2026-01-01T00:00:00Z","message":{"role":"assistant","content":"ok"},"done":true,"done_reason":"stop"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            body
        });

        let creds = AiCredentials::new(std::collections::HashMap::new(), format!("http://{addr}"));
        let model = Some(ModelProvider::Ollama("qwen3:8b".to_string()));
        let (reply, ..) = create_agent(&model, &creds, "System")
            .chat("Hello", Vec::new())
            .await
            .expect("reply");
        assert_eq!(reply, "ok");
        let body = server.await.expect("request");
        assert_eq!(body["options"]["num_ctx"], 32_768, "{body}");
    }

    #[tokio::test]
    async fn openrouter_wire_encodes_reasoning_effort_and_provider_routing() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            let mut captured = Vec::with_capacity(2);
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.expect("accept client");
                let mut req_buf = Vec::with_capacity(8192);
                let mut chunk = [0_u8; 4096];
                loop {
                    let n = socket.read(&mut chunk).await.expect("read request");
                    if n == 0 {
                        break;
                    }
                    req_buf.extend_from_slice(&chunk[..n]);
                    if let Some(hdr_end) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_str = String::from_utf8_lossy(&req_buf[..hdr_end]);
                        let content_len = hdr_str
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if req_buf.len() >= hdr_end + 4 + content_len {
                            break;
                        }
                    }
                }
                let raw_req = String::from_utf8_lossy(&req_buf).into_owned();
                let json_body = "{\"id\":\"gen_1\",\"object\":\"chat.completion\",\"created\":1,\"model\":\"vendor/reasoning-model\",\"choices\":[{\"index\":0,\"message\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":2,\"total_tokens\":10}}";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    json_body.len(),
                    json_body
                );
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("write response");
                captured.push(raw_req);
            }
            captured
        });

        // 1. Explicit thinking level + comma-separated provider routing + session ID
        let or_configured = ModelProvider::OpenRouter(
            boxxy_models::OpenRouterConfig::new("vendor/reasoning-model")
                .with_thinking(Some(boxxy_models::ThinkingLevel::Medium))
                .with_provider_routing(Some("google-vertex, fireworks".to_string())),
        );
        let reasoning = crate::resolve_model_reasoning(
            &or_configured,
            or_configured.effective_thinking_level(),
        );
        let model_1 = rig::providers::openai::OpenAIConfig::with_key(
            &rig::providers::openai::wire::OPENROUTER,
            "or-synthetic-key",
        )
        .with_base_url(format!("http://{addr}/v1"))
        .client()
        .chat("vendor/reasoning-model");
        let agent_1 = crate::configure_agent_builder(
            rig::agent::AgentBuilder::new(model_1),
            &or_configured,
            reasoning,
            &[],
            Some("sess-or-1"),
            false,
        )
        .preamble("System")
        .build();

        let resp_1 = agent_1
            .prompt("Hello")
            .await
            .expect("openrouter configured prompt");
        assert_eq!(resp_1.output(), "ok");

        // 2. Default thinking (None) + empty provider routing + stateless
        let or_default = ModelProvider::OpenRouter(boxxy_models::OpenRouterConfig::new(
            "vendor/reasoning-model",
        ));
        let model_2 = rig::providers::openai::OpenAIConfig::with_key(
            &rig::providers::openai::wire::OPENROUTER,
            "or-synthetic-key",
        )
        .with_base_url(format!("http://{addr}/v1"))
        .client()
        .chat("vendor/reasoning-model");
        let agent_2 = crate::configure_agent_builder(
            rig::agent::AgentBuilder::new(model_2),
            &or_default,
            crate::resolve_model_reasoning(&or_default, or_default.effective_thinking_level()),
            &[],
            Some("sess-ignored-in-stateless"),
            true,
        )
        .preamble("System")
        .build();

        let resp_2 = agent_2
            .prompt("Hello")
            .await
            .expect("openrouter default prompt");
        assert_eq!(resp_2.output(), "ok");

        let captured = server.await.expect("captured requests");
        let (_, body_1_str) = captured[0].split_once("\r\n\r\n").expect("HTTP body 1");
        let body_1: serde_json::Value = serde_json::from_str(body_1_str).expect("JSON 1");
        assert_eq!(body_1["model"], "vendor/reasoning-model");
        assert_eq!(body_1["reasoning"], serde_json::json!({"effort": "medium"}));
        assert_eq!(
            body_1["provider"],
            serde_json::json!({
                "order": ["google-vertex", "fireworks"],
                "only": ["google-vertex", "fireworks"]
            })
        );
        assert_eq!(body_1["session_id"], "sess-or-1");

        let (_, body_2_str) = captured[1].split_once("\r\n\r\n").expect("HTTP body 2");
        let body_2: serde_json::Value = serde_json::from_str(body_2_str).expect("JSON 2");
        assert!(body_2.get("reasoning").is_none());
        assert!(body_2.get("provider").is_none());
        assert!(body_2.get("session_id").is_none());
    }

    #[tokio::test]
    async fn openrouter_search_joins_the_own_tools_and_a_run_can_drop_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            let mut bodies = Vec::with_capacity(2);
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.expect("accept");
                let mut request = Vec::new();
                let mut chunk = [0_u8; 4096];
                let body = loop {
                    let n = socket.read(&mut chunk).await.expect("read request");
                    assert!(n > 0, "incomplete request");
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some((_, body)) = text.split_once("\r\n\r\n")
                        && let Ok(json) = serde_json::from_str::<serde_json::Value>(body)
                    {
                        break json;
                    }
                };
                bodies.push(body);
                let reply = serde_json::json!({
                    "id": "gen_1",
                    "object": "chat.completion",
                    "created": 1,
                    "model": "meta/muse-ember",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": "Found it.",
                            "annotations": [{
                                "type": "url_citation",
                                "url_citation": { "url": "https://example.com/a", "title": "Example" }
                            }]
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 8, "completion_tokens": 2, "total_tokens": 10 }
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("write response");
            }
            bodies
        });

        let provider =
            ModelProvider::OpenRouter(boxxy_models::OpenRouterConfig::new("meta/muse-ember"));
        let model = rig::providers::openai::OpenAIConfig::with_key(
            &rig::providers::openai::wire::OPENROUTER,
            "or-synthetic-key",
        )
        .with_base_url(format!("http://{addr}/v1"))
        .client()
        .chat("meta/muse-ember");
        let agent = attach_native_search(
            rig::agent::AgentBuilder::new(model).tool(InspectModuleTool),
            &provider,
        )
        .build();

        let reply = agent.prompt("Search").await.expect("reply with search");
        assert_eq!(
            append_citations_to_output(&reply.messages, &reply.output()),
            "Found it.\n\n**Sources:**\n- [Example](https://example.com/a)"
        );
        agent
            .prompt("No tools")
            .merge_additional_params(crate::without_hosted_tools())
            .await
            .expect("reply without search");

        let bodies = server.await.expect("requests");
        let search = serde_json::json!({
            "type": "openrouter:web_search",
            "parameters": { "max_uses": 5 }
        });
        let tools = bodies[0]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), 2, "{tools:?}");
        assert_eq!(tools[0]["function"]["name"], "inspect_module");
        assert_eq!(tools[1], search);
        let tools = bodies[1]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), 1, "{tools:?}");
        assert_eq!(tools[0]["function"]["name"], "inspect_module");
    }

    #[derive(Debug, serde::Deserialize)]
    struct InspectModuleArgs {
        module: String,
    }

    struct InspectModuleTool;

    impl rig::tool::Tool for InspectModuleTool {
        const NAME: &'static str = "inspect_module";
        type Error = rig::tool::ToolExecutionError;
        type Args = InspectModuleArgs;
        type Output = String;

        fn description(&self) -> String {
            "Inspects a synthetic module.".to_owned()
        }

        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "module": { "type": "string" }
                },
                "required": ["module"],
                "additionalProperties": false
            })
        }

        fn map_error(&self, error: Self::Error) -> rig::tool::ToolExecutionError {
            error
        }

        fn call(
            &self,
            _context: &mut rig::tool::ToolContext,
            args: Self::Args,
        ) -> impl std::future::Future<Output = Result<Self::Output, Self::Error>> + Send {
            std::future::ready(Ok(format!("module `{}` ok", args.module)))
        }
    }

    async fn read_http_json_request(socket: &mut tokio::net::TcpStream) -> serde_json::Value {
        let mut req_buf = Vec::with_capacity(8192);
        let mut chunk = [0_u8; 4096];
        loop {
            let n = socket.read(&mut chunk).await.expect("read request");
            assert!(n > 0, "client closed before sending full HTTP body");
            req_buf.extend_from_slice(&chunk[..n]);
            if let Some(hdr_end) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let hdr_str = String::from_utf8_lossy(&req_buf[..hdr_end]);
                let content_len = hdr_str
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if req_buf.len() >= hdr_end + 4 + content_len {
                    let body_slice = &req_buf[hdr_end + 4..hdr_end + 4 + content_len];
                    return serde_json::from_slice(body_slice).expect("valid JSON body");
                }
            }
        }
    }

    #[tokio::test]
    async fn openai_responses_multi_turn_tool_replay_preserves_call_ids_status_and_omits_temperature()
     {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            let scripted_replies = [
                "{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"id\":\"fc_item_1\",\"call_id\":\"call_mod_42\",\"name\":\"inspect_module\",\"arguments\":\"{\\\"module\\\":\\\"parser\\\"}\",\"status\":\"completed\"}],\"usage\":{\"input_tokens\":40,\"output_tokens\":10,\"total_tokens\":50}}",
                "{\"id\":\"resp_2\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_2\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Parser module verified.\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":65,\"output_tokens\":8,\"total_tokens\":73}}",
                "{\"id\":\"resp_3\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_3\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Summary complete.\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":90,\"output_tokens\":6,\"total_tokens\":96}}",
            ];

            let mut captured_bodies = Vec::with_capacity(scripted_replies.len());
            for reply_json in scripted_replies {
                let (mut socket, _) = listener.accept().await.expect("accept client");
                captured_bodies.push(read_http_json_request(&mut socket).await);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply_json.len(),
                    reply_json
                );
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("write response");
            }
            captured_bodies
        });

        let provider = ModelProvider::OpenAi(
            boxxy_models::OpenAiModel::new("gpt-6.2-sol"),
            Some(boxxy_models::ThinkingLevel::High),
        );
        let reasoning =
            crate::resolve_model_reasoning(&provider, provider.effective_thinking_level());
        let tool_handle = rig::tool::server::ToolServer::new()
            .tool(InspectModuleTool)
            .run();
        let model = rig::providers::openai::OpenAIConfig::new("sk-synthetic-test")
            .with_base_url(format!("http://{addr}/v1"))
            .client()
            .completion("gpt-6.2-sol");

        let agent = crate::configure_agent_builder(
            rig::agent::AgentBuilder::new(model)
                .preamble("System instructions")
                .max_turns(4)
                .tool_server_handle(tool_handle),
            &provider,
            reasoning,
            &[],
            Some("sess-responses-wire"),
            false,
        )
        .build();

        // Turn 1: triggers `inspect_module` tool call + tool output continuation
        let turn1 = agent
            .prompt("Check parser module")
            .await
            .expect("turn 1 succeeds");
        assert_eq!(turn1.output(), "Parser module verified.");

        // Turn 2: replays `turn1.messages` across `.history(...)`
        let turn2 = agent
            .prompt("Summarize in two words")
            .history(turn1.messages)
            .await
            .expect("turn 2 succeeds");
        assert_eq!(turn2.output(), "Summary complete.");

        let bodies = server.await.expect("captured 3 requests");
        assert_eq!(bodies.len(), 3);

        for (idx, body) in bodies.iter().enumerate() {
            assert!(
                body.get("temperature").is_none(),
                "request {idx} must never inject unsolicited temperature on reasoning models: {body}"
            );
            assert_eq!(
                body.get("reasoning"),
                Some(&serde_json::json!({"effort": "high", "summary": "auto"})),
                "request {idx} must carry configured reasoning effort and summary"
            );
        }

        // Both Request 2 (intra-turn tool continuation) and Request 3 (cross-turn history replay)
        // must round-trip `function_call` and `function_call_output` with matching `call_id` & `status`.
        for (req_label, body) in [
            ("intra-turn step 2", &bodies[1]),
            ("cross-turn replay", &bodies[2]),
        ] {
            let input = body["input"]
                .as_array()
                .expect("Responses API `input` array");
            let fn_call = input
                .iter()
                .find(|item| item["type"] == "function_call")
                .unwrap_or_else(|| panic!("{req_label}: missing function_call in {input:?}"));
            assert_eq!(fn_call["call_id"], "call_mod_42");
            assert_eq!(fn_call["name"], "inspect_module");
            assert_eq!(fn_call["status"], "completed");

            let fn_out = input
                .iter()
                .find(|item| item["type"] == "function_call_output")
                .unwrap_or_else(|| {
                    panic!("{req_label}: missing function_call_output in {input:?}")
                });
            assert_eq!(fn_out["call_id"], "call_mod_42");
            assert_eq!(fn_out["output"], "module `parser` ok");
            assert_eq!(fn_out["status"], "completed");
        }
    }

    /// Serves `replies` (status line, extra headers, JSON body) in order and returns the requests.
    async fn spawn_json_server(
        replies: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (String, Arc<parking_lot::Mutex<Vec<serde_json::Value>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        let bodies = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured = Arc::clone(&bodies);
        tokio::spawn(async move {
            for (status, headers, reply) in replies {
                let (mut socket, _) = listener.accept().await.expect("accept client");
                let body = read_http_json_request(&mut socket).await;
                captured.lock().push(body);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("write response");
            }
        });
        (base, bodies)
    }

    const ANTHROPIC_REPLY: &str = r#"{"id":"msg_9","type":"message","role":"assistant","model":"claude-sonnet-5","content":[{"type":"text","text":"Done."}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":5,"output_tokens":2}}"#;
    const OPENAI_REPLY: &str = r#"{"id":"resp_9","object":"response","model":"gpt-6.2-sol","status":"completed","output":[{"type":"message","id":"msg_9","status":"completed","role":"assistant","content":[{"type":"output_text","text":"Done.","annotations":[]}]}],"usage":{"input_tokens":5,"output_tokens":2,"total_tokens":7}}"#;

    fn anthropic_agent(base: &str) -> Agent {
        let provider =
            ModelProvider::Anthropic(boxxy_models::AnthropicModel::new("claude-sonnet-5"), None);
        let model = rig::providers::anthropic::AnthropicConfig::new("sk-synthetic-test")
            .with_base_url(base)
            .client()
            .completion("claude-sonnet-5");
        configure_agent_builder(
            rig::agent::AgentBuilder::new(model)
                .max_tokens(1_000)
                .tool_server_handle(
                    rig::tool::server::ToolServer::new()
                        .tool(InspectModuleTool)
                        .run(),
                ),
            &provider,
            None,
            &[],
            None,
            false,
        )
        .build()
    }

    #[tokio::test]
    async fn conversations_saved_with_rig_0_47_continue_with_their_reasoning_and_tool_calls() {
        let load = |json: &str| -> Vec<Message> {
            let history = serde_json::from_str(json).expect("0.47 history loads");
            let saved: serde_json::Value = serde_json::from_str(json).expect("fixture JSON");
            assert_eq!(
                serde_json::to_value(&history).expect("history serializes"),
                saved
            );
            history
        };

        let (base, bodies) = spawn_json_server(vec![("200 OK", "", OPENAI_REPLY)]).await;
        let model = rig::providers::openai::OpenAIConfig::new("sk-synthetic-test")
            .with_base_url(format!("{base}/v1"))
            .client()
            .completion("gpt-6.2-sol");
        rig::agent::AgentBuilder::new(model)
            .tool(InspectModuleTool)
            .build()
            .prompt("Go on")
            .history(load(include_str!("fixtures/history_rig_0_47_openai.json")))
            .await
            .expect("OpenAI takes the old history");
        let sent = bodies.lock()[0].to_string();
        for part in ["c3ludGhldGlj", "call_42", "module `parser` ok", "aGVsbG8="] {
            assert!(sent.contains(part), "missing {part}: {sent}");
        }

        let (base, bodies) = spawn_json_server(vec![("200 OK", "", ANTHROPIC_REPLY)]).await;
        anthropic_agent(&base)
            .prompt("Go on")
            .history(load(include_str!(
                "fixtures/history_rig_0_47_anthropic.json"
            )))
            .await
            .expect("Anthropic takes the old history");
        let sent = bodies.lock()[0].to_string();
        for part in ["c2lnbmF0dXJl", "toolu_42", "module `parser` ok", "aGVsbG8="] {
            assert!(sent.contains(part), "missing {part}: {sent}");
        }
    }

    #[tokio::test]
    async fn retries_an_overloaded_provider_but_not_a_rate_limit() {
        const OVERLOADED: &str =
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
        const LIMITED: &str =
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"Slow down"}}"#;

        let (base, bodies) = spawn_json_server(vec![
            ("529 Overloaded", "", OVERLOADED),
            ("200 OK", "", ANTHROPIC_REPLY),
        ])
        .await;
        let res = anthropic_agent(&base).prompt("hi").await.expect("retried");
        assert_eq!(res.output(), "Done.");
        assert_eq!(bodies.lock().len(), 2);

        let (base, bodies) = spawn_json_server(vec![(
            "429 Too Many Requests",
            "Retry-After: 3600\r\n",
            LIMITED,
        )])
        .await;
        let err = anthropic_agent(&base)
            .prompt("hi")
            .await
            .expect_err("a rate limit is reported at once");
        assert_eq!(bodies.lock().len(), 1);
        assert_eq!(crate::describe_prompt_error(&err), "HTTP 429: Slow down");
    }
}
