use crate::config::Settings;
use crate::ui_utils::SubpageHeader;
use adw::prelude::*;
use boxxy_shaders::{
    AnimationKind, ShaderCategory, ShaderMode, ShaderOrigin, ShaderSummary,
};
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{NONE_ID, open_shaders_folder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShaderSlotKind {
    Primary,
    SecondPass,
    Cursor,
}

impl ShaderSlotKind {
    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Primary => "Background and Post-Process",
            Self::SecondPass => "Chained Second Pass",
            Self::Cursor => "Cursor Effect",
        }
    }

    const fn none_subtitle(self) -> &'static str {
        match self {
            Self::Primary => "Disable background and post-process shader passes.",
            Self::SecondPass => "Run only the primary shader without a second pass.",
            Self::Cursor => "Use the standard terminal cursor without GPU trail or glow effects.",
        }
    }

    fn current_id(self, settings: &Settings) -> String {
        match self {
            Self::Primary => settings
                .background_shaders
                .first()
                .cloned()
                .unwrap_or_default(),
            Self::SecondPass => settings
                .background_shaders
                .get(1)
                .cloned()
                .unwrap_or_default(),
            Self::Cursor => settings.cursor_shader.clone().unwrap_or_default(),
        }
    }

    fn commit_selection(self, chosen_id: &str) {
        let chosen = chosen_id.trim().to_string();
        Settings::update(|s| match self {
            Self::Primary => {
                let second = s.background_shaders.get(1).cloned().unwrap_or_default();
                s.background_shaders.clear();
                if !chosen.is_empty() {
                    s.background_shaders.push(chosen.clone());
                    if !second.is_empty() {
                        s.background_shaders.push(second);
                    }
                }
            }
            Self::SecondPass => {
                let primary = s.background_shaders.first().cloned().unwrap_or_default();
                s.background_shaders.clear();
                if !primary.is_empty() {
                    s.background_shaders.push(primary);
                    if !chosen.is_empty() {
                        s.background_shaders.push(chosen.clone());
                    }
                }
            }
            Self::Cursor => {
                s.cursor_shader = (!chosen.is_empty()).then(|| chosen.clone());
            }
        });
    }
}

#[derive(Clone)]
pub(super) struct ShaderPickerPage {
    page: adw::PreferencesPage,
    shaders_stack: gtk::Stack,
    header: SubpageHeader,
    active_slot: Rc<Cell<Option<ShaderSlotKind>>>,
    added_groups: Rc<RefCell<Vec<adw::PreferencesGroup>>>,
}

impl ShaderPickerPage {
    pub(super) fn new(
        page: &adw::PreferencesPage,
        shaders_stack: &gtk::Stack,
        header: &SubpageHeader,
    ) -> Self {
        Self {
            page: page.clone(),
            shaders_stack: shaders_stack.clone(),
            header: header.clone(),
            active_slot: Rc::new(Cell::new(None)),
            added_groups: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub(super) fn open(
        &self,
        slot: ShaderSlotKind,
        catalog: &[ShaderSummary],
        settings: &Settings,
    ) {
        self.active_slot.set(Some(slot));
        self.populate(slot, catalog, settings);
        self.header
            .enter("Shaders", "Back to Shaders", slot.title());
        self.shaders_stack.set_visible_child_name("picker");
    }

    pub(super) fn refresh_if_open(&self, catalog: &[ShaderSummary], settings: &Settings) {
        if self.shaders_stack.visible_child_name().as_deref() == Some("picker")
            && let Some(slot) = self.active_slot.get()
        {
            self.populate(slot, catalog, settings);
        }
    }

    fn close_to_list(&self) {
        self.active_slot.set(None);
        self.shaders_stack.set_visible_child_name("list");
        self.header.leave("Shaders");
    }

    fn clear_groups(&self) {
        for group in self.added_groups.borrow_mut().drain(..) {
            self.page.remove(&group);
        }
    }

    fn add_group(&self, group: &adw::PreferencesGroup) {
        self.page.add(group);
        self.added_groups.borrow_mut().push(group.clone());
    }

    #[allow(clippy::too_many_lines)]
    fn populate(&self, slot: ShaderSlotKind, catalog: &[ShaderSummary], settings: &Settings) {
        self.clear_groups();
        let selected_id = slot.current_id(settings);

        // 1. Disabled ("None") option
        let none_group = adw::PreferencesGroup::new();
        let none_row = self.build_option_row(
            slot,
            NONE_ID,
            "None",
            slot.none_subtitle(),
            &[],
            true,
            selected_id.is_empty(),
        );
        none_group.add(&none_row);
        self.add_group(&none_group);

        match slot {
            ShaderSlotKind::Primary | ShaderSlotKind::SecondPass => {
                let bg_items: Vec<&ShaderSummary> = catalog
                    .iter()
                    .filter(|s| {
                        matches!(s.origin, ShaderOrigin::Bundled)
                            && s.category == ShaderCategory::Background
                    })
                    .collect();
                if !bg_items.is_empty() {
                    let group = adw::PreferencesGroup::builder()
                        .title("Background Shaders")
                        .description(
                            "Rendered behind native Pango text so glyphs stay razor-sharp.",
                        )
                        .build();
                    for item in bg_items {
                        group.add(&self.build_shader_row(slot, item, &selected_id));
                    }
                    self.add_group(&group);
                }

                let post_items: Vec<&ShaderSummary> = catalog
                    .iter()
                    .filter(|s| {
                        matches!(s.origin, ShaderOrigin::Bundled)
                            && s.category == ShaderCategory::Postprocess
                    })
                    .collect();
                if !post_items.is_empty() {
                    let group = adw::PreferencesGroup::builder()
                        .title("Post-Process Shaders")
                        .description(
                            "Full-terminal CRT, bloom, and glitch filters sampling rendered text via iChannel0.",
                        )
                        .build();
                    for item in post_items {
                        group.add(&self.build_shader_row(slot, item, &selected_id));
                    }
                    self.add_group(&group);
                }
            }
            ShaderSlotKind::Cursor => {
                let cur_items: Vec<&ShaderSummary> = catalog
                    .iter()
                    .filter(|s| {
                        matches!(s.origin, ShaderOrigin::Bundled)
                            && s.category == ShaderCategory::Cursor
                    })
                    .collect();
                if !cur_items.is_empty() {
                    let group = adw::PreferencesGroup::builder()
                        .title("Cursor Shaders")
                        .description(
                            "Event-driven trails, glows, and ripples that sleep at 0% GPU when idle.",
                        )
                        .build();
                    for item in cur_items {
                        group.add(&self.build_shader_row(slot, item, &selected_id));
                    }
                    self.add_group(&group);
                }
            }
        }

        // Custom `.glsl` shaders in `<config_dir>/shaders/` (selectable in any slot so
        // plain Ghostty / Shadertoy `.glsl` files without metadata headers always appear).
        let custom_items: Vec<&ShaderSummary> = catalog
            .iter()
            .filter(|s| matches!(s.origin, ShaderOrigin::UserFile(_)))
            .collect();

        let custom_group = adw::PreferencesGroup::builder()
            .title("Custom Shaders")
            .description("Ghostty and Shadertoy .glsl files loaded from your shaders folder.")
            .build();

        for item in custom_items {
            custom_group.add(&self.build_shader_row(slot, item, &selected_id));
        }

        let folder_row = adw::ActionRow::builder()
            .use_markup(false)
            .title("Open Shaders Folder")
            .subtitle("Add or edit custom .glsl shader files in your file manager.")
            .subtitle_lines(0)
            .build();
        let folder_btn = gtk::Button::builder()
            .label("Open Folder")
            .valign(gtk::Align::Center)
            .build();
        folder_btn.connect_clicked(|btn| {
            open_shaders_folder(btn);
        });
        folder_row.add_suffix(&folder_btn);
        custom_group.add(&folder_row);
        self.add_group(&custom_group);
    }

    fn build_shader_row(
        &self,
        slot: ShaderSlotKind,
        item: &ShaderSummary,
        selected_id: &str,
    ) -> adw::ActionRow {
        let subtitle = shader_display_description(item);
        let tags = shader_tag_labels(item);
        self.build_option_row(
            slot,
            &item.id,
            &item.name,
            &subtitle,
            &tags,
            item.valid,
            selected_id == item.id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_option_row(
        &self,
        slot: ShaderSlotKind,
        id: &str,
        title: &str,
        subtitle: &str,
        tags: &[String],
        valid: bool,
        is_selected: bool,
    ) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(subtitle)
            .subtitle_lines(0)
            .activatable(true)
            .build();

        let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        suffix.set_valign(gtk::Align::Center);

        if valid {
            for tag in tags.iter().take(2) {
                let pill = gtk::Label::new(Some(tag));
                pill.add_css_class("boxxy-theme-tag-pill");
                pill.set_valign(gtk::Align::Center);
                suffix.append(&pill);
            }
        } else {
            let err_pill = gtk::Label::new(Some("error"));
            err_pill.add_css_class("boxxy-badge-highlight");
            err_pill.set_valign(gtk::Align::Center);
            suffix.append(&err_pill);
        }

        let check_img = gtk::Image::from_icon_name("boxxy-object-select-symbolic");
        check_img.set_valign(gtk::Align::Center);
        check_img.set_margin_start(4);
        check_img.set_visible(is_selected);
        suffix.append(&check_img);

        row.add_suffix(&suffix);

        let chosen_id = id.to_string();
        let picker = self.clone();
        row.connect_activated(move |_| {
            slot.commit_selection(&chosen_id);
            picker.close_to_list();
        });

        row
    }
}

pub(super) fn shader_display_description(item: &ShaderSummary) -> String {
    if !item.valid
        && let Some(diag) = item.diagnostics.first()
    {
        return format!("Compiler error: {diag}");
    }
    if let Some(desc) = item.description.as_deref() {
        let trimmed = desc.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    match &item.origin {
        ShaderOrigin::Bundled => format!("{} shader ({})", item.category, item.animation),
        ShaderOrigin::UserFile(_) => format!("Custom shader ({})", item.id),
    }
}

fn shader_tag_labels(item: &ShaderSummary) -> Vec<String> {
    let mut tags = Vec::with_capacity(2);
    let stage_tag = if item.category == ShaderCategory::Cursor {
        "cursor"
    } else {
        match item.default_mode {
            ShaderMode::Background => "background",
            ShaderMode::FullContent => "full content",
        }
    };
    tags.push(stage_tag.to_string());

    let anim_tag = match item.animation {
        AnimationKind::Continuous => "animated",
        AnimationKind::OnEvent => "event-driven",
        AnimationKind::Static => "static",
    };
    tags.push(anim_tag.to_string());
    tags
}
