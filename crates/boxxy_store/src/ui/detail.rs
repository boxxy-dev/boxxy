//! Right-hand character detail view in `BoxxyStoreDialog`.

use crate::client::StoreClient;
use crate::installer::format_byte_size;
use crate::schema::{CharacterCatalogItem, LocalInstallState, format_changed_aspects};
use crate::ui::banner::{StorePortraitBanner, StoreTextureCache};
use boxxy_themes::ColorDot;
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::Cell;
use std::rc::Rc;

pub(super) struct DetailView {
    pub(super) detail_scroll: gtk::ScrolledWindow,
    pub(super) portrait_pic: gtk::Picture,
    pub(super) detail_avatar: adw::Avatar,
    pub(super) detail_name_lbl: gtk::Label,
    pub(super) detail_duties_lbl: gtk::Label,
    pub(super) detail_meta_lbl: gtk::Label,
    pub(super) color_dot: ColorDot,
    pub(super) primary_action_btn: gtk::Button,
    pub(super) remove_btn: gtk::Button,
    pub(super) action_hint_lbl: gtk::Label,
    pub(super) web_detail_btn: gtk::Button,
    pub(super) detail_desc_lbl: gtk::Label,
    pub(super) detail_tags_wrap: adw::WrapBox,
    pub(super) greetings_section: gtk::Box,
    pub(super) greetings_box: gtk::Box,
    pub(super) personality_lbl: gtk::Label,
    pub(super) render_gen: Rc<Cell<u64>>,
}

impl DetailView {
    pub(super) fn from_builder(builder: &gtk::Builder) -> Self {
        let detail_scroll: gtk::ScrolledWindow = builder.object("detail_scroll").unwrap();
        let portrait_banner_slot: gtk::Box = builder.object("portrait_banner_slot").unwrap();
        let detail_avatar: adw::Avatar = builder.object("detail_avatar").unwrap();
        let detail_name_lbl: gtk::Label = builder.object("detail_name_lbl").unwrap();
        let detail_duties_lbl: gtk::Label = builder.object("detail_duties_lbl").unwrap();
        let detail_meta_lbl: gtk::Label = builder.object("detail_meta_lbl").unwrap();
        let detail_color_slot: gtk::Box = builder.object("detail_color_slot").unwrap();
        let primary_action_btn: gtk::Button = builder.object("primary_action_btn").unwrap();
        let remove_btn: gtk::Button = builder.object("remove_btn").unwrap();
        let action_hint_lbl: gtk::Label = builder.object("action_hint_lbl").unwrap();
        let web_detail_btn: gtk::Button = builder.object("web_detail_btn").unwrap();
        let detail_desc_lbl: gtk::Label = builder.object("detail_desc_lbl").unwrap();
        let detail_tags_wrap: adw::WrapBox = builder.object("detail_tags_wrap").unwrap();
        let greetings_section: gtk::Box = builder.object("greetings_section").unwrap();
        let greetings_box: gtk::Box = builder.object("greetings_box").unwrap();
        let personality_lbl: gtk::Label = builder.object("personality_lbl").unwrap();

        let portrait_pic = gtk::Picture::new();
        portrait_pic.set_content_fit(gtk::ContentFit::Cover);
        portrait_pic.set_can_shrink(true);
        portrait_pic.set_hexpand(true);
        portrait_pic.set_vexpand(true);
        let banner = StorePortraitBanner::new(&portrait_pic);
        portrait_banner_slot.append(&banner);

        let color_dot = ColorDot::new("#8035D4", 18);
        color_dot.set_tooltip_text(Some("Character default accent color"));
        detail_color_slot.append(&color_dot);

        Self {
            detail_scroll,
            portrait_pic,
            detail_avatar,
            detail_name_lbl,
            detail_duties_lbl,
            detail_meta_lbl,
            color_dot,
            primary_action_btn,
            remove_btn,
            action_hint_lbl,
            web_detail_btn,
            detail_desc_lbl,
            detail_tags_wrap,
            greetings_section,
            greetings_box,
            personality_lbl,
            render_gen: Rc::new(Cell::new(0)),
        }
    }

    pub(super) fn bind_item(
        &self,
        item: &CharacterCatalogItem,
        state: &LocalInstallState,
        is_busy: bool,
        client: &StoreClient,
        tex_cache: &StoreTextureCache,
    ) {
        let next_gen = self.render_gen.get().wrapping_add(1);
        self.render_gen.set(next_gen);

        // Reset scroll to top when switching characters
        self.detail_scroll.vadjustment().set_value(0.0);

        self.detail_avatar.set_text(Some(&item.display_name));
        self.detail_name_lbl.set_text(&item.display_name);
        self.detail_duties_lbl.set_text(&item.duties);
        self.color_dot.set_hex(&item.accent_color);
        self.color_dot.set_tooltip_text(Some(&format!(
            "Default accent color: {}",
            item.accent_color
        )));

        let mut meta_parts: Vec<String> = Vec::with_capacity(4);
        if let Some(ref u) = item.universe
            && !u.trim().is_empty()
        {
            meta_parts.push(u.trim().to_string());
        }
        if !item.authors.is_empty() {
            meta_parts.push(format!("by {}", item.authors.join(", ")));
        }
        meta_parts.push(format!("v{}", item.version.trim_start_matches('v')));
        if !item.license.trim().is_empty() {
            meta_parts.push(item.license.trim().to_string());
        }
        self.detail_meta_lbl.set_text(&meta_parts.join("  ·  "));

        self.detail_desc_lbl.set_text(&item.description);
        self.detail_desc_lbl
            .set_visible(!item.description.trim().is_empty());

        while let Some(child) = self.detail_tags_wrap.first_child() {
            self.detail_tags_wrap.remove(&child);
        }
        for tag in &item.tags {
            let chip = gtk::Label::new(Some(&format!("#{tag}")));
            chip.set_use_markup(false);
            chip.add_css_class("boxxy-theme-tag-pill");
            self.detail_tags_wrap.append(&chip);
        }
        self.detail_tags_wrap.set_visible(!item.tags.is_empty());

        while let Some(child) = self.greetings_box.first_child() {
            self.greetings_box.remove(&child);
        }
        let non_empty_greetings: Vec<&str> = item
            .greetings
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .collect();
        self.greetings_section
            .set_visible(!non_empty_greetings.is_empty());
        for quote in non_empty_greetings {
            let lbl = gtk::Label::new(Some(&format!("“{quote}”")));
            lbl.set_use_markup(false);
            lbl.set_xalign(0.0);
            lbl.set_wrap(true);
            lbl.set_selectable(true);
            lbl.add_css_class("store-greeting-quote");
            self.greetings_box.append(&lbl);
        }

        self.personality_lbl.set_text(&item.personality);

        self.sync_action_controls(item, state, is_busy);

        tex_cache.load_avatar(
            client,
            &self.detail_avatar,
            &item.assets.avatar_url,
            &item.assets.avatar_sha256,
            Some((&self.render_gen, next_gen)),
        );
        tex_cache.load_portrait(
            client,
            &self.portrait_pic,
            &item.assets.portrait_url,
            &item.assets.portrait_sha256,
            &self.render_gen,
            next_gen,
        );
    }

    pub(super) fn sync_action_controls(
        &self,
        item: &CharacterCatalogItem,
        state: &LocalInstallState,
        is_busy: bool,
    ) {
        if is_busy {
            let verb = if state.has_update() {
                "Updating…"
            } else {
                "Installing…"
            };
            self.primary_action_btn.set_label(verb);
            self.primary_action_btn.set_sensitive(false);
            self.primary_action_btn.add_css_class("suggested-action");
            self.remove_btn.set_visible(false);
            self.action_hint_lbl
                .set_text("Verifying SHA-256 and unpacking package…");
            return;
        }

        match state {
            LocalInstallState::NotInstalled => {
                let size_str = format_byte_size(item.download.tar_gz_size);
                let label = if size_str.is_empty() {
                    "Install".to_string()
                } else {
                    format!("Install ({size_str})")
                };
                self.primary_action_btn.set_label(&label);
                self.primary_action_btn.set_sensitive(true);
                self.primary_action_btn.add_css_class("suggested-action");
                self.remove_btn.set_visible(false);
                self.action_hint_lbl
                    .set_text("Available immediately in Character Picker after install.");
            }
            LocalInstallState::Incompatible { required_version } => {
                self.primary_action_btn
                    .set_label(&format!("Requires Boxxy v{required_version}+"));
                self.primary_action_btn.set_sensitive(false);
                self.primary_action_btn.remove_css_class("suggested-action");
                self.remove_btn.set_visible(false);
                self.action_hint_lbl
                    .set_text("Update Boxxy Terminal to install this character.");
            }
            LocalInstallState::Installed {
                modified_locally, ..
            } => {
                self.primary_action_btn.set_label("Installed");
                self.primary_action_btn.set_sensitive(false);
                self.primary_action_btn.remove_css_class("suggested-action");
                self.remove_btn.set_visible(true);
                self.remove_btn.set_sensitive(true);
                if *modified_locally {
                    self.action_hint_lbl
                        .set_text("Up to date · Contains local edits in CHARACTER.toml");
                } else {
                    self.action_hint_lbl.set_text("Installed and up to date.");
                }
            }
            LocalInstallState::UpdateAvailable {
                installed_version,
                new_version,
                changed_aspects,
                modified_locally,
                ..
            } => {
                let btn_label = if installed_version == new_version {
                    "Update".to_string()
                } else {
                    format!(
                        "Update (v{} → v{})",
                        installed_version.trim_start_matches('v'),
                        new_version.trim_start_matches('v')
                    )
                };
                self.primary_action_btn.set_label(&btn_label);
                self.primary_action_btn.set_sensitive(true);
                self.primary_action_btn.add_css_class("suggested-action");
                self.remove_btn.set_visible(true);
                self.remove_btn.set_sensitive(true);

                let summary = format_changed_aspects(changed_aspects);
                if *modified_locally {
                    self.action_hint_lbl
                        .set_text(&format!("{summary} · Local edits detected"));
                } else {
                    self.action_hint_lbl.set_text(&summary);
                }
            }
        }
    }
}
