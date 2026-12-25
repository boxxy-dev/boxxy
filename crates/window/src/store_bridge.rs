//! Window-level integration bridge for **Boxxy Store** (`StoreThemeHost`, `StoreSkillHost`)
//! and the unified **Asset Updates** coordinator (`AssetUpdateRegistry` registering
//! `StoreCharactersProvider`, `StoreThemesProvider`, `StoreSkillsProvider`, `GnomeMcpProvider`,
//! and `GnomeCompanionProvider`, plus persistent `Review` toast tracking).

#![forbid(unsafe_code)]

use boxxy_asset_updater::{AssetUpdateRegistry, AssetUpdateService, UpdateSnapshot};
use boxxy_claw_protocol::skill_loader::is_skill_disabled;
use boxxy_core_widgets::EditField;
use boxxy_preferences::integrations::{GnomeCompanionProvider, GnomeMcpProvider};
use boxxy_settings::Settings;
use boxxy_store::{
    StoreAction, StoreCharactersProvider, StoreDialogState, StoreSkillHost, StoreSkillsProvider,
    StoreThemeHost, StoreThemesProvider, store_dialog_view_with_search, store_question_view,
};
use boxxy_themes::app_theme::{
    discover_community_themes, invalidate_community_theme_cache, system_theme_pair,
};
use boxxy_themes::{BoxxyChrome, boxxy_tokens};
use rune::{El, el};
use rune_kit::Kit;
use std::sync::Arc;

/// Concrete [`StoreThemeHost`] backed by [`boxxy_settings::Settings`].
#[derive(Default)]
pub struct WindowStoreThemeHost;

impl WindowStoreThemeHost {
    /// Goes back to a built-in theme when the removed one was in use.
    pub fn theme_removed(&self, slug: &str, was_dark: bool) {
        if !Settings::load().app_theme_id.eq_ignore_ascii_case(slug) {
            return;
        }
        let fallback = if was_dark {
            "boxxy-dark"
        } else {
            "boxxy-light"
        };
        Settings::update(|s| s.app_theme_id = fallback.to_string());
    }
}

impl StoreThemeHost for WindowStoreThemeHost {
    fn active_theme_ids(&self) -> Vec<String> {
        let settings = Settings::load();
        if !settings.follow_system_scheme {
            return vec![settings.app_theme_id.clone()];
        }
        system_theme_pair(&settings.app_theme_id, &discover_community_themes())
            .map_or_default(|pair| pair.map(|theme| theme.id.clone()).to_vec())
    }

    fn active_palette_name(&self) -> String {
        Settings::load().theme.clone()
    }

    fn apply_theme(&self, slug: &str) {
        invalidate_community_theme_cache();
        let slug_owned = slug.to_string();
        Settings::update(move |s| {
            s.app_theme_id = slug_owned;
            s.follow_system_scheme = false;
        });
    }

    fn follow_system(&self, slug: &str) {
        invalidate_community_theme_cache();
        Settings::update(|s| {
            s.app_theme_id = slug.to_string();
            s.follow_system_scheme = true;
        });
    }

    fn apply_palette(&self, palette_name: &str) {
        let pal_owned = palette_name.to_string();
        Settings::update(move |s| {
            s.theme = pal_owned;
        });
    }
}

/// Concrete [`StoreSkillHost`] backed by [`boxxy_settings::Settings::disabled_skills`].
#[derive(Default)]
pub struct WindowStoreSkillHost;

impl StoreSkillHost for WindowStoreSkillHost {
    fn is_skill_enabled(&self, slug: &str, name: &str) -> bool {
        !is_skill_disabled(&Settings::load().disabled_skills, slug, name)
    }

    fn set_skill_enabled(&self, slug: &str, name: &str, enabled: bool) {
        Settings::update(|s| {
            if enabled {
                s.disabled_skills
                    .retain(|d| ![slug.trim(), name.trim()].contains(&d.trim()));
            } else if !is_skill_disabled(&s.disabled_skills, slug, name) {
                s.disabled_skills.push(slug.trim().to_string());
            }
        });
    }
}

/// Whether Boxxy looks for asset updates on its own and says when some are ready. `--ephemeral`
/// runs do not, unless a test store or `BOXXY_ASSET_UPDATES_FORCE=1` asks for it.
#[must_use]
pub fn auto_asset_updates_enabled() -> bool {
    let clean_room = boxxy_sys_utils::is_ephemeral_mode()
        && !boxxy_sys_utils::env::asset_updates_force()
        && boxxy_sys_utils::env::store_url().is_none();
    !clean_room && Settings::load().enable_asset_update_checks
}

/// Builds the unified process-wide [`AssetUpdateRegistry`] covering Boxxy Store packages
/// and GNOME Desktop Integrations.
#[must_use]
pub fn build_default_asset_update_registry() -> AssetUpdateRegistry {
    AssetUpdateRegistry::builder()
        .register(StoreCharactersProvider::new())
        .register(StoreThemesProvider::new())
        .register(StoreSkillsProvider::new())
        .register(GnomeMcpProvider::new())
        .register(GnomeCompanionProvider::new())
        .build()
}

/// Initializes the global [`AssetUpdateService`] singleton and starts its `Once`-guarded
/// background poller (`25s` startup delay with `6h` cooldown + `12h` periodic interval).
pub fn init_global_asset_updates() -> &'static Arc<AssetUpdateService> {
    let svc = AssetUpdateService::init_global(build_default_asset_update_registry());
    svc.start_background_poller(Arc::new(auto_asset_updates_enabled));
    svc
}

/// Persistent `Review` toast state for unacknowledged asset updates, deduplicated by
/// [`UpdateSnapshot::unacknowledged_toast_fingerprint`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingAssetUpdateToast {
    pub unacknowledged_count: usize,
    pub title: String,
    pub fingerprint: String,
    pub dismissed_fingerprint: Option<String>,
}

impl PendingAssetUpdateToast {
    /// Updates toast visibility from a fresh [`UpdateSnapshot`]. Returns `true` if a new
    /// unacknowledged update batch should be surfaced.
    pub fn sync_from_snapshot(&mut self, snap: &UpdateSnapshot) -> bool {
        let Some(fp) = snap.unacknowledged_toast_fingerprint() else {
            self.unacknowledged_count = 0;
            self.fingerprint.clear();
            return false;
        };
        if self.dismissed_fingerprint.as_deref() == Some(fp.as_str()) {
            self.unacknowledged_count = 0;
            return false;
        }
        let changed = self.fingerprint != fp;
        self.fingerprint = fp;
        self.unacknowledged_count = snap.unacknowledged_count();
        let mut updates = snap.unacknowledged_updates();
        self.title = match (updates.next(), updates.next()) {
            (Some(only), None) => format!("Update available for {}", only.display_name),
            _ => format!("{} asset updates available", self.unacknowledged_count),
        };
        changed
    }

    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.unacknowledged_count > 0
    }

    /// Takes the message down until the next snapshot.
    pub fn hide(&mut self) {
        self.unacknowledged_count = 0;
        self.fingerprint.clear();
    }

    pub fn dismiss(&mut self) {
        if !self.fingerprint.is_empty() {
            self.dismissed_fingerprint = Some(self.fingerprint.clone());
        }
        self.unacknowledged_count = 0;
    }
}

/// The Store grows with the window up to this width.
const STORE_MAX_WIDTH: f32 = 1100.0;
/// Gaps to the window's edges. Above and below they are those of Preferences.
const STORE_SIDE_GAP: f32 = 20.0;
const STORE_TOP_GAP: f32 = 68.0;
const STORE_BOTTOM_GAP: f32 = 44.0;

/// Renders the centered single-instance modal overlay hosting [`store_dialog_view_with_search`],
/// with the question it asks above it. While `covered` by another modal it is not modal itself, and
/// its question waits.
#[must_use]
pub fn store_modal_overlay_view<S: 'static>(
    state: &StoreDialogState,
    covered: bool,
    search: Option<&EditField<'_, S>>,
    window_w: f32,
    window_h: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let dialog_w = (window_w - 2.0 * STORE_SIDE_GAP).clamp(0.0, STORE_MAX_WIDTH);
    let dialog_h = (window_h - STORE_TOP_GAP - STORE_BOTTOM_GAP).max(0.0);
    let on_dismiss = on_action.clone();

    // Workaround for https://github.com/anomalyco/rune/issues/11879: of two modals side by side,
    // Rune may take the lower one for the topmost, which leaves the question without keys and
    // clicks. A modal inside another is always above it, so the backdrop is the modal and holds
    // the question. Once that is fixed, `modal` can go back to `window-store-modal-frame`, and the
    // question next to this overlay in `shell_view.rs`.
    let mut backdrop = el().key("window-store-modal-backdrop");
    if !covered {
        backdrop = backdrop.modal(false, move |s: &mut S| on_dismiss(s, StoreAction::Close));
    }
    let question = if covered {
        None
    } else {
        store_question_view(state, kit, on_action.clone())
    };
    backdrop
        .absolute(0.0, 0.0)
        .size(window_w, window_h)
        .pt(STORE_TOP_GAP)
        .pb(STORE_BOTTOM_GAP)
        .dialog_layer(&boxxy_tokens(kit))
        .center()
        .child(
            el().key("window-store-modal-frame")
                .size(dialog_w, dialog_h)
                .around_dialog(&boxxy_tokens(kit))
                .child(store_dialog_view_with_search(state, search, kit, on_action)),
        )
        .children(question)
}
