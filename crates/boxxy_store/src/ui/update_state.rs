//! What the **Asset Updates** tab knows: one row per update, and how far each one is. The host
//! window follows the update service and reports back through the methods here.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use boxxy_asset_updater::{
    ApplyOutcome, AssetCategory, AssetIcon, AssetKey, AvailableAssetUpdate, PostUpdateAction,
    UpdateSnapshot,
};
use rune::Pixels;

use crate::schema::{SkillCatalogItem, ThemeCatalogItem};
use crate::ui::skills::category_icon;
use crate::ui::{StoreDialogState, StoreHostSignal, StoreTab};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStage {
    Pending,
    /// Being installed, with its latest progress message.
    Applying(String),
    /// The version that is installed now.
    Applied(String),
    Failed(String),
}

/// What a row shows of its asset.
#[derive(Clone, Debug)]
pub(super) enum UpdatePicture {
    Avatar(PathBuf),
    /// Shown as its colors.
    Theme(Box<ThemeCatalogItem>),
    Icon(&'static str),
}

impl UpdatePicture {
    fn of(update: &AvailableAssetUpdate) -> Self {
        let name = match &update.icon {
            AssetIcon::LocalFile(path) => return Self::Avatar(path.clone()),
            AssetIcon::Symbolic(name) => name,
        };
        let payload = update.provider_payload.clone();
        match update.category {
            AssetCategory::StoreThemes => {
                serde_json::from_value(payload).map_or(Self::Icon(name), Self::Theme)
            }
            AssetCategory::StoreSkills => serde_json::from_value::<SkillCatalogItem>(payload)
                .map_or(Self::Icon(name), |s| Self::Icon(category_icon(&s.category))),
            _ => Self::Icon(name),
        }
    }
}

#[derive(Clone, Debug)]
pub struct UpdateRow {
    pub update: AvailableAssetUpdate,
    pub(super) picture: UpdatePicture,
    /// Whether the batch update takes it. Packages with local edits start without.
    pub checked: bool,
    pub stage: UpdateStage,
}

impl UpdateRow {
    /// Whether it can be updated now.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.stage, UpdateStage::Pending | UpdateStage::Failed(_))
    }

    const fn is_applying(&self) -> bool {
        matches!(self.stage, UpdateStage::Applying(_))
    }

    const fn is_applied(&self) -> bool {
        matches!(self.stage, UpdateStage::Applied(_))
    }
}

/// How many rows are at which stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateCounts {
    pub open: usize,
    pub applying: usize,
    pub applied: usize,
    /// Open rows that the batch update takes.
    pub checked: usize,
}

#[derive(Default)]
pub struct UpdatesState {
    pub rows: Vec<UpdateRow>,
    pub checking: bool,
    /// Why the desktop session should be restarted.
    pub relogin: Option<String>,
    /// The update that would replace local edits.
    pub question: Option<AssetKey>,
    /// The user has seen the tab, so closing the dialog acknowledges the updates.
    pub visited: bool,
    /// Avatars of characters, by file.
    pub icons: HashMap<PathBuf, Pixels>,
    requested_icons: HashSet<PathBuf>,
}

impl UpdatesState {
    #[must_use]
    pub fn row(&self, key: &AssetKey) -> Option<&UpdateRow> {
        self.rows.iter().find(|row| row.update.key == *key)
    }

    fn row_mut(&mut self, key: &AssetKey) -> Option<&mut UpdateRow> {
        self.rows.iter_mut().find(|row| row.update.key == *key)
    }

    #[must_use]
    pub fn counts(&self) -> UpdateCounts {
        let mut counts = UpdateCounts::default();
        for row in &self.rows {
            match row.stage {
                UpdateStage::Pending | UpdateStage::Failed(_) => {
                    counts.open += 1;
                    counts.checked += usize::from(row.checked);
                }
                UpdateStage::Applying(_) => counts.applying += 1,
                UpdateStage::Applied(_) => counts.applied += 1,
            }
        }
        counts
    }

    /// Updates that are not installed yet, for the badge of the tab.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.rows.iter().filter(|row| !row.is_applied()).count()
    }

    /// Takes the updates the service knows. Rows keep their check mark, and running ones their
    /// progress. `fresh` lets go of the results of earlier updates.
    fn merge(&mut self, snapshot: UpdateSnapshot, applying: &HashSet<AssetKey>, fresh: bool) {
        let mut old = std::mem::take(&mut self.rows);
        for update in snapshot.available {
            let known = old
                .iter()
                .position(|row| row.update.key == update.key)
                .map(|index| old.swap_remove(index))
                .filter(|row| row.update.target_revision_id == update.target_revision_id);
            let running = applying.contains(&update.key);
            let checked = known
                .as_ref()
                .map_or(!update.has_local_modifications, |row| row.checked);
            let stage = match known.map(|row| row.stage) {
                Some(stage @ UpdateStage::Applying(_)) => stage,
                _ if running => UpdateStage::Applying("Updating…".to_string()),
                Some(stage @ UpdateStage::Failed(_)) if !fresh => stage,
                _ => UpdateStage::Pending,
            };
            self.rows.push(UpdateRow {
                picture: UpdatePicture::of(&update),
                update,
                checked,
                stage,
            });
        }
        // The service forgets an update once it is installed. Its row stays under the pointer.
        self.rows.extend(
            old.into_iter()
                .filter(|row| row.is_applying() || (row.is_applied() && !fresh)),
        );
        self.rows.sort_by_cached_key(|row| {
            (
                row.update.category,
                row.update.display_name.to_ascii_lowercase(),
                row.update.key.clone(),
            )
        });
        if let Some(key) = &self.question
            && !self.row(key).is_some_and(UpdateRow::is_open)
        {
            self.question = None;
        }
    }
}

impl StoreDialogState {
    pub(super) fn visit_updates(&mut self) {
        self.updates.visited = true;
        self.pending_signals.push(StoreHostSignal::LoadAssetUpdates);
    }

    pub(super) fn check_updates(&mut self) {
        if !self.updates.checking {
            self.updates.checking = true;
            self.pending_signals
                .push(StoreHostSignal::CheckAssetUpdates);
        }
    }

    /// Takes the latest updates of the service, and which of them are being installed. The tab
    /// starts a check when there was none yet.
    pub fn show_updates(&mut self, snapshot: UpdateSnapshot, applying: &HashSet<AssetKey>) {
        let unchecked = !snapshot.has_completed_check;
        if !self.updates.checking {
            self.updates.merge(snapshot, applying, false);
            self.load_update_icons();
        }
        if unchecked && self.active_tab == StoreTab::Updates {
            self.check_updates();
        }
    }

    /// Ends a check that the dialog asked for.
    pub fn updates_checked(&mut self, snapshot: UpdateSnapshot, applying: &HashSet<AssetKey>) {
        self.updates.checking = false;
        self.updates.merge(snapshot, applying, true);
        self.load_update_icons();
    }

    pub fn update_progress(&mut self, key: &AssetKey, message: String) {
        if let Some(row) = self.updates.row_mut(key) {
            row.stage = UpdateStage::Applying(message);
        }
    }

    pub fn update_applied(&mut self, key: &AssetKey, outcome: ApplyOutcome) {
        if let PostUpdateAction::WaylandReloginRecommended { reason } = outcome.post_action {
            self.updates.relogin = Some(reason);
        }
        if let Some(row) = self.updates.row_mut(key) {
            row.checked = false;
            row.stage = UpdateStage::Applied(outcome.installed_version);
        }
    }

    pub fn update_failed(&mut self, key: &AssetKey, error: String) {
        let Some(row) = self.updates.row_mut(key) else {
            return;
        };
        let message = format!("Failed updating {}: {error}", row.update.display_name);
        row.stage = UpdateStage::Failed(error);
        self.show_toast(message);
    }

    /// Takes an avatar, or `None` when it could not be loaded. Then its icon stays.
    pub fn update_icon_loaded(&mut self, path: PathBuf, pixels: Option<Pixels>) {
        if let Some(pixels) = pixels {
            self.updates.icons.insert(path, pixels);
        }
    }

    fn load_update_icons(&mut self) {
        let updates = &mut self.updates;
        let wanted: Vec<PathBuf> = updates
            .rows
            .iter()
            .filter_map(|row| match &row.picture {
                UpdatePicture::Avatar(path) => Some(path.as_path()),
                UpdatePicture::Theme(_) | UpdatePicture::Icon(_) => None,
            })
            .filter(|path| !updates.requested_icons.contains(*path))
            .map(Path::to_path_buf)
            .collect();
        if !wanted.is_empty() {
            updates.requested_icons.extend(wanted.iter().cloned());
            self.pending_signals
                .push(StoreHostSignal::LoadUpdateIcons(wanted));
        }
    }

    pub(super) fn toggle_update(&mut self, key: &AssetKey) {
        if let Some(row) = self.updates.row_mut(key)
            && row.is_open()
        {
            row.checked = !row.checked;
        }
    }

    /// Installs one update, after a question when that would replace local edits.
    pub(super) fn apply_update(&mut self, key: AssetKey) {
        let Some(row) = self.updates.row(&key).filter(|row| row.is_open()) else {
            return;
        };
        if row.update.has_local_modifications {
            self.updates.question = Some(key);
        } else {
            self.start_update(key);
        }
    }

    pub(super) fn confirm_update_question(&mut self) {
        if let Some(key) = self.updates.question.take() {
            self.start_update(key);
        }
    }

    fn start_update(&mut self, key: AssetKey) {
        if let Some(row) = self.updates.row_mut(&key)
            && row.is_open()
        {
            row.stage = UpdateStage::Applying("Starting update…".to_string());
            self.pending_signals
                .push(StoreHostSignal::ApplyAssetUpdates(vec![key]));
        }
    }

    /// Installs every open update with a check mark.
    pub(super) fn apply_checked_updates(&mut self) {
        let mut keys = Vec::new();
        for row in &mut self.updates.rows {
            if row.checked && row.is_open() {
                row.stage = UpdateStage::Applying("Queued for update…".to_string());
                keys.push(row.update.key.clone());
            }
        }
        if !keys.is_empty() {
            self.pending_signals
                .push(StoreHostSignal::ApplyAssetUpdates(keys));
        }
    }
}
