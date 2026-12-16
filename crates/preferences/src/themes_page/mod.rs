use crate::config::{AppThemeMode, ColorScheme, Settings};
use crate::ui_utils::{
    PageHooks, VoidCallbackSlot, bind_mapped_poller, make_editable_color_dot,
    make_store_header_suffix, open_directory, show_toast,
};
use adw::prelude::*;
use boxxy_themes::ColorDot;
use boxxy_themes::app_theme::{
    ACCENT_PRESETS, ADWAITA_DARK_HIGHLIGHT, ADWAITA_DARK_SECONDARY, ADWAITA_DARK_WINDOW_BG,
    ADWAITA_LIGHT_HIGHLIGHT, ADWAITA_LIGHT_SECONDARY, ADWAITA_LIGHT_WINDOW_BG, AppThemeDefinition,
    adwaita_extra_colors, builtin_app_themes, discover_community_themes, ensure_app_themes_dir,
    remove_community_theme, resolve_app_theme,
};
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

type CommunityScanHook = Rc<RefCell<Option<Weak<dyn Fn(bool)>>>>;
type CommunityRowEntry = (String, adw::PreferencesRow, Option<gtk::Image>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum ThemeRowAction {
    BoxxyTheme(String),
    LegacyAdwaita(ColorScheme),
}

fn open_themes_folder(widget: &impl IsA<gtk::Widget>) {
    let widget_weak = widget.downgrade();
    glib::spawn_future_local(async move {
        let dir = boxxy_sys_utils::runtime()
            .spawn_blocking(ensure_app_themes_dir)
            .await
            .unwrap_or_else(|_| boxxy_sys_utils::get_config_dir().join("themes"));
        if let Some(w) = widget_weak.upgrade() {
            open_directory(
                &w,
                dir,
                Some("Drop Themes v2 package folders or .toml theme files into the themes folder to load them."),
            );
        }
    });
}

/// Builds a unified `AdwPreferencesRow` with an optional inline badge next to the title,
/// full-width wrapped description, 4 color preview dots, and an active checkmark.
fn build_theme_row(
    title: &str,
    subtitle: &str,
    badge: Option<(&str, &str)>,
    dots: &[&str; 4],
    is_selected: bool,
    on_activate: impl Fn() + 'static,
) -> (adw::PreferencesRow, gtk::Box, gtk::Image, [ColorDot; 4]) {
    let row = adw::PreferencesRow::builder()
        .use_markup(false)
        .title(title)
        .activatable(true)
        .build();

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    title_row.set_valign(gtk::Align::Center);

    let title_label = gtk::Label::builder()
        .label(title)
        .use_markup(false)
        .xalign(0.0)
        .valign(gtk::Align::Center)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title"])
        .build();
    title_row.append(&title_label);

    if let Some((badge_text, badge_class)) = badge {
        let badge_lbl = gtk::Label::builder()
            .label(badge_text)
            .use_markup(false)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Start)
            .css_classes([badge_class])
            .build();
        title_row.append(&badge_lbl);
    }

    let text_col = gtk::Box::new(gtk::Orientation::Vertical, 3);
    text_col.set_hexpand(true);
    text_col.set_valign(gtk::Align::Center);
    text_col.append(&title_row);

    if !subtitle.trim().is_empty() {
        let subtitle_label = gtk::Label::builder()
            .label(subtitle)
            .use_markup(false)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["subtitle"])
            .build();
        text_col.append(&subtitle_label);
    }

    let suffix_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    suffix_box.set_valign(gtk::Align::Center);

    let dots_box = gtk::Box::new(gtk::Orientation::Horizontal, 3);
    dots_box.set_valign(gtk::Align::Center);
    let dot_widgets = std::array::from_fn(|idx| {
        let dot = ColorDot::new(dots[idx], 14);
        dots_box.append(&dot);
        dot
    });
    suffix_box.append(&dots_box);

    let check_img = gtk::Image::from_icon_name("boxxy-object-select-symbolic");
    check_img.set_valign(gtk::Align::Center);
    check_img.set_margin_start(4);
    check_img.set_visible(is_selected);
    suffix_box.append(&check_img);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(10);
    content.set_margin_bottom(10);
    content.append(&text_col);
    content.append(&suffix_box);
    row.set_child(Some(&content));

    let on_activate = Rc::new(on_activate);
    let on_click = on_activate.clone();
    let click = gtk::GestureClick::new();
    click.connect_released(move |gesture, _, x, y| {
        let Some(widget) = gesture.widget() else {
            return;
        };
        // Ignore clicks on interactive child buttons (e.g. the remove trash icon).
        let on_button = widget.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|picked| {
            let mut cur = Some(picked);
            while let Some(w) = cur {
                if w.is::<gtk::Button>() {
                    return true;
                }
                if w == widget {
                    break;
                }
                cur = w.parent();
            }
            false
        });
        if !on_button {
            on_click();
        }
    });
    row.add_controller(click);

    row.connect_activate(move |_| {
        on_activate();
    });

    (row, suffix_box, check_img, dot_widgets)
}

#[allow(clippy::too_many_lines)]
pub(crate) fn setup_themes_page(builder: &gtk::Builder) -> PageHooks {
    let page: adw::PreferencesPage = builder.object("page_themes").unwrap();

    let static_rows: Rc<RefCell<Vec<(ThemeRowAction, gtk::Image)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let refresh_selection_ui: VoidCallbackSlot = Rc::new(RefCell::new(None));
    let initial = Settings::load();

    // ── 1. Boxxy Official Themes Group ────────────────────────────────────────
    let official_group = adw::PreferencesGroup::new();
    official_group.set_title("Boxxy Official Themes");
    official_group.set_description(Some(
        "Official playful themes with crisp ink borders and tactile controls.",
    ));

    for theme in builtin_app_themes() {
        let is_selected = initial.app_theme_mode == AppThemeMode::Boxxy
            && initial.app_theme_id.eq_ignore_ascii_case(&theme.id);
        let dots = theme.colors.preview_dots();
        let theme_id = theme.id.clone();
        let refresh_ui = refresh_selection_ui.clone();
        let mode_badge = if theme.is_dark { "Dark" } else { "Light" };

        let (row, _, check_img, _) = build_theme_row(
            &theme.name,
            &theme.description,
            Some((mode_badge, "model-badge-default")),
            &dots,
            is_selected,
            move || {
                Settings::update(|s| {
                    s.app_theme_mode = AppThemeMode::Boxxy;
                    s.app_theme_id.clone_from(&theme_id);
                });
                if let Some(ref f) = *refresh_ui.borrow() {
                    f();
                }
            },
        );

        official_group.add(&row);
        static_rows
            .borrow_mut()
            .push((ThemeRowAction::BoxxyTheme(theme.id), check_img));
    }
    page.add(&official_group);

    // ── 2. Accent Color Group ─────────────────────────────────────────────────
    let accent_group = adw::PreferencesGroup::new();
    accent_group.set_title("Accent Color");
    accent_group.set_description(Some(
        "Override the highlight color for active buttons, switches, and sidebar pills.",
    ));

    let accent_row = adw::ActionRow::new();
    accent_row.set_title("Accent Color");

    let accent_suffix_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    accent_suffix_box.set_valign(gtk::Align::Center);

    let reset_accent_btn = gtk::Button::with_label("Default");
    reset_accent_btn.add_css_class("flat");
    reset_accent_btn.set_valign(gtk::Align::Center);
    reset_accent_btn.set_tooltip_text(Some("Use the active theme's built-in accent color"));

    for &(preset_name, preset_hex) in ACCENT_PRESETS {
        let refresh_ui = refresh_selection_ui.clone();
        let hex_owned = preset_hex.to_string();

        let dot_btn = gtk::Button::new();
        dot_btn.set_size_request(22, 22);
        dot_btn.set_valign(gtk::Align::Center);
        dot_btn.set_halign(gtk::Align::Center);
        dot_btn.set_focus_on_click(false);
        dot_btn.set_cursor_from_name(Some("pointer"));
        dot_btn.set_tooltip_text(Some(preset_name));
        dot_btn.add_css_class("flat");
        dot_btn.add_css_class("circular");
        dot_btn.set_child(Some(&ColorDot::new(preset_hex, 18)));

        dot_btn.connect_clicked(move |_| {
            Settings::update(|s| {
                s.custom_accent_color = Some(hex_owned.clone());
            });
            if let Some(ref f) = *refresh_ui.borrow() {
                f();
            }
        });
        accent_suffix_box.append(&dot_btn);
    }

    let initial_accent = initial
        .custom_accent_color
        .clone()
        .unwrap_or_else(|| resolve_app_theme(&initial.app_theme_id).colors.accent);
    let refresh_ui_custom = refresh_selection_ui.clone();
    let (custom_picker_btn, update_custom_picker_color) = make_editable_color_dot(
        &initial_accent,
        "Pick a custom accent color…",
        move |chosen_hex| {
            Settings::update(|s| {
                s.custom_accent_color = Some(chosen_hex.clone());
            });
            if let Some(ref f) = *refresh_ui_custom.borrow() {
                f();
            }
        },
    );
    accent_suffix_box.append(&custom_picker_btn);

    let refresh_ui_reset = refresh_selection_ui.clone();
    reset_accent_btn.connect_clicked(move |_| {
        Settings::update(|s| {
            s.custom_accent_color = None;
        });
        if let Some(ref f) = *refresh_ui_reset.borrow() {
            f();
        }
    });
    accent_suffix_box.append(&reset_accent_btn);

    accent_row.add_suffix(&accent_suffix_box);
    accent_group.add(&accent_row);
    page.add(&accent_group);

    // ── 3. Community Themes Group ─────────────────────────────────────────────
    let community_group = adw::PreferencesGroup::new();
    community_group.set_title("Community Themes");
    community_group.set_description(Some(
        "Themes v2 packages installed from Boxxy Store or custom TOML themes in your configuration directory.",
    ));
    let community_header_actions = make_store_header_suffix(
        "win.boxxy-store-themes",
        "Browse and install community themes from Boxxy Store",
        "Open Themes Folder",
        open_themes_folder,
    );
    community_group.set_header_suffix(Some(&community_header_actions));
    page.add(&community_group);

    // ── 4. Legacy Adwaita Themes Group ────────────────────────────────────────
    let legacy_group = adw::PreferencesGroup::new();
    legacy_group.set_title("Legacy Adwaita Themes");
    legacy_group.set_description(Some(
        "You can still use standard Adwaita themes, though our main focus is on Boxxy themes.",
    ));

    let legacy_specs = [
        (
            "System Follow",
            "Follow your operating system's dark or light GTK preference.",
            [
                ADWAITA_DARK_WINDOW_BG,
                "#3584e4",
                ADWAITA_DARK_SECONDARY,
                ADWAITA_DARK_HIGHLIGHT,
            ],
            ColorScheme::Default,
        ),
        (
            "System Dark",
            "Standard Libadwaita dark appearance.",
            [
                ADWAITA_DARK_WINDOW_BG,
                "#3584e4",
                ADWAITA_DARK_SECONDARY,
                ADWAITA_DARK_HIGHLIGHT,
            ],
            ColorScheme::Dark,
        ),
        (
            "System Light",
            "Standard Libadwaita light appearance.",
            [
                ADWAITA_LIGHT_WINDOW_BG,
                "#3584e4",
                ADWAITA_LIGHT_SECONDARY,
                ADWAITA_LIGHT_HIGHLIGHT,
            ],
            ColorScheme::Light,
        ),
    ];

    let mut legacy_dot_sets = Vec::with_capacity(legacy_specs.len());
    for (title, subtitle, dots, scheme) in legacy_specs {
        let is_selected =
            initial.app_theme_mode == AppThemeMode::DefaultGtk && initial.color_scheme == scheme;
        let refresh_ui = refresh_selection_ui.clone();

        let (row, _, check_img, dot_widgets) = build_theme_row(
            title,
            subtitle,
            None,
            &dots,
            is_selected,
            move || {
                Settings::update(|s| {
                    s.app_theme_mode = AppThemeMode::DefaultGtk;
                    s.color_scheme = scheme;
                });
                if let Some(ref f) = *refresh_ui.borrow() {
                    f();
                }
            },
        );

        legacy_group.add(&row);
        static_rows
            .borrow_mut()
            .push((ThemeRowAction::LegacyAdwaita(scheme), check_img));
        legacy_dot_sets.push((scheme, dot_widgets));
    }
    page.add(&legacy_group);

    // Keep Legacy Adwaita preview swatches synced with the live OS accent color and dark/light state
    {
        let style_manager = adw::StyleManager::default();
        let sync_legacy_dots: Rc<dyn Fn(&adw::StyleManager)> = Rc::new(move |sm| {
            let accent_rgba = sm.accent_color_rgba();
            let sys_dark = sm.is_dark();
            for (scheme, dots) in &legacy_dot_sets {
                let row_dark = match scheme {
                    ColorScheme::Dark => true,
                    ColorScheme::Light => false,
                    ColorScheme::Default => sys_dark,
                };
                dots[0].set_hex(if row_dark {
                    ADWAITA_DARK_WINDOW_BG
                } else {
                    ADWAITA_LIGHT_WINDOW_BG
                });
                dots[1].set_rgba(accent_rgba);
                let (secondary, _, highlight, _) = adwaita_extra_colors(row_dark);
                dots[2].set_hex(secondary);
                dots[3].set_hex(highlight);
            }
        });
        sync_legacy_dots(&style_manager);

        let sync_for_accent = sync_legacy_dots.clone();
        let accent_handler = style_manager.connect_accent_color_rgba_notify(move |sm| {
            sync_for_accent(sm);
        });
        let dark_handler = style_manager.connect_dark_notify(move |sm| {
            sync_legacy_dots(sm);
        });
        let handlers = RefCell::new(Some((accent_handler, dark_handler)));
        page.connect_destroy(move |_| {
            if let Some((accent_id, dark_id)) = handlers.borrow_mut().take() {
                let sm = adw::StyleManager::default();
                sm.disconnect(accent_id);
                sm.disconnect(dark_id);
            }
        });
    }

    let community_rows: Rc<RefCell<Vec<CommunityRowEntry>>> = Rc::new(RefCell::new(Vec::new()));
    let last_community_list: Rc<RefCell<Option<Vec<AppThemeDefinition>>>> =
        Rc::new(RefCell::new(None));

    // Synchronize active checkmarks and subtitles across Official, Accent, Community, and Legacy rows
    let apply_selection_states: Rc<dyn Fn(&Settings)> = {
        let community_rows = community_rows.clone();
        let accent_group = accent_group.clone();

        Rc::new(move |s: &Settings| {
            let is_boxxy = s.app_theme_mode == AppThemeMode::Boxxy;

            for (action, check_img) in static_rows.borrow().iter() {
                let selected = match action {
                    ThemeRowAction::BoxxyTheme(id) => {
                        is_boxxy && id.eq_ignore_ascii_case(&s.app_theme_id)
                    }
                    ThemeRowAction::LegacyAdwaita(scheme) => !is_boxxy && s.color_scheme == *scheme,
                };
                check_img.set_visible(selected);
            }

            for (id, _row, check_img) in community_rows.borrow().iter() {
                if let Some(check_img) = check_img {
                    let selected = is_boxxy && id.eq_ignore_ascii_case(&s.app_theme_id);
                    check_img.set_visible(selected);
                }
            }

            accent_group.set_sensitive(is_boxxy);
            let active_theme = resolve_app_theme(&s.app_theme_id);
            let effective_accent = s
                .custom_accent_color
                .as_deref()
                .unwrap_or(&active_theme.colors.accent);
            update_custom_picker_color(effective_accent);

            if !is_boxxy {
                accent_row.set_subtitle(
                    "Adwaita follows your system accent color; select a Boxxy or Community theme to override",
                );
                reset_accent_btn.set_sensitive(false);
            } else if let Some(ref custom_hex) = s.custom_accent_color {
                accent_row
                    .set_subtitle(&glib::markup_escape_text(&format!("Custom ({custom_hex})")));
                reset_accent_btn.set_sensitive(true);
            } else {
                accent_row.set_subtitle(&glib::markup_escape_text(&format!(
                    "{} default ({})",
                    active_theme.name, active_theme.colors.accent
                )));
                reset_accent_btn.set_sensitive(false);
            }
        })
    };

    let update_selection_states: Rc<dyn Fn()> = {
        let apply = apply_selection_states.clone();
        Rc::new(move || {
            apply(&Settings::load());
        })
    };
    *refresh_selection_ui.borrow_mut() = Some(update_selection_states.clone());
    apply_selection_states(&initial);

    // Asynchronously scan community themes off the GTK main thread
    let scan_in_flight = Rc::new(Cell::new(false));
    let scan_hook: CommunityScanHook = Rc::new(RefCell::new(None));
    let trigger_community_scan: Rc<dyn Fn(bool)> = {
        let community_group = community_group.clone();
        let community_rows = community_rows;
        let last_community_list = last_community_list.clone();
        let update_ui = update_selection_states;
        let scan_hook = scan_hook.clone();

        Rc::new(move |force: bool| {
            if scan_in_flight.get() {
                return;
            }
            scan_in_flight.set(true);

            let community_group = community_group.clone();
            let community_rows = community_rows.clone();
            let last_community_list = last_community_list.clone();
            let update_ui = update_ui.clone();
            let scan_in_flight = scan_in_flight.clone();
            let scan_hook = scan_hook.clone();

            glib::spawn_future_local(async move {
                let discovered = boxxy_sys_utils::runtime()
                    .spawn_blocking(discover_community_themes)
                    .await
                    .unwrap_or_default();
                scan_in_flight.set(false);

                let unchanged = !force
                    && last_community_list
                        .borrow()
                        .as_ref()
                        .is_some_and(|prev| prev == &discovered);
                if unchanged {
                    return;
                }
                let had_previous = last_community_list.borrow().is_some();
                *last_community_list.borrow_mut() = Some(discovered.clone());

                for (_, old_row, _) in community_rows.borrow_mut().drain(..) {
                    community_group.remove(&old_row);
                }

                if discovered.is_empty() {
                    let empty_row = adw::ActionRow::new();
                    empty_row.set_title("No community themes installed");
                    empty_row.set_subtitle(
                        "Install themes from Boxxy Store or drop Themes v2 folders into the themes folder",
                    );
                    empty_row.set_activatable(true);
                    let add_icon = gtk::Image::from_icon_name("list-add-symbolic");
                    add_icon.set_valign(gtk::Align::Center);
                    empty_row.add_suffix(&add_icon);
                    empty_row.connect_activated(open_themes_folder);
                    community_group.add(&empty_row);
                    community_rows
                        .borrow_mut()
                        .push((String::new(), empty_row.upcast(), None));
                } else {
                    let current = Settings::load();
                    for theme in discovered {
                        let (badge_text, badge_class) = theme.version.as_deref().map_or_else(
                            || ("Local".to_string(), "model-badge-default"),
                            |ver| {
                                (
                                    format!("v{}", ver.trim_start_matches('v')),
                                    "boxxy-theme-tag-pill",
                                )
                            },
                        );
                        let by_author = format!("by {}", theme.author);
                        let subtitle = if theme.description.is_empty() {
                            by_author
                        } else {
                            format!("{} · {by_author}", theme.description)
                        };
                        let is_selected = current.app_theme_mode == AppThemeMode::Boxxy
                            && current.app_theme_id.eq_ignore_ascii_case(&theme.id);
                        let dots = theme.colors.preview_dots();
                        let theme_id = theme.id.clone();
                        let update_ui = update_ui.clone();

                        let (row, suffix_box, check_img, _) = build_theme_row(
                            &theme.name,
                            &subtitle,
                            Some((&badge_text, badge_class)),
                            &dots,
                            is_selected,
                            move || {
                                Settings::update(|s| {
                                    s.app_theme_id.clone_from(&theme_id);
                                    s.app_theme_mode = AppThemeMode::Boxxy;
                                });
                                update_ui();
                            },
                        );

                        let remove_btn = gtk::Button::builder()
                            .icon_name("boxxy-user-trash-symbolic")
                            .valign(gtk::Align::Center)
                            .tooltip_text(format!("Remove {}", theme.name))
                            .css_classes(["flat", "destructive-action"])
                            .focus_on_click(false)
                            .build();
                        {
                            let slug_remove = theme.id.clone();
                            let name_remove = theme.name.clone();
                            let was_dark = theme.is_dark;
                            let scan_hook_remove = scan_hook.clone();
                            remove_btn.connect_clicked(move |btn| {
                                show_remove_theme_confirmation(
                                    btn,
                                    &slug_remove,
                                    &name_remove,
                                    was_dark,
                                    &scan_hook_remove,
                                );
                            });
                        }
                        suffix_box.append(&remove_btn);

                        community_group.add(&row);
                        community_rows
                            .borrow_mut()
                            .push((theme.id.clone(), row, Some(check_img)));
                    }
                }

                update_ui();

                // If a community `.toml` changed during live polling while Boxxy theme mode
                // is active, notify all windows so edits apply immediately.
                if !force && had_previous && Settings::load().app_theme_mode == AppThemeMode::Boxxy
                {
                    Settings::notify_changed();
                }
            });
        })
    };
    *scan_hook.borrow_mut() = Some(Rc::downgrade(&trigger_community_scan));

    // Kick off initial non-blocking discovery and single-instance 500ms poll while mapped
    trigger_community_scan(true);
    {
        let scan_map = trigger_community_scan.clone();
        let scan_tick = trigger_community_scan;
        bind_mapped_poller(
            &page,
            Duration::from_millis(500),
            move || scan_map(false),
            move || scan_tick(false),
        );
    }

    let sync = Box::new(move |s: &Settings| {
        apply_selection_states(s);
    });

    let filter = Box::new(move |query: &str| {
        if query.is_empty() {
            official_group.set_visible(true);
            accent_group.set_visible(true);
            community_group.set_visible(true);
            legacy_group.set_visible(true);
            return true;
        }

        let static_keywords = "theme themes boxxy dark light official legacy adwaita system follow gtk color scheme accent custom community toml";
        let community_match = last_community_list.borrow().as_ref().is_some_and(|list| {
            list.iter().any(|t| {
                t.name.to_lowercase().contains(query)
                    || t.id.to_lowercase().contains(query)
                    || t.author.to_lowercase().contains(query)
                    || t.description.to_lowercase().contains(query)
                    || t.tags.iter().any(|tag| tag.to_lowercase().contains(query))
            })
        });
        let matched = static_keywords.contains(query) || community_match;
        official_group.set_visible(matched);
        accent_group.set_visible(matched);
        community_group.set_visible(matched);
        legacy_group.set_visible(matched);
        matched
    });

    (sync, filter)
}

fn show_remove_theme_confirmation(
    parent: &gtk::Button,
    theme_slug: &str,
    display_name: &str,
    was_dark: bool,
    scan_hook: &CommunityScanHook,
) {
    let current = Settings::load();
    let is_active = current.app_theme_mode == AppThemeMode::Boxxy
        && current.app_theme_id.eq_ignore_ascii_case(theme_slug);
    let fallback_id = if was_dark {
        "boxxy-dark"
    } else {
        "boxxy-light"
    };
    let fallback_name = if was_dark {
        "Boxxy Dark"
    } else {
        "Boxxy Light"
    };

    let body = if is_active {
        format!(
            "{display_name} is currently your active Boxxy theme. Removing it will delete \
             the theme package from your themes folder and switch back to {fallback_name}."
        )
    } else {
        format!("Remove {display_name} from your local themes folder?")
    };

    let dialog = adw::AlertDialog::new(Some(&format!("Remove {display_name}?")), Some(&body));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("remove", "Remove");
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    let parent_weak = parent.downgrade();
    let slug_owned = theme_slug.to_string();
    let name_owned = display_name.to_string();
    let scan_hook_clone = scan_hook.clone();

    dialog.connect_response(None, move |_, response| {
        if response != "remove" {
            return;
        }
        if let Some(btn) = parent_weak.upgrade() {
            btn.set_sensitive(false);
        }

        let parent_weak = parent_weak.clone();
        let slug_for_io = slug_owned.clone();
        let slug_for_check = slug_owned.clone();
        let slug_for_notify = slug_owned.clone();
        let name_for_toast = name_owned.clone();
        let scan_hook_done = scan_hook_clone.clone();

        glib::spawn_future_local(async move {
            let res = boxxy_sys_utils::runtime()
                .spawn_blocking(move || remove_community_theme(&slug_for_io))
                .await;

            match res {
                Ok(Ok(())) => {
                    let still_active = {
                        let cur = Settings::load();
                        cur.app_theme_mode == AppThemeMode::Boxxy
                            && cur.app_theme_id.eq_ignore_ascii_case(&slug_for_check)
                    };
                    if still_active {
                        Settings::update(|s| {
                            s.app_theme_id = fallback_id.to_string();
                            s.app_theme_mode = AppThemeMode::Boxxy;
                        });
                    }
                    if let Some(svc) = boxxy_asset_updater::AssetUpdateService::try_global() {
                        svc.notify_asset_mutated(&boxxy_asset_updater::AssetKey::new(
                            "store.themes",
                            &slug_for_notify,
                        ));
                    }
                    if let Some(btn) = parent_weak.upgrade() {
                        show_toast(&btn, &format!("Removed {name_for_toast}"));
                    }
                    if let Some(scan) = scan_hook_done.borrow().as_ref().and_then(Weak::upgrade) {
                        scan(true);
                    }
                }
                Ok(Err(e)) => {
                    log::error!("Failed to remove theme '{slug_for_notify}': {e}");
                    if let Some(btn) = parent_weak.upgrade() {
                        btn.set_sensitive(true);
                        show_toast(&btn, &format!("Failed to remove {name_for_toast}: {e}"));
                    }
                }
                Err(e) => {
                    log::error!("Remove theme task panicked: {e}");
                    if let Some(btn) = parent_weak.upgrade() {
                        btn.set_sensitive(true);
                    }
                }
            }
        });
    });

    dialog.present(Some(parent));
}
