//! Which web search a character uses.

use crate::settings::Settings;
use boxxy_models::ModelProvider;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WebSearchEngine {
    #[default]
    Off,
    /// The provider of the model searches itself.
    Native,
    Tavily,
    /// `OpenCode` Web Search, for models of `OpenCode` only.
    OpenCode,
}

impl WebSearchEngine {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Native => "Native",
            Self::Tavily => "Tavily",
            Self::OpenCode => "OpenCode",
        }
    }
}

impl Settings {
    /// The one place that decides which web search `model` uses.
    ///
    /// `on_here` is the switch of the pane, and `opencode_search` says whether the workspace of
    /// the model's `OpenCode` key has web search turned on. `OpenRouter` and `OpenCode` bill every
    /// search on top of the model, so a Tavily key the user has set up goes first there.
    #[must_use]
    pub fn web_search_engine(
        &self,
        model: Option<&ModelProvider>,
        on_here: bool,
        has_tavily_key: bool,
        opencode_search: bool,
    ) -> WebSearchEngine {
        if !self.enable_web_search || !on_here {
            return WebSearchEngine::Off;
        }
        let model = model.filter(|_| self.use_native_search);
        let bills_searches = model.is_some_and(|m| matches!(m, ModelProvider::OpenRouter(_)));
        if model.is_some_and(ModelProvider::supports_native_search)
            && !(has_tavily_key && bills_searches)
        {
            WebSearchEngine::Native
        } else if has_tavily_key {
            WebSearchEngine::Tavily
        } else if opencode_search && model.is_some_and(ModelProvider::is_opencode) {
            WebSearchEngine::OpenCode
        } else {
            WebSearchEngine::Off
        }
    }

    /// The `OpenCode` provider whose key pays for the searches of `model`, if its workspace has to
    /// be asked first whether it allows them.
    #[must_use]
    pub fn opencode_search_provider<'a>(
        &self,
        model: Option<&'a ModelProvider>,
        on_here: bool,
        has_tavily_key: bool,
    ) -> Option<&'a str> {
        let engine = self.web_search_engine(model, on_here, has_tavily_key, true);
        model
            .filter(|_| engine == WebSearchEngine::OpenCode)
            .map(ModelProvider::provider_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boxxy_models::{GeminiModel, OpenCodeGoModel, OpenCodeZenModel, OpenRouterConfig};

    #[test]
    fn each_model_gets_its_web_search() {
        use WebSearchEngine::{Native, Off, OpenCode, Tavily};
        let gemini = ModelProvider::Gemini(GeminiModel::new("gemini-3.8-flash"), None);
        let openrouter = ModelProvider::OpenRouter(OpenRouterConfig::new("meta/muse-ember"));
        let zen = ModelProvider::OpenCodeZen(OpenCodeZenModel::new("glm-5.3"), None);
        let go = ModelProvider::OpenCodeGo(OpenCodeGoModel::new("glm-5.3"), None);
        let ollama = ModelProvider::Ollama("llama3.2".to_string());

        let mut settings = Settings {
            enable_web_search: true,
            use_native_search: true,
            ..Settings::default()
        };
        // With a Tavily key, without one, and without one while OpenCode search is turned off.
        for (model, expected) in [
            (&gemini, [Native, Native, Native]),
            (&openrouter, [Tavily, Native, Native]),
            (&zen, [Tavily, OpenCode, Off]),
            (&go, [Tavily, OpenCode, Off]),
            (&ollama, [Tavily, Off, Off]),
        ] {
            let engine =
                |tavily, opencode| settings.web_search_engine(Some(model), true, tavily, opencode);
            let engines = [
                engine(true, true),
                engine(false, true),
                engine(false, false),
            ];
            assert_eq!(engines, expected, "{model}");
            assert_eq!(
                settings.web_search_engine(Some(model), false, true, true),
                Off
            );
        }
        let asks = |model, tavily| settings.opencode_search_provider(Some(model), true, tavily);
        assert_eq!(asks(&go, false), Some("OpenCode Go"));
        assert_eq!(asks(&go, true), None);
        assert_eq!(asks(&ollama, false), None);

        settings.use_native_search = false;
        for model in [&gemini, &openrouter, &zen] {
            let engine = |tavily| settings.web_search_engine(Some(model), true, tavily, true);
            assert_eq!([engine(true), engine(false)], [Tavily, Off], "{model}");
        }
    }
}
