//! The menu behind the composer's `+`: session switches and adding files.

use boxxy_core_widgets::BoxxySwitch;
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Align, Anim, El, Side, Tx, col, el, row, text};
use rune_kit::Kit;

use super::{MsgBarAction, MsgBarState};
use boxxy_claw_protocol::AgentStatus;

const WIDTH: f32 = 264.0;

/// The menu above `anchor`, with a layer below it that closes it on a click elsewhere.
#[must_use]
pub fn plus_menu_view<S: 'static>(
    state: &MsgBarState,
    incognito: bool,
    anchor: String,
    kit: &Kit,
    on_action: impl Fn(&mut S, MsgBarAction, &mut Tx) + Clone + 'static,
) -> [El; 2] {
    let tok = boxxy_tokens(kit);
    let has_session = state.status != AgentStatus::Off;

    let switch = |key: &str,
                  icon,
                  title,
                  help: &'static str,
                  on: bool,
                  enabled: bool,
                  action: MsgBarAction| {
        let control = BoxxySwitch::new(format!("{key}-switch"), on)
            .disabled(!enabled)
            .build(kit)
            .focusable(false)
            .a11y_hidden();
        let mut item = menu_row(key, icon, title, None, &tok)
            .role("switch")
            .checked(on)
            .child(control);
        if enabled {
            let on_action = on_action.clone();
            item = item
                .focusable(true)
                .press_on_return()
                .help(help)
                .hover_fill(tok.surface_hover)
                .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx));
        } else {
            item = item.opacity(0.48);
        }
        item
    };

    let mut menu = col()
        .key("msgbar-plus-menu")
        .role("menu")
        .label("Message options")
        // A click on a disabled row must not reach the backdrop.
        .on_press(|_: &mut S, tx: &mut Tx| tx.live_only())
        .focusable(false)
        .preserve_focus_on_press(true)
        .w(WIDTH)
        .px(6.0)
        .py(6.0)
        .gap(2.0)
        .radius(kit.radius.md)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(switch(
            "msgbar-sleep",
            "boxxy-bedtime-symbolic",
            "Sleep Mode",
            if state.is_sleep {
                "Wake up (Resume from Sleep)"
            } else {
                "Sleep Mode (Passive Observer)"
            },
            state.is_sleep,
            has_session && !incognito,
            MsgBarAction::ToggleSleep,
        ))
        .child(switch(
            "msgbar-pin",
            "boxxy-view-pin-symbolic",
            "Pin Session",
            if state.is_pinned {
                "Unpin this session"
            } else {
                "Pin this session"
            },
            state.is_pinned,
            has_session && !incognito,
            MsgBarAction::TogglePin,
        ));
    if state.web_search_available {
        menu = menu.child(switch(
            "msgbar-web",
            "boxxy-globe-symbolic",
            "Web Search",
            if state.is_web_search {
                "Disable Web Search"
            } else {
                "Enable Web Search"
            },
            state.is_web_search,
            !incognito,
            MsgBarAction::ToggleWebSearch,
        ));
    }
    let on_add = on_action.clone();
    menu = menu
        .child(switch(
            "msgbar-vibe",
            "boxxy-vibe-symbolic",
            "Vibe Mode",
            if state.is_vibe {
                "Disable Vibe Mode"
            } else {
                "Vibe Mode (Auto-run safe commands and workspace edits)"
            },
            state.is_vibe && !incognito,
            !incognito,
            MsgBarAction::ToggleVibe,
        ))
        .child(
            el().w_full()
                .px(4.0)
                .py(4.0)
                .child(el().w_full().h(1.0).fill(tok.ink_border.alpha(0.3))),
        )
        .child(
            menu_row(
                "msgbar-add-files",
                "boxxy-folder-open-symbolic",
                "Add photos & files",
                Some("Images, text & code · Max 10 MB"),
                &tok,
            )
            .role("menuitem")
            .focusable(true)
            .press_on_return()
            .help("Attach PNG, JPEG, WebP, or GIF images and UTF-8 text or code files")
            .hover_fill(tok.surface_hover)
            .on_press(move |s: &mut S, tx: &mut Tx| on_add(s, MsgBarAction::OpenAttachPicker, tx)),
        );

    let backdrop = el()
        .key("msgbar-plus-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, MsgBarAction::ClosePlusMenu, tx));
    [
        backdrop,
        menu.anchored_fit(anchor, Side::Top, Align::Start, 16.0),
    ]
}

fn menu_row(key: &str, icon: &str, title: &str, subtitle: Option<&str>, tok: &BoxxyTokens) -> El {
    let mut words = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(title)
            .shrink()
            .truncate()
            .font(type_scale::BODY)
            .color(tok.popover_fg),
    );
    if let Some(subtitle) = subtitle {
        words = words.child(
            text(subtitle)
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.65)),
        );
    }
    row()
        .key(key.to_string())
        .label(title)
        // A click leaves the keyboard with the message.
        .keyboard_focus_only()
        .preserve_focus_on_press(true)
        .w_full()
        .min_h(36.0)
        .px(8.0)
        .py(4.0)
        .gap(12.0)
        .items_center()
        .radius(6.0)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .child(boxxy_gpa::icon_el(icon, 16.0, tok.popover_fg.alpha(0.7)))
        .child(words)
}
