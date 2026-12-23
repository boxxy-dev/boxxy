//! What the **Characters** tab knows: its catalog, filters, pictures, running jobs and questions.
//! The host window runs the [`StoreHostSignal`]s and reports back through the methods here.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};

use boxxy_claw_protocol::characters::CLAIMS_CACHE;
use boxxy_core_widgets::DialogToast;
use rune::Pixels;

use crate::client::CatalogSource;
use crate::schema::{CharacterCatalogItem, CharactersCatalog, LocalInstallState, UniverseMeta};
use crate::ui::{StatusFilter, StoreDialogState, StoreHostSignal, StoreTab};

/// The universe filter for characters that belong to none.
pub const STANDALONE_UNIVERSE: &str = "_standalone";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CatalogLoad {
    #[default]
    Idle,
    Loading,
    /// There is nothing to show, for this reason.
    Failed(String),
}

/// A picture of the catalog, known by its checksum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreImage {
    pub url: String,
    pub sha256: String,
}

/// Something to confirm before a character changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharacterQuestion {
    Remove {
        slug: String,
        in_use: bool,
    },
    /// The update would replace the user's edits.
    Overwrite {
        slug: String,
    },
}

#[derive(Default)]
pub struct CharactersState {
    pub items: Vec<CharacterCatalogItem>,
    pub universes: Vec<UniverseMeta>,
    pub install_states: HashMap<String, LocalInstallState>,
    pub load: CatalogLoad,
    /// Why the catalog on show may be out of date.
    pub notice: Option<String>,
    pub selected_slug: Option<String>,
    pub search: String,
    pub status: StatusFilter,
    /// A universe's slug, [`STANDALONE_UNIVERSE`], or `None` for all.
    pub universe: Option<String>,
    pub universe_open: bool,
    /// Characters being installed, updated or removed.
    pub busy: HashSet<String>,
    pub question: Option<CharacterQuestion>,
    pub images: HashMap<String, Pixels>,
    requested_images: HashSet<String>,
}

/// The checksum as a key of [`CharactersState::images`].
fn image_key(sha256: &str) -> String {
    sha256.trim().to_ascii_lowercase()
}

impl CharactersState {
    #[must_use]
    pub fn item(&self, slug: &str) -> Option<&CharacterCatalogItem> {
        self.items.iter().find(|c| c.slug == slug)
    }

    #[must_use]
    pub fn install_state(&self, slug: &str) -> &LocalInstallState {
        self.install_states
            .get(slug)
            .unwrap_or(&LocalInstallState::NotInstalled)
    }

    #[must_use]
    pub fn image(&self, sha256: &str) -> Option<&Pixels> {
        self.images.get(&image_key(sha256))
    }

    /// The characters that match the search and both filters.
    #[must_use]
    pub fn filtered(&self) -> Vec<&CharacterCatalogItem> {
        let query = self.search.trim().to_lowercase();
        let tokens: Vec<&str> = query.split_whitespace().collect();
        self.items
            .iter()
            .filter(|item| {
                let universe = item.universe_slug.as_deref();
                let in_universe = match self.universe.as_deref() {
                    None => true,
                    Some(STANDALONE_UNIVERSE) => universe.is_none(),
                    wanted => universe == wanted,
                };
                in_universe
                    && self.status.matches(self.install_state(&item.slug))
                    && (tokens.is_empty() || {
                        let haystack = item.build_search_haystack();
                        tokens.iter().all(|token| haystack.contains(token))
                    })
            })
            .collect()
    }

    /// Characters that Update All may update: those without local edits.
    #[must_use]
    pub fn auto_updatable(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|item| &item.slug)
            .filter(|slug| !self.busy.contains(*slug))
            .filter(|slug| {
                matches!(
                    self.install_state(slug),
                    LocalInstallState::UpdateAvailable {
                        modified_locally: false,
                        ..
                    }
                )
            })
            .cloned()
            .collect()
    }

    /// Marks a picture as wanted. Returns it unless it is here or on its way.
    fn want_image(&mut self, url: &str, sha256: &str) -> Option<StoreImage> {
        let key = image_key(sha256);
        if key.is_empty() || !self.requested_images.insert(key.clone()) {
            return None;
        }
        Some(StoreImage {
            url: url.to_string(),
            sha256: key,
        })
    }
}

impl StoreDialogState {
    /// Asks for the catalog unless it is here or on its way.
    pub(super) fn ensure_characters(&mut self) {
        if self.characters.items.is_empty() && self.characters.load != CatalogLoad::Loading {
            self.fetch_characters(false);
        }
    }

    pub(super) fn fetch_characters(&mut self, force: bool) {
        self.characters.load = CatalogLoad::Loading;
        self.pending_signals
            .push(StoreHostSignal::FetchCharacters { force });
    }

    pub fn show_characters(
        &mut self,
        catalog: CharactersCatalog,
        source: &CatalogSource,
        install_states: HashMap<String, LocalInstallState>,
    ) {
        let chars = &mut self.characters;
        chars.load = CatalogLoad::Idle;
        chars.notice = source
            .is_offline()
            .then(|| "Offline — showing cached Boxxy Store catalog.".to_string());
        chars.items = catalog.items;
        chars.universes = catalog.universes;
        chars.install_states = install_states;
        let universe_is_gone = match chars.universe.as_deref() {
            None => false,
            Some(STANDALONE_UNIVERSE) => chars.items.iter().all(|i| i.universe_slug.is_some()),
            Some(slug) => chars.universes.iter().all(|u| u.slug != slug),
        };
        if universe_is_gone {
            chars.universe = None;
        }

        let avatars: Vec<(String, String)> = chars
            .items
            .iter()
            .map(|i| (i.assets.avatar_url.clone(), i.assets.avatar_sha256.clone()))
            .collect();
        let wanted: Vec<StoreImage> = avatars
            .iter()
            .filter_map(|(url, sha256)| chars.want_image(url, sha256))
            .collect();
        self.load_images(wanted);
        self.settle_character();
    }

    pub fn characters_failed(&mut self, reason: &str) {
        let chars = &mut self.characters;
        if chars.items.is_empty() {
            chars.load = CatalogLoad::Failed(reason.to_string());
        } else {
            chars.load = CatalogLoad::Idle;
            chars.notice = Some(format!(
                "Refresh failed ({reason}) — showing cached catalog."
            ));
        }
    }

    /// Takes what a fresh look at the characters folder found.
    pub fn set_character_states(&mut self, states: HashMap<String, LocalInstallState>) {
        self.characters.install_states = states;
        self.settle_character();
    }

    /// Takes a picture, or `None` when it could not be loaded. Then the next selection asks again.
    pub fn character_image_loaded(&mut self, sha256: &str, pixels: Option<Pixels>) {
        let key = image_key(sha256);
        match pixels {
            Some(pixels) => {
                self.characters.images.insert(key, pixels);
            }
            None => {
                self.characters.requested_images.remove(&key);
            }
        }
    }

    /// Ends the job of a character. `state` is what is installed now, or `None` after a failure.
    pub fn character_done(
        &mut self,
        slug: &str,
        state: Option<LocalInstallState>,
        message: String,
    ) {
        self.characters.busy.remove(slug);
        if let Some(state) = state {
            self.characters
                .install_states
                .insert(slug.to_string(), state);
            self.settle_character();
        }
        self.show_toast(message);
    }

    /// Shows a character whatever the filters were, now or once the catalog is here.
    pub(super) fn focus_character(&mut self, slug: String) {
        let chars = &mut self.characters;
        chars.search.clear();
        chars.status = StatusFilter::All;
        chars.universe = None;
        self.select_character(slug);
    }

    pub(super) fn select_character(&mut self, slug: String) {
        self.characters.selected_slug = Some(slug);
        self.settle_character();
    }

    /// Moves the selection to the first match when the selected character is filtered out, and
    /// asks for the pictures of the one on show.
    pub(super) fn settle_character(&mut self) {
        let chars = &mut self.characters;
        let shown = {
            let matches = chars.filtered();
            let selected = chars.selected_slug.as_deref();
            matches
                .iter()
                .find(|item| Some(item.slug.as_str()) == selected)
                .or_else(|| matches.first())
                .map(|item| (item.slug.clone(), item.assets.clone()))
        };
        // Without a match the last character stays on show, dimmed.
        let Some((slug, assets)) = shown else {
            return;
        };
        chars.selected_slug = Some(slug);
        let wanted = [
            chars.want_image(&assets.avatar_url, &assets.avatar_sha256),
            chars.want_image(&assets.portrait_url, &assets.portrait_sha256),
        ];
        self.load_images(wanted.into_iter().flatten().collect());
    }

    fn load_images(&mut self, images: Vec<StoreImage>) {
        if !images.is_empty() {
            self.pending_signals
                .push(StoreHostSignal::LoadCharacterImages(images));
        }
    }

    /// Installs or updates a character, after a question when that would replace local edits.
    pub(super) fn install_character(&mut self, slug: String) {
        let edited = matches!(
            self.characters.install_state(&slug),
            LocalInstallState::UpdateAvailable {
                modified_locally: true,
                ..
            }
        );
        if edited {
            self.characters.question = Some(CharacterQuestion::Overwrite { slug });
        } else {
            self.start_install(slug);
        }
    }

    pub(super) fn start_install(&mut self, slug: String) {
        if self.characters.item(&slug).is_some() && self.characters.busy.insert(slug.clone()) {
            self.pending_signals
                .push(StoreHostSignal::InstallCharacter(slug));
        }
    }

    pub(super) fn ask_to_remove_character(&mut self, slug: String) {
        let Some(item) = self.characters.item(&slug) else {
            return;
        };
        let in_use = CLAIMS_CACHE
            .load()
            .iter()
            .any(|claim| claim.character_id == item.id);
        self.characters.question = Some(CharacterQuestion::Remove { slug, in_use });
    }

    pub(super) fn confirm_character_question(&mut self) {
        match self.characters.question.take() {
            Some(CharacterQuestion::Overwrite { slug }) => self.start_install(slug),
            Some(CharacterQuestion::Remove { slug, .. }) => {
                let local_slug = self
                    .characters
                    .install_state(&slug)
                    .local_slug()
                    .unwrap_or(&slug)
                    .to_string();
                if self.characters.busy.insert(slug.clone()) {
                    self.pending_signals
                        .push(StoreHostSignal::RemoveCharacter { slug, local_slug });
                }
            }
            None => {}
        }
    }

    pub fn show_toast(&mut self, text: String) {
        self.toast = Some(DialogToast::new(text));
    }

    /// Takes down a message that was up long enough. Returns `true` when it went.
    pub fn tick(&mut self, now: f64) -> bool {
        DialogToast::tick(&mut self.toast, now)
    }

    /// When [`Self::tick`] has something to do next.
    #[must_use]
    pub fn due(&self) -> Option<f64> {
        self.toast.as_ref()?.due()
    }

    /// The search of the tab on show, or `None` when its search is not the host's text field.
    #[must_use]
    pub fn search_text(&self) -> Option<&str> {
        match self.active_tab {
            StoreTab::Characters => Some(&self.characters.search),
            StoreTab::Themes => Some(&self.themes.search),
            StoreTab::Skills => Some(&self.skills.search),
            StoreTab::Updates => None,
        }
    }

    /// Whether a menu or a question of the dialog takes Escape before the dialog does.
    #[must_use]
    pub const fn takes_escape(&self) -> bool {
        self.characters.question.is_some()
            || self.characters.universe_open
            || self.themes.question.is_some()
            || self.themes.mode_open
            || self.skills.question.is_some()
            || self.skills.category_open
            || self.updates.question.is_some()
    }
}
