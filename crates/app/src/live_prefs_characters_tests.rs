use boxxy_claw_protocol::character_loader::{
    get_characters_dir, load_characters, reset_to_defaults,
};
use boxxy_claw_protocol::characters::update_catalog_preserving_claims;
use boxxy_preferences::{CharacterAction, CharacterJob, PreferencesAction};
use rune::Runtime;

use crate::BootstrapState;
use crate::live_prefs::tests::{open_preferences, wait_until};
use crate::startup_tests::LIVE_GLOBAL_STATE_LOCK;

fn act(rt: &mut Runtime<BootstrapState>, action: CharacterAction) {
    rt.update(|s, _| {
        let live = s.live.clone();
        let signal = live
            .prefs
            .borrow_mut()
            .apply_action(PreferencesAction::Characters(action));
        if let Some(signal) = signal {
            live.handle_preferences_signal(signal, &mut s.live_model_selector);
        }
    });
}

fn slugs(s: &BootstrapState) -> Vec<String> {
    let prefs = s.live.prefs.borrow();
    let catalog = prefs.inner.as_ref().unwrap().characters.catalog();
    catalog.iter().map(|c| c.config.name.clone()).collect()
}

fn color(s: &BootstrapState, slug: &str) -> String {
    let prefs = s.live.prefs.borrow();
    let catalog = prefs.inner.as_ref().unwrap().characters.catalog();
    let info = catalog.iter().find(|c| c.config.name == slug).unwrap();
    info.config.color.clone()
}

#[test]
fn the_characters_page_changes_the_characters_folder() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_preferences("characters-page-test");
    // The folder of an earlier run may still be there.
    reset_to_defaults().unwrap();
    update_catalog_preserving_claims(load_characters().unwrap());
    wait_until(&mut rt, |s| slugs(s).len() == 3);
    let on_disk = |slug: &str| {
        let all = load_characters().unwrap();
        let info = all.into_iter().find(|c| c.config.name == slug);
        info.map(|c| c.config.color)
    };

    let default = color(&rt.state, "kuro");
    act(
        &mut rt,
        CharacterAction::SetColor {
            slug: "kuro".to_string(),
            color: "#123456".to_string(),
        },
    );
    wait_until(&mut rt, |_| on_disk("kuro").as_deref() == Some("#123456"));
    act(
        &mut rt,
        CharacterAction::Run(CharacterJob::ResetColor {
            slug: "kuro".to_string(),
        }),
    );
    wait_until(&mut rt, |s| color(s, "kuro") == default);

    let mut order = slugs(&rt.state);
    act(
        &mut rt,
        CharacterAction::Move {
            slug: order[0].clone(),
            to: order[2].clone(),
        },
    );
    order.rotate_left(1);
    assert_eq!(slugs(&rt.state), order);
    wait_until(&mut rt, |_| {
        let all = load_characters().unwrap();
        all.iter().map(|c| &c.config.name).eq(&order)
    });

    act(&mut rt, CharacterAction::AskRemove("kuro".to_string()));
    act(&mut rt, CharacterAction::ConfirmRemove);
    wait_until(&mut rt, |s| slugs(s).len() == 2);
    assert!(!get_characters_dir().unwrap().join("kuro").exists());
}

#[test]
fn a_picture_can_be_changed_again_and_again() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_preferences("user-picture-test");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("me.png");
    let png = boxxy_gpa::png_asset("dev.boxxy.BoxxyTerminal").unwrap();
    std::fs::write(&file, png).unwrap();
    rt.update(|s, _| {
        let _ = s
            .live
            .prefs
            .borrow_mut()
            .apply_action(PreferencesAction::SelectCategory(
                boxxy_preferences::PreferencesCategory::Characters,
            ));
    });
    let has_crop = |s: &BootstrapState| {
        let prefs = s.live.prefs.borrow();
        prefs.inner.as_ref().unwrap().avatar_crop.is_some()
    };
    let press = |rt: &mut Runtime<BootstrapState>, key: &str| {
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };
    let avatar = boxxy_assets::user::get_user_avatar_path();
    for round in 0..4 {
        press(&mut rt, "pref-user-avatar-edit");
        for _ in 0..20 {
            if rt.file_dialog().is_some() {
                break;
            }
            rt.frame(1.0 / 60.0);
        }
        rt.resolve_file_dialog(Some(file.clone())).unwrap();
        wait_until(&mut rt, has_crop);
        {
            let prefs = rt.state.live.prefs.borrow();
            assert!(!prefs.inner.as_ref().unwrap().avatar_loading);
        }
        press(&mut rt, "pref-crop-avatar-save");
        wait_until(&mut rt, |s| !has_crop(s) && avatar.exists());
        wait_until(&mut rt, |_| {
            boxxy_claw_ui::character_style::cached_user_avatar().is_some()
        });
        if round % 2 == 1 {
            press(&mut rt, "pref-user-avatar-remove");
            wait_until(&mut rt, |_| {
                boxxy_claw_ui::character_style::cached_user_avatar().is_none()
            });
        }
    }
}
