//! What the Characters page of Preferences does to files: the user's picture, and the colors, the
//! order and the removal of characters.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use boxxy_asset_updater::AssetKey;
use boxxy_assets::image::load_avatar_source;
use boxxy_assets::user::get_user_avatar_path;
use boxxy_claw_protocol::character_loader::{
    get_characters_dir, has_custom_character_color, remove_character, reset_character_color,
    save_character_color, save_character_order,
};
use boxxy_claw_protocol::characters::{CharacterInfo, load_coherent_registry};
use boxxy_claw_ui::character_style::{
    CHARACTER_IMAGES, character_images_revision, note_character_image,
};
use boxxy_core_widgets::AvatarCropState;
use boxxy_preferences::{CharacterJob, avatar_crop_focus};
use boxxy_settings::Settings;
use boxxy_terminal::PickerSources;
use rune::{FileDialogOptions, Tx};

use crate::BootstrapState;
use crate::live::{LiveEvent, LiveSession};
use crate::live_prefs::PrefsUpdate;
use crate::live_store::change_characters;
use crate::windows;

pub(crate) enum CharacterUpdate {
    /// Only `poll` can open the file picker.
    PickAvatar,
    AvatarDecoded(Result<AvatarCropState, String>),
    /// The characters of this catalog whose color can be reset.
    CustomColors(Arc<Vec<CharacterInfo>>, BTreeSet<String>),
    Removed {
        id: String,
        slug: String,
        name: String,
    },
    /// The page shows a change that did not reach the disk.
    Failed(String),
}

fn event(update: CharacterUpdate) -> LiveEvent {
    LiveEvent::Prefs(PrefsUpdate::Characters(update))
}

fn notice(title: impl Into<String>, body: Option<String>) -> LiveEvent {
    LiveEvent::Notice {
        title: title.into(),
        body,
    }
}

fn custom_colors(catalog: &[CharacterInfo]) -> BTreeSet<String> {
    let Ok(dir) = get_characters_dir() else {
        return BTreeSet::new();
    };
    catalog
        .iter()
        .map(|info| &info.config.name)
        .filter(|slug| has_custom_character_color(slug, &dir.join(slug)))
        .cloned()
        .collect()
}

impl LiveSession {
    pub(crate) fn run_character_job(&self, job: CharacterJob) {
        match job {
            CharacterJob::PickAvatar => self.updates().send(event(CharacterUpdate::PickAvatar)),
            CharacterJob::SaveAvatar => self.save_user_avatar(),
            CharacterJob::RemoveAvatar => self.remove_user_avatar(),
            CharacterJob::SetColor { slug, color } => self.change_character(
                "Could not save the character's color",
                move || save_character_color(&get_characters_dir()?.join(slug), &color),
                None,
            ),
            CharacterJob::ResetColor { slug } => self.change_character(
                "Could not reset the character's color",
                move || {
                    let dir = get_characters_dir()?.join(&slug);
                    reset_character_color(&slug, &dir).map(|_| ())
                },
                None,
            ),
            CharacterJob::SaveOrder(order) => self.change_character(
                "Could not save the new order",
                move || save_character_order(order),
                None,
            ),
            CharacterJob::Remove { id, slug, name } => {
                let folder = slug.clone();
                self.change_character(
                    "Could not remove the character",
                    move || remove_character(&folder),
                    Some(CharacterUpdate::Removed { id, slug, name }),
                );
            }
        }
    }

    fn change_character(
        &self,
        failure: &'static str,
        change: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        done: Option<CharacterUpdate>,
    ) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            match change_characters(change).await {
                Ok(()) => {
                    if let Some(done) = done {
                        updates.send(event(done));
                    }
                }
                Err(err) => {
                    log::error!("{failure}: {err}");
                    updates.send(event(CharacterUpdate::Failed(format!("{failure}: {err}"))));
                }
            }
        });
    }

    fn save_user_avatar(&self) {
        let mut prefs = self.prefs.borrow_mut();
        let Some(crop) = prefs.inner.as_mut().and_then(|p| p.avatar_crop.take()) else {
            return;
        };
        let updates = self.updates();
        crop.save_to_user_avatar_async(move |saved| match saved {
            Ok(path) => {
                CHARACTER_IMAGES.load_or_refresh_blocking(&path);
                note_character_image();
                windows::send_to_all(&updates, || LiveEvent::CharacterImageLoaded);
                updates.send(notice("Avatar updated", None));
            }
            Err(err) => updates.send(notice("Could not save the avatar", Some(err))),
        });
    }

    fn remove_user_avatar(&self) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let path = get_user_avatar_path();
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                let why = Some(err.to_string());
                return updates.send(notice("Could not remove the avatar", why));
            }
            CHARACTER_IMAGES.forget(&path);
            note_character_image();
            windows::send_to_all(&updates, || LiveEvent::CharacterImageLoaded);
            updates.send(notice("Avatar removed", None));
        });
    }

    fn pick_user_avatar(tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Select Your Avatar".into(),
            ..Default::default()
        }
        .filter("Images", &["png", "jpg", "jpeg", "webp"]);
        tx.open_file(options, |s: &mut BootstrapState, answer, _tx| {
            let live = s.live.clone();
            match answer {
                Ok(Some(picked)) => live.decode_user_avatar(picked),
                Ok(None) => {}
                Err(err) => live.notify(
                    "Could not open the file picker".into(),
                    Some(err.to_string()),
                ),
            }
        });
    }

    fn decode_user_avatar(&self, picked: PathBuf) {
        {
            let mut prefs = self.prefs.borrow_mut();
            let Some(prefs) = prefs.inner.as_mut() else {
                return;
            };
            prefs.avatar_loading = true;
        }
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let source = std::fs::read(picked)
                .map_err(|e| e.to_string())
                .and_then(|bytes| load_avatar_source(&bytes).map_err(|e| e.to_string()))
                .map(AvatarCropState::from_source);
            updates.send(event(CharacterUpdate::AvatarDecoded(source)));
        });
    }

    /// Keeps the open Preferences in step with the character registry. Returns `true` when it
    /// changed.
    pub(crate) fn sync_prefs_characters(&self) -> bool {
        let (catalog, claims, _) = load_coherent_registry();
        {
            let mut prefs = self.prefs.borrow_mut();
            let Some(prefs) = prefs.inner.as_mut() else {
                return false;
            };
            let known = prefs.characters.is_from(&catalog);
            if !prefs.show_characters(&catalog, &claims) {
                return false;
            }
            if known {
                return true;
            }
        }
        self.request_character_images(&PickerSources::current(character_images_revision()));
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let slugs = custom_colors(&catalog);
            updates.send(event(CharacterUpdate::CustomColors(catalog, slugs)));
        });
        true
    }

    pub(crate) fn handle_character_update(&self, update: CharacterUpdate, tx: &mut Tx) {
        match update {
            CharacterUpdate::PickAvatar => Self::pick_user_avatar(tx),
            CharacterUpdate::AvatarDecoded(decoded) => {
                let failure = {
                    let mut prefs = self.prefs.borrow_mut();
                    // Preferences was closed while the picture loaded.
                    let Some(prefs) = prefs.inner.as_mut().filter(|p| p.avatar_loading) else {
                        return;
                    };
                    prefs.avatar_loading = false;
                    match decoded {
                        Ok(crop) => {
                            prefs.avatar_crop = Some(crop);
                            tx.focus(avatar_crop_focus(), false);
                            None
                        }
                        Err(why) => Some(why),
                    }
                };
                if let Some(why) = failure {
                    self.notify("Could not use this picture".into(), Some(why));
                }
            }
            CharacterUpdate::CustomColors(catalog, slugs) => {
                if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut()
                    && prefs.characters.is_from(&catalog)
                {
                    prefs.characters.set_custom_colors(slugs);
                }
            }
            CharacterUpdate::Removed { id, slug, name } => {
                let _ = Settings::update(|s| {
                    s.character_models.remove(&id);
                });
                // Preferences keeps its own copy and would write the old one back.
                if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
                    prefs.settings.character_models.remove(&id);
                }
                self.asset_changed(&AssetKey::new("store.characters", &slug));
                self.notify(format!("Removed {name}"), None);
            }
            CharacterUpdate::Failed(why) => {
                if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
                    prefs.characters.invalidate();
                }
                self.notify(why, None);
            }
        }
    }
}

#[cfg(test)]
#[path = "live_prefs_characters_tests.rs"]
mod tests;
