//! Prompts waiting for the current turn to finish.

use boxxy_themes::type_scale;
use rune::{Color, Cursor, El, Tx, el, row, text};
use uuid::Uuid;

use super::rows::{Header, RowCx};
use super::{QueuedPromptRow, QueuedRowStatus, TimelineAction};

/// `position` counts from 1.
fn badge_label(paused: bool, position: usize, total: usize) -> String {
    let state = if paused { "Paused" } else { "Queued" };
    if total > 1 {
        format!("{state} #{position}")
    } else {
        state.to_string()
    }
}

impl<F> RowCx<'_, F> {
    pub(super) fn queued<S: 'static>(
        &self,
        item: &QueuedPromptRow,
        position: usize,
        total: usize,
    ) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let tok = &self.tok;
        let paused = item.status == QueuedRowStatus::Paused;
        let (fill, color, help) = if paused {
            (
                tok.warning_bg.alpha(0.16),
                tok.warning_text,
                "Turn was interrupted — click Send to run this message",
            )
        } else {
            (
                tok.window_fg.alpha(0.08),
                tok.window_fg.alpha(0.78),
                "Queued — runs automatically right after the current turn finishes",
            )
        };
        let badge = el()
            .px(7.0)
            .py(1.0)
            .radius(999.0)
            .fill(fill)
            .help(help)
            .child(
                text(badge_label(paused, position, total))
                    .font(tok.scaled(type_scale::em(0.85, 600.0)))
                    .color(color),
            );

        let quiet = tok.window_fg.alpha(0.70);
        let mut controls = row()
            .key(format!("queued-{}", item.id))
            .gap(4.0)
            .items_center()
            .child(badge);
        if paused {
            controls = controls.child(self.dot()).child(self.queue_button(
                "send",
                "Send",
                "Run this queued message now",
                tok.accent,
                item.id,
                TimelineAction::SendQueued,
            ));
        }
        controls = controls
            .child(self.dot())
            .child(self.queue_button(
                "edit",
                "Edit",
                "Move back into input bar for editing",
                quiet,
                item.id,
                TimelineAction::EditQueued,
            ))
            .child(self.dot())
            .child(self.queue_button(
                "cancel",
                "Cancel",
                "Cancel queued message",
                quiet,
                item.id,
                TimelineAction::CancelQueued,
            ));
        let header = Header {
            extra: Some(controls),
            dimmed: true,
            ..Header::default()
        };
        let body = self.user_body(&item.text, &item.images, &item.text_attachments);
        self.frame(&self.user(), header, body)
    }

    fn dot(&self) -> El {
        text("·")
            .font(self.tok.scaled(type_scale::em(0.85, 400.0)))
            .color(self.tok.window_fg.alpha(0.45))
    }

    fn queue_button<S: 'static>(
        &self,
        name: &str,
        label: &'static str,
        help: &'static str,
        color: Color,
        id: Uuid,
        action: fn(Uuid) -> TimelineAction,
    ) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let on_action = self.on_action.clone();
        el().key(format!("q-{name}-{id}"))
            .role("button")
            .label(label)
            .help(help)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .px(5.0)
            .py(1.0)
            .hit_slop_xy(2.0, 4.0)
            .radius(5.0)
            .hover_fill(color.alpha(0.12))
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action(id), tx))
            .child(
                text(label)
                    .font(self.tok.scaled(type_scale::em(0.85, 600.0)))
                    .color(color),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_number_prompts_only_when_there_are_several() {
        assert_eq!(badge_label(false, 1, 1), "Queued");
        assert_eq!(badge_label(false, 2, 3), "Queued #2");
        assert_eq!(badge_label(true, 1, 1), "Paused");
        assert_eq!(badge_label(true, 1, 2), "Paused #1");
    }
}
