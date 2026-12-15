//! Right-hand skill detail view in `BoxxyStoreDialog` (metadata, category & `Pinned` badges,
//! install/update/enable/remove/folder controls, trigger chips, and `SKILL.md` preview).

use crate::installer::format_byte_size;
use crate::schema::{LocalInstallState, SkillCatalogItem, format_changed_aspects};
use crate::ui::common::{StoreSkillHost, skill_category_icon_name};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;

pub(super) struct SkillDetailView {
    pub(super) detail_scroll: gtk::ScrolledWindow,
    pub(super) detail_icon: gtk::Image,
    pub(super) detail_name_lbl: gtk::Label,
    pub(super) detail_category_badge: gtk::Label,
    pub(super) detail_pinned_badge: gtk::Label,
    pub(super) detail_meta_lbl: gtk::Label,
    pub(super) primary_action_btn: gtk::Button,
    pub(super) toggle_enable_btn: gtk::Button,
    pub(super) remove_btn: gtk::Button,
    pub(super) action_hint_lbl: gtk::Label,
    pub(super) open_folder_btn: gtk::Button,
    pub(super) web_detail_btn: gtk::Button,
    pub(super) detail_desc_lbl: gtk::Label,
    pub(super) agent_desc_box: gtk::Box,
    pub(super) agent_desc_lbl: gtk::Label,
    pub(super) detail_tags_wrap: adw::WrapBox,
    pub(super) triggers_section: gtk::Box,
    pub(super) triggers_wrap: adw::WrapBox,
    pub(super) instructions_heading_lbl: gtk::Label,
    pub(super) instructions_lbl: gtk::Label,
}

impl SkillDetailView {
    pub(super) fn from_builder(builder: &gtk::Builder) -> Self {
        Self {
            detail_scroll: builder.object("skill_detail_scroll").unwrap(),
            detail_icon: builder.object("skill_detail_icon").unwrap(),
            detail_name_lbl: builder.object("skill_detail_name_lbl").unwrap(),
            detail_category_badge: builder.object("skill_detail_category_badge").unwrap(),
            detail_pinned_badge: builder.object("skill_detail_pinned_badge").unwrap(),
            detail_meta_lbl: builder.object("skill_detail_meta_lbl").unwrap(),
            primary_action_btn: builder.object("skill_primary_action_btn").unwrap(),
            toggle_enable_btn: builder.object("skill_toggle_enable_btn").unwrap(),
            remove_btn: builder.object("skill_remove_btn").unwrap(),
            action_hint_lbl: builder.object("skill_action_hint_lbl").unwrap(),
            open_folder_btn: builder.object("skill_open_folder_btn").unwrap(),
            web_detail_btn: builder.object("skill_web_detail_btn").unwrap(),
            detail_desc_lbl: builder.object("skill_detail_desc_lbl").unwrap(),
            agent_desc_box: builder.object("skill_agent_desc_box").unwrap(),
            agent_desc_lbl: builder.object("skill_agent_desc_lbl").unwrap(),
            detail_tags_wrap: builder.object("skill_detail_tags_wrap").unwrap(),
            triggers_section: builder.object("skill_triggers_section").unwrap(),
            triggers_wrap: builder.object("skill_triggers_wrap").unwrap(),
            instructions_heading_lbl: builder.object("skill_instructions_heading_lbl").unwrap(),
            instructions_lbl: builder.object("skill_instructions_lbl").unwrap(),
        }
    }

    pub(super) fn bind_item(
        &self,
        item: &SkillCatalogItem,
        state: &LocalInstallState,
        is_busy: bool,
        host: &StoreSkillHost,
    ) {
        self.detail_scroll.vadjustment().set_value(0.0);

        self.detail_icon
            .set_icon_name(Some(skill_category_icon_name(&item.category)));
        self.detail_name_lbl.set_text(item.effective_name());
        self.detail_category_badge
            .set_text(item.effective_category_name());
        self.detail_pinned_badge.set_visible(item.pinned);

        let mut meta_parts: Vec<String> = Vec::with_capacity(5);
        if !item.authors.is_empty() {
            meta_parts.push(format!("by {}", item.authors.join(", ")));
        }
        meta_parts.push(format!("v{}", item.version.trim_start_matches('v')));
        if !item.license.trim().is_empty() {
            meta_parts.push(item.license.trim().to_string());
        }
        if item.instructions_lines > 0 {
            let unit = if item.instructions_lines == 1 {
                "line"
            } else {
                "lines"
            };
            meta_parts.push(format!("{} {unit}", item.instructions_lines));
        }
        self.detail_meta_lbl.set_text(&meta_parts.join("  ·  "));

        let pkg_desc = item.effective_description();
        self.detail_desc_lbl.set_text(pkg_desc);
        self.detail_desc_lbl.set_visible(!pkg_desc.is_empty());

        let skill_desc = item.skill_description.trim();
        if !skill_desc.is_empty() && skill_desc != pkg_desc {
            self.agent_desc_lbl.set_text(skill_desc);
            self.agent_desc_box.set_visible(true);
        } else {
            self.agent_desc_box.set_visible(false);
        }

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

        while let Some(child) = self.triggers_wrap.first_child() {
            self.triggers_wrap.remove(&child);
        }
        for trigger in &item.triggers {
            let chip = gtk::Label::new(Some(trigger));
            chip.set_use_markup(false);
            chip.add_css_class("shortcut-pill");
            self.triggers_wrap.append(&chip);
        }
        self.triggers_section.set_visible(!item.triggers.is_empty());

        if item.instructions_lines > 0 {
            self.instructions_heading_lbl.set_text(&format!(
                "SKILL.md Instructions ({} lines)",
                item.instructions_lines
            ));
        } else {
            self.instructions_heading_lbl
                .set_text("SKILL.md Instructions");
        }

        let preview = item.instructions_preview.trim();
        self.instructions_lbl.set_text(if preview.is_empty() {
            "No instructions preview provided."
        } else {
            preview
        });

        self.sync_action_controls(item, state, is_busy, host);
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn sync_action_controls(
        &self,
        item: &SkillCatalogItem,
        state: &LocalInstallState,
        is_busy: bool,
        host: &StoreSkillHost,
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
            self.toggle_enable_btn.set_visible(false);
            self.remove_btn.set_visible(false);
            self.open_folder_btn.set_visible(false);
            self.action_hint_lbl
                .set_text("Verifying SHA-256 and installing skill…");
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
                self.toggle_enable_btn.set_visible(false);
                self.remove_btn.set_visible(false);
                self.open_folder_btn.set_visible(false);
                self.action_hint_lbl
                    .set_text("Hot-loads into Boxxy Claw and Preferences → Skills.");
            }
            LocalInstallState::Incompatible { required_version } => {
                self.primary_action_btn
                    .set_label(&format!("Requires Boxxy v{required_version}+"));
                self.primary_action_btn.set_sensitive(false);
                self.primary_action_btn.remove_css_class("suggested-action");
                self.toggle_enable_btn.set_visible(false);
                self.remove_btn.set_visible(false);
                self.open_folder_btn.set_visible(false);
                self.action_hint_lbl
                    .set_text("Update Boxxy Terminal to install this skill.");
            }
            LocalInstallState::Installed {
                local_slug,
                modified_locally,
                ..
            } => {
                self.toggle_enable_btn.set_visible(false);
                self.remove_btn.set_visible(true);
                self.remove_btn.set_sensitive(true);
                self.open_folder_btn.set_visible(true);
                self.open_folder_btn.set_sensitive(true);

                let can_toggle = host.set_enabled.is_some();
                let enabled = host.is_skill_enabled(local_slug, item.effective_name());

                if !can_toggle {
                    self.primary_action_btn.set_label("Installed");
                    self.primary_action_btn.set_sensitive(false);
                    self.primary_action_btn.remove_css_class("suggested-action");
                } else if enabled {
                    self.primary_action_btn.set_label("Disable Skill");
                    self.primary_action_btn.set_sensitive(true);
                    self.primary_action_btn.remove_css_class("suggested-action");
                } else {
                    self.primary_action_btn.set_label("Enable Skill");
                    self.primary_action_btn.set_sensitive(true);
                    self.primary_action_btn.add_css_class("suggested-action");
                }

                if *modified_locally {
                    self.action_hint_lbl.set_text(if enabled {
                        "Enabled · Contains local edits in SKILL.md"
                    } else {
                        "Disabled · Contains local edits in SKILL.md"
                    });
                } else if enabled {
                    self.action_hint_lbl
                        .set_text("Enabled · Ready for Claw agents when relevant.");
                } else {
                    self.action_hint_lbl
                        .set_text("Disabled · Ignored by Claw agents until enabled.");
                }
            }
            LocalInstallState::UpdateAvailable {
                local_slug,
                installed_version,
                new_version,
                changed_aspects,
                modified_locally,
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

                let can_toggle = host.set_enabled.is_some();
                if can_toggle {
                    let enabled = host.is_skill_enabled(local_slug, item.effective_name());
                    self.toggle_enable_btn
                        .set_label(if enabled { "Disable" } else { "Enable" });
                    self.toggle_enable_btn.set_visible(true);
                    self.toggle_enable_btn.set_sensitive(true);
                } else {
                    self.toggle_enable_btn.set_visible(false);
                }

                self.remove_btn.set_visible(true);
                self.remove_btn.set_sensitive(true);
                self.open_folder_btn.set_visible(true);
                self.open_folder_btn.set_sensitive(true);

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
