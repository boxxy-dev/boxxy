//! Fills the character picker from the live registry, the claims on it and the model settings.

use std::sync::Arc;

use boxxy_claw_protocol::character_loader::bundled_default_avatar;
use boxxy_claw_protocol::characters::{
    CharacterClaim, CharacterInfo, HolderKind, find_first_available_in, is_incognito_character,
    load_coherent_registry,
};
use boxxy_claw_ui::character_style::{cached_avatar, cached_portrait, full_character_title};
use boxxy_claw_widget::{CardModel, CharacterCardModel, ModelsLink, RecentConversation};
use boxxy_settings::{ModelConfigState, Settings};

use super::PaneState;

/// What the cards were built from. Each part is replaced whole when it changes, so comparing
/// pointers tells whether the cards are out of date.
#[derive(Clone)]
pub struct PickerSources {
    pub catalog: Arc<Vec<CharacterInfo>>,
    pub claims: Arc<Vec<CharacterClaim>>,
    pub settings: Arc<Settings>,
    /// Counts pictures that finished loading.
    pub images: u64,
}

impl PickerSources {
    #[must_use]
    pub fn current(images: u64) -> Self {
        let (catalog, claims, _) = load_coherent_registry();
        Self {
            catalog,
            claims,
            settings: Settings::load(),
            images,
        }
    }

    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.catalog, &other.catalog)
            && Arc::ptr_eq(&self.claims, &other.claims)
            && Arc::ptr_eq(&self.settings, &other.settings)
            && self.images == other.images
    }

    /// Who else holds the character.
    fn claim(&self, character_id: &str, pane_id: &str) -> Option<&CharacterClaim> {
        self.claims.iter().find(|claim| {
            claim.holder_kind == HolderKind::Pane
                && claim.character_id == character_id
                && claim.holder_id != pane_id
        })
    }

    fn is_taken(&self, character_id: &str, pane_id: &str) -> bool {
        self.claim(character_id, pane_id).is_some()
    }

    /// `current` while it can still be used, else the first free character.
    fn select(&self, current: Option<&str>, pane_id: &str) -> Option<String> {
        let current = current.filter(|id| self.catalog.iter().any(|c| c.config.id == *id));
        if let Some(id) = current.filter(|id| !self.is_taken(id, pane_id)) {
            return Some(id.to_string());
        }
        find_first_available_in(&self.catalog, &self.claims, Some(pane_id))
            .map(|c| c.config.id.clone())
            .or_else(|| current.map(str::to_string))
            .or_else(|| self.catalog.first().map(|c| c.config.id.clone()))
    }

    fn card(&self, info: &CharacterInfo, pane_id: &str) -> CharacterCardModel {
        let id = &info.config.id;
        let claim = self.claim(id, pane_id);
        CharacterCardModel {
            id: id.clone(),
            name: full_character_title(info),
            role: info
                .config
                .duties
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Boxxy Claw Character")
                .to_string(),
            color_hex: info.config.color.clone(),
            portrait: cached_portrait(info),
            avatar: cached_avatar(info),
            tooltip: card_tooltip(info),
            in_use: claim.is_some(),
            session_id: claim
                .map(|c| c.session_id.clone())
                .filter(|s| !s.is_empty()),
            model: card_model(&self.settings, id),
            has_custom_override: self.settings.has_custom_character_model(id),
            greeting: info.deterministic_greeting(pane_id).map(str::to_string),
        }
    }
}

impl PaneState {
    /// Rebuilds the picker's cards if it shows and `sources` changed. Drops them once a
    /// conversation takes its place. Returns `true` when the view must redraw.
    pub fn refresh_claw_picker(&mut self, sources: &PickerSources) -> bool {
        if !self.is_claw_drawer_visible() {
            return false;
        }
        let shows = self.overlay_mut().shows_picker() && self.claw_timeline().is_none();
        let pane_id = self.id.clone();
        let claw = self.claw_mut();
        if !shows {
            if claw.picker_sources.take().is_some() {
                self.overlay_mut().picker.cards.clear();
            }
            return false;
        }
        if claw
            .picker_sources
            .as_ref()
            .is_some_and(|s| s.is_same(sources))
        {
            return false;
        }
        claw.picker_sources = Some(sources.clone());
        let picker = &mut self.overlay_mut().picker;
        picker.selected_id = sources.select(picker.selected_id.as_deref(), &pane_id);
        picker.cards = sources
            .catalog
            .iter()
            .filter(|c| !is_incognito_character(&c.config.id))
            .map(|c| sources.card(c, &pane_id))
            .collect();
        picker.models_link = models_link(&sources.settings, picker.selected_id.as_deref());
        self.sync_btw_agent();
        true
    }

    /// Whether the drawer shows what to start with.
    #[must_use]
    pub fn shows_claw_picker(&self) -> bool {
        self.is_claw_drawer_visible()
            && self.claw_timeline().is_none()
            && self
                .aux
                .as_ref()
                .is_some_and(|a| a.claw_overlay.shows_picker())
    }

    /// Shows the last conversations above the cards. `character` is who the last of
    /// them was with, and is selected unless the user has picked someone or it is busy.
    pub fn show_recent_conversations(
        &mut self,
        recent: Vec<RecentConversation>,
        character: Option<&str>,
        has_history: bool,
    ) {
        let picker = &mut self.overlay_mut().picker;
        picker.recent = recent;
        picker.has_history = has_history;
        if picker.chosen {
            return;
        }
        let mut cards = picker.cards.iter();
        let card = cards.find(|c| Some(c.id.as_str()) == character && !c.in_use);
        if let Some(id) = card.map(|c| c.id.clone()) {
            picker.selected_id = Some(id);
            self.sync_picker_selection();
            self.sync_btw_agent();
        }
    }

    /// Updates what depends on the selected card.
    pub(super) fn sync_picker_selection(&mut self) {
        let picker = &mut self.overlay_mut().picker;
        picker.models_link = models_link(&Settings::load(), picker.selected_id.as_deref());
    }
}

fn card_tooltip(info: &CharacterInfo) -> Option<String> {
    let description = info.manifest.as_ref()?.package.description.trim();
    let credit = bundled_default_avatar(&info.config.name)
        .is_none()
        .then(|| info.package_attribution())
        .flatten();
    let lines: Vec<&str> = [Some(description), credit.as_deref()]
        .into_iter()
        .flatten()
        .filter(|l| !l.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[allow(clippy::redundant_closure_for_method_calls)]
fn card_model(settings: &Settings, character_id: &str) -> CardModel {
    let model = settings.resolve_character_model(character_id);
    let problem = |label: &str| CardModel {
        label: label.to_string(),
        needs_setup: true,
        ..CardModel::default()
    };
    match settings.resolve_model_state(&model) {
        ModelConfigState::Ready(m) => {
            let level = m.effective_thinking_level().map(|l| l.short_label());
            CardModel {
                label: m.display_model_name(),
                thinking: level.map(str::to_string),
                thinking_off: level == Some("Off"),
                needs_setup: false,
            }
        }
        ModelConfigState::Unconfigured => problem("No model set"),
        ModelConfigState::MissingApiKey { provider_name } => problem(
            if matches!(provider_name.as_str(), "ChatGPT" | "GitHub Copilot") {
                "Not signed in"
            } else {
                "Missing API key"
            },
        ),
        ModelConfigState::ProviderUnavailable { .. } => problem("Unavailable"),
        ModelConfigState::OllamaOffline => problem("Ollama offline"),
        ModelConfigState::LlamaCppOffline => problem("llama.cpp offline"),
    }
}

fn models_link(settings: &Settings, character_id: Option<&str>) -> ModelsLink {
    let model = settings.resolve_character_model(character_id.unwrap_or_default());
    let state = settings.resolve_model_state(&model);
    let issue = settings.default_model_broken_reason();
    ModelsLink {
        needs_setup: matches!(state, ModelConfigState::Unconfigured),
        warn: issue.is_some() || !matches!(state, ModelConfigState::Ready(_)),
        issue,
    }
}
