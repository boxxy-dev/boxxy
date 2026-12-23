//! A character's turn, while it runs and after.

use boxxy_claw_protocol::{PersistentClawRow, TurnTraceItem};
use boxxy_themes::type_scale;
use rune::{El, Tx, text};

use super::rows::{Header, RowCx};
use super::{LiveTurnState, TimelineAction, ViewerPart};
use crate::character_style::{Speaker, resolve_speaker};

impl<F> RowCx<'_, F> {
    pub(super) fn agent(&self, data: &PersistentClawRow) -> Speaker {
        resolve_speaker(data.character_id(), data.agent_name()).unwrap_or_else(Speaker::unknown)
    }

    pub(super) fn live<S: 'static>(&self, live: &LiveTurnState) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let speaker = resolve_speaker(Some(&live.character_id), Some(&live.agent_name))
            .unwrap_or_else(Speaker::unknown);
        let status = match &live.active_status {
            Some(status) => Some(status.as_str()),
            None => live.working.then_some("Thinking…"),
        };
        let header = Header {
            working: live.working,
            ..Header::default()
        };
        self.frame(&speaker, header, self.agent_body(&live.trace, status))
    }

    /// The steps, an edit waiting for approval, then the answer.
    pub(super) fn agent_body<S: 'static>(
        &self,
        trace: &[TurnTraceItem],
        status: Option<&str>,
    ) -> Vec<El>
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        self.trace(trace, status)
            .into_iter()
            .chain(self.viewer(ViewerPart::PendingDiff))
            .chain(self.viewer(ViewerPart::Body))
            .collect()
    }

    pub(super) fn command_line(&self, command: &str) -> El {
        text(command)
            .w_full()
            .wrap()
            .selectable(true)
            .font(self.tok.scaled(type_scale::BODY.mono()))
            .color(self.tok.window_fg.alpha(0.70))
    }
}
