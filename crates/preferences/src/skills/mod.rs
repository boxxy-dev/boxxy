use crate::config::Settings;
use crate::ui_utils::{
    PageHooks, bind_mapped_poller, make_store_header_suffix, open_directory, show_toast,
};
use adw::prelude::*;
use boxxy_claw_protocol::skill_loader::{
    SkillSource, SkillSummary, discover_skill_summaries, get_skills_dir, is_skill_disabled,
    remove_skill,
};
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

type SkillsRefreshHook = Rc<RefCell<Option<Weak<dyn Fn(bool)>>>>;

struct SkillRowHandle {
    slug: String,
    name: String,
    row: adw::PreferencesRow,
    switch: Option<gtk::Switch>,
}

fn open_skills_folder(widget: &impl IsA<gtk::Widget>) {
    open_directory(
        widget,
        get_skills_dir(),
        Some("Changes in the skills folder apply automatically."),
    );
}

#[allow(clippy::too_many_lines)]
pub(crate) fn setup_skills_page(builder: &gtk::Builder) -> PageHooks {
    let page: adw::PreferencesPage = builder.object("page_skills").unwrap();

    let skills_group = adw::PreferencesGroup::new();
    skills_group.set_title("Skills");
    skills_group.set_description(Some(
        "Reusable markdown instructions that teach agents specialized workflows.",
    ));
    let header_actions = make_store_header_suffix(
        "win.boxxy-store-skills",
        "Browse and install community skills from Boxxy Store",
        "Open Skills Folder",
        open_skills_folder,
    );
    skills_group.set_header_suffix(Some(&header_actions));
    page.add(&skills_group);

    let is_syncing = Rc::new(Cell::new(false));
    let added_rows: Rc<RefCell<Vec<SkillRowHandle>>> = Rc::new(RefCell::new(Vec::new()));
    let last_summaries: Rc<RefCell<Option<Vec<SkillSummary>>>> = Rc::new(RefCell::new(None));
    let scan_in_flight = Rc::new(Cell::new(false));
    let refresh_hook: SkillsRefreshHook = Rc::new(RefCell::new(None));

    let refresh_skills: Rc<dyn Fn(bool)> = {
        let skills_group = skills_group.clone();
        let added_rows = added_rows.clone();
        let last_summaries = last_summaries.clone();
        let is_syncing = is_syncing.clone();
        let refresh_hook = refresh_hook.clone();

        Rc::new(move |force: bool| {
            if scan_in_flight.get() {
                return;
            }
            scan_in_flight.set(true);

            let skills_group = skills_group.clone();
            let added_rows = added_rows.clone();
            let last_summaries = last_summaries.clone();
            let is_syncing = is_syncing.clone();
            let scan_in_flight = scan_in_flight.clone();
            let refresh_hook = refresh_hook.clone();

            glib::spawn_future_local(async move {
                let summaries = boxxy_sys_utils::runtime()
                    .spawn_blocking(discover_skill_summaries)
                    .await
                    .unwrap_or_default();
                scan_in_flight.set(false);

                if !force
                    && last_summaries
                        .borrow()
                        .as_ref()
                        .is_some_and(|prev| prev == &summaries)
                {
                    return;
                }
                *last_summaries.borrow_mut() = Some(summaries.clone());

                for old in added_rows.borrow_mut().drain(..) {
                    skills_group.remove(&old.row);
                }

                if summaries.is_empty() {
                    let add_row = adw::ActionRow::new();
                    add_row.set_title("Add a Skill");
                    add_row.set_subtitle(
                        "Install community skills from Boxxy Store or drop a SKILL.md folder into the skills folder",
                    );
                    add_row.set_activatable(true);

                    let add_icon = gtk::Image::from_icon_name("list-add-symbolic");
                    add_icon.set_valign(gtk::Align::Center);
                    add_row.add_suffix(&add_icon);
                    add_row.connect_activated(open_skills_folder);

                    skills_group.add(&add_row);
                    added_rows.borrow_mut().push(SkillRowHandle {
                        slug: String::new(),
                        name: String::new(),
                        row: add_row.upcast(),
                        switch: None,
                    });
                } else {
                    let disabled_snapshot = Settings::load().disabled_skills.clone();
                    let has_any_removable =
                        summaries.iter().any(|s| s.source != SkillSource::Bundled);
                    let trash_size_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);

                    for skill in summaries {
                        let row = adw::PreferencesRow::builder()
                            .use_markup(false)
                            .title(&skill.name)
                            .activatable(true)
                            .build();

                        let (badge_text, badge_class): (String, &'static str) =
                            match (skill.source, skill.version.as_deref()) {
                                (SkillSource::Bundled, _) => {
                                    ("Built-in".to_string(), "model-badge-default")
                                }
                                (SkillSource::Store, Some(ver)) => (
                                    format!("Store · v{}", ver.trim_start_matches('v')),
                                    "boxxy-theme-tag-pill",
                                ),
                                (SkillSource::Store, None) => {
                                    ("Store".to_string(), "boxxy-theme-tag-pill")
                                }
                                (SkillSource::Local, Some(ver)) => (
                                    format!("Local · v{}", ver.trim_start_matches('v')),
                                    "model-badge-default",
                                ),
                                (SkillSource::Local, None) => {
                                    ("Local".to_string(), "model-badge-default")
                                }
                            };

                        // Place the provenance badge inline next to the title so the
                        // description below spans the full row width up to the controls.
                        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                        title_row.set_valign(gtk::Align::Center);

                        let title_label = gtk::Label::builder()
                            .label(&skill.name)
                            .use_markup(false)
                            .xalign(0.0)
                            .valign(gtk::Align::Center)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .css_classes(["title"])
                            .build();
                        title_row.append(&title_label);

                        let badge = gtk::Label::builder()
                            .label(&badge_text)
                            .use_markup(false)
                            .valign(gtk::Align::Center)
                            .halign(gtk::Align::Start)
                            .css_classes([badge_class])
                            .build();
                        title_row.append(&badge);

                        let text_col = gtk::Box::new(gtk::Orientation::Vertical, 3);
                        text_col.set_hexpand(true);
                        text_col.set_valign(gtk::Align::Center);
                        text_col.append(&title_row);

                        if !skill.description.trim().is_empty() {
                            let subtitle_label = gtk::Label::builder()
                                .label(&skill.description)
                                .use_markup(false)
                                .xalign(0.0)
                                .wrap(true)
                                .wrap_mode(gtk::pango::WrapMode::WordChar)
                                .css_classes(["subtitle"])
                                .build();
                            text_col.append(&subtitle_label);
                        }

                        let enabled =
                            !is_skill_disabled(&disabled_snapshot, &skill.slug, &skill.name);
                        let switch = gtk::Switch::builder()
                            .active(enabled)
                            .valign(gtk::Align::Center)
                            .build();

                        let slug = skill.slug.clone();
                        let name = skill.name.clone();
                        let is_syncing_sw = is_syncing.clone();
                        switch.connect_active_notify(move |sw| {
                            if is_syncing_sw.get() {
                                return;
                            }
                            let is_enabled = sw.is_active();
                            let slug = slug.clone();
                            let name = name.clone();
                            Settings::update(|s| {
                                if is_enabled {
                                    s.disabled_skills.retain(|d| {
                                        let dt = d.trim();
                                        dt != slug.trim() && dt != name.trim()
                                    });
                                } else if !is_skill_disabled(&s.disabled_skills, &slug, &name) {
                                    s.disabled_skills.push(slug.clone());
                                }
                            });
                        });

                        let controls_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                        controls_box.set_valign(gtk::Align::Center);
                        controls_box.append(&switch);

                        if skill.source != SkillSource::Bundled {
                            let remove_btn = gtk::Button::builder()
                                .icon_name("boxxy-user-trash-symbolic")
                                .valign(gtk::Align::Center)
                                .tooltip_text(format!("Remove {}", skill.name))
                                .css_classes(["flat", "destructive-action"])
                                .focus_on_click(false)
                                .build();
                            let slug_remove = skill.slug.clone();
                            let name_remove = skill.name.clone();
                            let hook_remove = refresh_hook.clone();
                            remove_btn.connect_clicked(move |btn| {
                                show_remove_skill_confirmation(
                                    btn,
                                    &slug_remove,
                                    &name_remove,
                                    &hook_remove,
                                );
                            });
                            trash_size_group.add_widget(&remove_btn);
                            controls_box.append(&remove_btn);
                        } else if has_any_removable {
                            // Keep switches vertically aligned across Built-in and removable rows.
                            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                            spacer.set_can_target(false);
                            spacer.set_focusable(false);
                            trash_size_group.add_widget(&spacer);
                            controls_box.append(&spacer);
                        }

                        let content = gtk::Box::new(gtk::Orientation::Horizontal, 16);
                        content.set_margin_start(12);
                        content.set_margin_end(12);
                        content.set_margin_top(10);
                        content.set_margin_bottom(10);
                        content.append(&text_col);
                        content.append(&controls_box);
                        row.set_child(Some(&content));

                        // Match AdwActionRow's activatable-widget behavior: clicking
                        // anywhere on the row (outside interactive child controls) or
                        // pressing Enter/Space toggles the switch.
                        let sw_for_click = switch.clone();
                        let click = gtk::GestureClick::new();
                        click.connect_released(move |gesture, _, x, y| {
                            let Some(widget) = gesture.widget() else {
                                return;
                            };
                            let on_control =
                                widget.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|picked| {
                                    let mut cur = Some(picked);
                                    while let Some(w) = cur {
                                        if w.is::<gtk::Switch>() || w.is::<gtk::Button>() {
                                            return true;
                                        }
                                        if w == widget {
                                            break;
                                        }
                                        cur = w.parent();
                                    }
                                    false
                                });
                            if !on_control {
                                sw_for_click.set_active(!sw_for_click.is_active());
                            }
                        });
                        row.add_controller(click);

                        let sw_for_activate = switch.clone();
                        row.connect_activate(move |_| {
                            sw_for_activate.set_active(!sw_for_activate.is_active());
                        });

                        skills_group.add(&row);
                        added_rows.borrow_mut().push(SkillRowHandle {
                            slug: skill.slug,
                            name: skill.name,
                            row,
                            switch: Some(switch),
                        });
                    }
                }
            });
        })
    };
    *refresh_hook.borrow_mut() = Some(Rc::downgrade(&refresh_skills));

    {
        let on_map = refresh_skills.clone();
        let on_tick = refresh_skills.clone();
        bind_mapped_poller(
            &page,
            Duration::from_millis(1000),
            move || on_map(false),
            move || on_tick(false),
        );
    }

    let refresh_on_sync = refresh_skills;
    let sync = Box::new(move |s: &Settings| {
        is_syncing.set(true);
        for item in added_rows.borrow().iter() {
            if let Some(ref sw) = item.switch {
                let enabled = !is_skill_disabled(&s.disabled_skills, &item.slug, &item.name);
                if sw.is_active() != enabled {
                    sw.set_active(enabled);
                }
            }
        }
        is_syncing.set(false);
        refresh_on_sync(false);
    });

    let filter = Box::new(move |query: &str| {
        let matches = query.is_empty()
            || "skills skill md workflow agent instructions toolbox enable disable open folder add boxxy store browse community local built-in"
                .contains(query)
            || last_summaries.borrow().as_ref().is_some_and(|list| {
                list.iter().any(|s| {
                    s.name.to_lowercase().contains(query)
                        || s.description.to_lowercase().contains(query)
                        || s.slug.to_lowercase().contains(query)
                        || s.category
                            .as_deref()
                            .is_some_and(|c| c.to_lowercase().contains(query))
                        || s.authors.iter().any(|a| a.to_lowercase().contains(query))
                })
            });
        skills_group.set_visible(matches);
        matches
    });

    (sync, filter)
}

fn show_remove_skill_confirmation(
    parent: &gtk::Button,
    skill_slug: &str,
    display_name: &str,
    refresh_hook: &SkillsRefreshHook,
) {
    let dialog = adw::AlertDialog::new(
        Some(&format!("Remove {display_name}?")),
        Some(&format!(
            "Remove {display_name} from your local skills folder?"
        )),
    );
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("remove", "Remove");
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    let parent_weak = parent.downgrade();
    let slug_owned = skill_slug.to_string();
    let name_owned = display_name.to_string();
    let refresh_hook_clone = refresh_hook.clone();

    dialog.connect_response(None, move |_, response| {
        if response != "remove" {
            return;
        }
        if let Some(btn) = parent_weak.upgrade() {
            btn.set_sensitive(false);
        }

        let parent_weak = parent_weak.clone();
        let slug_for_io = slug_owned.clone();
        let slug_for_settings = slug_owned.clone();
        let name_for_settings = name_owned.clone();
        let slug_for_notify = slug_owned.clone();
        let name_for_toast = name_owned.clone();
        let refresh_hook_done = refresh_hook_clone.clone();

        glib::spawn_future_local(async move {
            let res = boxxy_sys_utils::runtime()
                .spawn_blocking(move || remove_skill(&slug_for_io))
                .await;

            match res {
                Ok(Ok(())) => {
                    Settings::update(|s| {
                        s.disabled_skills.retain(|d| {
                            let dt = d.trim();
                            dt != slug_for_settings.trim() && dt != name_for_settings.trim()
                        });
                    });
                    if let Some(svc) = boxxy_asset_updater::AssetUpdateService::try_global() {
                        svc.notify_asset_mutated(&boxxy_asset_updater::AssetKey::new(
                            "store.skills",
                            slug_for_notify,
                        ));
                    }
                    if let Some(btn) = parent_weak.upgrade() {
                        show_toast(&btn, &format!("Removed {name_for_toast}"));
                    }
                    if let Some(refresh) = refresh_hook_done
                        .borrow()
                        .as_ref()
                        .and_then(Weak::upgrade)
                    {
                        refresh(true);
                    }
                }
                Ok(Err(err)) => {
                    if let Some(btn) = parent_weak.upgrade() {
                        btn.set_sensitive(true);
                        show_toast(&btn, &format!("Failed to remove skill: {err}"));
                    }
                }
                Err(err) => {
                    if let Some(btn) = parent_weak.upgrade() {
                        btn.set_sensitive(true);
                        show_toast(&btn, &format!("Failed to remove skill: {err}"));
                    }
                }
            }
        });
    });

    dialog.present(Some(parent));
}
