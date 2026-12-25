//! The drawer's thinking pill: a spinner, the tool in use and a cancel button.

use boxxy_core_widgets::boxxy_spinner;
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, Tx, el, row, text};
use rune_kit::Kit;

/// Action emitted by interactive controls on `ClawIndicator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndicatorAction {
    CancelThinking,
}

/// Who is working and on what. The terminal's corner badge shows it while the drawer is closed.
#[derive(Debug, Clone, Default)]
pub struct ClawIndicatorState {
    pub agent_name: Option<String>,
    pub character_color: Option<String>,
    pub active_tool: Option<String>,
    pub is_thinking: bool,
}

impl ClawIndicatorState {
    pub fn show_thinking(&mut self, tool: Option<String>) {
        self.is_thinking = true;
        self.active_tool = tool;
    }

    pub fn clear_thinking(&mut self) {
        self.is_thinking = false;
        self.active_tool = None;
    }
}

/// The pill's text, worded as in GTK: `Reading file..`, or `Drinking Water..` without a tool.
fn busy_label(tool: Option<&str>) -> String {
    let tool = tool.unwrap_or_default().trim_end_matches(['…', '.']);
    let label = if tool.is_empty() {
        "Drinking Water"
    } else {
        tool
    };
    format!("{label}..")
}

/// Renders the in-drawer thinking pill (`boxxy-spinner.gpa` + live tool status + Cancel). It is
/// shaped like the buttons next to it.
#[must_use]
pub fn claw_thinking_pill_view<S: 'static>(
    state: &ClawIndicatorState,
    kit: &Kit,
    on_action: impl Fn(&mut S, IndicatorAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    row()
        .key("claw-thinking-pill")
        .min_w(0.0)
        .shrink()
        .min_h(34.0)
        .pl(12.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(kit.radius.md)
        .fill(tok.card_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_control)
        .child(boxxy_spinner(20.0))
        .child(
            text(busy_label(state.active_tool.as_deref()))
                .role("status")
                .shrink()
                .truncate()
                .font(type_scale::em(0.9, 700.0))
                .color(tok.card_fg),
        )
        .child(
            el().key("claw-thinking-cancel")
                .role("button")
                .label("Cancel")
                .help("Cancel")
                .focusable(true)
                .press_on_return()
                .size(24.0, 24.0)
                .center()
                .radius(12.0)
                .hover_fill(tok.surface_hover)
                .press_fill(tok.surface_press)
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    on_action(s, IndicatorAction::CancelThinking, tx);
                })
                .child(boxxy_gpa::icon_el(
                    "boxxy-window-close-symbolic",
                    16.0,
                    tok.card_fg,
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::busy_label;

    #[test]
    fn busy_label_matches_gtk() {
        assert_eq!(busy_label(None), "Drinking Water..");
        assert_eq!(busy_label(Some("")), "Drinking Water..");
        assert_eq!(busy_label(Some("Reading file…")), "Reading file..");
    }
}
