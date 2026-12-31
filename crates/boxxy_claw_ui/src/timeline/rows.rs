//! What all rows share: the frame with a round picture, the header, and viewers.

use std::borrow::Cow;
use std::rc::Rc;

use boxxy_claw_protocol::PersistentClawRow;
use boxxy_themes::{BoxxyTokens, type_scale};
use boxxy_viewer::{process_table, structured_viewer_view};
use rune::{Color, Cursor, El, LoopSpec, Tx, col, el, row, text};
use rune_kit::Kit;

use super::{ConversationTimelineState, Disclosure, RowId, TimelineAction, ViewerPart};
use crate::character_style::{Speaker, cached_user_avatar, round_avatar};

/// Below this width the picture and margins shrink to leave room for the text.
const NARROW_WIDTH: f32 = 460.0;

struct Metrics {
    margin: f32,
    gap: f32,
    avatar: f32,
}

/// What a row is built with.
pub(crate) struct RowCx<'a, F> {
    pub(crate) timeline: &'a Rc<ConversationTimelineState>,
    pub(crate) id: RowId,
    pub(crate) width: f32,
    pub(crate) kit: &'a Kit,
    pub(crate) tok: Cow<'a, BoxxyTokens>,
    pub(crate) on_action: F,
}

impl<F> RowCx<'_, F> {
    fn metrics(&self) -> Metrics {
        if self.width < NARROW_WIDTH {
            Metrics {
                margin: 12.0,
                gap: 10.0,
                avatar: 28.0,
            }
        } else {
            Metrics {
                margin: 20.0,
                gap: 16.0,
                avatar: 42.0,
            }
        }
    }

    /// Room for text beside the picture.
    pub(crate) fn body_width(&self) -> f32 {
        let m = self.metrics();
        (self.width - 2.0 * m.margin - m.avatar - RING - m.gap).max(120.0)
    }

    pub(crate) fn user(&self) -> Speaker {
        Speaker {
            avatar: cached_user_avatar(),
            ..self.timeline.user.clone()
        }
    }

    pub(crate) fn caption(&self, content: impl Into<String>) -> El {
        text(content.into())
            .font(self.tok.scaled(type_scale::em(0.85, 400.0)))
            .color(self.tok.window_fg.alpha(0.70))
    }
}

/// Space the ring around a picture takes, both sides together.
const RING: f32 = 8.0;

/// The top line of a row, next to the picture.
#[derive(Default)]
pub(crate) struct Header {
    /// Replaces the speaker's name.
    pub(crate) title: Option<String>,
    pub(crate) working: bool,
    pub(crate) extra: Option<El>,
    pub(crate) can_copy: bool,
    pub(crate) can_branch: bool,
    /// Dims a row that is not part of the conversation yet.
    pub(crate) dimmed: bool,
}

impl<F> RowCx<'_, F> {
    pub(crate) fn settled<S: 'static>(&self, data: &PersistentClawRow) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let copyable = || Header {
            can_copy: true,
            ..Header::default()
        };
        let answer = || Header {
            can_branch: true,
            ..copyable()
        };
        match data {
            PersistentClawRow::SystemMessage { .. } => {
                el().key(self.id.key())
                    .w_full()
                    .px(self.metrics().margin)
                    .py(8.0)
                    .opacity(0.62)
                    .children(self.viewer_with_width(
                        ViewerPart::Body,
                        self.width - 2.0 * self.metrics().margin,
                    ))
            }
            PersistentClawRow::User {
                content,
                images,
                text_attachments,
                ..
            } => self.frame(
                &self.user(),
                copyable(),
                self.user_body(content, images, text_attachments),
            ),
            PersistentClawRow::Command { exit_code, .. } => {
                let status = if *exit_code == 0 {
                    "Command Execution"
                } else {
                    "Command Failed"
                };
                let header = Header {
                    extra: Some(self.caption(status)),
                    ..copyable()
                };
                self.frame(
                    &self.user(),
                    header,
                    self.viewer(ViewerPart::Body).into_iter().collect(),
                )
            }
            PersistentClawRow::Diagnosis { trace, .. } => {
                let body = self.agent_body(trace, None);
                self.frame(&self.agent(data), answer(), body)
            }
            PersistentClawRow::Suggested { command, trace, .. } => {
                let mut body = self.agent_body(trace, None);
                if !command.is_empty() {
                    body.push(self.command_line(command));
                }
                self.frame(&self.agent(data), answer(), body)
            }
            PersistentClawRow::FileDiff { .. } => {
                let body = self.viewer(ViewerPart::Body).into_iter().collect();
                self.frame(&self.agent(data), copyable(), body)
            }
            PersistentClawRow::ProcessList { result_json, .. } => {
                let table = process_table(
                    format!("{}-processes", self.id.key()),
                    result_json,
                    self.kit,
                );
                self.frame(&self.agent(data), Header::default(), vec![table])
            }
            PersistentClawRow::ToolCall { tool_name, .. } => {
                let header = Header {
                    title: Some(format!("Used tool: {tool_name}")),
                    ..Header::default()
                };
                self.frame(&self.agent(data), header, Vec::new())
            }
        }
    }

    /// Lays out the picture, the header and the body.
    pub(crate) fn frame<S: 'static>(&self, speaker: &Speaker, header: Header, body: Vec<El>) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let m = self.metrics();
        let tint = speaker.tint(&self.tok);
        let dim = if header.dimmed { 0.72 } else { 1.0 };
        let mut ring = el()
            .size(m.avatar + RING, m.avatar + RING)
            .radius(f32::midpoint(m.avatar, RING))
            .center()
            .opacity(dim)
            .child(round_avatar(
                speaker.avatar.as_ref(),
                &speaker.name,
                tint,
                m.avatar,
            ));
        ring = if header.working {
            ring.border(2.0, tint.alpha(0.85))
                .looping(LoopSpec::scale(1.8, 0.0, 1.0, 1.06))
        } else {
            ring.border(2.0, Color::TRANSPARENT)
                .group_border(tint.alpha(0.85))
                .group_scale(1.06)
        };
        let content = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(3.0)
            .child(self.header(speaker, &header))
            .child(col().w_full().gap(6.0).opacity(dim).children(body));
        row()
            .key(self.id.key())
            .w_full()
            .px(m.margin)
            .py(8.0)
            .gap(m.gap)
            .items_start()
            .hover_group()
            .child(ring)
            .child(content)
    }

    fn header<S: 'static>(&self, speaker: &Speaker, header: &Header) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let color = speaker.title_color(&self.tok);
        let name = header.title.as_deref().unwrap_or(&speaker.name);
        let mut line = row().w_full().min_h(28.0).gap(6.0).items_center().child(
            text(name)
                .shrink()
                .truncate()
                .font(self.tok.scaled(type_scale::em(1.05, 700.0)))
                .color(color),
        );
        if header.working {
            line = line.child(working_dots(speaker.tint(&self.tok)));
        }
        line = line.children(header.extra.clone()).child(el().grow(1.0));
        if header.can_branch {
            line = line.child(self.branch_button());
        }
        if header.can_copy {
            line = line.child(self.copy_button());
        }
        line
    }

    fn branch_button<S: 'static>(&self) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let (id, on_action) = (self.id, self.on_action.clone());
        self.header_button("branch", "Branch from here")
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, TimelineAction::Branch(id), tx))
            .child(boxxy_gpa::icon_el(
                "boxxy-git-branch-symbolic",
                16.0,
                self.tok.window_fg,
            ))
            .group_opacity(0.0, 0.75)
    }

    fn header_button(&self, name: &str, label: &str) -> El {
        el().key(format!("{}-{name}", self.id.key()))
            .role("button")
            .label(label)
            .help(label)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .size(28.0, 28.0)
            .radius(14.0)
            .center()
            .hover_fill(self.tok.window_fg.alpha(0.08))
    }

    fn copy_button<S: 'static>(&self) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let copied = self.timeline.copied.shows(self.id);
        let (id, on_action) = (self.id, self.on_action.clone());
        let button = self
            .header_button("copy", "Copy prompt and response")
            .label(if copied {
                "Copied"
            } else {
                "Copy prompt and response"
            })
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, TimelineAction::Copy(id), tx))
            .child(boxxy_gpa::icon_el(
                if copied {
                    "boxxy-object-select-symbolic"
                } else {
                    "boxxy-edit-copy-symbolic"
                },
                16.0,
                if copied {
                    self.tok.success_text
                } else {
                    self.tok.window_fg
                },
            ));
        if copied {
            button
        } else {
            button.group_opacity(0.0, 0.75)
        }
    }

    /// A line that opens or closes part of the row. The row keeps its place on screen.
    pub(crate) fn toggle<S: 'static>(&self, part: Disclosure, label: &str) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let (id, on_action) = (self.id, self.on_action.clone());
        row()
            .key(disclosure_key(id, part))
            .role("button")
            .label(label)
            .expanded(self.timeline.is_open(id, part))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .pl(2.0)
            .pr(6.0)
            .py(1.0)
            // Steps are only 2 pt apart.
            .hit_slop_xy(0.0, 2.0)
            .gap(6.0)
            .max_w_full()
            .self_start()
            .items_center()
            .radius(5.0)
            .hover_fill(self.tok.window_fg.alpha(0.06))
            .on_press(move |s: &mut S, tx: &mut Tx| {
                tx.keep_on_screen(id.key());
                on_action(s, TimelineAction::Toggle(id, part), tx);
            })
    }

    pub(crate) fn viewer<S: 'static>(&self, part: ViewerPart) -> Option<El>
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        self.viewer_with_width(part, self.body_width())
    }

    pub(crate) fn viewer_with_width<S: 'static>(&self, part: ViewerPart, width: f32) -> Option<El>
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let viewer = self.timeline.viewer(self.id, part)?;
        (!viewer.blocks.is_empty()).then(|| self.viewer_view(&viewer, part, width))
    }

    pub(crate) fn viewer_view<S: 'static>(
        &self,
        viewer: &boxxy_viewer::StructuredViewerState,
        part: ViewerPart,
        width: f32,
    ) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let (id, on_action) = (self.id, self.on_action.clone());
        let body = structured_viewer_view(viewer, width, self.kit, move |s: &mut S, action, tx| {
            tx.keep_on_screen(id.key());
            on_action(s, TimelineAction::Viewer(id, part, action), tx);
        });
        el().key(format!("viewer-{part:?}")).w_full().child(body)
    }
}

#[must_use]
pub(crate) fn disclosure_key(id: RowId, part: Disclosure) -> String {
    match part {
        Disclosure::Trace => format!("{}-trace", id.key()),
        Disclosure::Step(at) => format!("{}-step-{at}", id.key()),
        Disclosure::Group(at) => format!("{}-group-{at}", id.key()),
        Disclosure::Prompt => format!("{}-prompt", id.key()),
    }
}

fn working_dots(color: Color) -> El {
    let mut dots = row()
        .key("claw-working-dots")
        .gap(3.0)
        .px(2.0)
        .items_center();
    for i in 0..3 {
        dots = dots.child(
            el().size(5.0, 5.0)
                .radius(2.5)
                .fill(color)
                .looping(LoopSpec::opacity(1.25, 0.2 * f64::from(i), 0.25, 1.0)),
        );
    }
    dots
}
