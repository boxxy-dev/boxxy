//! Folds the raw steps of a turn into the lines that show.

use std::fmt::Write as _;

use boxxy_claw_protocol::{TraceCategory, TurnTraceItem};

/// One line of an open trace. Positions are those of the first item in the trace, which stay the
/// same while steps are added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceGroup {
    /// Consecutive thoughts.
    Thoughts {
        at: usize,
        len: usize,
    },
    /// Consecutive reads and searches, at least two.
    Exploration {
        at: usize,
        len: usize,
    },
    Tool {
        at: usize,
    },
    Edit {
        at: usize,
    },
}

fn is_lookup(item: &TurnTraceItem) -> bool {
    matches!(
        item,
        TurnTraceItem::Tool {
            category: TraceCategory::Read | TraceCategory::Search,
            ..
        }
    )
}

fn has_text(item: &TurnTraceItem) -> bool {
    matches!(item, TurnTraceItem::Thought { content, .. } if !content.trim().is_empty())
}

/// Items from the start of `items` for which `f` holds.
fn run(items: &[TurnTraceItem], f: impl Fn(&TurnTraceItem) -> bool) -> usize {
    items.iter().take_while(|i| f(i)).count()
}

#[must_use]
pub fn group_trace_steps(items: &[TurnTraceItem]) -> Vec<TraceGroup> {
    let mut groups = Vec::new();
    let mut at = 0;
    while let Some(item) = items.get(at) {
        let mut len = 1;
        match item {
            TurnTraceItem::Thought { .. } if has_text(item) => {
                len = run(&items[at..], |i| matches!(i, TurnTraceItem::Thought { .. }));
                groups.push(TraceGroup::Thoughts { at, len });
            }
            // Skills have their own line above the steps.
            TurnTraceItem::Skill { .. } | TurnTraceItem::Thought { .. } => {}
            TurnTraceItem::Tool { .. } => {
                len = run(&items[at..], is_lookup).max(1);
                groups.push(if len > 1 {
                    TraceGroup::Exploration { at, len }
                } else {
                    TraceGroup::Tool { at }
                });
            }
            TurnTraceItem::Edit { .. } => groups.push(TraceGroup::Edit { at }),
        }
        at += len;
    }
    groups
}

fn thoughts(items: &[TurnTraceItem]) -> impl Iterator<Item = (Option<&str>, &str, Option<u64>)> {
    items
        .iter()
        .take_while(|i| matches!(i, TurnTraceItem::Thought { .. }))
        .filter(|i| has_text(i))
        .filter_map(|i| match i {
            TurnTraceItem::Thought {
                summary,
                content,
                duration_ms,
            } => Some((
                summary.as_deref().filter(|s| !s.is_empty()),
                content.trim(),
                *duration_ms,
            )),
            _ => None,
        })
}

/// "Thought: Title · 3 steps · 1.2s", for the thoughts `items` starts with.
#[must_use]
pub fn thoughts_label(items: &[TurnTraceItem]) -> String {
    let count = thoughts(items).count();
    let title = thoughts(items).filter_map(|(title, ..)| title).last();
    let millis = thoughts(items)
        .filter_map(|(.., ms)| ms)
        .fold(0, u64::saturating_add);
    let mut label = String::from("Thought");
    if let Some(title) = title {
        let _ = write!(label, ": {title}");
    }
    if count > 1 {
        let _ = write!(label, " · {count} steps");
    }
    if millis > 0 {
        let _ = write!(label, " · {}", format_duration_ms(millis));
    }
    label
}

/// The text of the thoughts `items` starts with.
#[must_use]
pub fn thoughts_markdown(items: &[TurnTraceItem]) -> String {
    let parts: Vec<String> = thoughts(items)
        .map(|(title, content, _)| match title {
            Some(title) if title != content => format!("**{title}**\n\n{content}"),
            _ => content.to_string(),
        })
        .collect();
    parts.join("\n\n---\n\n")
}

/// "Explored: 3 reads, 2 searches".
#[must_use]
pub fn exploration_label(items: &[TurnTraceItem]) -> String {
    let reads = items
        .iter()
        .filter(|i| {
            matches!(
                i,
                TurnTraceItem::Tool {
                    category: TraceCategory::Read,
                    ..
                }
            )
        })
        .count();
    let count = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    let parts: Vec<String> = [
        count(reads, "read", "reads"),
        count(items.len() - reads, "search", "searches"),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!("Explored: {}", parts.join(", "))
}

#[must_use]
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{}.{}s", ms / 1_000, (ms % 1_000) / 100)
    } else {
        let secs = (ms + 500) / 1_000;
        format!("{}m {}s", secs / 60, secs % 60)
    }
}
