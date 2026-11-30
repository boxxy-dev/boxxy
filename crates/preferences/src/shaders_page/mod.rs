#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

mod picker;

use crate::config::{Settings, ShaderAnimationMode, ShaderExecutionMode};
use crate::ui_utils::{
    Debouncer, PageHooks, SearchRow, SubpageHeader, bind_mapped_poller, make_editable_color_dot,
    open_directory, show_toast,
};
use adw::prelude::*;
use boxxy_shaders::{
    ControlKind, ShaderControlSpec, ShaderSummary, discover_shader_catalog, ensure_shaders_dir_in,
    format_hex_rgba, get_shaders_dir, parse_hex_rgba,
};
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use picker::{ShaderPickerPage, ShaderSlotKind, shader_display_description};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

pub(super) const NONE_ID: &str = "";

pub(super) fn open_shaders_folder(widget: &impl IsA<gtk::Widget>) {
    let widget_weak = widget.downgrade();
    glib::spawn_future_local(async move {
        let dir = boxxy_sys_utils::runtime()
            .spawn_blocking(|| {
                let d = get_shaders_dir();
                let _ = ensure_shaders_dir_in(&d);
                d
            })
            .await
            .unwrap_or_else(|_| get_shaders_dir());
        if let Some(w) = widget_weak.upgrade() {
            open_directory(
                &w,
                dir,
                Some("Drop Ghostty or Shadertoy .glsl files into the shaders folder."),
            );
        }
    });
}

fn tag_status_title_label_once(widget: &gtk::Widget, title: &str) -> bool {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.text() == title
    {
        label.add_css_class("status-title");
        return true;
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if tag_status_title_label_once(&c, title) {
            return true;
        }
        child = c.next_sibling();
    }
    false
}

fn make_segmented_row(title: &str, hint: &str) -> (adw::PreferencesRow, adw::ToggleGroup) {
    let row = adw::PreferencesRow::builder()
        .use_markup(false)
        .title(title)
        .activatable(false)
        .focusable(false)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.set_margin_top(8);
    root.set_margin_bottom(8);

    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);

    let title_lbl = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .valign(gtk::Align::Start)
        .build();

    let toggle = adw::ToggleGroup::new();
    toggle.set_homogeneous(false);
    toggle.set_halign(gtk::Align::End);
    toggle.set_valign(gtk::Align::Center);

    top_row.append(&title_lbl);
    top_row.append(&toggle);

    let hint_lbl = gtk::Label::builder()
        .label(hint)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["subtitle"])
        .build();

    root.append(&top_row);
    root.append(&hint_lbl);
    row.set_child(Some(&root));

    (row, toggle)
}

fn make_shader_slot_row(title: &str, empty_subtitle: &str) -> (adw::ActionRow, gtk::Label) {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(empty_subtitle)
        .subtitle_lines(0)
        .activatable(true)
        .build();

    let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    suffix.set_valign(gtk::Align::Center);

    let value_lbl = gtk::Label::new(Some("None"));
    value_lbl.add_css_class("dim-label");
    value_lbl.set_valign(gtk::Align::Center);
    suffix.append(&value_lbl);

    let arrow = gtk::Image::from_icon_name("boxxy-right-symbolic");
    arrow.set_valign(gtk::Align::Center);
    suffix.append(&arrow);

    row.add_suffix(&suffix);
    (row, value_lbl)
}

fn sync_shader_slot_row(
    row: &adw::ActionRow,
    value_lbl: &gtk::Label,
    shader_id: &str,
    empty_subtitle: &str,
    catalog: &[ShaderSummary],
) {
    if shader_id.is_empty() {
        row.set_subtitle(empty_subtitle);
        value_lbl.set_label("None");
        value_lbl.add_css_class("dim-label");
        return;
    }

    if let Some(item) = catalog.iter().find(|s| s.id == shader_id) {
        row.set_subtitle(&shader_display_description(item));
        value_lbl.set_label(&item.name);
    } else {
        row.set_subtitle("Custom shader file in your Boxxy shaders directory.");
        value_lbl.set_label(shader_id);
    }
    value_lbl.remove_css_class("dim-label");
}

#[allow(clippy::too_many_lines)]
pub(crate) fn setup_shaders_page(builder: &gtk::Builder) -> PageHooks {
    let shaders_stack: gtk::Stack = builder.object("shaders_stack").unwrap();
    let page: adw::PreferencesPage = builder.object("page_shaders").unwrap();
    let page_shader_picker: adw::PreferencesPage = builder.object("page_shader_picker").unwrap();
    let subpage_header = SubpageHeader::from_builder(builder);

    let picker_page = ShaderPickerPage::new(&page_shader_picker, &shaders_stack, &subpage_header);

    let syncing = Rc::new(Cell::new(false));
    let catalog_state: Rc<RefCell<Vec<ShaderSummary>>> = Rc::new(RefCell::new(Vec::new()));

    // ── 1. Master Switch Group ────────────────────────────────────────────────
    let master_group = adw::PreferencesGroup::new();
    master_group.set_title("GPU Shaders");
    master_group.set_description(Some(
        "Hardware-accelerated Ghostty and Shadertoy GLSL effects for backgrounds, text post-processing, and cursor trails.",
    ));

    let enable_row = adw::SwitchRow::builder()
        .title("Enable Terminal Shaders")
        .subtitle("Zero GPU contexts or timers are allocated while disabled.")
        .subtitle_lines(0)
        .build();
    master_group.add(&enable_row);
    page.add(&master_group);

    // ── 2. Active Shaders Group ───────────────────────────────────────────────
    let active_group = adw::PreferencesGroup::new();
    active_group.set_title("Active Shaders");

    let primary_empty_sub = "Choose an animated backdrop, CRT scanline filter, or phosphor bloom.";
    let (bg_row, bg_val_lbl) =
        make_shader_slot_row("Background and Post-Process", primary_empty_sub);
    active_group.add(&bg_row);

    let (mode_row, mode_toggle) = make_segmented_row(
        "Execution Stage",
        "Auto follows the shader, Background renders behind text, Full Content post-processes the full terminal.",
    );
    mode_toggle.add(
        adw::Toggle::builder()
            .name("auto")
            .label("Auto")
            .tooltip("Follow the shader's declared stage and iChannel0 usage")
            .build(),
    );
    mode_toggle.add(
        adw::Toggle::builder()
            .name("background")
            .label("Background")
            .tooltip("Render behind native Pango text so glyphs stay razor-sharp")
            .build(),
    );
    mode_toggle.add(
        adw::Toggle::builder()
            .name("full_content")
            .label("Full Content")
            .tooltip("Post-process the full terminal texture including text")
            .build(),
    );
    mode_toggle.set_active_name(Some("auto"));
    active_group.add(&mode_row);

    let chain_empty_sub = "Optional second shader pass receiving Pass 1 output on iChannel0.";
    let (chain_row, chain_val_lbl) = make_shader_slot_row("Chained Second Pass", chain_empty_sub);
    active_group.add(&chain_row);

    let cursor_empty_sub =
        "Event-driven trails, glows, and keystroke ripples that sleep at 0% GPU when idle.";
    let (cursor_row, cursor_val_lbl) = make_shader_slot_row("Cursor Effect", cursor_empty_sub);
    active_group.add(&cursor_row);

    let hide_cursor_row = adw::SwitchRow::builder()
        .title("Hide Native Cursor")
        .subtitle("Let the cursor shader draw a custom cursor shape instead of the terminal cursor.")
        .subtitle_lines(0)
        .build();
    active_group.add(&hide_cursor_row);

    let pause_alt_row = adw::SwitchRow::builder()
        .title("Pause Cursor Effect in Fullscreen TUIs")
        .subtitle("Suspend cursor effects automatically inside alternate-screen apps like vim or btop.")
        .subtitle_lines(0)
        .build();
    active_group.add(&pause_alt_row);
    page.add(&active_group);

    // ── 3. Dynamic Shader Controls Group ──────────────────────────────────────
    let controls_group = adw::PreferencesGroup::new();
    controls_group.set_title("Shader Controls");
    controls_group.set_description(Some(
        "Live uniform controls declared by your active shaders.",
    ));
    controls_group.set_visible(false);
    page.add(&controls_group);
    let dynamic_control_rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::new(RefCell::new(Vec::new()));
    let last_controls_sig: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

    // ── 4. Readability and Power Group ────────────────────────────────────────
    let power_group = adw::PreferencesGroup::new();
    power_group.set_title("Readability and Power");

    let (brightness_row, brightness_scale, brightness_val_lbl) = make_slider_row(
        "Backdrop Brightness",
        "Default brightness multiplier for background shaders.",
        0.05,
        1.0,
        0.05,
        |v| format!("{}%", (v * 100.0).round() as i32),
    );
    power_group.add(&brightness_row);

    let (speed_row, speed_scale, speed_val_lbl) = make_slider_row(
        "Animation Speed",
        "Global playback speed multiplier for animated shaders.",
        0.1,
        3.0,
        0.1,
        |v| format!("{v:.1}x"),
    );
    power_group.add(&speed_row);

    let readability_row = adw::SwitchRow::builder()
        .title("Readability Dimming Mode")
        .subtitle("Quickly attenuate bright background shaders while reading dense logs.")
        .subtitle_lines(0)
        .build();
    power_group.add(&readability_row);

    let (anim_row, anim_toggle) = make_segmented_row(
        "Animation Policy",
        "Focused animates only the active pane, All Panes animates every split, Static freezes timers at 0 Hz.",
    );
    anim_toggle.add(
        adw::Toggle::builder()
            .name("focused")
            .label("Focused")
            .tooltip("Animate only the focused terminal pane")
            .build(),
    );
    anim_toggle.add(
        adw::Toggle::builder()
            .name("always")
            .label("All Panes")
            .tooltip("Animate all visible split panes")
            .build(),
    );
    anim_toggle.add(
        adw::Toggle::builder()
            .name("static")
            .label("Static")
            .tooltip("Freeze continuous shader timers at 0 Hz")
            .build(),
    );
    anim_toggle.set_active_name(Some("focused"));
    power_group.add(&anim_row);

    let battery_row = adw::SwitchRow::builder()
        .title("Pause Animations on Battery")
        .subtitle("Freeze continuous shader timers automatically when running on battery power.")
        .subtitle_lines(0)
        .build();
    power_group.add(&battery_row);

    let hot_reload_row = adw::SwitchRow::builder()
        .title("Live Hot-Reload")
        .subtitle("Automatically recompile custom .glsl files in the shaders folder on save.")
        .subtitle_lines(0)
        .build();
    power_group.add(&hot_reload_row);
    page.add(&power_group);

    // ── 5. Diagnostics and Custom Shaders Group ───────────────────────────────
    let diag_group = adw::PreferencesGroup::new();
    diag_group.set_title("Diagnostics and Custom Shaders");

    let status_row = adw::ActionRow::builder()
        .use_markup(false)
        .title("Compiler Status")
        .subtitle("No active shader selected.")
        .subtitle_lines(0)
        .build();
    let _ = tag_status_title_label_once(status_row.upcast_ref(), "Compiler Status");
    diag_group.add(&status_row);

    let validate_row = adw::ActionRow::builder()
        .title("Validate Shaders")
        .subtitle("Run Naga GLSL 330 and GLES 300 validation across all shaders.")
        .subtitle_lines(0)
        .build();
    let validate_btn = gtk::Button::builder()
        .label("Validate")
        .valign(gtk::Align::Center)
        .build();
    validate_row.add_suffix(&validate_btn);
    diag_group.add(&validate_row);

    let open_folder_row = adw::ActionRow::builder()
        .title("Open Shaders Folder")
        .subtitle("Manage custom Ghostty and Shadertoy .glsl files and channel textures.")
        .subtitle_lines(0)
        .build();
    let open_folder_btn = gtk::Button::builder()
        .label("Open Folder")
        .valign(gtk::Align::Center)
        .build();
    open_folder_row.add_suffix(&open_folder_btn);
    diag_group.add(&open_folder_row);
    page.add(&diag_group);

    // ── Dynamic Controls & Diagnostics Rebuilder ──────────────────────────────
    let rebuild_dynamic_ui: Rc<dyn Fn(&Settings)> = {
        let catalog_state = catalog_state.clone();
        let last_controls_sig = last_controls_sig.clone();
        let status_row = status_row.clone();

        Rc::new(move |settings: &Settings| {
            let cat = catalog_state.borrow();
            let primary_id = settings
                .background_shaders
                .first()
                .map_or("", String::as_str);
            let second_id = settings
                .background_shaders
                .get(1)
                .map_or("", String::as_str);
            let cursor_id = settings.cursor_shader.as_deref().unwrap_or("");

            let mut active_ids: Vec<&str> = Vec::with_capacity(3);
            for id in [primary_id, second_id, cursor_id] {
                if !id.is_empty() && !active_ids.contains(&id) {
                    active_ids.push(id);
                }
            }

            let active_summaries: Vec<&ShaderSummary> = active_ids
                .iter()
                .filter_map(|&id| cat.iter().find(|s| s.id == id))
                .collect();

            if active_summaries.is_empty() {
                status_row.set_title("Compiler Status");
                status_row.set_subtitle("Select a background, post-process, or cursor shader above.");
                status_row.remove_css_class("model-status-success");
                status_row.remove_css_class("model-status-warning");
            } else if let Some(broken) = active_summaries.iter().find(|s| !s.valid) {
                let msg = broken
                    .diagnostics
                    .first()
                    .map_or_else(|| "Validation error".to_string(), ToString::to_string);
                status_row.set_title("Compiler Error");
                status_row.set_subtitle(&format!("{}: {msg}", broken.name));
                status_row.remove_css_class("model-status-success");
                status_row.add_css_class("model-status-warning");
            } else {
                let parts: Vec<String> = active_summaries
                    .iter()
                    .map(|s| format!("{} ({})", s.name, s.animation))
                    .collect();
                status_row.set_title("Compiler Status");
                status_row.set_subtitle(&format!("Valid · {}", parts.join(" + ")));
                status_row.remove_css_class("model-status-warning");
                status_row.add_css_class("model-status-success");
            }

            // Collect controls from active primary + chained + cursor shaders
            let mut target_controls: Vec<(String, String, ShaderControlSpec)> = Vec::new();
            for summary in &active_summaries {
                for spec in &summary.controls {
                    target_controls.push((
                        summary.id.clone(),
                        summary.name.clone(),
                        spec.clone(),
                    ));
                }
            }

            let sig = format!(
                "{primary_id}|{second_id}|{cursor_id}|{}",
                target_controls.len()
            );
            if *last_controls_sig.borrow() == sig {
                return;
            }
            *last_controls_sig.borrow_mut() = sig;

            for old in dynamic_control_rows.borrow_mut().drain(..) {
                controls_group.remove(&old);
            }

            if target_controls.is_empty() {
                controls_group.set_visible(false);
                return;
            }
            controls_group.set_visible(true);

            let multi_shader = active_summaries.len() > 1;
            for (shader_id, shader_name, spec) in target_controls {
                let row_widget = build_dynamic_control_row(
                    &shader_id,
                    if multi_shader {
                        Some(shader_name.as_str())
                    } else {
                        None
                    },
                    &spec,
                    settings,
                );
                controls_group.add(&row_widget);
                dynamic_control_rows.borrow_mut().push(row_widget);
            }

            let reset_row = adw::ActionRow::builder()
                .title("Reset Shader Defaults")
                .subtitle("Restore default uniform and stage values for active shaders.")
                .subtitle_lines(0)
                .build();
            let reset_btn = gtk::Button::builder()
                .label("Reset")
                .valign(gtk::Align::Center)
                .build();
            let last_sig_for_reset = last_controls_sig.clone();
            reset_btn.connect_clicked(move |btn| {
                *last_sig_for_reset.borrow_mut() = String::new();
                Settings::update(|s| {
                    for pid in s.background_shaders.clone() {
                        s.shader_configs.remove(&pid);
                    }
                    if let Some(cid) = s.cursor_shader.clone() {
                        s.shader_configs.remove(&cid);
                    }
                });
                show_toast(btn, "Restored shader defaults.");
            });
            reset_row.add_suffix(&reset_btn);
            let upcast: gtk::Widget = reset_row.upcast();
            controls_group.add(&upcast);
            dynamic_control_rows.borrow_mut().push(upcast);
        })
    };

    // ── Sync Function ─────────────────────────────────────────────────────────
    let sync_ui: Rc<dyn Fn(&Settings)> = {
        let syncing = syncing.clone();
        let catalog_state = catalog_state.clone();
        let picker_page = picker_page.clone();
        let enable_row = enable_row.clone();
        let bg_row = bg_row.clone();
        let bg_val_lbl = bg_val_lbl;
        let mode_row = mode_row.clone();
        let mode_toggle = mode_toggle.clone();
        let chain_row = chain_row.clone();
        let chain_val_lbl = chain_val_lbl;
        let cursor_row = cursor_row.clone();
        let cursor_val_lbl = cursor_val_lbl;
        let hide_cursor_row = hide_cursor_row.clone();
        let pause_alt_row = pause_alt_row.clone();
        let brightness_scale = brightness_scale.clone();
        let brightness_val_lbl = brightness_val_lbl.clone();
        let speed_scale = speed_scale.clone();
        let speed_val_lbl = speed_val_lbl.clone();
        let readability_row = readability_row.clone();
        let anim_toggle = anim_toggle.clone();
        let battery_row = battery_row.clone();
        let hot_reload_row = hot_reload_row.clone();
        let rebuild_dynamic_ui = rebuild_dynamic_ui;

        Rc::new(move |s: &Settings| {
            syncing.set(true);
            enable_row.set_active(s.enable_shaders);

            let primary_id = s
                .background_shaders
                .first()
                .map_or(NONE_ID, String::as_str);
            let second_id = s
                .background_shaders
                .get(1)
                .map_or(NONE_ID, String::as_str);
            let cur_id = s.cursor_shader.as_deref().unwrap_or(NONE_ID);

            {
                let cat = catalog_state.borrow();
                sync_shader_slot_row(&bg_row, &bg_val_lbl, primary_id, primary_empty_sub, &cat);
                sync_shader_slot_row(
                    &chain_row,
                    &chain_val_lbl,
                    second_id,
                    chain_empty_sub,
                    &cat,
                );
                sync_shader_slot_row(
                    &cursor_row,
                    &cursor_val_lbl,
                    cur_id,
                    cursor_empty_sub,
                    &cat,
                );
                picker_page.refresh_if_open(&cat, s);
            }

            chain_row.set_sensitive(!primary_id.is_empty());

            let mode_ov = s
                .shader_configs
                .get(primary_id)
                .and_then(|c| c.mode_override)
                .unwrap_or(ShaderExecutionMode::Auto);
            mode_toggle.set_active_name(Some(match mode_ov {
                ShaderExecutionMode::Auto => "auto",
                ShaderExecutionMode::BackgroundOnly => "background",
                ShaderExecutionMode::FullContent => "full_content",
            }));
            mode_row.set_sensitive(!primary_id.is_empty());

            hide_cursor_row.set_active(s.cursor_shader_hides_cursor);
            pause_alt_row.set_active(s.cursor_shader_disable_in_alt_screen);

            brightness_scale.set_value(f64::from(s.shader_brightness));
            brightness_val_lbl
                .set_label(&format!("{}%", (s.shader_brightness * 100.0).round() as i32));

            speed_scale.set_value(f64::from(s.shader_animation_speed));
            speed_val_lbl.set_label(&format!("{:.1}x", s.shader_animation_speed));

            readability_row.set_active(s.shader_readability_mode);
            anim_toggle.set_active_name(Some(match s.shader_animation_mode {
                ShaderAnimationMode::FocusedOnly => "focused",
                ShaderAnimationMode::Always => "always",
                ShaderAnimationMode::Static => "static",
            }));
            battery_row.set_active(s.pause_shaders_on_battery);
            hot_reload_row.set_active(s.shader_hot_reload);

            rebuild_dynamic_ui(s);
            syncing.set(false);
        })
    };

    // ── Off-Thread Catalog Refresh ────────────────────────────────────────────
    let refresh_catalog: Rc<dyn Fn(bool)> = {
        let catalog_state = catalog_state.clone();
        let sync_ui = sync_ui.clone();
        let page_weak = page.downgrade();

        Rc::new(move |toast_summary: bool| {
            let catalog_state = catalog_state.clone();
            let sync_ui = sync_ui.clone();
            let last_controls_sig = last_controls_sig.clone();
            let page_weak = page_weak.clone();

            glib::spawn_future_local(async move {
                let Ok(discovered) = boxxy_sys_utils::runtime()
                    .spawn_blocking(discover_shader_catalog)
                    .await
                else {
                    return;
                };

                (*catalog_state.borrow_mut()).clone_from(&discovered);

                if toast_summary && let Some(p) = page_weak.upgrade() {
                    *last_controls_sig.borrow_mut() = String::new();
                    let invalid = discovered.iter().filter(|s| !s.valid).count();
                    if invalid == 0 {
                        show_toast(
                            &p,
                            &format!("Validated {} shaders with zero errors.", discovered.len()),
                        );
                    } else {
                        show_toast(
                            &p,
                            &format!("Found {invalid} shader(s) with compiler errors."),
                        );
                    }
                }

                let current = Settings::load();
                sync_ui(&current);
            });
        })
    };

    // ── Signal Wiring ─────────────────────────────────────────────────────────
    {
        let syncing = syncing.clone();
        enable_row.connect_active_notify(move |r| {
            if !syncing.get() {
                let val = r.is_active();
                Settings::update(|s| s.enable_shaders = val);
            }
        });
    }

    {
        let picker = picker_page.clone();
        let catalog = catalog_state.clone();
        bg_row.connect_activated(move |_| {
            let s = Settings::load();
            picker.open(ShaderSlotKind::Primary, &catalog.borrow(), &s);
        });
    }

    {
        let picker = picker_page.clone();
        let catalog = catalog_state.clone();
        chain_row.connect_activated(move |_| {
            let s = Settings::load();
            picker.open(ShaderSlotKind::SecondPass, &catalog.borrow(), &s);
        });
    }

    {
        let picker = picker_page;
        let catalog = catalog_state.clone();
        cursor_row.connect_activated(move |_| {
            let s = Settings::load();
            picker.open(ShaderSlotKind::Cursor, &catalog.borrow(), &s);
        });
    }

    {
        let syncing = syncing.clone();
        mode_toggle.connect_active_name_notify(move |group| {
            if syncing.get() {
                return;
            }
            let mode = match group.active_name().as_deref() {
                Some("background") => ShaderExecutionMode::BackgroundOnly,
                Some("full_content") => ShaderExecutionMode::FullContent,
                _ => ShaderExecutionMode::Auto,
            };
            Settings::update(|s| {
                if let Some(primary) = s.background_shaders.first().cloned()
                    && !primary.is_empty()
                {
                    let entry = s.shader_configs.entry(primary).or_default();
                    entry.mode_override = (mode != ShaderExecutionMode::Auto).then_some(mode);
                }
            });
        });
    }

    {
        let syncing = syncing.clone();
        hide_cursor_row.connect_active_notify(move |r| {
            if !syncing.get() {
                let val = r.is_active();
                Settings::update(|s| s.cursor_shader_hides_cursor = val);
            }
        });
    }

    {
        let syncing = syncing.clone();
        pause_alt_row.connect_active_notify(move |r| {
            if !syncing.get() {
                let val = r.is_active();
                Settings::update(|s| s.cursor_shader_disable_in_alt_screen = val);
            }
        });
    }

    {
        let syncing = syncing.clone();
        let lbl = brightness_val_lbl;
        let debouncer = Debouncer::new();
        debouncer.bind_flush_lifecycle(&brightness_scale);
        brightness_scale.connect_value_changed(move |sc| {
            let v = sc.value() as f32;
            lbl.set_label(&format!("{}%", (v * 100.0).round() as i32));
            if !syncing.get() {
                debouncer.schedule(Duration::from_millis(80), move || {
                    Settings::update(|s| s.shader_brightness = v);
                });
            }
        });
    }

    {
        let syncing = syncing.clone();
        let lbl = speed_val_lbl;
        let debouncer = Debouncer::new();
        debouncer.bind_flush_lifecycle(&speed_scale);
        speed_scale.connect_value_changed(move |sc| {
            let v = sc.value() as f32;
            lbl.set_label(&format!("{v:.1}x"));
            if !syncing.get() {
                debouncer.schedule(Duration::from_millis(80), move || {
                    Settings::update(|s| s.shader_animation_speed = v);
                });
            }
        });
    }

    {
        let syncing = syncing.clone();
        readability_row.connect_active_notify(move |r| {
            if !syncing.get() {
                let val = r.is_active();
                Settings::update(|s| s.shader_readability_mode = val);
            }
        });
    }

    {
        let syncing = syncing.clone();
        anim_toggle.connect_active_name_notify(move |group| {
            if !syncing.get() {
                let mode = match group.active_name().as_deref() {
                    Some("always") => ShaderAnimationMode::Always,
                    Some("static") => ShaderAnimationMode::Static,
                    _ => ShaderAnimationMode::FocusedOnly,
                };
                Settings::update(|s| s.shader_animation_mode = mode);
            }
        });
    }

    {
        let syncing = syncing.clone();
        battery_row.connect_active_notify(move |r| {
            if !syncing.get() {
                let val = r.is_active();
                Settings::update(|s| s.pause_shaders_on_battery = val);
            }
        });
    }

    {
        hot_reload_row.connect_active_notify(move |r| {
            if !syncing.get() {
                let val = r.is_active();
                Settings::update(|s| s.shader_hot_reload = val);
            }
        });
    }

    {
        let refresh_for_btn = refresh_catalog.clone();
        validate_btn.connect_clicked(move |_| {
            refresh_for_btn(true);
        });
    }

    open_folder_btn.connect_clicked(|btn| {
        open_shaders_folder(btn);
    });

    {
        let refresh_map = refresh_catalog.clone();
        let refresh_tick = refresh_catalog;
        bind_mapped_poller(
            &page,
            Duration::from_millis(1500),
            move || refresh_map(false),
            move || refresh_tick(false),
        );
    }

    let initial = Settings::load();
    sync_ui(&initial);

    let search_rows = vec![
        SearchRow::new(
            &enable_row,
            "shaders glsl gpu crt bloom cursor trail aurora shadertoy ghostty",
        ),
        SearchRow::new(
            &bg_row,
            "background shader postprocess crt scanlines aurora starfield cyber grid film grain bloom glitch",
        ),
        SearchRow::new(
            &mode_row,
            "render behind native text post-process stage full content background crisp text mode",
        ),
        SearchRow::new(&chain_row, "multi pass chain multipass second pass"),
        SearchRow::new(&cursor_row, "cursor trail blaze glow ripple comet"),
        SearchRow::new(&hide_cursor_row, "hide native cursor"),
        SearchRow::new(&pause_alt_row, "alt screen tui vim fullscreen"),
        SearchRow::new(&brightness_row, "shader brightness dim"),
        SearchRow::new(&speed_row, "animation speed fps"),
        SearchRow::new(&readability_row, "readability dim text contrast"),
        SearchRow::new(
            &anim_row,
            "unfocused split panes zero gpu ticks focused pane static battery all panes mode",
        ),
        SearchRow::new(&battery_row, "battery power save"),
        SearchRow::new(&hot_reload_row, "hot reload watch glsl"),
        SearchRow::new(&status_row, "diagnostics naga lint compiler error"),
        SearchRow::new(&validate_row, "validate lint check shaders"),
        SearchRow::new(&open_folder_row, "open shaders folder custom glsl"),
    ];

    let sync_hook = Box::new(move |s: &Settings| {
        sync_ui(s);
    });
    let filter_hook = Box::new(move |query: &str| {
        let mut any = false;
        for sr in &search_rows {
            if sr.apply(query) {
                any = true;
            }
        }
        if !query.is_empty() && !any {
            let cat_matched = catalog_state.borrow().iter().any(|s| {
                s.name.to_lowercase().contains(query)
                    || s.id.to_lowercase().contains(query)
                    || s.description
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(query))
            });
            if cat_matched {
                bg_row.set_visible(true);
                cursor_row.set_visible(true);
                any = true;
            }
        }
        master_group.set_visible(query.is_empty() || any);
        any
    });

    (sync_hook, filter_hook)
}

fn make_slider_row(
    title: &str,
    subtitle: &str,
    min: f64,
    max: f64,
    step: f64,
    fmt: impl Fn(f64) -> String + 'static,
) -> (adw::ActionRow, gtk::Scale, gtk::Label) {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(subtitle)
        .subtitle_lines(0)
        .build();
    let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    suffix.set_valign(gtk::Align::Center);

    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    scale.set_size_request(150, -1);
    scale.set_draw_value(false);
    scale.set_valign(gtk::Align::Center);

    let val_lbl = gtk::Label::new(Some(&fmt(min)));
    val_lbl.set_width_chars(5);
    val_lbl.set_xalign(1.0);
    val_lbl.add_css_class("dim-label");
    val_lbl.add_css_class("numeric");

    suffix.append(&scale);
    suffix.append(&val_lbl);
    row.add_suffix(&suffix);
    (row, scale, val_lbl)
}

fn set_shader_uniform(shader_id: &str, uniform_name: &str, val: &serde_json::Value) {
    Settings::update(|s| {
        s.shader_configs
            .entry(shader_id.to_string())
            .or_default()
            .uniforms
            .insert(uniform_name.to_string(), val.clone());
    });
}

#[allow(clippy::too_many_lines)]
fn build_dynamic_control_row(
    shader_id: &str,
    shader_prefix: Option<&str>,
    spec: &ShaderControlSpec,
    settings: &Settings,
) -> gtk::Widget {
    let title = shader_prefix
        .map_or_else(|| spec.label.clone(), |prefix| format!("{prefix} · {}", spec.label));
    let existing = settings
        .shader_configs
        .get(shader_id)
        .and_then(|c| c.uniforms.get(&spec.name));

    let sid = shader_id.to_string();
    let uname = spec.name.clone();

    match &spec.kind {
        ControlKind::Slider {
            min,
            max,
            step,
            default,
            ..
        } => {
            let cur = existing
                .and_then(serde_json::Value::as_f64)
                .unwrap_or_else(|| f64::from(*default));
            let (row, scale, lbl) = make_slider_row(
                &title,
                &spec.name,
                f64::from(*min),
                f64::from(*max),
                f64::from(*step),
                |v| format!("{v:.2}"),
            );
            scale.set_value(cur);
            lbl.set_label(&format!("{cur:.2}"));
            let debouncer = Debouncer::new();
            debouncer.bind_flush_lifecycle(&scale);
            scale.connect_value_changed(move |sc| {
                let val = sc.value();
                lbl.set_label(&format!("{val:.2}"));
                let sid_c = sid.clone();
                let uname_c = uname.clone();
                debouncer.schedule(Duration::from_millis(50), move || {
                    if let Some(num) = serde_json::Number::from_f64(val) {
                        set_shader_uniform(&sid_c, &uname_c, &serde_json::Value::Number(num));
                    }
                });
            });
            row.upcast()
        }
        ControlKind::Int {
            min,
            max,
            step,
            default,
        } => {
            let cur = existing
                .and_then(serde_json::Value::as_i64)
                .unwrap_or_else(|| i64::from(*default));
            let adj = gtk::Adjustment::new(
                cur as f64,
                f64::from(*min),
                f64::from(*max),
                f64::from(*step),
                f64::from(*step),
                0.0,
            );
            let row = adw::SpinRow::builder()
                .use_markup(false)
                .title(&title)
                .subtitle(&spec.name)
                .subtitle_lines(0)
                .adjustment(&adj)
                .digits(0)
                .build();
            row.connect_value_notify(move |r| {
                let v = r.value().round() as i64;
                set_shader_uniform(&sid, &uname, &serde_json::Value::Number(v.into()));
            });
            row.upcast()
        }
        ControlKind::Checkbox { default } => {
            let cur = existing
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(*default);
            let row = adw::SwitchRow::builder()
                .use_markup(false)
                .title(&title)
                .subtitle(&spec.name)
                .subtitle_lines(0)
                .active(cur)
                .build();
            row.connect_active_notify(move |r| {
                set_shader_uniform(&sid, &uname, &serde_json::Value::Bool(r.is_active()));
            });
            row.upcast()
        }
        ControlKind::Color { has_alpha, default } => {
            let cur_rgba = existing
                .and_then(serde_json::Value::as_str)
                .and_then(parse_hex_rgba)
                .unwrap_or(*default);
            let hex = format_hex_rgba(cur_rgba, *has_alpha);
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&title)
                .subtitle(&spec.name)
                .subtitle_lines(0)
                .build();
            let (dot_btn, _) = make_editable_color_dot(&hex, "Choose uniform color", move |chosen| {
                set_shader_uniform(&sid, &uname, &serde_json::Value::String(chosen));
            });
            row.add_suffix(&dot_btn);
            row.upcast()
        }
        ControlKind::Select { options, default } => {
            let strs: Vec<&str> = options.iter().map(String::as_str).collect();
            let model = gtk::StringList::new(&strs);
            let cur = existing
                .and_then(serde_json::Value::as_u64)
                .map_or(*default as u32, |v| v as u32);
            let row = adw::ComboRow::builder()
                .use_markup(false)
                .title(&title)
                .subtitle(&spec.name)
                .subtitle_lines(0)
                .model(&model)
                .selected(cur)
                .build();
            row.connect_selected_notify(move |r| {
                let v = i64::from(r.selected());
                set_shader_uniform(&sid, &uname, &serde_json::Value::Number(v.into()));
            });
            row.upcast()
        }
    }
}
