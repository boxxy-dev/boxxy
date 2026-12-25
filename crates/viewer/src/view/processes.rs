//! The process table of `list_processes` results.

use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Color, El, col, el, row, text};
use rune_kit::Kit;
use serde::Deserialize;

/// Rows the table shows.
const MAX_ROWS: usize = 20;

#[derive(Deserialize)]
struct Process {
    pid: u32,
    name: String,
    cpu_usage: f64,
    memory_bytes: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Payload {
    Report {
        processes: Vec<Process>,
    },
    List(Vec<Process>),
    /// `(pid, name, cpu, memory, read, written)`, from old sessions.
    Tuples(Vec<(u32, String, f64, u64, u64, u64)>),
}

fn parse(payload: &str) -> Option<Vec<Process>> {
    Some(match serde_json::from_str(payload).ok()? {
        Payload::Report { processes } | Payload::List(processes) => processes,
        Payload::Tuples(tuples) => tuples
            .into_iter()
            .map(|(pid, name, cpu_usage, memory_bytes, _, _)| Process {
                pid,
                name,
                cpu_usage,
                memory_bytes,
            })
            .collect(),
    })
}

/// Renders a `list_processes` result as a compact table.
#[must_use]
pub fn process_table(key: String, result_json: &str, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let parsed = parse(result_json);
    let failed = parsed.is_none();
    let samples = parsed.unwrap_or_default();
    let inner_r = (8.0 - tok.border_width).max(0.0);

    let mut inner = col()
        .w_full()
        .clip_rounded(inner_r)
        .child(
            row()
                .w_full()
                .px(8.0)
                .py(5.0)
                .gap(8.0)
                .fill(tok.sidebar_bg)
                .child(
                    text("PID")
                        .w(58.0)
                        .font(tok.scaled(type_scale::CAPTION_HEADING.mono()))
                        .color(tok.sidebar_fg),
                )
                .child(
                    text("PROCESS")
                        .grow(1.0)
                        .min_w(0.0)
                        .font(tok.scaled(type_scale::CAPTION_HEADING.mono()))
                        .color(tok.sidebar_fg),
                )
                .child(
                    text("CPU")
                        .w(56.0)
                        .font(tok.scaled(type_scale::CAPTION_HEADING.mono()))
                        .color(tok.sidebar_fg),
                )
                .child(
                    text("MEM")
                        .w(68.0)
                        .font(tok.scaled(type_scale::CAPTION_HEADING.mono()))
                        .color(tok.sidebar_fg),
                ),
        )
        .child(el().w_full().h(tok.thin_border).fill(tok.ink_border));

    let wrap_card = |content: El| {
        col()
            .key(key)
            .w_full()
            .radius(8.0)
            .fill(tok.card_bg)
            .border(tok.border_width, tok.ink_border)
            .border_layout()
            .box_shadow(tok.shadow_control)
            .child(content)
    };

    if samples.is_empty() {
        return wrap_card(
            inner.child(
                el().px(8.0).py(6.0).child(
                    text(if failed {
                        "Failed to parse process list."
                    } else {
                        "No running processes reported"
                    })
                    .font(tok.scaled(type_scale::BODY))
                    .color(tok.card_fg.alpha(0.65)),
                ),
            ),
        );
    }

    for (idx, p) in samples.iter().take(MAX_ROWS).enumerate() {
        let bg = if idx % 2 == 1 {
            tok.sidebar_bg.alpha(0.35)
        } else {
            Color::TRANSPARENT
        };
        #[allow(clippy::cast_precision_loss)]
        let mem_mb = p.memory_bytes as f64 / (1024.0 * 1024.0);
        inner = inner.child(
            row()
                .w_full()
                .px(8.0)
                .py(4.0)
                .gap(8.0)
                .fill(bg)
                .child(
                    text(format!("{}", p.pid))
                        .w(58.0)
                        .font(tok.scaled(type_scale::CAPTION.mono()))
                        .color(tok.card_fg.alpha(0.75)),
                )
                .child(
                    text(&p.name)
                        .grow(1.0)
                        .min_w(0.0)
                        .shrink()
                        .font(tok.scaled(type_scale::BODY))
                        .color(tok.card_fg),
                )
                .child(
                    text(format!("{:.1}%", p.cpu_usage))
                        .w(56.0)
                        .font(tok.scaled(type_scale::CAPTION.mono()))
                        .color(tok.secondary_readable),
                )
                .child(
                    text(format!("{mem_mb:.1}M"))
                        .w(68.0)
                        .font(tok.scaled(type_scale::CAPTION.mono()))
                        .color(tok.card_fg.alpha(0.8)),
                ),
        );
    }

    wrap_card(inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_payload_form() {
        let object = r#"{"pid":7,"name":"zsh","cpu_usage":1.5,"memory_bytes":1024,"read_bytes":0,"written_bytes":0}"#;
        for payload in [
            format!(r#"{{"processes":[{object}]}}"#),
            format!("[{object}]"),
            r#"[[7,"zsh",1.5,1024,0,0]]"#.to_string(),
        ] {
            let list = parse(&payload).expect(&payload);
            assert_eq!(
                (list.len(), list[0].pid, list[0].name.as_str()),
                (1, 7, "zsh")
            );
        }
        assert!(parse("oops").is_none());
    }
}
