//! `16:9` bounded `StorePortraitBanner` widget and generation-guarded, SHA-256-indexed
//! async `gdk::Texture` loader for Store avatars and portraits.

use crate::client::StoreClient;
use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

const MIN_BANNER_HEIGHT: i32 = 135;
// Native Characters v2 portrait height (768x432, exact 16:9) so faces are never cropped.
const MAX_BANNER_HEIGHT: i32 = 432;

mod imp {
    #[allow(clippy::wildcard_imports)]
    use super::*;

    #[derive(Default)]
    pub struct StorePortraitBanner;

    #[glib::object_subclass]
    impl ObjectSubclass for StorePortraitBanner {
        const NAME: &'static str = "BoxxyStorePortraitBanner";
        type Type = super::StorePortraitBanner;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for StorePortraitBanner {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for StorePortraitBanner {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            // HeightForWidth derives a bounded 16:9 banner height from the detail card's width
            // without letting a 768x432 GtkPicture inflate the dialog's natural size.
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if let Some(child) = self.obj().first_child() {
                let _ = child.measure(orientation, -1);
            }
            match orientation {
                gtk::Orientation::Horizontal => (240, 360, -1, -1),
                gtk::Orientation::Vertical => {
                    if for_size > 0 {
                        let h = ((for_size * 9) / 16).clamp(MIN_BANNER_HEIGHT, MAX_BANNER_HEIGHT);
                        // Pin min == nat for the known width so GtkViewport (GTK_SCROLL_MINIMUM)
                        // does not squash the 16:9 banner when the detail card scrolls.
                        (h, h, -1, -1)
                    } else {
                        (MIN_BANNER_HEIGHT, 240, -1, -1)
                    }
                }
                _ => (240, 240, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                let _ = child.measure(gtk::Orientation::Vertical, width);
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct StorePortraitBanner(ObjectSubclass<imp::StorePortraitBanner>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StorePortraitBanner {
    #[must_use]
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        obj.set_overflow(gtk::Overflow::Hidden);
        obj.add_css_class("store-portrait-banner");
        child.set_parent(&obj);
        obj
    }
}

/// Dialog-scoped in-memory `sha256 -> gdk::Texture` cache backed by `StoreClient`'s
/// content-addressed disk cache (`<config_dir>/cache/store/assets/`).
#[derive(Clone, Default)]
pub(super) struct StoreTextureCache {
    textures: Rc<RefCell<HashMap<String, gdk::Texture>>>,
}

impl StoreTextureCache {
    #[must_use]
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn load_avatar(
        &self,
        client: &StoreClient,
        avatar: &adw::Avatar,
        url: &str,
        sha256: &str,
        generation: Option<(&Rc<Cell<u64>>, u64)>,
    ) {
        let key = sha256.trim().to_ascii_lowercase();
        if key.is_empty() {
            avatar.set_custom_image(None::<&gdk::Paintable>);
            return;
        }
        if let Some(tex) = self.textures.borrow().get(&key).cloned() {
            avatar.set_custom_image(Some(&tex));
            return;
        }

        avatar.set_custom_image(None::<&gdk::Paintable>);
        let client_owned = client.clone();
        let url_owned = url.to_string();
        let cache_map = self.textures.clone();
        let avatar_weak = avatar.downgrade();
        let gen_guard = generation.map(|(cell, expected)| (cell.clone(), expected));

        glib::spawn_future_local(async move {
            let Ok(path) = client_owned.fetch_cached_asset(&url_owned, &key).await else {
                return;
            };
            let Ok(Some(tex)) = boxxy_sys_utils::runtime()
                .spawn_blocking(move || boxxy_core_widgets::decode_texture_from_file(&path))
                .await
            else {
                return;
            };

            cache_map.borrow_mut().insert(key, tex.clone());
            if let Some((ref cell, expected)) = gen_guard
                && cell.get() != expected
            {
                return;
            }
            if let Some(av) = avatar_weak.upgrade() {
                av.set_custom_image(Some(&tex));
            }
        });
    }

    pub(super) fn load_portrait(
        &self,
        client: &StoreClient,
        picture: &gtk::Picture,
        url: &str,
        sha256: &str,
        generation_cell: &Rc<Cell<u64>>,
        expected_gen: u64,
    ) {
        let key = sha256.trim().to_ascii_lowercase();
        if key.is_empty() {
            picture.set_paintable(None::<&gdk::Paintable>);
            return;
        }
        if let Some(tex) = self.textures.borrow().get(&key).cloned() {
            picture.set_paintable(Some(&tex));
            return;
        }

        picture.set_paintable(None::<&gdk::Paintable>);
        let client_owned = client.clone();
        let url_owned = url.to_string();
        let cache_map = self.textures.clone();
        let pic_weak = picture.downgrade();
        let gen_cell = generation_cell.clone();

        glib::spawn_future_local(async move {
            let Ok(path) = client_owned.fetch_cached_asset(&url_owned, &key).await else {
                return;
            };
            let Ok(Some(tex)) = boxxy_sys_utils::runtime()
                .spawn_blocking(move || boxxy_core_widgets::decode_texture_from_file(&path))
                .await
            else {
                return;
            };

            cache_map.borrow_mut().insert(key, tex.clone());
            if gen_cell.get() != expected_gen {
                return;
            }
            if let Some(pic) = pic_weak.upgrade() {
                pic.set_paintable(Some(&tex));
            }
        });
    }
}
