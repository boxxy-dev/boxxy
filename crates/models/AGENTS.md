# Models Crate (`boxxy-models`)

## Responsibility
AI model types, the provider registry and live model discovery (`Ollama`, `llama.cpp` and `OpenAI`-compatible endpoints). It has no UI, because `boxxy-agent` depends on it. The model selector and its dialog are in `boxxy-model-selection`.

## Module Layout
- **`src/models.rs`**: `ModelProvider`, `ThinkingLevel`, `OpenRouterConfig`, `OpenAiCompatibleEndpoint`, `CustomModelConfig`, `OpenAiApiRoute`, `CharacterModelTarget`, `ModelAssignmentConfig`, dynamic `rig::catalog::Catalog::builtin()` model wrappers, live ChatGPT/Copilot account model caches, and `/models` HTTP discovery helpers.
- **`src/registry.rs`**: `AiProvider` trait, `ProviderSelectionSync`, built-in implementations for all 18 providers plus `OpenAiCompatibleEndpoint` providers, `get_providers()`, and `get_providers_with_custom()`.
- **`src/live_cache.rs`**: Thread-safe single-flight `LiveModelsCache` (backed by a shared `LazyLock<reqwest::Client>` with 5-second timeout) and `OllamaTagsCache`, coalescing concurrent discovery requests on `boxxy_sys_utils::runtime()`.

## Key Invariants
1. **No UI:** Never depend on Rune or a crate with UI, not even behind a Cargo feature. `crates/boxxy_agent/tests/no_ui.rs` checks it. `AiProvider::resolve_selection` works on `Vec<String>` and indices only.
2. **Single-Flight Discovery:** `LiveModelsCache` ensures concurrent selectors (`Default`, `Character Overrides`, `Dreams`) issue at most one in-flight HTTP request per `LiveModelSource`, with generation-stamped invalidation.
3. **Catalog-Driven Capabilities:** Model lists, thinking levels, default thinking levels, and route inference derive dynamically from `rig::catalog::Catalog::builtin()`.
4. **One Import Path:** Other crates import these types from `boxxy_models` and do not re-export them.
