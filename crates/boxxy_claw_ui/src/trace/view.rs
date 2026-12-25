//! Draws a turn's steps: a summary line that opens a rail of steps.

use boxxy_claw_protocol::{ActivitySummary, TurnTraceItem};
use boxxy_themes::type_scale;
use boxxy_viewer::always_expand_code_blocks;
use rune::{Color, El, Tx, col, el, row, text};

use super::group::{TraceGroup, exploration_label, group_trace_steps, thoughts_label};
use crate::timeline::{CommandStatus, Disclosure, RowCx, TimelineAction, ViewerPart};

/// Indent and border of the open steps.
const RAIL_INDENT: f32 = 18.0;

impl<F> RowCx<'_, F> {
    /// The steps of a turn. `status` is what the character is doing now.
    pub(crate) fn trace<S: 'static>(
        &self,
        items: &[TurnTraceItem],
        status: Option<&str>,
    ) -> Option<El>
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let summary = ActivitySummary::summarize(items);
        let has_steps = summary.has_steps();
        if !has_steps && status.is_none() && summary.skills.is_empty() {
            return None;
        }
        let open = has_steps && self.timeline.is_open(self.id, Disclosure::Trace);
        let always_code = always_expand_code_blocks();
        let mut out = col().key("claw-trace").w_full().gap(4.0);
        if has_steps {
            out = out.child(self.summary_line(&summary, status, open));
        } else if let Some(status) = status {
            out = out.child(
                self.line(status, 0.88, self.tok.window_fg.alpha(0.68))
                    .px(2.0),
            );
        }
        if open {
            out = out.child(self.rail(items, always_code));
        }
        if !summary.skills.is_empty() {
            let skills = format!("◇ Skill: {}", summary.skills.join(", "));
            out = out.child(
                self.line(&skills, 0.86, self.tok.window_fg.alpha(0.65))
                    .px(2.0),
            );
        }
        if always_code {
            out = out.children(
                (0..items.len())
                    .filter(|&at| matches!(items[at], TurnTraceItem::Edit { .. }))
                    .filter_map(|at| self.viewer(ViewerPart::Edit(at))),
            );
        }
        Some(out)
    }

    fn summary_line<S: 'static>(
        &self,
        summary: &ActivitySummary,
        status: Option<&str>,
        open: bool,
    ) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let counts = summary.format_label();
        let color = self.tok.window_fg.alpha(0.72);
        let mut line = self
            .toggle(Disclosure::Trace, &format!("Steps: {counts}"))
            .child(self.glyph(if open { "−" } else { "+" }, color))
            .child(self.line(&counts, 0.88, color));
        if let Some(status) = status.filter(|s| !s.is_empty()) {
            let status = format!("· {status}");
            line = line.child(self.line(&status, 0.88, self.tok.window_fg.alpha(0.52)));
        }
        line
    }

    fn rail<S: 'static>(&self, items: &[TurnTraceItem], always_code: bool) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let mut steps = col().grow(1.0).min_w(0.0).gap(4.0);
        for group in group_trace_steps(items) {
            steps = match group {
                TraceGroup::Thoughts { at, .. } => steps.child(self.thoughts(items, at)),
                TraceGroup::Exploration { at, len } => {
                    steps.child(self.exploration(items, at, len))
                }
                TraceGroup::Tool { at } => steps.child(self.tool(items, at)),
                // Every diff already shows in full below the rail.
                TraceGroup::Edit { at } if always_code => {
                    steps.children(self.edit_marker(items, at))
                }
                TraceGroup::Edit { at } => steps.children(
                    self.viewer_with_width(ViewerPart::Edit(at), self.body_width() - RAIL_INDENT),
                ),
            };
        }
        self.railed(steps, 0.14)
    }

    /// Indents `child` behind a vertical line.
    fn railed(&self, child: El, strength: f32) -> El {
        row()
            .w_full()
            .pl(6.0)
            .py(2.0)
            .gap(10.0)
            .items_stretch()
            .child(el().w(2.0).fill(self.tok.window_fg.alpha(strength)))
            .child(child)
    }

    fn thoughts<S: 'static>(&self, items: &[TurnTraceItem], at: usize) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let part = Disclosure::Step(at);
        let open = self.timeline.is_open(self.id, part);
        let label = thoughts_label(&items[at..]);
        let color = self.tok.warning_text.alpha(0.86);
        let mut out = col().w_full().gap(2.0).child(
            self.toggle(part, &label)
                .child(self.glyph(if open { "−" } else { "+" }, color))
                .child(self.line(&label, 0.86, color)),
        );
        if open {
            let width = self.body_width() - 2.0 * RAIL_INDENT;
            let body = col()
                .grow(1.0)
                .min_w(0.0)
                .opacity(0.76)
                .children(self.viewer_with_width(ViewerPart::Thought(at), width));
            out = out.child(self.railed(body, 0.16));
        }
        out
    }

    fn exploration<S: 'static>(&self, items: &[TurnTraceItem], at: usize, len: usize) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let part = Disclosure::Group(at);
        let label = exploration_label(&items[at..at + len]);
        let color = self.tok.window_fg.alpha(0.66);
        let mut out = col().w_full().gap(2.0).child(
            self.toggle(part, &label)
                .child(self.glyph("→", color))
                .child(self.line(&label, 0.86, color)),
        );
        if self.timeline.is_open(self.id, part) {
            out = out.child(
                col()
                    .w_full()
                    .pl(14.0)
                    .gap(2.0)
                    .children((at..at + len).map(|i| self.tool(items, i))),
            );
        }
        out
    }

    fn tool<S: 'static>(&self, items: &[TurnTraceItem], at: usize) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let Some(TurnTraceItem::Tool {
            label,
            preview,
            failed,
            command_id,
            ..
        }) = items.get(at)
        else {
            return el();
        };
        let preview = preview.as_deref().filter(|p| !p.trim().is_empty());
        let part = Disclosure::Step(at);
        let open = preview.is_some() && self.timeline.is_open(self.id, part);
        let color = if *failed {
            self.tok.destructive_text
        } else {
            self.tok.window_fg.alpha(0.66)
        };
        let glyph = match (*failed, preview.is_some(), open) {
            (true, ..) => "✗",
            (_, false, _) => "•",
            (_, _, true) => "▾",
            (_, _, false) => "▸",
        };
        let line = if preview.is_some() {
            self.toggle(part, label)
        } else {
            row()
                .max_w_full()
                .pl(2.0)
                .pr(6.0)
                .py(1.0)
                .gap(6.0)
                .items_center()
        };
        let mut out = col().w_full().gap(2.0).child(
            line.child(self.glyph(glyph, color))
                .child(
                    text(label)
                        .shrink()
                        .truncate()
                        .font(self.tok.scaled(type_scale::em(0.84, 400.0).mono()))
                        .color(color),
                )
                .children(command_id.as_deref().map(|id| self.command_status(id))),
        );
        if let Some(preview) = preview.filter(|_| open) {
            out = out.child(
                el().w_full().pl(14.0).py(2.0).child(
                    el().w_full()
                        .px(8.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(self.tok.window_fg.alpha(0.05))
                        .child(
                            text(preview)
                                .w_full()
                                .wrap()
                                .selectable(true)
                                .font(self.tok.scaled(type_scale::em(0.84, 400.0).mono()))
                                .color(self.tok.window_fg.alpha(0.82)),
                        ),
                ),
            );
        }
        out
    }

    /// How the command that this step left in the background is doing.
    fn command_status(&self, id: &str) -> El {
        let quiet = self.tok.window_fg.alpha(0.52);
        let (label, color) = match self.timeline.command_status(id) {
            Some(CommandStatus::Running) => ("Running in the background", self.tok.accent),
            Some(CommandStatus::Ended { label, failed }) => (
                label.as_str(),
                if *failed {
                    self.tok.destructive_text
                } else {
                    quiet
                },
            ),
            // From before the agent restarted, or so old that it forgot.
            None => ("Ran in the background", quiet),
        };
        text(format!("· {label}"))
            .font(self.tok.scaled(type_scale::em(0.84, 400.0)))
            .color(color)
    }

    fn edit_marker(&self, items: &[TurnTraceItem], at: usize) -> Option<El> {
        let TurnTraceItem::Edit { diff, .. } = items.get(at)? else {
            return None;
        };
        let part = |label: String, color: Color| {
            text(label)
                .font(self.tok.scaled(type_scale::em(0.84, 400.0).mono()))
                .color(color)
        };
        Some(
            row()
                .max_w_full()
                .px(2.0)
                .gap(6.0)
                .child(
                    part(
                        format!("← Edited {}", diff.path),
                        self.tok.window_fg.alpha(0.66),
                    )
                    .shrink()
                    .truncate(),
                )
                .child(part(
                    format!("+{}", diff.stats.added_lines),
                    self.tok.success_text,
                ))
                .child(part(
                    format!("−{}", diff.stats.removed_lines),
                    self.tok.destructive_text,
                )),
        )
    }

    fn line(&self, content: &str, em: f32, color: Color) -> El {
        text(content)
            .shrink()
            .truncate()
            .font(self.tok.scaled(type_scale::em(em, 400.0)))
            .color(color)
    }

    fn glyph(&self, glyph: &'static str, color: Color) -> El {
        text(glyph)
            .font(self.tok.scaled(type_scale::em(0.88, 700.0).mono()))
            .color(color)
    }
}
