//! The project's instruction files that the character was given.

use boxxy_claw_protocol::{ProjectRuleFile, ProjectRules};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, type_scale};
use rune::{El, ScrollSpec, Tx, col, row, text};

use super::{SidebarAction, heading, section};

/// More files than fit in here scroll.
const MAX_LIST_HEIGHT: f32 = 96.0;

pub(super) fn project_rules_view<S: 'static>(
    rules: &ProjectRules,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, SidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let list = col()
        .w_full()
        .gap(4.0)
        .children(rules.files.iter().enumerate().map(|(i, file)| {
            let on_action = on_action.clone();
            let action = SidebarAction::OpenProjectRule(file.path.clone());
            file_row(i, file, &rules.root, tok)
                .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx))
        }));
    section("Project Rules")
        .key("sb-rules-panel")
        .child(heading("Project Rules", tok))
        .child(
            col()
                .key("sb-rules-scroll")
                .w_full()
                .max_h(MAX_LIST_HEIGHT)
                .scroll(ScrollSpec::default())
                .child(list)
                .boxxy_scroll_bar(tok),
        )
}

fn file_row(index: usize, file: &ProjectRuleFile, root: &str, tok: &BoxxyTokens) -> El {
    let name = file
        .path
        .strip_prefix(root)
        .map_or(file.path.as_str(), |rest| rest.trim_start_matches('/'));
    let size = format_size(file.size_bytes);
    let (note, color, help) = if file.truncated {
        (
            format!("{size}, shortened"),
            tok.warning_text,
            format!(
                "{}\nToo long, so the character gets only the beginning",
                file.path
            ),
        )
    } else {
        (size, tok.sidebar_fg.alpha(0.55), file.path.clone())
    };
    row()
        .key(format!("sb-rule-{index}"))
        .role("button")
        .label(format!("Open {name}, {note}"))
        .help(help)
        .focusable(true)
        .press_on_return()
        .w_full()
        // Up to the next row.
        .hit_slop_xy(0.0, 2.0)
        .gap(8.0)
        .items_center()
        .child(
            text(name)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate_middle()
                .font(type_scale::CAPTION)
                .color(tok.accent),
        )
        .child(text(note).font(type_scale::CAPTION).color(color))
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}
