//! Virtualized conversation timeline (`El::virtual_rows`): finished rows, the live turn, then the
//! prompts waiting in the queue.

mod agent_row;
pub(crate) mod copy;
mod follow;
mod queue;
mod rows;
mod state;
mod typing;
mod user_row;

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use boxxy_claw_protocol::characters::CHARACTER_CACHE;
use boxxy_themes::{BoxxyChrome, boxxy_tokens, kit_with_text_scale};
use boxxy_viewer::code_blocks_policy_generation;
use boxxy_viewer::media::media_revision;
use rune::{El, GrowthSpec, ScrollSpec, Tx, col, el, memo};
use rune_kit::Kit;

pub use copy::format_exchange_for_copy;
pub use follow::timeline_scroll_key;
pub(crate) use state::CommandStatus;
pub use state::{
    ConversationTimelineState, Disclosure, LiveTurnState, QueuedPromptRow, QueuedRowStatus, RowId,
    TimelineAction, TimelineEffect, TimelineRow, ViewerPart,
};
pub(crate) use typing::Typing;

use crate::character_style::character_images_revision;
pub(crate) use rows::RowCx;

const ESTIMATED_ROW_HEIGHT: f32 = 72.0;

/// Everything outside the timeline that its rows are drawn from.
fn surroundings_stamp(width: f32, text_scale: f32, kit: &Kit) -> u64 {
    let tok = boxxy_tokens(kit);
    let mut h = DefaultHasher::new();
    width.to_bits().hash(&mut h);
    text_scale.to_bits().hash(&mut h);
    tok.theme_id.hash(&mut h);
    for c in [tok.accent, tok.window_bg, tok.window_fg, tok.card_bg] {
        [c.r, c.g, c.b, c.a].map(f32::to_bits).hash(&mut h);
    }
    code_blocks_policy_generation().hash(&mut h);
    (Arc::as_ptr(&CHARACTER_CACHE.load()) as usize).hash(&mut h);
    character_images_revision().hash(&mut h);
    media_revision().hash(&mut h);
    h.finish()
}

/// Renders conversation `id` using Rune's native `El::virtual_rows`, so long histories build only
/// visible rows + overscan. `text_scale` is the drawer's own zoom.
#[must_use]
pub fn virtual_conversation_view<S: 'static>(
    id: &str,
    timeline: &Rc<ConversationTimelineState>,
    avail_width: f32,
    text_scale: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
) -> El {
    let stamp = surroundings_stamp(avail_width, text_scale, kit);
    let kit = kit_with_text_scale(kit, text_scale);
    let tok = boxxy_tokens(&kit).into_owned();
    let scroll_key = timeline_scroll_key(id);
    let key_rows = Rc::clone(timeline);
    let build_rows = Rc::clone(timeline);
    let on_far = on_action.clone();
    let on_row = on_action;

    let list = col()
        .key("claw-virtual-timeline")
        .w_full()
        .selection_group(true)
        .growth(GrowthSpec::default())
        .virtual_rows_version((timeline.version, stamp))
        .virtual_rows::<S>(
            timeline.total_virtual_rows(),
            ESTIMATED_ROW_HEIGHT,
            move |_: &S, idx| {
                Cow::Owned(row_at(&key_rows, idx).map_or_else(String::new, RowId::key))
            },
            move |_: &S, idx| build_row(&build_rows, idx, stamp, avail_width, &kit, on_row.clone()),
        );

    let mut root = el().w_full().grow(1.0).min_h(0.0).child(
        col()
            .key(scroll_key.clone())
            .w_full()
            .h_full()
            .min_h(0.0)
            .py(8.0)
            .scroll(ScrollSpec { stick_bottom: true })
            .on_far_from_bottom_if(follow::FAR_POINTS, None, move |s: &mut S, far| {
                on_far(s, TimelineAction::FarFromEnd(far), &mut Tx::default());
                true
            })
            .child(list)
            .boxxy_scroll_bar(&tok),
    );
    if timeline.far_from_end {
        root = root.child(follow::jump_to_latest::<S>(scroll_key, &tok));
    }
    root
}

fn row_at(timeline: &ConversationTimelineState, idx: usize) -> Option<RowId> {
    let settled = timeline.settled();
    if let Some(row) = settled.get(idx) {
        return Some(row.id);
    }
    let rest = idx - settled.len();
    if timeline.live_turn.active && rest == 0 {
        return Some(timeline.live_turn.row);
    }
    let queued = rest - usize::from(timeline.live_turn.active);
    timeline.queued_prompts.get(queued).map(|q| q.row)
}

fn build_row<S: 'static>(
    timeline: &Rc<ConversationTimelineState>,
    idx: usize,
    stamp: u64,
    width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
) -> El {
    let cx = |id| RowCx {
        timeline,
        id,
        width,
        kit,
        tok: boxxy_tokens(kit),
        on_action: on_action.clone(),
    };
    let settled = timeline.settled();
    if let Some(row) = settled.get(idx) {
        let version = (stamp, timeline.touches(row.id), &timeline.user);
        return memo(row.id.key(), version, || cx(row.id).settled(&row.data));
    }
    let rest = idx - settled.len();
    if timeline.live_turn.active && rest == 0 {
        return cx(timeline.live_turn.row).live(&timeline.live_turn);
    }
    let queued = rest - usize::from(timeline.live_turn.active);
    match timeline.queued_prompts.get(queued) {
        Some(q) => cx(q.row).queued(q, queued + 1, timeline.queued_prompts.len()),
        None => el(),
    }
}
