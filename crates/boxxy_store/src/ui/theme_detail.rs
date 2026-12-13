//! Right-hand theme detail view in `BoxxyStoreDialog` (GSK Live Mini-UI Preview, actions,
//! optional terminal ANSI palette pairing, and 14-token click-to-copy hex swatches).

use crate::installer::format_byte_size;
use crate::schema::{LocalInstallState, ThemeCatalogItem, format_changed_aspects};
use crate::ui::common::{StoreThemeHost, show_store_toast};
use crate::ui::theme_preview::ThemeMiniPreview;
use boxxy_themes::ColorDot;
use boxxy_themes::app_theme::AppThemeColors;
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;

const SWATCH_ROLES: [&str; 14] = [
    "window_bg",
    "window_fg",
    "headerbar_bg",
    "sidebar_bg",
    "card_bg",
    "popover_bg",
    "accent",
    "accent_fg",
    "secondary",
    "secondary_fg",
    "highlight",
    "highlight_fg",
    "ink_border",
    "shadow",
];

struct SwatchSlot {
    dot: ColorDot,
    hex_lbl: gtk::Label,
    current_hex: Rc<RefCell<String>>,
    btn: gtk::Button,
}

pub(super) struct ThemeDetailView {
    pub(super) detail_scroll: gtk::ScrolledWindow,
    pub(super) preview: ThemeMiniPreview,
    pub(super) detail_name_lbl: gtk::Label,
    pub(super) detail_mode_badge: gtk::Label,
    pub(super) detail_meta_lbl: gtk::Label,
    pub(super) header_dots: [ColorDot; 4],
    pub(super) primary_action_btn: gtk::Button,
    pub(super) install_only_btn: gtk::Button,
    pub(super) remove_btn: gtk::Button,
    pub(super) action_hint_lbl: gtk::Label,
    pub(super) web_detail_btn: gtk::Button,
    pub(super) detail_desc_lbl: gtk::Label,
    pub(super) pairing_box: gtk::Box,
    pub(super) pairing_lbl: gtk::Label,
    pub(super) apply_palette_btn: gtk::Button,
    pub(super) detail_tags_wrap: adw::WrapBox,
    swatches: [SwatchSlot; 14],
}

impl ThemeDetailView {
    pub(super) fn from_builder(builder: &gtk::Builder, toast_overlay: &adw::ToastOverlay) -> Self {
        let detail_scroll: gtk::ScrolledWindow = builder.object("theme_detail_scroll").unwrap();
        let preview_slot: gtk::Box = builder.object("theme_preview_slot").unwrap();
        let detail_name_lbl: gtk::Label = builder.object("theme_detail_name_lbl").unwrap();
        let detail_mode_badge: gtk::Label = builder.object("theme_detail_mode_badge").unwrap();
        let detail_meta_lbl: gtk::Label = builder.object("theme_detail_meta_lbl").unwrap();
        let dots_slot: gtk::Box = builder.object("theme_detail_dots_slot").unwrap();
        let primary_action_btn: gtk::Button = builder.object("theme_primary_action_btn").unwrap();
        let install_only_btn: gtk::Button = builder.object("theme_install_only_btn").unwrap();
        let remove_btn: gtk::Button = builder.object("theme_remove_btn").unwrap();
        let action_hint_lbl: gtk::Label = builder.object("theme_action_hint_lbl").unwrap();
        let web_detail_btn: gtk::Button = builder.object("theme_web_detail_btn").unwrap();
        let detail_desc_lbl: gtk::Label = builder.object("theme_detail_desc_lbl").unwrap();
        let pairing_box: gtk::Box = builder.object("theme_pairing_box").unwrap();
        let pairing_lbl: gtk::Label = builder.object("theme_pairing_lbl").unwrap();
        let apply_palette_btn: gtk::Button = builder.object("theme_apply_palette_btn").unwrap();
        let detail_tags_wrap: adw::WrapBox = builder.object("theme_detail_tags_wrap").unwrap();
        let swatches_wrap: adw::WrapBox = builder.object("theme_swatches_wrap").unwrap();

        let preview = ThemeMiniPreview::new();
        preview_slot.append(&preview);

        let header_dots = std::array::from_fn(|_| {
            let dot = ColorDot::new("#1d1d20", 16);
            dots_slot.append(&dot);
            dot
        });

        let swatches = std::array::from_fn(|idx| {
            let role = SWATCH_ROLES[idx];
            let current_hex = Rc::new(RefCell::new("#1d1d20".to_string()));
            let dot = ColorDot::new("#1d1d20", 14);

            let role_lbl = gtk::Label::new(Some(role));
            role_lbl.set_use_markup(false);
            role_lbl.add_css_class("caption");

            let hex_lbl = gtk::Label::new(Some("#1d1d20"));
            hex_lbl.set_use_markup(false);
            hex_lbl.add_css_class("dim-label");
            hex_lbl.add_css_class("store-swatch-hex");

            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            inner.append(&dot);
            inner.append(&role_lbl);
            inner.append(&hex_lbl);

            let btn = gtk::Button::new();
            btn.add_css_class("store-swatch-chip");
            btn.set_child(Some(&inner));

            let hex_ref = current_hex.clone();
            let overlay_weak = toast_overlay.downgrade();
            btn.connect_clicked(move |b| {
                let hex = hex_ref.borrow().clone();
                b.clipboard().set_text(&hex);
                if let Some(ov) = overlay_weak.upgrade() {
                    show_store_toast(&ov, &format!("Copied {hex} ({role})"));
                }
            });

            swatches_wrap.append(&btn);
            SwatchSlot {
                dot,
                hex_lbl,
                current_hex,
                btn,
            }
        });

        Self {
            detail_scroll,
            preview,
            detail_name_lbl,
            detail_mode_badge,
            detail_meta_lbl,
            header_dots,
            primary_action_btn,
            install_only_btn,
            remove_btn,
            action_hint_lbl,
            web_detail_btn,
            detail_desc_lbl,
            pairing_box,
            pairing_lbl,
            apply_palette_btn,
            detail_tags_wrap,
            swatches,
        }
    }

    pub(super) fn bind_item(
        &self,
        item: &ThemeCatalogItem,
        state: &LocalInstallState,
        is_busy: bool,
        host: &StoreThemeHost,
    ) {
        self.detail_scroll.vadjustment().set_value(0.0);

        let colors = item.sanitized_colors();
        self.preview.set_colors(&colors);

        self.detail_name_lbl.set_text(item.effective_name());
        self.detail_mode_badge
            .set_text(if item.is_dark() { "Dark" } else { "Light" });

        let dots = colors.preview_dots();
        for (idx, dot) in self.header_dots.iter().enumerate() {
            dot.set_hex(dots[idx]);
        }

        let mut meta_parts: Vec<String> = Vec::with_capacity(4);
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

        self.bind_swatches(&colors);
        self.sync_pairing_controls(item, host);
        self.sync_action_controls(item, state, is_busy, host);
    }

    fn bind_swatches(&self, c: &AppThemeColors) {
        let values: [&str; 14] = [
            &c.window_bg,
            &c.window_fg,
            &c.headerbar_bg,
            &c.sidebar_bg,
            &c.card_bg,
            &c.popover_bg,
            &c.accent,
            &c.accent_fg,
            &c.secondary,
            &c.secondary_fg,
            &c.highlight,
            &c.highlight_fg,
            &c.ink_border,
            &c.shadow,
        ];
        for (idx, hex) in values.into_iter().enumerate() {
            let slot = &self.swatches[idx];
            slot.dot.set_hex(hex);
            slot.hex_lbl.set_text(hex);
            slot.btn
                .set_tooltip_text(Some(&format!("Click to copy {} ({hex})", SWATCH_ROLES[idx])));
            *slot.current_hex.borrow_mut() = hex.to_string();
        }
    }

    pub(super) fn sync_pairing_controls(&self, item: &ThemeCatalogItem, host: &StoreThemeHost) {
        let Some(raw_pal) = item
            .recommended_palette
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            self.pairing_box.set_visible(false);
            return;
        };

        self.pairing_box.set_visible(true);
        if let Some(resolved) = boxxy_themes::load_palette(raw_pal) {
            self.pairing_lbl.set_text(&format!(
                "Recommended Terminal Palette: {}",
                resolved.name
            ));
            if host.is_palette_active(resolved.name) {
                self.apply_palette_btn.set_label("Palette Active");
                self.apply_palette_btn.set_sensitive(false);
            } else {
                self.apply_palette_btn.set_label("Apply Terminal Palette");
                self.apply_palette_btn
                    .set_sensitive(host.apply_terminal_palette.is_some());
            }
        } else {
            self.pairing_lbl
                .set_text(&format!("Recommended Terminal Palette: {raw_pal}"));
            self.apply_palette_btn.set_label("Palette Not Found");
            self.apply_palette_btn.set_sensitive(false);
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn sync_action_controls(
        &self,
        item: &ThemeCatalogItem,
        state: &LocalInstallState,
        is_busy: bool,
        host: &StoreThemeHost,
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
            self.install_only_btn.set_visible(false);
            self.remove_btn.set_visible(false);
            self.action_hint_lbl
                .set_text("Verifying SHA-256 and installing theme…");
            return;
        }

        match state {
            LocalInstallState::NotInstalled => {
                let size_str = format_byte_size(item.download.tar_gz_size);
                let can_apply = host.apply_app_theme.is_some();
                let base_verb = if can_apply {
                    "Install and Apply"
                } else {
                    "Install"
                };
                let label = if size_str.is_empty() {
                    base_verb.to_string()
                } else {
                    format!("{base_verb} ({size_str})")
                };
                self.primary_action_btn.set_label(&label);
                self.primary_action_btn.set_sensitive(true);
                self.primary_action_btn.add_css_class("suggested-action");
                self.install_only_btn.set_visible(can_apply);
                self.install_only_btn.set_sensitive(true);
                self.remove_btn.set_visible(false);
                self.action_hint_lbl.set_text(if can_apply {
                    "Applies immediately across all open Boxxy windows."
                } else {
                    "Available immediately in Preferences → Themes."
                });
            }
            LocalInstallState::Incompatible { required_version } => {
                self.primary_action_btn
                    .set_label(&format!("Requires Boxxy v{required_version}+"));
                self.primary_action_btn.set_sensitive(false);
                self.primary_action_btn.remove_css_class("suggested-action");
                self.install_only_btn.set_visible(false);
                self.remove_btn.set_visible(false);
                self.action_hint_lbl
                    .set_text("Update Boxxy Terminal to install this theme.");
            }
            LocalInstallState::Installed {
                local_slug,
                modified_locally,
                ..
            } => {
                self.install_only_btn.set_visible(false);
                self.remove_btn.set_visible(true);
                self.remove_btn.set_sensitive(true);

                let active = host.is_theme_active(local_slug);
                if active {
                    self.primary_action_btn.set_label("Active Theme");
                    self.primary_action_btn.set_sensitive(false);
                    self.primary_action_btn.remove_css_class("suggested-action");
                } else {
                    self.primary_action_btn.set_label("Apply Theme");
                    self.primary_action_btn
                        .set_sensitive(host.apply_app_theme.is_some());
                    self.primary_action_btn.add_css_class("suggested-action");
                }

                if *modified_locally {
                    self.action_hint_lbl
                        .set_text("Up to date · Contains local edits in THEME.toml");
                } else if active {
                    self.action_hint_lbl
                        .set_text("Currently active Boxxy app theme.");
                } else {
                    self.action_hint_lbl
                        .set_text("Installed and ready to apply.");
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
                self.install_only_btn.set_visible(false);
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
