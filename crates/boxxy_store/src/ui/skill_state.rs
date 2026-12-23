//! What the **Skills** tab knows: its catalog, filters, running jobs and questions. The host
//! window runs the [`StoreHostSignal`]s and reports back through the methods here.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};

use crate::client::CatalogSource;
use crate::schema::{LocalInstallState, SkillCatalogItem, SkillCategoryMeta, SkillsCatalog};
use crate::ui::character_state::CatalogLoad;
use crate::ui::{StatusFilter, StoreDialogState, StoreHostSignal};

/// Something to confirm before a skill changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillQuestion {
    Remove {
        slug: String,
    },
    /// The update would replace the user's edits.
    Overwrite {
        slug: String,
    },
}

#[derive(Default)]
pub struct SkillsState {
    pub items: Vec<SkillCatalogItem>,
    pub categories: Vec<SkillCategoryMeta>,
    pub install_states: HashMap<String, LocalInstallState>,
    pub load: CatalogLoad,
    /// Why the catalog on show may be out of date.
    pub notice: Option<String>,
    pub selected_slug: Option<String>,
    pub search: String,
    pub status: StatusFilter,
    /// A category's slug, or `None` for all.
    pub category: Option<String>,
    pub category_open: bool,
    /// Skills being installed, updated or removed.
    pub busy: HashSet<String>,
    pub question: Option<SkillQuestion>,
    /// Skills of the catalog that agents ignore.
    pub disabled: HashSet<String>,
}

impl SkillsState {
    #[must_use]
    pub fn item(&self, slug: &str) -> Option<&SkillCatalogItem> {
        self.items.iter().find(|s| s.slug == slug)
    }

    #[must_use]
    pub fn install_state(&self, slug: &str) -> &LocalInstallState {
        self.install_states
            .get(slug)
            .unwrap_or(&LocalInstallState::NotInstalled)
    }

    /// The folder a skill is installed to, which can differ from its name in the catalog.
    #[must_use]
    pub fn local_slug<'a>(&'a self, slug: &'a str) -> &'a str {
        self.install_state(slug).local_slug().unwrap_or(slug)
    }

    #[must_use]
    pub fn is_enabled(&self, slug: &str) -> bool {
        !self.disabled.contains(slug)
    }

    /// The skills that match the search and both filters.
    #[must_use]
    pub fn filtered(&self) -> Vec<&SkillCatalogItem> {
        let query = self.search.trim().to_lowercase();
        let tokens: Vec<&str> = query.split_whitespace().collect();
        self.items
            .iter()
            .filter(|item| {
                self.category.as_ref().is_none_or(|c| *c == item.category)
                    && self.status.matches(self.install_state(&item.slug))
                    && (tokens.is_empty() || {
                        let haystack = item.build_search_haystack();
                        tokens.iter().all(|token| haystack.contains(token))
                    })
            })
            .collect()
    }

    /// Skills that Update All may update: those without local edits.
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

    /// Moves the selection to the first match when the selected skill is filtered out. Without a
    /// match the last skill stays on show, dimmed.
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
    pub(super) fn ensure_skills(&mut self) {
        if self.skills.load == CatalogLoad::Loading {
            return;
        }
        if self.skills.items.is_empty() {
            self.fetch_skills(false);
        } else {
            self.pending_signals.push(StoreHostSignal::CheckSkills);
        }
    }

    pub(super) fn fetch_skills(&mut self, force: bool) {
        self.skills.load = CatalogLoad::Loading;
        self.pending_signals
            .push(StoreHostSignal::FetchSkills { force });
    }

    pub fn show_skills(
        &mut self,
        catalog: SkillsCatalog,
        source: &CatalogSource,
        install_states: HashMap<String, LocalInstallState>,
    ) {
        let skills = &mut self.skills;
        skills.load = CatalogLoad::Idle;
        skills.notice = source
            .is_offline()
            .then(|| "Offline — showing cached Boxxy Store skills catalog.".to_string());
        skills.items = catalog.items;
        skills.categories = catalog.categories;
        skills.install_states = install_states;
        if let Some(category) = &skills.category
            && skills.categories.iter().all(|c| c.slug != *category)
        {
            skills.category = None;
        }
        skills.settle();
        self.sync_enabled_skills();
    }

    pub fn skills_failed(&mut self, reason: &str) {
        let skills = &mut self.skills;
        if skills.items.is_empty() {
            skills.load = CatalogLoad::Failed(reason.to_string());
        } else {
            skills.load = CatalogLoad::Idle;
            skills.notice = Some(format!(
                "Refresh failed ({reason}) — showing cached skills."
            ));
        }
    }

    /// Takes what a fresh look at the skills folder found.
    pub fn set_skill_states(&mut self, states: HashMap<String, LocalInstallState>) {
        self.skills.install_states = states;
        self.skills.settle();
        self.sync_enabled_skills();
    }

    /// Ends the job of a skill. `state` is what is installed now, or `None` after a failure.
    pub fn skill_done(&mut self, slug: &str, state: Option<LocalInstallState>, message: String) {
        self.skills.busy.remove(slug);
        if let Some(state) = state {
            self.skills.install_states.insert(slug.to_string(), state);
            self.skills.settle();
        }
        self.sync_enabled_skills();
        self.show_toast(message);
    }

    /// Asks the host which skills are enabled.
    pub fn sync_enabled_skills(&mut self) {
        let Some(host) = &self.skill_host else {
            return;
        };
        let skills = &self.skills;
        let disabled = skills
            .items
            .iter()
            .filter(|item| {
                !host.is_skill_enabled(skills.local_slug(&item.slug), item.effective_name())
            })
            .map(|item| item.slug.clone())
            .collect();
        self.skills.disabled = disabled;
    }

    /// Shows a skill whatever the filters were, now or once the catalog is here.
    pub(super) fn focus_skill(&mut self, slug: String) {
        let skills = &mut self.skills;
        skills.search.clear();
        skills.status = StatusFilter::All;
        skills.category = None;
        skills.selected_slug = Some(slug);
        skills.settle();
    }

    /// Installs or updates a skill, after a question when that would replace local edits.
    pub(super) fn install_skill(&mut self, slug: String) {
        let edited = matches!(
            self.skills.install_state(&slug),
            LocalInstallState::UpdateAvailable {
                modified_locally: true,
                ..
            }
        );
        if edited {
            self.skills.question = Some(SkillQuestion::Overwrite { slug });
        } else {
            self.start_skill_install(slug);
        }
    }

    pub(super) fn start_skill_install(&mut self, slug: String) {
        if self.skills.item(&slug).is_some() && self.skills.busy.insert(slug.clone()) {
            self.pending_signals
                .push(StoreHostSignal::InstallSkill(slug));
        }
    }

    pub(super) fn toggle_skill(&mut self, slug: &str) {
        let Some(name) = self
            .skills
            .item(slug)
            .map(|item| item.effective_name().to_string())
        else {
            return;
        };
        let enabled = !self.skills.is_enabled(slug);
        if let Some(host) = &self.skill_host {
            host.set_skill_enabled(self.skills.local_slug(slug), &name, enabled);
        }
        self.sync_enabled_skills();
        let verb = if enabled { "Enabled" } else { "Disabled" };
        self.show_toast(format!("{verb} {name}"));
    }

    pub(super) fn confirm_skill_question(&mut self) {
        match self.skills.question.take() {
            Some(SkillQuestion::Overwrite { slug }) => self.start_skill_install(slug),
            Some(SkillQuestion::Remove { slug }) => {
                let local_slug = self.skills.local_slug(&slug).to_string();
                if self.skills.busy.insert(slug.clone()) {
                    self.pending_signals
                        .push(StoreHostSignal::RemoveSkill { slug, local_slug });
                }
            }
            None => {}
        }
    }
}
