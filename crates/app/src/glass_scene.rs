//! The Glass style over a painted desktop, because snapshots can't show what a compositor blurs.

use boxxy_themes::{ThemeStyle, boxxy_tokens, build_boxxy_kit_styled, kit_over_desktop};
use rune::{Color, El, el};

use crate::{AppScene, BootstrapState};

const SIZE: (f32, f32) = (1040.0, 680.0);

/// Blurred spots of a wallpaper: position, size and color.
const SPOTS: [(f32, f32, f32, u32); 5] = [
    (-120.0, -140.0, 520.0, 0xff_7a3d),
    (-80.0, 320.0, 460.0, 0x7a_4dff),
    (380.0, -60.0, 480.0, 0xff_3d81),
    (560.0, 300.0, 520.0, 0x1f_a2ff),
    (820.0, -100.0, 420.0, 0xff_c23d),
];

pub(crate) fn show(state: &mut BootstrapState, dark: bool, dialog: bool) {
    state.scene = AppScene::GlassWindow { dark, dialog };
    if dialog {
        let settings = boxxy_settings::Settings::default();
        state
            .prefs_demo
            .open(settings, Some("appearance"), Vec::new());
    }
}

pub(crate) fn view(state: &BootstrapState, scale: f32, dark: bool, dialog: bool) -> El {
    let theme = if dark { "boxxy-dark" } else { "boxxy-light" };
    let kit = build_boxxy_kit_styled(theme, false, None, Some(ThemeStyle::Glass), dark);
    let kit = kit_over_desktop(kit, true);
    // Frosted Glass is on, so that the terminal shows the desktop too.
    let settings = boxxy_settings::Settings {
        frosted_glass: true,
        opacity: 0.85,
        ..Default::default()
    };
    let mut slot = state.window_demo.borrow_mut();
    let win = slot.get_or_insert_with(boxxy_window::demo_window_state);
    for tab in &mut win.tabs {
        for pane in tab.terminal.panes.values_mut() {
            pane.apply_settings(&settings, dark);
        }
    }
    win.glass_tint = win
        .active_tab()
        .and_then(|tab| tab.terminal.active_pane())
        .map(|pane| pane.view.palette.background);
    let window = boxxy_window::app_window_view(
        win,
        SIZE.0,
        SIZE.1,
        scale,
        &kit,
        |s: &mut BootstrapState, act| {
            if let Some(win) = s.window_demo.borrow_mut().as_mut() {
                win.apply_action(act);
            }
        },
    );
    let preferences = dialog
        .then(|| {
            boxxy_preferences::preferences_dialog_view_with_lens(
                &state.prefs_demo,
                &kit,
                |s: &mut BootstrapState| &mut s.prefs_demo,
                |s: &mut BootstrapState, act| {
                    let _ = s.prefs_demo.apply_action(act);
                },
            )
        })
        .flatten();
    let desktop = SPOTS.into_iter().map(|(x, y, size, color)| {
        el().absolute(x, y)
            .size(size, size)
            .radius(size / 2.0)
            .fill(Color::srgb(color))
            .blur(90.0)
    });
    el().key("glass-scene-root")
        .w_full()
        .h_full()
        .fill(boxxy_tokens(&kit).secondary)
        .children(desktop)
        .child(el().absolute(0.0, 0.0).size(SIZE.0, SIZE.1).child(window))
        .children(
            preferences.map(|dialog| el().absolute(0.0, 0.0).size(SIZE.0, SIZE.1).child(dialog)),
        )
}
