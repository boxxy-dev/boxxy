//! Keeps the character cards and pictures current: follows the registry, and decodes pictures away
//! from the UI thread.

#![forbid(unsafe_code)]

use std::sync::Arc;

use boxxy_claw_protocol::character_loader::load_characters;
use boxxy_claw_protocol::characters::{
    CHARACTER_CACHE, subscribe_registry_changes, update_catalog_preserving_claims,
};
use boxxy_claw_ui::character_style::{
    CHARACTER_IMAGES, card_image_paths, character_images_revision, note_character_image,
};
use boxxy_terminal::PickerSources;

use crate::live::{LiveEvent, LiveSession};
use crate::windows;

impl LiveSession {
    /// Wakes `poll` when a character is claimed, released, added, changed or removed.
    pub(crate) fn watch_characters(&self) {
        let mut changes = subscribe_registry_changes();
        let tx = self.tx.clone();
        let waker = self.waker.borrow().clone();
        boxxy_sys_utils::runtime().spawn(async move {
            while changes.changed().await.is_ok() {
                if tx.try_send(LiveEvent::CharactersChanged).is_err() {
                    break;
                }
                if let Some(waker) = &waker {
                    waker();
                }
            }
        });
    }

    /// Refreshes every visible picker. Returns `true` when one changed.
    pub(crate) fn sync_characters(&self) -> bool {
        let sources = PickerSources::current(character_images_revision());
        let mut open = false;
        let mut changed = false;
        for pane in self
            .window
            .borrow_mut()
            .tabs
            .iter_mut()
            .flat_map(|t| t.terminal.panes.values_mut())
        {
            open |= pane.is_claw_drawer_visible();
            changed |= pane.refresh_claw_picker(&sources);
        }
        if open {
            self.request_character_images(&sources);
        }
        changed
    }

    /// Loads the pictures of a catalog once, or the catalog itself when the agent has sent none.
    pub(crate) fn request_character_images(&self, sources: &PickerSources) {
        let mut pictured = self.pictured_catalog.borrow_mut();
        if pictured
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, &sources.catalog))
        {
            return;
        }
        *pictured = Some(sources.catalog.clone());
        if sources.catalog.is_empty() {
            boxxy_sys_utils::runtime().spawn_blocking(|| match load_characters() {
                Ok(catalog) if CHARACTER_CACHE.load().is_empty() => {
                    update_catalog_preserving_claims(catalog);
                }
                Ok(_) => {}
                Err(err) => log::warn!("Failed to load characters: {err:#}"),
            });
            return;
        }
        let user = boxxy_assets::user::get_user_avatar_path();
        for path in sources
            .catalog
            .iter()
            .flat_map(card_image_paths)
            .chain([user])
        {
            let updates = self.updates();
            CHARACTER_IMAGES.request_load(path, move || {
                note_character_image();
                windows::send_to_all(&updates, || LiveEvent::CharacterImageLoaded);
            });
        }
    }
}
