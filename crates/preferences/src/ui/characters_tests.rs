use std::sync::Arc;

use boxxy_claw_protocol::characters::{CharacterClaim, CharacterConfig, CharacterInfo, HolderKind};
use boxxy_settings::Settings;
use rune::Runtime;

use super::tests::{click, dialog_of_height, type_text};
use super::*;

pub(super) fn character(slug: &str) -> CharacterInfo {
    CharacterInfo::new(
        CharacterConfig {
            id: format!("id-{slug}"),
            name: slug.to_string(),
            display_name: slug.to_string(),
            color: "#204a87".to_string(),
            duties: format!("Looks after {slug} and everything that belongs to it."),
            personality: String::new(),
            greetings: Vec::new(),
        },
        false,
    )
}

fn page(slugs: &[&str]) -> Runtime<PreferencesDialogHost> {
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), Some("characters"), Vec::new());
    let catalog = Arc::new(slugs.iter().map(|slug| character(slug)).collect());
    let claims = Arc::new(vec![CharacterClaim {
        holder_id: "pane".into(),
        holder_kind: HolderKind::Pane,
        character_id: "id-alpha".into(),
        session_id: "s".into(),
        petname: String::new(),
        owner_bus_name: String::new(),
    }]);
    let prefs = host.inner.as_deref_mut().unwrap();
    assert!(prefs.show_characters(&catalog, &claims));
    assert!(!prefs.show_characters(&catalog, &claims));
    dialog_of_height(host, 1400.0)
}

fn state(rt: &Runtime<PreferencesDialogHost>) -> &PreferencesUiState {
    rt.state.inner.as_deref().unwrap()
}

fn job(rt: &Runtime<PreferencesDialogHost>) -> Option<CharacterJob> {
    match &state(rt).last_host_signal {
        Some(PreferencesHostSignal::Characters(job)) => Some(job.clone()),
        _ => None,
    }
}

fn slugs(rt: &Runtime<PreferencesDialogHost>) -> Vec<&str> {
    let catalog = state(rt).characters.catalog();
    catalog.iter().map(|c| c.config.name.as_str()).collect()
}

#[test]
fn the_user_can_change_their_name_color_and_picture() {
    let mut rt = page(&["alpha"]);
    click(&mut rt, "pref-user-name-field", 1.0);
    type_text(&mut rt, "Mii");
    assert_eq!(state(&rt).settings.user_profile.display_name, "Mii");

    click(&mut rt, "pref-user-color-swatch", 2.0);
    assert!(rt.state.controls.is_list_open());
    click(&mut rt, "swatch4", 3.0);
    assert_eq!(
        state(&rt).settings.user_profile.color.as_deref(),
        Some("#ff7eb6")
    );
    click(&mut rt, "pref-user-color-reset", 4.0);
    assert_eq!(state(&rt).settings.user_profile.color, None);
    assert!(!rt.state.controls.is_list_open());

    let mut rt = page(&["alpha"]);
    click(&mut rt, "pref-user-avatar-edit", 1.0);
    assert_eq!(job(&rt), Some(CharacterJob::PickAvatar));
}

#[test]
fn a_picture_is_cropped_before_it_is_saved() {
    let mut rt = page(&["alpha"]);
    rt.update(|h, _| {
        let png = boxxy_gpa::png_asset("dev.boxxy.BoxxyTerminal").unwrap();
        let source = boxxy_assets::image::load_avatar_source(png).unwrap();
        h.inner.as_deref_mut().unwrap().avatar_crop = Some(AvatarCropState::from_source(source));
    });
    rt.frame(1.0);
    rt.frame(1.0);
    let region = |rt: &Runtime<PreferencesDialogHost>| {
        let crop = state(rt).avatar_crop.as_ref().unwrap();
        crop.region()
    };
    let drag = |rt: &mut Runtime<PreferencesDialogHost>, key: &str, dx: f32, dy: f32| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_move(x + dx, y + dy);
        rt.pointer_up(x + dx, y + dy);
        rt.frame(1.0);
    };
    let whole = region(&rt);
    drag(&mut rt, "pref-crop-avatar-handle-1-1", -100.0, -100.0);
    let small = region(&rt);
    assert!(small.width < whole.width);
    assert_eq!((small.x, small.y), (whole.x, whole.y));
    drag(&mut rt, "pref-crop-avatar-square", 30.0, 20.0);
    let moved = region(&rt);
    assert!(moved.x > small.x && moved.y > small.y);
    assert_eq!(moved.width, small.width);
    click(&mut rt, "pref-crop-avatar-larger", 2.0);
    assert!(region(&rt).width > moved.width);

    click(&mut rt, "pref-crop-avatar-save", 3.0);
    assert_eq!(job(&rt), Some(CharacterJob::SaveAvatar));
    rt.update(|h, _| {
        let prefs = h.inner.as_deref_mut().unwrap();
        assert!(prefs.dismiss_question());
        assert!(!prefs.dismiss_question());
    });
}

#[test]
fn every_character_has_a_row_with_its_own_color() {
    let mut rt = page(&["alpha", "beta"]);
    click(&mut rt, "pref-char-color-beta-swatch", 1.0);
    click(&mut rt, "swatch4", 2.0);
    assert_eq!(
        job(&rt),
        Some(CharacterJob::SetColor {
            slug: "beta".to_string(),
            color: "#ff7eb6".to_string(),
        })
    );
    let colors: Vec<_> = state(&rt)
        .characters
        .catalog()
        .iter()
        .map(|c| c.config.color.as_str())
        .collect();
    assert_eq!(colors, ["#204a87", "#ff7eb6"]);

    let mut rt = page(&["alpha", "beta"]);
    click(&mut rt, "pref-char-color-beta-swatch", 0.5);
    click(&mut rt, "pref-char-color-beta-reset", 1.0);
    assert_eq!(job(&rt), None, "it has its default color");
    rt.update(|h, _| {
        let prefs = h.inner.as_deref_mut().unwrap();
        prefs
            .characters
            .set_custom_colors(["beta".to_string()].into());
    });
    rt.frame(1.0);
    click(&mut rt, "pref-char-color-beta-reset", 2.0);
    assert_eq!(
        job(&rt),
        Some(CharacterJob::ResetColor {
            slug: "beta".to_string()
        })
    );
}

#[test]
fn dragging_a_character_saves_the_new_order() {
    let mut rt = page(&["alpha", "beta", "gamma"]);
    let (x, y) = rt.find("pref-char-drag-alpha").unwrap();
    let (_, to) = rt.find("pref-char-gamma").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x, y + 10.0);
    rt.frame(0.1);
    rt.pointer_move(x, to);
    rt.frame(0.1);
    rt.pointer_up(x, to);
    rt.frame(0.1);
    assert_eq!(slugs(&rt), ["beta", "gamma", "alpha"]);
    let order = ["beta", "gamma", "alpha"].map(str::to_string).to_vec();
    assert_eq!(job(&rt), Some(CharacterJob::SaveOrder(order)));
}

#[test]
fn removing_and_resetting_ask_first() {
    let mut rt = page(&["alpha", "beta"]);
    click(&mut rt, "pref-char-remove-beta", 1.0);
    click(&mut rt, "pref-confirm-remove-character-cancel", 2.0);
    assert_eq!(job(&rt), None);
    click(&mut rt, "pref-char-remove-beta", 3.0);
    click(&mut rt, "pref-confirm-remove-character-confirm", 4.0);
    assert_eq!(
        job(&rt),
        Some(CharacterJob::Remove {
            id: "id-beta".to_string(),
            slug: "beta".to_string(),
            name: "Beta".to_string(),
        })
    );

    click(&mut rt, "pref-chars-reset-defaults", 5.0);
    assert_eq!(
        state(&rt).last_host_signal,
        Some(PreferencesHostSignal::Characters(job(&rt).unwrap()))
    );
    click(&mut rt, "pref-confirm-reset-characters-confirm", 6.0);
    assert_eq!(
        state(&rt).last_host_signal,
        Some(PreferencesHostSignal::ResetCharactersToDefaults)
    );

    // The last one stays.
    let mut rt = page(&["alpha"]);
    click(&mut rt, "pref-char-remove-alpha", 1.0);
    assert_eq!(state(&rt).removing_character, None);
    assert!(rt.find("pref-char-drag-alpha").is_none());
}

#[test]
fn search_finds_characters_by_name() {
    let mut rt = page(&["alpha", "zelda"]);
    rt.update(|h, _| {
        let _ = h.apply_action(PreferencesAction::SearchChanged("zelda".to_string()));
    });
    rt.frame(1.0);
    assert_eq!(
        state(&rt).matching_categories(),
        [PreferencesCategory::Characters]
    );
    assert!(rt.find("pref-char-zelda").is_some());
    assert!(rt.find("pref-char-alpha").is_none());
}
