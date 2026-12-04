use adw::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::BoxxyTabOverview;
use super::OverviewCallbacks;
use super::card::{OverviewTabCard, PinnedOverviewChip};
use crate::widgets::tab_bar::TabDragPayload;

pub(super) fn attach_card_interactions(
    overview: &BoxxyTabOverview,
    card: &OverviewTabCard,
    tab_view: &adw::TabView,
    page: &adw::TabPage,
    callbacks: &OverviewCallbacks,
) {
    setup_card_clicks(overview, card, tab_view, page, callbacks);
    setup_card_drag_source(overview, card, tab_view, page, callbacks);
    setup_card_drop_targets(overview, card, tab_view, page, callbacks);
}

pub(super) fn attach_pinned_interactions(
    overview: &BoxxyTabOverview,
    chip: &PinnedOverviewChip,
    tab_view: &adw::TabView,
    page: &adw::TabPage,
    callbacks: &OverviewCallbacks,
) {
    let click = gtk::GestureClick::new();
    click.set_button(0);
    let middle_armed = Rc::new(RefCell::new(false));

    {
        let ov_weak = overview.downgrade();
        let chip_weak = chip.downgrade();
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        let on_ctx = callbacks.on_context_menu.clone();
        let on_before_sel = callbacks.on_before_select.clone();
        let mid_c = middle_armed.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(ov), Some(chip), Some(tv), Some(p)) = (
                ov_weak.upgrade(),
                chip_weak.upgrade(),
                tv_weak.upgrade(),
                page_weak.upgrade(),
            ) else {
                return;
            };
            if chip.is_point_on_close_button(x, y) {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            let btn = gesture.current_button();
            if btn == gdk::BUTTON_SECONDARY {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                on_ctx(chip.upcast_ref(), &p);
            } else if btn == gdk::BUTTON_MIDDLE {
                *mid_c.borrow_mut() = true;
                gesture.set_state(gtk::EventSequenceState::Claimed);
            } else if btn == gdk::BUTTON_PRIMARY {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if tv.selected_page().as_ref() != Some(&p) {
                    on_before_sel(&p);
                }
                tv.set_selected_page(&p);
                ov.close();
            } else {
                gesture.set_state(gtk::EventSequenceState::Denied);
            }
        });
    }
    {
        let chip_weak = chip.downgrade();
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        click.connect_released(move |gesture, _, x, y| {
            if gesture.current_button() != gdk::BUTTON_MIDDLE {
                return;
            }
            let armed = std::mem::replace(&mut *middle_armed.borrow_mut(), false);
            if !armed {
                return;
            }
            let (Some(chip), Some(tv), Some(p)) =
                (chip_weak.upgrade(), tv_weak.upgrade(), page_weak.upgrade())
            else {
                return;
            };
            if x >= 0.0
                && x <= f64::from(chip.width())
                && y >= 0.0
                && y <= f64::from(chip.height())
            {
                tv.close_page(&p);
            }
        });
    }
    chip.add_controller(click);
}

fn setup_card_clicks(
    overview: &BoxxyTabOverview,
    card: &OverviewTabCard,
    tab_view: &adw::TabView,
    page: &adw::TabPage,
    callbacks: &OverviewCallbacks,
) {
    let click = gtk::GestureClick::new();
    click.set_button(0);
    let primary_armed = Rc::new(RefCell::new(false));
    let middle_armed = Rc::new(RefCell::new(false));

    {
        let card_weak = card.downgrade();
        let on_ctx = callbacks.on_context_menu.clone();
        let page_weak = page.downgrade();
        let prim_c = primary_armed.clone();
        let mid_c = middle_armed.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            *prim_c.borrow_mut() = false;
            *mid_c.borrow_mut() = false;
            let (Some(card), Some(p)) = (card_weak.upgrade(), page_weak.upgrade()) else {
                return;
            };
            if card.is_point_on_close_button(x, y) {
                gesture.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            let btn = gesture.current_button();
            if btn == gdk::BUTTON_SECONDARY {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                on_ctx(card.upcast_ref(), &p);
            } else if btn == gdk::BUTTON_MIDDLE {
                *mid_c.borrow_mut() = true;
                gesture.set_state(gtk::EventSequenceState::Claimed);
            } else if btn == gdk::BUTTON_PRIMARY {
                // Leave unclaimed on press so `DragSource` can take over if the pointer drags.
                *prim_c.borrow_mut() = true;
            } else {
                gesture.set_state(gtk::EventSequenceState::Denied);
            }
        });
    }
    {
        let ov_weak = overview.downgrade();
        let card_weak = card.downgrade();
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        let on_before_sel = callbacks.on_before_select.clone();
        let prim_c = primary_armed;
        let mid_c = middle_armed;
        click.connect_released(move |gesture, _, x, y| {
            let prim = std::mem::replace(&mut *prim_c.borrow_mut(), false);
            let mid = std::mem::replace(&mut *mid_c.borrow_mut(), false);
            let (Some(ov), Some(card), Some(tv), Some(p)) = (
                ov_weak.upgrade(),
                card_weak.upgrade(),
                tv_weak.upgrade(),
                page_weak.upgrade(),
            ) else {
                return;
            };
            if x < 0.0
                || x > f64::from(card.width())
                || y < 0.0
                || y > f64::from(card.height())
                || card.is_point_on_close_button(x, y)
            {
                return;
            }
            let btn = gesture.current_button();
            if btn == gdk::BUTTON_PRIMARY && prim {
                if tv.selected_page().as_ref() != Some(&p) {
                    on_before_sel(&p);
                }
                tv.set_selected_page(&p);
                ov.close();
            } else if btn == gdk::BUTTON_MIDDLE && mid {
                tv.close_page(&p);
            }
        });
    }
    card.add_controller(click);
}

fn setup_card_drag_source(
    overview: &BoxxyTabOverview,
    card: &OverviewTabCard,
    tab_view: &adw::TabView,
    page: &adw::TabPage,
    callbacks: &OverviewCallbacks,
) {
    let drag_src = gtk::DragSource::new();
    drag_src.set_actions(gdk::DragAction::MOVE);

    let active_handled: Rc<RefCell<Option<Arc<AtomicBool>>>> = Rc::new(RefCell::new(None));

    {
        let ov_weak = overview.downgrade();
        let card_weak = card.downgrade();
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        let handled_slot = active_handled.clone();
        drag_src.connect_prepare(move |_, x, y| {
            let (Some(ov), Some(card), Some(tv), Some(p)) = (
                ov_weak.upgrade(),
                card_weak.upgrade(),
                tv_weak.upgrade(),
                page_weak.upgrade(),
            ) else {
                return None;
            };
            if ov.is_search_active()
                || p.is_pinned()
                || (tv.n_pages() - tv.n_pinned_pages()) <= 1
                || card.is_point_on_close_button(x, y)
            {
                return None;
            }

            let handled = Arc::new(AtomicBool::new(false));
            *handled_slot.borrow_mut() = Some(handled.clone());
            let payload = TabDragPayload {
                source_view: tv.downgrade(),
                page: p.downgrade(),
                handled,
            };
            Some(gdk::ContentProvider::new_union(&[
                gdk::ContentProvider::for_value(&payload.to_value()),
                gdk::ContentProvider::for_bytes(
                    "application/x-rootwindow-drop",
                    &glib::Bytes::from_static(b""),
                ),
            ]))
        });
    }

    {
        let card_weak = card.downgrade();
        drag_src.connect_drag_begin(move |src, _| {
            let Some(card) = card_weak.upgrade() else {
                return;
            };
            card.add_css_class("dragging-card");
            let w = card.width() as f32;
            let h = card.height() as f32;
            if w > 1.0 && h > 1.0 {
                let scale = 0.65_f32;
                let wp = gtk::WidgetPaintable::new(Some(&card));
                let snap = gtk::Snapshot::new();
                snap.scale(scale, scale);
                gdk::prelude::PaintableExt::snapshot(&wp, &snap, f64::from(w), f64::from(h));
                if let Some(paintable) = snap.to_paintable(None) {
                    src.set_icon(
                        Some(&paintable),
                        ((w * scale) * 0.5) as i32,
                        ((h * scale) * 0.2) as i32,
                    );
                }
            }
        });
    }

    {
        let card_weak = card.downgrade();
        let handled_slot = active_handled.clone();
        drag_src.connect_drag_end(move |_, _, _| {
            if let Some(card) = card_weak.upgrade() {
                card.remove_css_class("dragging-card");
            }
            *handled_slot.borrow_mut() = None;
        });
    }

    {
        let card_weak = card.downgrade();
        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        let handled_slot = active_handled;
        let on_detach = callbacks.on_detach_to_new_window.clone();
        drag_src.connect_drag_cancel(move |_, _, reason| {
            if let Some(card) = card_weak.upgrade() {
                card.remove_css_class("dragging-card");
            }
            let already_handled = handled_slot
                .borrow()
                .as_ref()
                .is_some_and(|h| h.load(Ordering::SeqCst));
            if !already_handled
                && reason == gdk::DragCancelReason::NoTarget
                && let (Some(tv), Some(p)) = (tv_weak.upgrade(), page_weak.upgrade())
                && (tv.n_pages() - tv.n_pinned_pages()) > 1
            {
                if let Some(ref h) = *handled_slot.borrow() {
                    h.store(true, Ordering::SeqCst);
                }
                let key = p.child().as_ptr() as usize;
                on_detach(key);
                return true;
            }
            false
        });
    }

    card.add_controller(drag_src);
}

fn setup_card_drop_targets(
    overview: &BoxxyTabOverview,
    card: &OverviewTabCard,
    tab_view: &adw::TabView,
    page: &adw::TabPage,
    callbacks: &OverviewCallbacks,
) {
    // 1. Reorder or cross-window transfer when dropping a `TabDragPayload` onto a card.
    let tab_drop = gtk::DropTarget::new(TabDragPayload::static_type(), gdk::DragAction::MOVE);
    tab_drop.set_preload(true);
    {
        let ov_weak = overview.downgrade();
        let target_tv_weak = tab_view.downgrade();
        let target_page_weak = page.downgrade();
        tab_drop.connect_drop(move |_, value, _, _| {
            let Ok(payload) = value.get::<TabDragPayload>() else {
                return false;
            };
            let (Some(ov), Some(src_tv), Some(src_page), Some(target_tv), Some(target_page)) = (
                ov_weak.upgrade(),
                payload.source_view.upgrade(),
                payload.page.upgrade(),
                target_tv_weak.upgrade(),
                target_page_weak.upgrade(),
            ) else {
                return false;
            };
            if ov.is_search_active() || src_page.is_pinned() || target_page.is_pinned() {
                return false;
            }
            payload.handled.store(true, Ordering::SeqCst);
            let dst_pos = target_tv.page_position(&target_page);
            if src_tv == target_tv {
                if src_page != target_page {
                    target_tv.reorder_page(&src_page, dst_pos);
                }
            } else {
                src_tv.transfer_page(&src_page, &target_tv, dst_pos);
                target_tv.set_selected_page(&src_page);
                if let Some(win) = target_tv.root().and_downcast::<gtk::Window>() {
                    win.present();
                }
            }
            true
        });
    }
    card.add_controller(tab_drop);

    // 2. Accept dragged split panes (`PaneDragPayload`) directly onto any overview card.
    let pane_drop = gtk::DropTarget::new(
        boxxy_terminal::PaneDragPayload::static_type(),
        gdk::DragAction::MOVE,
    );
    pane_drop.set_preload(true);
    {
        let ov_weak = overview.downgrade();
        let page_weak = page.downgrade();
        let on_pane_drop = callbacks.on_pane_drop.clone();
        pane_drop.connect_drop(move |_, value, _, _| {
            let Ok(boxxy_terminal::PaneDragPayload(source_pane_id)) =
                value.get::<boxxy_terminal::PaneDragPayload>()
            else {
                return false;
            };
            let (Some(ov), Some(p)) = (ov_weak.upgrade(), page_weak.upgrade()) else {
                return false;
            };
            if p.is_pinned() {
                return false;
            }
            let target_key = p.child().as_ptr() as usize;
            on_pane_drop(source_pane_id, target_key);
            ov.close();
            true
        });
    }
    card.add_controller(pane_drop);
}
