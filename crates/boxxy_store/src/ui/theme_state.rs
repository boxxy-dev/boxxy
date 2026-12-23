//! What the **Themes** tab knows: its catalog, filters, running jobs and questions. The host
//! window runs the [`StoreHostSignal`]s and reports back through the methods here.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};

use crate::client::CatalogSource;
use crate::schema::{LocalInstallState, ThemeCatalogItem, ThemesCatalog};
use crate::ui::character_state::CatalogLoad;
use crate::ui::{StatusFilter, StoreDialogState, StoreHostSignal, ThemeModeFilter};

/// Something to confirm before a theme changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeQuestion {
    Remove {
        slug: String,
    },
    /// The update would replace the user's edits.
    Overwrite {
        slug: String,
    },
}

#[derive(Default)]
pub struct ThemesState {
    pub items: Vec<ThemeCatalogItem>,
    pub install_states: HashMap<String, LocalInstallState>,
    pub load: CatalogLoad,
    /// Why the catalog on show may be out of date.
    pub notice: Option<String>,
    pub selected_slug: Option<String>,
    pub search: String,
    pub status: StatusFilter,
    pub mode: ThemeModeFilter,
    pub mode_open: bool,
    /// Themes being installed, updated or removed.
    pub busy: HashSet<String>,
    pub question: Option<ThemeQuestion>,
    /// The folders of the themes in use: one, or two that follow the system.
    pub active_themes: Vec<String>,
    /// The terminal palette in use.
    pub active_palette: String,
}

impl ThemesState {
    #[must_use]
    pub fn item(&self, slug: &str) -> Option<&ThemeCatalogItem> {
        self.items.iter().find(|t| t.slug == slug)
    }

    #[must_use]
    pub fn install_state(&self, slug: &str) -> &LocalInstallState {
        self.install_states
            .get(slug)
            .unwrap_or(&LocalInstallState::NotInstalled)
    }

    /// The folder a theme is installed to, which can differ from its name in the catalog.
    #[must_use]
    pub fn local_slug<'a>(&'a self, slug: &'a str) -> &'a str {
        self.install_state(slug).local_slug().unwrap_or(slug)
    }

    #[must_use]
    pub fn is_active(&self, slug: &str) -> bool {
        self.install_state(slug).local_slug().is_some_and(|local| {
            self.active_themes
                .iter()
                .any(|active| local.eq_ignore_ascii_case(active))
        })
    }

    /// The same theme in the other mode, if the catalog has it.
    #[must_use]
    pub fn partner(&self, item: &ThemeCatalogItem) -> Option<&ThemeCatalogItem> {
        self.item(item.partner_theme.as_deref()?)
            .filter(|partner| partner.is_dark() != item.is_dark())
    }

    /// The themes that match the search and both filters.
    #[must_use]
    pub fn filtered(&self) -> Vec<&ThemeCatalogItem> {
        let query = self.search.trim().to_lowercase();
        let tokens: Vec<&str> = query.split_whitespace().collect();
        self.items
            .iter()
            .filter(|item| {
                self.mode.matches(item)
                    && self.status.matches(self.install_state(&item.slug))
                    && (tokens.is_empty() || {
                        let haystack = item.build_search_haystack();
                        tokens.iter().all(|token| haystack.contains(token))
                    })
            })
            .collect()
    }

    /// Themes that Update All may update: those without local edits.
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

    /// Moves the selection to the first match when the selected theme is filtered out. Without a
    /// match the last theme stays on show, dimmed.
    pub(super) fn settle(&mut self) {
        let shown = {
            let matches = self.filtered();
            let selected = self.selected_slug.as_deref();
            matches
                .iter()
                .find(|item| Some(item.slug.as_str()) == selected)
                .or_else(|| matches.first())
                .map(|item| item.slug.clone())
        };
        if shown.is_some() {
            self.selected_slug = shown;
        }
    }
}

impl StoreDialogState {
    /// Asks for the catalog, or only what is installed when the catalog is here already.
    pub(super) fn ensure_themes(&mut self) {
        if self.themes.load == CatalogLoad::Loading {
            return;
        }
        if self.themes.items.is_empty() {
            self.fetch_themes(false);
        } else {
            self.pending_signals.push(StoreHostSignal::CheckThemes);
        }
    }

    pub(super) fn fetch_themes(&mut self, force: bool) {
        self.themes.load = CatalogLoad::Loading;
        self.pending_signals
            .push(StoreHostSignal::FetchThemes { force });
    }

    pub fn show_themes(
        &mut self,
        catalog: ThemesCatalog,
        source: &CatalogSource,
        install_states: HashMap<String, LocalInstallState>,
    ) {
        let themes = &mut self.themes;
        themes.load = CatalogLoad::Idle;
        themes.notice = source
            .is_offline()
            .then(|| "Offline — showing cached Boxxy Store themes catalog.".to_string());
        themes.items = catalog.items;
        themes.install_states = install_states;
        themes.settle();
    }

    pub fn themes_failed(&mut self, reason: &str) {
        let themes = &mut self.themes;
        if themes.items.is_empty() {
            themes.load = CatalogLoad::Failed(reason.to_string());
        } else {
            themes.load = CatalogLoad::Idle;
            themes.notice = Some(format!(
                "Refresh failed ({reason}) — showing cached themes."
            ));
        }
    }

    /// Takes what a fresh look at the themes folder found.
    pub fn set_theme_states(&mut self, states: HashMap<String, LocalInstallState>) {
        self.themes.install_states = states;
        self.themes.settle();
    }

    /// Ends the job of a theme. `state` is what is installed now, or `None` after a failure.
    pub fn theme_done(&mut self, slug: &str, state: Option<LocalInstallState>, message: String) {
        self.themes.busy.remove(slug);
        if let Some(state) = state {
            self.themes.install_states.insert(slug.to_string(), state);
            self.themes.settle();
        }
        self.sync_active_theme();
        self.show_toast(message);
    }

    /// Asks the host which theme and terminal palette are in use.
    pub fn sync_active_theme(&mut self) {
        if let Some(host) = &self.theme_host {
            self.themes.active_themes = host.active_theme_ids();
            self.themes.active_palette = host.active_palette_name();
        }
    }

    /// Shows a theme whatever the filters were, now or once the catalog is here.
    pub(super) fn focus_theme(&mut self, slug: String) {
        let themes = &mut self.themes;
        themes.search.clear();
        themes.status = StatusFilter::All;
        themes.mode = ThemeModeFilter::All;
        themes.selected_slug = Some(slug);
        themes.settle();
    }

    /// Installs or updates a theme, after a question when that would replace local edits.
    pub(super) fn install_theme(&mut self, slug: String, apply_after: bool) {
        let edited = matches!(
            self.themes.install_state(&slug),
            LocalInstallState::UpdateAvailable {
                modified_locally: true,
                ..
            }
        );
        if edited {
            self.themes.question = Some(ThemeQuestion::Overwrite { slug });
        } else {
            self.start_theme_install(slug, apply_after);
        }
    }

    pub(super) fn start_theme_install(&mut self, slug: String, apply_after: bool) {
        if self.themes.item(&slug).is_some() && self.themes.busy.insert(slug.clone()) {
            self.pending_signals
                .push(StoreHostSignal::InstallTheme { slug, apply_after });
        }
    }

    pub(super) fn apply_theme(&mut self, slug: &str) {
        let Some(name) = self
            .themes
            .item(slug)
            .map(|item| item.effective_name().to_string())
        else {
            return;
        };
        if let Some(host) = &self.theme_host {
            host.apply_theme(self.themes.local_slug(slug));
        }
        self.sync_active_theme();
        self.show_toast(format!("Applied {name}"));
    }

    pub(super) fn follow_system(&mut self, slug: &str) {
        let Some((name, partner)) = self.themes.item(slug).and_then(|item| {
            let partner = self.themes.partner(item)?;
            Some((item.effective_name(), partner.effective_name()))
        }) else {
            return;
        };
        let message = format!("{name} and {partner} now follow the system");
        if let Some(host) = &self.theme_host {
            host.follow_system(self.themes.local_slug(slug));
        }
        self.sync_active_theme();
        self.show_toast(message);
    }

    pub(super) fn apply_palette(&mut self, name: &str) {
        let Some(palette) = boxxy_themes::load_palette(name) else {
            return;
        };
        if let Some(host) = &self.theme_host {
            host.apply_palette(palette.name);
        }
        self.sync_active_theme();
        self.show_toast(format!("Applied '{}' terminal palette", palette.name));
    }

    pub(super) fn confirm_theme_question(&mut self) {
        match self.themes.question.take() {
            Some(ThemeQuestion::Overwrite { slug }) => self.start_theme_install(slug, false),
            Some(ThemeQuestion::Remove { slug }) => {
                let local_slug = self.themes.local_slug(&slug).to_string();
                if self.themes.busy.insert(slug.clone()) {
                    self.pending_signals
                        .push(StoreHostSignal::RemoveTheme { slug, local_slug });
                }
            }
            None => {}
        }
    }
}
