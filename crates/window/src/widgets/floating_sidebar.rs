use adw::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;

const OPEN_ANIM_MS: u32 = 180;
const CLOSE_ANIM_MS: u32 = 130;
const POP_MIN_SCALE: f32 = 0.94;
const CARD_MARGIN_PX: i32 = 12;

type ClosedCallback = Box<dyn Fn()>;

mod imp {
    use super::{CARD_MARGIN_PX, ClosedCallback, POP_MIN_SCALE, adw, glib, gtk};
    use adw::prelude::*;
    use gtk::subclass::prelude::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct FloatingSidebar {
        pub card: RefCell<Option<gtk::Widget>>,
        pub is_open: Cell<bool>,
        pub anim_progress: Cell<f64>,
        pub transition_anim: RefCell<Option<adw::TimedAnimation>>,
        pub on_closed: RefCell<Option<ClosedCallback>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FloatingSidebar {
        const NAME: &'static str = "BoxxyFloatingSidebar";
        type Type = super::FloatingSidebar;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("floatingsidebar");
        }
    }

    impl ObjectImpl for FloatingSidebar {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.add_css_class("floating-sidebar-backdrop");
            obj.set_halign(gtk::Align::Fill);
            obj.set_valign(gtk::Align::Fill);
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_visible(false);
            obj.set_can_target(false);

            // Dismiss when clicking anywhere outside the inset card bounds.
            let dismiss_click = gtk::GestureClick::new();
            dismiss_click.set_button(0);
            dismiss_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let host_weak = obj.downgrade();
            dismiss_click.connect_pressed(move |gesture, _, x, y| {
                let Some(host) = host_weak.upgrade() else {
                    return;
                };
                if !host.is_open() {
                    return;
                }
                let pt = gtk::graphene::Point::new(x as f32, y as f32);
                let inside_card = host
                    .imp()
                    .card
                    .borrow()
                    .as_ref()
                    .and_then(|c| c.compute_bounds(&host))
                    .is_some_and(|b| b.contains_point(&pt));
                if !inside_card {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    host.close();
                }
            });
            obj.add_controller(dismiss_click);

            // Bubble-phase Escape dismissal when focus resides inside the card.
            let esc_ctrl = gtk::EventControllerKey::new();
            esc_ctrl.set_propagation_phase(gtk::PropagationPhase::Bubble);
            let host_esc = obj.downgrade();
            esc_ctrl.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gtk::gdk::Key::Escape
                    && let Some(host) = host_esc.upgrade()
                    && host.is_open()
                {
                    host.close();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            obj.add_controller(esc_ctrl);
        }

        fn dispose(&self) {
            if let Some(anim) = self.transition_anim.borrow_mut().take() {
                anim.pause();
            }
            if let Some(card) = self.card.borrow_mut().take() {
                card.unparent();
            }
        }
    }

    impl WidgetImpl for FloatingSidebar {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(ref card) = *self.card.borrow() else {
                return (0, 0, -1, -1);
            };
            if !card.should_layout() {
                return (0, 0, -1, -1);
            }
            let margin = CARD_MARGIN_PX * 2;
            let inner_for = if for_size >= 0 {
                (for_size - margin).max(0)
            } else {
                -1
            };
            let (min_s, nat_s, _, _) = card.measure(orientation, inner_for);
            if orientation == gtk::Orientation::Horizontal {
                // Report `min_s` as natural width too so unwrapped labels inside `AdwViewStack`
                // never inflate the parent `GtkOverlay` or window's natural horizontal width.
                (min_s + margin, min_s + margin, -1, -1)
            } else {
                (min_s + margin, nat_s + margin, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(ref card) = *self.card.borrow() else {
                return;
            };
            if !card.should_layout() {
                return;
            }
            let avail_w = (width - CARD_MARGIN_PX * 2).max(0);
            let avail_h = (height - CARD_MARGIN_PX * 2).max(0);

            // Match normal docked `AdwOverlaySplitView` sidebar width (`max(clamp(0.25 * W, 180, 280), min_w)`),
            // where `min_w` comes from `sidebar_toolbar.width_request` (`Settings.ai_chat_width`, default 400px)
            // rather than `AdwViewStack`'s unconstrained natural text width.
            let (card_min_w, _, _, _) = card.measure(gtk::Orientation::Horizontal, -1);
            let split_pref_w = ((f64::from(width) * 0.25).round() as i32).clamp(180, 280);
            let card_w = split_pref_w.max(card_min_w).min(avail_w).max(card_min_w);

            let (card_min_h, _, _, _) = card.measure(gtk::Orientation::Vertical, card_w);
            let card_h = avail_h.max(card_min_h);

            card.size_allocate(
                &gtk::Allocation::new(CARD_MARGIN_PX, CARD_MARGIN_PX, card_w, card_h),
                baseline,
            );
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let p = self.anim_progress.get().clamp(0.0, 1.0) as f32;
            if p <= 0.001 {
                return;
            }
            let Some(ref card) = *self.card.borrow() else {
                return;
            };
            if !card.should_layout() || card.width() <= 0 || card.height() <= 0 {
                return;
            }
            let obj = self.obj();

            // At rest (`p == 1.0`), snapshot the card directly with zero intermediate
            // opacity or transform nodes so text subpixel rendering stays razor-sharp.
            if p >= 0.999 {
                obj.snapshot_child(card, snapshot);
                return;
            }

            // Dialog-style pop + fade anchored on the card's center (zero backdrop scrim).
            let (cx, cy) = card.compute_bounds(&*obj).map_or_else(
                || {
                    let fallback_x = f32::from(CARD_MARGIN_PX as i16) + 200.0;
                    (fallback_x, obj.height() as f32 * 0.5)
                },
                |b| (b.x() + b.width() * 0.5, b.y() + b.height() * 0.5),
            );
            let scale = POP_MIN_SCALE + (1.0 - POP_MIN_SCALE) * p;

            snapshot.push_opacity(f64::from(p));
            snapshot.save();
            snapshot.translate(&gtk::graphene::Point::new(cx, cy));
            snapshot.scale(scale, scale);
            snapshot.translate(&gtk::graphene::Point::new(-cx, -cy));
            obj.snapshot_child(card, snapshot);
            snapshot.restore();
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct FloatingSidebar(ObjectSubclass<imp::FloatingSidebar>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for FloatingSidebar {
    fn default() -> Self {
        Self::new()
    }
}

impl FloatingSidebar {
    #[must_use]
    pub fn new() -> Self {
        glib::Object::builder().build()
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.imp().is_open.get()
    }

    #[must_use]
    pub fn has_card(&self) -> bool {
        self.imp().card.borrow().is_some()
    }

    pub fn set_on_closed<F: Fn() + 'static>(&self, cb: F) {
        *self.imp().on_closed.borrow_mut() = Some(Box::new(cb));
    }

    /// Reparents `card` (the window's `sidebar_overlay`) into this floating layer,
    /// positioned with `12px` inset margins and normal-mode docked sidebar width.
    pub fn set_card(&self, card: Option<&impl IsA<gtk::Widget>>) {
        self.close_immediate();
        let imp = self.imp();
        if let Some(old) = imp.card.borrow_mut().take() {
            old.unparent();
        }
        if let Some(new_card) = card {
            let w = new_card.as_ref();
            w.set_parent(self);
            *imp.card.borrow_mut() = Some(w.clone());
        }
        self.queue_resize();
    }

    /// Detaches and returns the hosted `sidebar_overlay` so it can dock cleanly back
    /// into `AdwOverlaySplitView`.
    pub fn take_card(&self) -> Option<gtk::Widget> {
        self.close_immediate();
        let card = self.imp().card.borrow_mut().take()?;
        card.unparent();
        self.queue_resize();
        Some(card)
    }

    pub fn open(&self) {
        if self.is_open() {
            return;
        }
        let imp = self.imp();
        let Some(card) = imp.card.borrow().clone() else {
            return;
        };

        imp.is_open.set(true);
        if let Some(prev) = imp.transition_anim.borrow_mut().take() {
            prev.pause();
        }

        card.set_visible(true);
        self.set_can_target(true);
        self.set_visible(true);
        self.queue_resize();

        if self.settings().is_gtk_enable_animations() {
            let start_p = imp.anim_progress.get().clamp(0.0, 1.0);
            let host_weak = self.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |val| {
                if let Some(host) = host_weak.upgrade() {
                    host.imp().anim_progress.set(val);
                    host.queue_draw();
                }
            });
            let anim = adw::TimedAnimation::builder()
                .widget(self)
                .value_from(start_p)
                .value_to(1.0)
                .duration(OPEN_ANIM_MS)
                .easing(adw::Easing::EaseOutQuint)
                .target(&target)
                .build();
            *imp.transition_anim.borrow_mut() = Some(anim.clone());
            anim.play();
        } else {
            imp.anim_progress.set(1.0);
            self.queue_draw();
        }

        if card.root().is_some() {
            let _ = card.child_focus(gtk::DirectionType::TabForward);
        }
    }

    pub fn close(&self) {
        let imp = self.imp();
        if !imp.is_open.replace(false) {
            return;
        }
        if let Some(prev) = imp.transition_anim.borrow_mut().take() {
            prev.pause();
        }

        // Release pointer hit-testing immediately so clicks/typing reach the terminal
        // with 0ms latency while the card plays its pop-out animation.
        self.set_can_target(false);

        if self.settings().is_gtk_enable_animations() && self.is_mapped() {
            let start_p = imp.anim_progress.get().clamp(0.0, 1.0);
            let host_tick = self.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |val| {
                if let Some(host) = host_tick.upgrade() {
                    host.imp().anim_progress.set(val);
                    host.queue_draw();
                }
            });
            let anim = adw::TimedAnimation::builder()
                .widget(self)
                .value_from(start_p)
                .value_to(0.0)
                .duration(CLOSE_ANIM_MS)
                .easing(adw::Easing::EaseOutCubic)
                .target(&target)
                .build();
            let host_done = self.downgrade();
            anim.connect_done(move |_| {
                if let Some(host) = host_done.upgrade()
                    && !host.is_open()
                {
                    host.imp().anim_progress.set(0.0);
                    if let Some(ref c) = *host.imp().card.borrow() {
                        c.set_visible(false);
                    }
                    host.set_visible(false);
                }
            });
            *imp.transition_anim.borrow_mut() = Some(anim.clone());
            anim.play();
        } else {
            imp.anim_progress.set(0.0);
            if let Some(ref c) = *imp.card.borrow() {
                c.set_visible(false);
            }
            self.set_visible(false);
        }

        if let Some(ref cb) = *imp.on_closed.borrow() {
            cb();
        }
    }

    /// Synchronously hides the floating sidebar without firing `on_closed` or running
    /// an exit animation (used when switching `hide_headerbar` modes).
    pub fn close_immediate(&self) {
        let imp = self.imp();
        imp.is_open.set(false);
        if let Some(prev) = imp.transition_anim.borrow_mut().take() {
            prev.pause();
        }
        imp.anim_progress.set(0.0);
        self.set_can_target(false);
        if let Some(ref c) = *imp.card.borrow() {
            c.set_visible(false);
        }
        self.set_visible(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn floating_sidebar_attaches_detaches_and_renders_pop_animation_without_backdrop() {
        let _ = adw::init();
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }

        let host = FloatingSidebar::new();
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.set_width_request(400);
        // Simulate a wide unwrapped label inside `AdwViewStack` whose natural width (680px)
        // exceeds `sidebar_toolbar.width_request` (400px): `FloatingSidebar` must still
        // allocate normal-mode docked width (400px) rather than natural width!
        let wide_lbl = gtk::Label::builder()
            .label("A long unwrapped past session summary line inside the sidebar view stack that has a wide natural size")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        card.append(&wide_lbl);

        let win = gtk::Window::builder()
            .default_width(1200)
            .default_height(700)
            .child(&host)
            .build();
        win.set_visible(true);

        host.set_card(Some(&card));
        assert!(host.has_card());

        host.open();
        assert!(host.is_open());
        assert!(host.is_visible());
        assert!(host.can_target());

        let (_, nat_h, _, _) = host.measure(gtk::Orientation::Vertical, 1200);
        host.allocate(1200, nat_h.max(700), -1, None);

        let card_bounds = card.compute_bounds(&host).expect("allocated card bounds");
        assert_eq!(card_bounds.x() as i32, CARD_MARGIN_PX);
        assert_eq!(card_bounds.y() as i32, CARD_MARGIN_PX);
        assert_eq!(
            card_bounds.width() as i32,
            400,
            "FloatingSidebar must match normal docked sidebar width (400px), not natural text width"
        );

        // Mid-transition (`p = 0.5`): emits a single OpacityNode wrapping TransformNode (no scrim node).
        host.imp().anim_progress.set(0.5);
        let snap_mid = gtk::Snapshot::new();
        host.imp().snapshot(&snap_mid);
        let node = snap_mid.to_node().expect("mid-transition render node");
        assert!(
            node.downcast_ref::<gtk::gsk::OpacityNode>().is_some(),
            "expected OpacityNode during pop-in, got {:?}",
            node.node_type()
        );

        host.close();
        assert!(!host.is_open());
        assert!(!host.can_target());
        assert!(!host.is_visible());

        let detached = host.take_card().expect("detached card");
        assert!(detached.parent().is_none());

        win.destroy();
    }
}
