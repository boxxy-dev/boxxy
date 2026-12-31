//! The character that the active pane talks to, and the button that shows the conversations instead.

use boxxy_claw_protocol::format_number_with_commas;
use boxxy_core_widgets::{SIDEBAR_PORTRAIT_SIZE, SidebarPortraitFrame, TactileButton, TactileTone};
use boxxy_themes::{BoxxyTokens, parse_rune_color, type_scale};
use rune::{Align, El, col, el, text};
use rune_kit::Kit;

use super::{ClawSidebarState, SidebarAgent};
use crate::character_style::round_avatar;

const AVATAR_SIZE: f32 = 84.0;
const BADGE_SIZE: f32 = 26.0;
const SWITCH_AVATAR_SIZE: f32 = 22.0;

/// Switches between the character and the conversations, in the same corner of both. It is right
/// below the buttons that choose the sidebar's page, but flat in every style.
pub(super) fn page_button(agent: &SidebarAgent, history: bool, kit: &Kit, tok: &BoxxyTokens) -> El {
    let key = "claw-page-button";
    if !history {
        let label = "Conversations";
        return TactileButton::header_icon(key, "boxxy-chat-symbolic", label)
            .in_header(tok.sidebar_fg)
            .tone(TactileTone::Flat)
            .build(kit)
            .help(label);
    }
    let name = &agent.speaker.name;
    let color = parse_rune_color(&agent.speaker.color_hex, tok.accent);
    let label = format!("Back to {name}");
    TactileButton::header_picture(key, label.clone())
        .in_header(tok.sidebar_fg)
        .tone(TactileTone::Flat)
        .build(kit)
        .help(label)
        .child(round_avatar(
            agent.speaker.avatar.as_ref(),
            name,
            color,
            SWITCH_AVATAR_SIZE,
        ))
}

/// The picture and what there is to know about the character.
pub(super) fn hero_view(
    state: &ClawSidebarState,
    agent: &SidebarAgent,
    kit: &Kit,
    tok: &BoxxyTokens,
) -> El {
    let name = &agent.speaker.name;
    let accent = parse_rune_color(&agent.speaker.color_hex, tok.accent);
    let picture = if let Some(portrait) = &agent.portrait {
        SidebarPortraitFrame::new("sidebar-portrait", name)
            .accent(accent)
            .pixels(Some(portrait.clone()))
            .build(kit)
    } else {
        round_avatar(agent.speaker.avatar.as_ref(), name, accent, AVATAR_SIZE).key("sidebar-avatar")
    };
    // Sleeping matters more than Vibe Mode, which does nothing meanwhile.
    let badge = if agent.incognito {
        None
    } else if agent.sleep {
        Some(("boxxy-bedtime-symbolic", tok.warning_text))
    } else {
        agent
            .vibe
            .then_some(("boxxy-vibe-symbolic", tok.highlight_readable))
    };
    let mut framed = el().child(picture);
    if let Some((icon, color)) = badge {
        let (x, y) = if agent.portrait.is_some() {
            (
                SIDEBAR_PORTRAIT_SIZE.0 - BADGE_SIZE - 8.0,
                SIDEBAR_PORTRAIT_SIZE.1 - BADGE_SIZE - 8.0,
            )
        } else {
            (AVATAR_SIZE - BADGE_SIZE, AVATAR_SIZE - BADGE_SIZE)
        };
        framed = framed.child(
            el().absolute(x, y)
                .size(BADGE_SIZE, BADGE_SIZE)
                .radius(BADGE_SIZE / 2.0)
                .center()
                .fill(tok.window_bg)
                .border(tok.thin_border, color.alpha(0.5))
                .child(boxxy_gpa::icon_el(icon, 14.0, color)),
        );
    }

    let dim = |label: String| {
        text(label)
            .shrink()
            .wrap()
            .align(Align::Center)
            .font(type_scale::CAPTION)
            .color(tok.sidebar_fg.alpha(0.55))
    };
    let mut hero = col()
        .key("claw-sidebar-hero")
        .w_full()
        .gap(10.0)
        .items_center()
        .child(framed)
        .child(
            text(name)
                .shrink()
                .wrap()
                .align(Align::Center)
                .font(type_scale::TITLE_2)
                .color(agent.speaker.title_color(tok)),
        );
    if !agent.duties.is_empty() {
        hero = hero.child(
            text(&agent.duties)
                .shrink()
                .align(Align::Center)
                .max_lines(4)
                .font(type_scale::BODY)
                .color(tok.sidebar_fg.alpha(0.55)),
        );
    }
    if agent.incognito {
        return hero.child(dim("Incognito Mode  •  Ephemeral".to_string()));
    }
    let on_off = |on| if on { "On" } else { "Off" };
    let counted = |n: u64, one, many| {
        format!(
            "{} {}",
            format_number_with_commas(n),
            if n == 1 { one } else { many }
        )
    };
    hero.child(dim(format!(
        "Vibe {}  •  Sleep {}  •  Pin {}  •  Web {}",
        on_off(agent.vibe),
        on_off(agent.sleep),
        on_off(agent.pinned),
        on_off(agent.web_search),
    )))
    .child(dim(format!(
        "🧠 {}  •  🛠️ {}",
        counted(state.memories, "Memory", "Memories"),
        counted(state.usage.tools_used, "Tool", "Tools"),
    )))
}
