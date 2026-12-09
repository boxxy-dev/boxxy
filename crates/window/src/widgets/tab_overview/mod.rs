mod card;
mod dnd;
pub mod thumbnail;

pub use card::{OverviewTabCard, PinnedOverviewChip, shorten_home_path};

use adw::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const OPEN_ANIM_MS: u32 = 230;
const CLOSE_ANIM_MS: u32 = 180;
const ZOOM_DELTA: f32 = 0.16;

const CARD_WIDTH_PAIR: i32 = 340;
const CARD_WIDTH_TRIPLE: i32 = 296;
const CARD_WIDTH_GRID: i32 = 256;

pub(super) type ContextMenuCallback = Rc<dyn Fn(&gtk::Widget, &adw::TabPage)>;
pub(super) type PaneDropCallback = Rc<dyn Fn(String, usize)>;
pub(super) type DetachTabCallback = Rc<dyn Fn(usize)>;
pub(super) type BeforeSelectCallback = Rc<dyn Fn(&adw::TabPage)>;
pub(super) type ClosedCallback = Rc<dyn Fn()>;

#[derive(Clone)]
pub(super) struct OverviewCallbacks {
    pub on_context_menu: ContextMenuCallback,
    pub on_pane_drop: PaneDropCallback,
    pub on_detach_to_new_window: DetachTabCallback,
    pub on_before_select: BeforeSelectCallback,
}

mod imp {
    use super::*;

    pub struct BoxxyTabOverview {
        pub backdrop: gtk::Box,
        pub header_chrome: gtk::Box,
        pub search_btn: gtk::ToggleButton,
        pub title_label: gtk::Label,
        pub detached_btn: gtk::Button,
        pub detached_count_lbl: gtk::Label,
        pub search_revealer: gtk::Revealer,
        pub search_entry: gtk::SearchEntry,
        pub pinned_box: gtk::Box,
        pub body_stack: gtk::Stack,
        pub scrolled: gtk::ScrolledWindow,
        pub flow_box: gtk::FlowBox,
        pub empty_status: adw::StatusPage,
        pub new_tab_btn: gtk::Button,
        pub is_open: Cell<bool>,
        pub anim_progress: Cell<f64>,
        pub suppress_search_signal: Cell<bool>,
        pub transition_anim: RefCell<Option<adw::TimedAnimation>>,
        pub focal_card: RefCell<Option<glib::WeakRef<OverviewTabCard>>>,
        pub tab_view: RefCell<Option<adw::TabView>>,
        pub view_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub cards: RefCell<HashMap<adw::TabPage, (gtk::FlowBoxChild, OverviewTabCard)>>,
        pub pinned_chips: RefCell<HashMap<adw::TabPage, PinnedOverviewChip>>,
        pub on_context_menu: RefCell<Option<ContextMenuCallback>>,
        pub on_pane_drop: RefCell<Option<PaneDropCallback>>,
        pub on_detach_to_new_window: RefCell<Option<DetachTabCallback>>,
        pub on_before_select: RefCell<Option<BeforeSelectCallback>>,
        pub on_closed: RefCell<Option<ClosedCallback>>,
    }

    impl Default for BoxxyTabOverview {
        fn default() -> Self {
            Self {
                backdrop: gtk::Box::new(gtk::Orientation::Vertical, 0),
                header_chrome: gtk::Box::new(gtk::Orientation::Vertical, 0),
                search_btn: gtk::ToggleButton::new(),
                title_label: gtk::Label::new(Some("1 Tab")),
                detached_btn: gtk::Button::new(),
                detached_count_lbl: gtk::Label::new(Some("0")),
                search_revealer: gtk::Revealer::new(),
                search_entry: gtk::SearchEntry::new(),
                pinned_box: gtk::Box::new(gtk::Orientation::Horizontal, 6),
                body_stack: gtk::Stack::new(),
                scrolled: gtk::ScrolledWindow::new(),
                flow_box: gtk::FlowBox::new(),
                empty_status: adw::StatusPage::new(),
                new_tab_btn: gtk::Button::new(),
                is_open: Cell::new(false),
                anim_progress: Cell::new(0.0),
                suppress_search_signal: Cell::new(false),
                transition_anim: RefCell::new(None),
                focal_card: RefCell::new(None),
                tab_view: RefCell::new(None),
                view_handlers: RefCell::new(Vec::new()),
                cards: RefCell::new(HashMap::new()),
                pinned_chips: RefCell::new(HashMap::new()),
                on_context_menu: RefCell::new(None),
                on_pane_drop: RefCell::new(None),
                on_detach_to_new_window: RefCell::new(None),
                on_before_select: RefCell::new(None),
                on_closed: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BoxxyTabOverview {
        const NAME: &'static str = "BoxxyTabOverview";
        type Type = super::BoxxyTabOverview;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("taboverview");
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for BoxxyTabOverview {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.add_css_class("boxxy-tab-overview");
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_visible(false);

            // 1. Full-bleed backdrop surface (theme-colored in CSS, faded smoothly in `snapshot`)
            self.backdrop.add_css_class("overview-backdrop");
            self.backdrop.set_can_target(false);

            // 2. Seamless chromeless `AdwHeaderBar` top strip sharing `.content-header`
            //    geometry so button and window-control coordinates stay pixel-identical
            //    to the main terminal headerbar across themes and WM button layouts
            //    (while remaining visible in `#110` headerless mode with no background/divider).
            self.header_chrome.add_css_class("overview-header-chrome");

            let top_bar = adw::HeaderBar::new();
            top_bar.add_css_class("flat");
            top_bar.add_css_class("content-header");
            top_bar.add_css_class("overview-top-bar");

            self.search_btn.set_icon_name("boxxy-edit-find-symbolic");
            self.search_btn.set_css_classes(&[
                "image-button",
                "overview-top-btn",
                "overview-search-toggle",
            ]);
            self.search_btn.set_valign(gtk::Align::Center);
            self.search_btn.set_tooltip_text(Some("Search Tabs"));
            self.search_btn.set_focus_on_click(false);
            {
                let ov_weak = obj.downgrade();
                self.search_btn.connect_toggled(move |btn| {
                    let Some(ov) = ov_weak.upgrade() else {
                        return;
                    };
                    let imp = ov.imp();
                    if imp.suppress_search_signal.get() {
                        return;
                    }
                    if btn.is_active() {
                        imp.search_revealer.set_reveal_child(true);
                        let _ = imp.search_entry.grab_focus();
                    } else {
                        imp.suppress_search_signal.set(true);
                        imp.search_entry.set_text("");
                        imp.suppress_search_signal.set(false);
                        imp.search_revealer.set_reveal_child(false);
                        ov.apply_search_filter();
                        ov.focus_selected_or_search();
                    }
                });
            }
            top_bar.pack_start(&self.search_btn);

            self.title_label.set_valign(gtk::Align::Center);
            self.title_label
                .set_css_classes(&["overview-title-label", "heading"]);
            top_bar.set_title_widget(Some(&self.title_label));

            let badge_content = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            badge_content.set_valign(gtk::Align::Center);
            let badge_icon = gtk::Image::builder()
                .icon_name("utilities-terminal-symbolic")
                .pixel_size(13)
                .valign(gtk::Align::Center)
                .build();
            self.detached_count_lbl.set_valign(gtk::Align::Center);
            self.detached_count_lbl
                .set_css_classes(&["monospace", "detached-shells-count"]);
            badge_content.append(&badge_icon);
            badge_content.append(&self.detached_count_lbl);

            self.detached_btn.set_child(Some(&badge_content));
            self.detached_btn
                .set_css_classes(&["flat", "detached-shells-pill"]);
            self.detached_btn.set_valign(gtk::Align::Center);
            self.detached_btn.set_focus_on_click(false);
            self.detached_btn.set_tooltip_text(Some("Background Shells"));
            self.detached_btn
                .set_action_name(Some("win.detached-sessions"));
            self.detached_btn.set_visible(false);
            self.detached_btn.set_cursor_from_name(Some("pointer"));
            top_bar.pack_end(&self.detached_btn);

            if let Some(tag_text) = boxxy_sys_utils::dev_header_tag() {
                let tooltip = format!(
                    "Isolated development instance ({})",
                    boxxy_sys_utils::get_config_dir().display()
                );
                let dev_tag = gtk::Label::builder()
                    .label(&tag_text)
                    .valign(gtk::Align::Center)
                    .css_classes(["monospace", "dev-mode-tag"])
                    .tooltip_text(&tooltip)
                    .build();
                top_bar.pack_end(&dev_tag);
            }

            self.header_chrome.append(&top_bar);

            // Centered Search bar inside the overview body (slides open on `🔍`, `Ctrl+F`, or typing)
            self.search_entry
                .set_placeholder_text(Some("Search tabs, folders, apps, or characters…"));
            self.search_entry.set_hexpand(true);
            self.search_entry.add_css_class("overview-search-entry");
            {
                let ov_weak = obj.downgrade();
                gtk::prelude::EditableExt::connect_changed(&self.search_entry, move |entry| {
                    let Some(ov) = ov_weak.upgrade() else {
                        return;
                    };
                    let imp = ov.imp();
                    if imp.suppress_search_signal.get() {
                        return;
                    }
                    if !entry.text().is_empty() && !imp.search_revealer.reveals_child() {
                        imp.suppress_search_signal.set(true);
                        imp.search_btn.set_active(true);
                        imp.suppress_search_signal.set(false);
                        imp.search_revealer.set_reveal_child(true);
                    }
                    ov.apply_search_filter();
                });
            }

            let search_clamp = adw::Clamp::builder()
                .maximum_size(400)
                .tightening_threshold(300)
                .margin_top(2)
                .margin_bottom(8)
                .margin_start(24)
                .margin_end(24)
                .child(&self.search_entry)
                .build();

            self.search_revealer
                .set_transition_type(gtk::RevealerTransitionType::SlideDown);
            self.search_revealer.set_transition_duration(170);
            self.search_revealer.set_reveal_child(false);
            self.search_revealer.set_child(Some(&search_clamp));
            self.header_chrome.append(&self.search_revealer);

            self.pinned_box.set_halign(gtk::Align::Center);
            self.pinned_box.set_valign(gtk::Align::Center);
            self.pinned_box.set_margin_top(2);
            self.pinned_box.set_margin_bottom(6);
            self.pinned_box.set_visible(false);
            self.header_chrome.append(&self.pinned_box);

            // 3. Centered adaptive card grid (`FlowBox`)
            self.flow_box.set_selection_mode(gtk::SelectionMode::None);
            self.flow_box.set_homogeneous(true);
            self.flow_box.set_halign(gtk::Align::Center);
            self.flow_box.set_valign(gtk::Align::Start);
            self.flow_box.set_min_children_per_line(1);
            self.flow_box.set_max_children_per_line(4);
            self.flow_box.set_column_spacing(20);
            self.flow_box.set_row_spacing(20);
            self.flow_box.set_margin_top(16);
            self.flow_box.set_margin_bottom(92);
            self.flow_box.set_margin_start(28);
            self.flow_box.set_margin_end(28);
            self.flow_box.add_css_class("overview-flow-grid");

            let clamp = adw::Clamp::builder()
                .maximum_size(1440)
                .tightening_threshold(980)
                .child(&self.flow_box)
                .build();

            self.scrolled
                .set_hscrollbar_policy(gtk::PolicyType::Never);
            self.scrolled
                .set_vscrollbar_policy(gtk::PolicyType::Automatic);
            self.scrolled.set_hexpand(true);
            self.scrolled.set_vexpand(true);
            self.scrolled.set_child(Some(&clamp));

            self.empty_status
                .set_icon_name(Some("boxxy-edit-find-symbolic"));
            self.empty_status.set_title("No Matching Tabs");
            self.empty_status
                .set_description(Some("Try a different tab title, folder, app, or character."));
            self.empty_status.add_css_class("compact");

            self.body_stack
                .set_transition_type(gtk::StackTransitionType::Crossfade);
            self.body_stack.set_transition_duration(120);
            self.body_stack.add_named(&self.scrolled, Some("grid"));
            self.body_stack
                .add_named(&self.empty_status, Some("empty"));
            self.body_stack.set_visible_child_name("grid");

            // 4. Floating bottom-center `+ New Tab` pill button
            let new_tab_content = gtk::Box::new(gtk::Orientation::Horizontal, 7);
            new_tab_content.set_halign(gtk::Align::Center);
            new_tab_content.set_valign(gtk::Align::Center);
            let plus_icon = gtk::Image::from_icon_name("boxxy-plus-symbolic");
            let new_tab_lbl = gtk::Label::new(Some("New Tab"));
            new_tab_content.append(&plus_icon);
            new_tab_content.append(&new_tab_lbl);

            self.new_tab_btn.set_child(Some(&new_tab_content));
            self.new_tab_btn.set_css_classes(&[
                "pill",
                "suggested-action",
                "overview-new-tab-btn",
            ]);
            self.new_tab_btn.set_tooltip_text(Some("New Tab"));
            self.new_tab_btn.set_focus_on_click(false);
            self.new_tab_btn.set_cursor_from_name(Some("pointer"));
            {
                let ov_weak = obj.downgrade();
                self.new_tab_btn.connect_clicked(move |btn| {
                    if let Some(ov) = ov_weak.upgrade() {
                        ov.close_quietly();
                    }
                    let _ = gtk::prelude::WidgetExt::activate_action(btn, "win.new-tab", None);
                });
            }

            // Parent direct children in stacking order (bottom -> top) so default `pick`
            // tests `new_tab_btn`, then `header_chrome`, then `body_stack`.
            self.backdrop.set_parent(&*obj);
            self.body_stack.set_parent(&*obj);
            self.header_chrome.set_parent(&*obj);
            self.new_tab_btn.set_parent(&*obj);

            obj.setup_backdrop_dismiss();
            obj.setup_keyboard_navigation();
        }

        fn dispose(&self) {
            if let Some(anim) = self.transition_anim.borrow_mut().take() {
                anim.skip();
            }
            if let Some(tv) = self.tab_view.borrow_mut().take() {
                for h in self.view_handlers.borrow_mut().drain(..) {
                    tv.disconnect(h);
                }
            }
            for (_, (_, card)) in self.cards.borrow_mut().drain() {
                card.unbind_page();
            }
            for (_, chip) in self.pinned_chips.borrow_mut().drain() {
                chip.unbind_page();
            }
            for child in [
                self.new_tab_btn.upcast_ref::<gtk::Widget>(),
                self.header_chrome.upcast_ref::<gtk::Widget>(),
                self.body_stack.upcast_ref::<gtk::Widget>(),
                self.backdrop.upcast_ref::<gtk::Widget>(),
            ] {
                if child.parent().is_some() {
                    child.unparent();
                }
            }
        }
    }

    impl WidgetImpl for BoxxyTabOverview {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                let (h_min, h_nat, _, _) = self.header_chrome.measure(orientation, -1);
                let (b_min, b_nat, _, _) = self.body_stack.measure(orientation, -1);
                let (n_min, n_nat, _, _) = self.new_tab_btn.measure(orientation, -1);
                (
                    h_min.max(b_min).max(n_min),
                    h_nat.max(b_nat).max(n_nat),
                    -1,
                    -1,
                )
            } else {
                let (h_min, h_nat, _, _) = self.header_chrome.measure(orientation, for_size);
                let (b_min, b_nat, _, _) = self.body_stack.measure(orientation, for_size);
                (h_min + b_min, h_nat + b_nat, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.backdrop
                .size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);

            let (_, header_nat_h, _, _) = self
                .header_chrome
                .measure(gtk::Orientation::Vertical, width);
            let header_h = header_nat_h.min(height);
            self.header_chrome
                .size_allocate(&gtk::Allocation::new(0, 0, width, header_h), baseline);

            let body_h = (height - header_h).max(0);
            self.body_stack
                .size_allocate(&gtk::Allocation::new(0, header_h, width, body_h), -1);

            let (_, btn_nat_w, _, _) = self
                .new_tab_btn
                .measure(gtk::Orientation::Horizontal, -1);
            let (_, btn_nat_h, _, _) = self
                .new_tab_btn
                .measure(gtk::Orientation::Vertical, btn_nat_w);
            let btn_w = btn_nat_w.min((width - 24).max(0));
            let btn_h = btn_nat_h.min(height);
            let btn_x = ((width - btn_w) / 2).max(0);
            let btn_y = (height - btn_h - 24).max(0);
            self.new_tab_btn
                .size_allocate(&gtk::Allocation::new(btn_x, btn_y, btn_w, btn_h), -1);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let p = self.anim_progress.get().clamp(0.0, 1.0) as f32;
            if p <= 0.001 {
                return;
            }
            if p >= 0.999 {
                obj.snapshot_child(&self.backdrop, snapshot);
                obj.snapshot_child(&self.body_stack, snapshot);
                obj.snapshot_child(&self.header_chrome, snapshot);
                obj.snapshot_child(&self.new_tab_btn, snapshot);
                return;
            }

            // 1. Smoothly fade the canvas backdrop so the live terminal underneath
            //    recedes/emerges cleanly without resizing the PTY grid.
            let bg_alpha = (p * 1.22).clamp(0.0, 1.0);
            snapshot.push_opacity(f64::from(bg_alpha));
            obj.snapshot_child(&self.backdrop, snapshot);
            snapshot.pop();

            // 2. Focal-point spatial camera zoom: scales the card grid radially around
            //    the active/selected card's center (`1.16 -> 1.0` on open, `1.0 -> 1.16`
            //    into the chosen card on close), giving the signature Adwaita spatial feel.
            let (pivot_x, pivot_y) = self
                .focal_card
                .borrow()
                .as_ref()
                .and_then(|w| w.upgrade())
                .filter(|c| c.is_visible())
                .and_then(|c| c.compute_bounds(&*obj))
                .map(|r| (r.x() + r.width() * 0.5, r.y() + r.height() * 0.5))
                .unwrap_or_else(|| (obj.width() as f32 * 0.5, obj.height() as f32 * 0.46));

            let grid_scale = 1.0 + (1.0 - p) * ZOOM_DELTA;
            snapshot.push_opacity(f64::from(p));
            snapshot.save();
            snapshot.translate(&gtk::graphene::Point::new(pivot_x, pivot_y));
            snapshot.scale(grid_scale, grid_scale);
            snapshot.translate(&gtk::graphene::Point::new(-pivot_x, -pivot_y));
            obj.snapshot_child(&self.body_stack, snapshot);
            snapshot.restore();
            snapshot.pop();

            // 3. Top chromeless controls glide gently from the top edge
            let top_dy = -(1.0 - p) * 14.0;
            snapshot.push_opacity(f64::from(p));
            snapshot.save();
            snapshot.translate(&gtk::graphene::Point::new(0.0, top_dy));
            obj.snapshot_child(&self.header_chrome, snapshot);
            snapshot.restore();
            snapshot.pop();

            // 4. Floating bottom `+ New Tab` pill rises smoothly from the bottom edge
            let bot_dy = (1.0 - p) * 20.0;
            let btn_scale = 0.92 + 0.08 * p;
            let (btn_cx, btn_cy) = self
                .new_tab_btn
                .compute_bounds(&*obj)
                .map(|r| (r.x() + r.width() * 0.5, r.y() + r.height() * 0.5))
                .unwrap_or_else(|| (obj.width() as f32 * 0.5, obj.height() as f32 - 42.0));

            snapshot.push_opacity(f64::from(p));
            snapshot.save();
            snapshot.translate(&gtk::graphene::Point::new(btn_cx, btn_cy + bot_dy));
            snapshot.scale(btn_scale, btn_scale);
            snapshot.translate(&gtk::graphene::Point::new(-btn_cx, -btn_cy));
            obj.snapshot_child(&self.new_tab_btn, snapshot);
            snapshot.restore();
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct BoxxyTabOverview(ObjectSubclass<imp::BoxxyTabOverview>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for BoxxyTabOverview {
    fn default() -> Self {
        glib::Object::builder().build()
    }
}

impl BoxxyTabOverview {
    #[must_use]
    pub fn new(tab_view: &adw::TabView) -> Self {
        let obj = Self::default();
        obj.set_view(tab_view);
        obj
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.imp().is_open.get()
    }

    #[must_use]
    pub fn is_search_active(&self) -> bool {
        !self.imp().search_entry.text().trim().is_empty()
    }

    #[must_use]
    pub fn search_entry(&self) -> &gtk::SearchEntry {
        &self.imp().search_entry
    }

    #[must_use]
    pub fn card_for_page(&self, page: &adw::TabPage) -> Option<OverviewTabCard> {
        self.imp()
            .cards
            .borrow()
            .get(page)
            .map(|(_, card)| card.clone())
    }

    pub fn set_on_context_menu(&self, cb: impl Fn(&gtk::Widget, &adw::TabPage) + 'static) {
        *self.imp().on_context_menu.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn set_on_pane_drop(&self, cb: impl Fn(String, usize) + 'static) {
        *self.imp().on_pane_drop.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn set_on_detach_to_new_window(&self, cb: impl Fn(usize) + 'static) {
        *self.imp().on_detach_to_new_window.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn set_on_before_select(&self, cb: impl Fn(&adw::TabPage) + 'static) {
        *self.imp().on_before_select.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn set_on_closed(&self, cb: impl Fn() + 'static) {
        *self.imp().on_closed.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn update_detached_badge(&self, count: usize, waiting_for_input: bool) {
        let imp = self.imp();
        if count == 0 {
            imp.detached_btn.set_visible(false);
            imp.detached_btn.remove_css_class("warning");
            return;
        }
        imp.detached_count_lbl.set_label(&count.to_string());
        imp.detached_btn.set_visible(true);
        if waiting_for_input {
            imp.detached_btn.add_css_class("warning");
        } else {
            imp.detached_btn.remove_css_class("warning");
        }
    }

    pub fn open(&self) {
        if self.is_open() {
            return;
        }
        let imp = self.imp();
        imp.is_open.set(true);

        if let Some(prev) = imp.transition_anim.borrow_mut().take() {
            prev.pause();
        }

        imp.suppress_search_signal.set(true);
        imp.search_btn.set_active(false);
        imp.search_entry.set_text("");
        imp.suppress_search_signal.set(false);
        imp.search_revealer.set_reveal_child(false);

        self.rebuild_all();
        self.apply_search_filter();
        self.update_focal_card_from_selected();
        self.set_can_target(true);
        self.set_visible(true);

        if self.settings().is_gtk_enable_animations() {
            let start_p = imp.anim_progress.get().clamp(0.0, 1.0);
            let ov_weak = self.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |val| {
                if let Some(ov) = ov_weak.upgrade() {
                    ov.imp().anim_progress.set(val);
                    ov.queue_draw();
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

        self.focus_selected_or_search();
    }

    pub fn close(&self) {
        if !self.close_quietly() {
            return;
        }
        if let Some(ref cb) = *self.imp().on_closed.borrow() {
            cb();
        }
    }

    /// Closes the overview without firing `on_closed` (used when immediately dispatching
    /// `win.new-tab`, which manages terminal focus itself).
    fn close_quietly(&self) -> bool {
        let imp = self.imp();
        if !imp.is_open.replace(false) {
            return false;
        }
        if let Some(prev) = imp.transition_anim.borrow_mut().take() {
            prev.pause();
        }

        // Aim the zoom-in exit camera at the newly selected tab card and release pointer/key
        // capture immediately so terminal input has 0ms latency while fading out.
        self.update_focal_card_from_selected();
        self.set_can_target(false);

        imp.suppress_search_signal.set(true);
        imp.search_btn.set_active(false);
        imp.search_entry.set_text("");
        imp.suppress_search_signal.set(false);

        if self.settings().is_gtk_enable_animations() && self.is_mapped() {
            let start_p = imp.anim_progress.get().clamp(0.0, 1.0);
            let ov_tick = self.downgrade();
            let target = adw::CallbackAnimationTarget::new(move |val| {
                if let Some(ov) = ov_tick.upgrade() {
                    ov.imp().anim_progress.set(val);
                    ov.queue_draw();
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
            let ov_done = self.downgrade();
            anim.connect_done(move |_| {
                if let Some(ov) = ov_done.upgrade()
                    && !ov.is_open()
                {
                    ov.imp().anim_progress.set(0.0);
                    ov.imp().search_revealer.set_reveal_child(false);
                    ov.set_visible(false);
                }
            });
            *imp.transition_anim.borrow_mut() = Some(anim.clone());
            anim.play();
        } else {
            imp.anim_progress.set(0.0);
            imp.search_revealer.set_reveal_child(false);
            self.set_visible(false);
        }
        boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
        true
    }

    fn update_focal_card_from_selected(&self) {
        let imp = self.imp();
        let selected_card = imp
            .tab_view
            .borrow()
            .as_ref()
            .and_then(|tv| tv.selected_page())
            .and_then(|sel| self.card_for_page(&sel));
        *imp.focal_card.borrow_mut() = selected_card.map(|c| c.downgrade());
    }

    fn reveal_and_focus_search(&self) {
        let imp = self.imp();
        if !imp.search_btn.is_active() {
            imp.suppress_search_signal.set(true);
            imp.search_btn.set_active(true);
            imp.suppress_search_signal.set(false);
        }
        imp.search_revealer.set_reveal_child(true);
        let _ = imp.search_entry.grab_focus();
    }

    fn collapse_and_clear_search(&self) {
        let imp = self.imp();
        imp.suppress_search_signal.set(true);
        imp.search_btn.set_active(false);
        imp.search_entry.set_text("");
        imp.suppress_search_signal.set(false);
        imp.search_revealer.set_reveal_child(false);
        self.apply_search_filter();
    }

    fn sync_grid_columns(&self, visible_count: usize) {
        let imp = self.imp();
        let cols = visible_count.clamp(1, 4) as u32;
        let card_width = match visible_count {
            0..=2 => CARD_WIDTH_PAIR,
            3 => CARD_WIDTH_TRIPLE,
            _ => CARD_WIDTH_GRID,
        };
        if imp.flow_box.max_children_per_line() != cols {
            imp.flow_box.set_max_children_per_line(cols);
        }
        for (_, card) in imp.cards.borrow().values() {
            if card.width_request() != card_width {
                card.set_width_request(card_width);
            }
        }
    }

    fn make_callbacks(&self) -> OverviewCallbacks {
        let ov_ctx = self.downgrade();
        let ov_pane = self.downgrade();
        let ov_detach = self.downgrade();
        let ov_before = self.downgrade();
        OverviewCallbacks {
            on_context_menu: Rc::new(move |anchor, page| {
                if let Some(ov) = ov_ctx.upgrade()
                    && let Some(ref cb) = *ov.imp().on_context_menu.borrow()
                {
                    cb(anchor, page);
                }
            }),
            on_pane_drop: Rc::new(move |pane_id, target_key| {
                if let Some(ov) = ov_pane.upgrade()
                    && let Some(ref cb) = *ov.imp().on_pane_drop.borrow()
                {
                    cb(pane_id, target_key);
                }
            }),
            on_detach_to_new_window: Rc::new(move |page_key| {
                if let Some(ov) = ov_detach.upgrade()
                    && let Some(ref cb) = *ov.imp().on_detach_to_new_window.borrow()
                {
                    cb(page_key);
                }
            }),
            on_before_select: Rc::new(move |next_page| {
                if let Some(ov) = ov_before.upgrade()
                    && let Some(ref cb) = *ov.imp().on_before_select.borrow()
                {
                    cb(next_page);
                }
            }),
        }
    }

    fn set_view(&self, tab_view: &adw::TabView) {
        let imp = self.imp();
        *imp.tab_view.borrow_mut() = Some(tab_view.clone());

        // Accept cross-window `TabDragPayload` drops onto the empty grid area as well.
        let bg_drop = gtk::DropTarget::new(
            crate::widgets::tab_bar::TabDragPayload::static_type(),
            gdk::DragAction::MOVE,
        );
        bg_drop.set_preload(true);
        {
            let ov_weak = self.downgrade();
            let target_tv_weak = tab_view.downgrade();
            bg_drop.connect_drop(move |_, value, _, _| {
                let Ok(payload) = value.get::<crate::widgets::tab_bar::TabDragPayload>() else {
                    return false;
                };
                let (Some(ov), Some(src_tv), Some(page), Some(target_tv)) = (
                    ov_weak.upgrade(),
                    payload.source_view.upgrade(),
                    payload.page.upgrade(),
                    target_tv_weak.upgrade(),
                ) else {
                    return false;
                };
                if ov.is_search_active() || page.is_pinned() || src_tv == target_tv {
                    return false;
                }
                payload
                    .handled
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                src_tv.transfer_page(&page, &target_tv, target_tv.n_pages());
                target_tv.set_selected_page(&page);
                if let Some(win) = target_tv.root().and_downcast::<gtk::Window>() {
                    win.present();
                }
                true
            });
        }
        imp.scrolled.add_controller(bg_drop);

        let mut handlers = Vec::with_capacity(5);
        {
            let ov_weak = self.downgrade();
            handlers.push(tab_view.connect_page_attached(move |_, _, _| {
                if let Some(ov) = ov_weak.upgrade()
                    && ov.is_open()
                {
                    ov.rebuild_all();
                    ov.apply_search_filter();
                }
            }));
        }
        {
            let ov_weak = self.downgrade();
            handlers.push(tab_view.connect_page_detached(move |tv, _, _| {
                if let Some(ov) = ov_weak.upgrade()
                    && ov.is_open()
                {
                    if tv.n_pages() == 0 {
                        ov.close();
                    } else {
                        ov.rebuild_all();
                        ov.apply_search_filter();
                    }
                }
            }));
        }
        {
            let ov_weak = self.downgrade();
            handlers.push(tab_view.connect_page_reordered(move |_, _, _| {
                if let Some(ov) = ov_weak.upgrade()
                    && ov.is_open()
                {
                    ov.rebuild_all();
                    ov.apply_search_filter();
                }
            }));
        }
        {
            let ov_weak = self.downgrade();
            handlers.push(tab_view.connect_selected_page_notify(move |_| {
                if let Some(ov) = ov_weak.upgrade()
                    && ov.is_open()
                {
                    ov.sync_selected_state();
                }
            }));
        }
        {
            let ov_weak = self.downgrade();
            handlers.push(
                tab_view.connect_notify_local(Some("n-pinned-pages"), move |_, _| {
                    if let Some(ov) = ov_weak.upgrade()
                        && ov.is_open()
                    {
                        ov.rebuild_all();
                        ov.apply_search_filter();
                    }
                }),
            );
        }
        *imp.view_handlers.borrow_mut() = handlers;
    }

    pub fn rebuild_all(&self) {
        let imp = self.imp();
        let Some(tv) = imp.tab_view.borrow().clone() else {
            return;
        };
        let callbacks = self.make_callbacks();

        let n_pages = tv.n_pages();
        let n_pinned = tv.n_pinned_pages();

        // 1. Pinned chips
        let mut live_pinned = HashSet::with_capacity(n_pinned as usize);
        let mut pinned_order = Vec::with_capacity(n_pinned as usize);
        for i in 0..n_pinned {
            let p = tv.nth_page(i);
            live_pinned.insert(p.clone());
            pinned_order.push(p);
        }

        imp.pinned_chips.borrow_mut().retain(|page, chip| {
            if live_pinned.contains(page) {
                true
            } else {
                chip.unbind_page();
                if chip.parent().is_some() {
                    imp.pinned_box.remove(chip);
                }
                false
            }
        });

        let mut prev_chip: Option<PinnedOverviewChip> = None;
        for page in &pinned_order {
            let chip = {
                let mut map = imp.pinned_chips.borrow_mut();
                if let Some(existing) = map.get(page) {
                    existing.clone()
                } else {
                    let c = PinnedOverviewChip::new(&tv, page);
                    dnd::attach_pinned_interactions(self, &c, &tv, page, &callbacks);
                    imp.pinned_box.append(&c);
                    map.insert(page.clone(), c.clone());
                    c
                }
            };
            chip.sync_from_page();
            chip.insert_after(&imp.pinned_box, prev_chip.as_ref());
            prev_chip = Some(chip);
        }
        imp.pinned_box.set_visible(!pinned_order.is_empty());

        // 2. Unpinned terminal cards in `FlowBox`
        let unpinned_count = (n_pages - n_pinned).max(0) as usize;
        let display_tab_count = if unpinned_count > 0 {
            unpinned_count
        } else {
            n_pages.max(0) as usize
        };
        let title_text = if display_tab_count == 1 {
            "1 Tab".to_string()
        } else {
            format!("{display_tab_count} Tabs")
        };
        if imp.title_label.text() != title_text {
            imp.title_label.set_label(&title_text);
        }

        let mut live_unpinned = HashSet::with_capacity(unpinned_count);
        let mut unpinned_order = Vec::with_capacity(unpinned_count);
        for i in n_pinned..n_pages {
            let p = tv.nth_page(i);
            live_unpinned.insert(p.clone());
            unpinned_order.push(p);
        }

        let stale_children: Vec<gtk::FlowBoxChild> = {
            let mut cards_map = imp.cards.borrow_mut();
            let mut removed = Vec::new();
            cards_map.retain(|page, (fb_child, card)| {
                if live_unpinned.contains(page) {
                    true
                } else {
                    card.unbind_page();
                    removed.push(fb_child.clone());
                    false
                }
            });
            removed
        };
        for fb_child in stale_children {
            if fb_child.parent().is_some() {
                imp.flow_box.remove(&fb_child);
            }
        }

        // Ensure every live page has a card and matches `AdwTabView` order.
        let mut desired_children = Vec::with_capacity(unpinned_order.len());
        for page in &unpinned_order {
            let (fb_child, card) = {
                let mut map = imp.cards.borrow_mut();
                if let Some(existing) = map.get(page) {
                    existing.clone()
                } else {
                    let card = OverviewTabCard::new(&tv, page);
                    card.set_width_request(CARD_WIDTH_GRID);
                    dnd::attach_card_interactions(self, &card, &tv, page, &callbacks);

                    let fb_child = gtk::FlowBoxChild::new();
                    fb_child.set_focusable(false);
                    fb_child.add_css_class("overview-flow-child");
                    fb_child.set_child(Some(&card));
                    imp.flow_box.insert(&fb_child, -1);

                    map.insert(page.clone(), (fb_child.clone(), card.clone()));
                    (fb_child, card)
                }
            };
            card.sync_from_page();
            desired_children.push(fb_child);
        }

        // Reconcile FlowBox visual order if pages were reordered.
        let mut order_matches = true;
        for (idx, expected) in desired_children.iter().enumerate() {
            if imp.flow_box.child_at_index(idx as i32).as_ref() != Some(expected) {
                order_matches = false;
                break;
            }
        }
        if !order_matches {
            for fb_child in &desired_children {
                if fb_child.parent().is_some() {
                    imp.flow_box.remove(fb_child);
                }
            }
            for fb_child in &desired_children {
                imp.flow_box.insert(fb_child, -1);
            }
        }

        self.sync_grid_columns(unpinned_order.len());
        self.sync_selected_state();
    }

    pub fn sync_selected_state(&self) {
        let imp = self.imp();
        let Some(tv) = imp.tab_view.borrow().clone() else {
            return;
        };
        let selected = tv.selected_page();

        for (page, chip) in imp.pinned_chips.borrow().iter() {
            chip.set_selected(selected.as_ref() == Some(page));
        }
        for (page, (_, card)) in imp.cards.borrow().iter() {
            card.set_selected(selected.as_ref() == Some(page));
        }
        self.update_focal_card_from_selected();
    }

    pub fn apply_search_filter(&self) {
        let imp = self.imp();
        let query = imp.search_entry.text().to_lowercase();
        let has_query = !query.trim().is_empty();

        let mut visible_count = 0usize;
        let cards_snapshot: Vec<(gtk::FlowBoxChild, OverviewTabCard)> =
            imp.cards.borrow().values().cloned().collect();
        for (fb_child, card) in cards_snapshot {
            let matches = !has_query || card.matches_query(&query);
            fb_child.set_visible(matches);
            if matches {
                visible_count += 1;
            }
        }

        self.sync_grid_columns(visible_count);

        if has_query && visible_count == 0 {
            imp.body_stack.set_visible_child_name("empty");
        } else {
            imp.body_stack.set_visible_child_name("grid");
        }
    }

    fn visible_ordered_cards(&self) -> Vec<OverviewTabCard> {
        let imp = self.imp();
        let mut out = Vec::new();
        let mut idx = 0;
        while let Some(fb_child) = imp.flow_box.child_at_index(idx) {
            idx += 1;
            if !fb_child.is_visible() {
                continue;
            }
            if let Some(card) = fb_child.child().and_downcast::<OverviewTabCard>() {
                out.push(card);
            }
        }
        out
    }

    pub fn restore_focus(&self) {
        if self.is_open() {
            self.focus_selected_or_search();
        }
    }

    fn focus_selected_or_search(&self) {
        let imp = self.imp();
        if let Some(tv) = imp.tab_view.borrow().clone()
            && let Some(sel) = tv.selected_page()
            && let Some(card) = self.card_for_page(&sel)
        {
            let _ = card.grab_focus();
            return;
        }
        let visible = self.visible_ordered_cards();
        if let Some(first) = visible.first() {
            let _ = first.grab_focus();
        } else if imp.search_revealer.reveals_child() {
            let _ = imp.search_entry.grab_focus();
        } else {
            let _ = imp.new_tab_btn.grab_focus();
        }
    }

    fn activate_card(&self, card: &OverviewTabCard) {
        let Some(tv) = self.imp().tab_view.borrow().clone() else {
            return;
        };
        let Some(page) = card.page() else {
            return;
        };
        if tv.selected_page().as_ref() != Some(&page)
            && let Some(ref cb) = *self.imp().on_before_select.borrow()
        {
            cb(&page);
        }
        tv.set_selected_page(&page);
        self.close();
    }

    /// Clicking empty canvas space outside cards, scrollbars, or interactive controls
    /// dismisses the overview cleanly (matching GNOME / Ptyxis overview muscle memory).
    fn setup_backdrop_dismiss(&self) {
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.set_propagation_phase(gtk::PropagationPhase::Bubble);

        let pressed_on_empty = Rc::new(Cell::new(false));
        {
            let body_weak = self.imp().body_stack.downgrade();
            let flag = pressed_on_empty.clone();
            click.connect_pressed(move |_, n_press, x, y| {
                if n_press != 1 {
                    flag.set(false);
                    return;
                }
                let is_empty = body_weak
                    .upgrade()
                    .and_then(|b| b.pick(x, y, gtk::PickFlags::DEFAULT))
                    .is_some_and(|hit| {
                        hit.downcast_ref::<OverviewTabCard>().is_none()
                            && hit.ancestor(OverviewTabCard::static_type()).is_none()
                            && hit.ancestor(gtk::Button::static_type()).is_none()
                            && hit.ancestor(gtk::Scrollbar::static_type()).is_none()
                    });
                flag.set(is_empty);
            });
        }
        {
            let ov_weak = self.downgrade();
            let body_weak = self.imp().body_stack.downgrade();
            click.connect_released(move |_, _, x, y| {
                let armed = pressed_on_empty.replace(false);
                if !armed {
                    return;
                }
                let (Some(ov), Some(body)) = (ov_weak.upgrade(), body_weak.upgrade()) else {
                    return;
                };
                if !ov.is_open()
                    || x < 0.0
                    || y < 0.0
                    || x > f64::from(body.width())
                    || y > f64::from(body.height())
                {
                    return;
                }
                let still_empty = body
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|hit| {
                        hit.downcast_ref::<OverviewTabCard>().is_none()
                            && hit.ancestor(OverviewTabCard::static_type()).is_none()
                            && hit.ancestor(gtk::Button::static_type()).is_none()
                            && hit.ancestor(gtk::Scrollbar::static_type()).is_none()
                    });
                if still_empty {
                    ov.close();
                }
            });
        }
        self.imp().body_stack.add_controller(click);
    }

    fn setup_keyboard_navigation(&self) {
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);

        let ov_weak = self.downgrade();
        key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
            let Some(ov) = ov_weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !ov.is_open() {
                return glib::Propagation::Proceed;
            }
            let imp = ov.imp();
            let mods = state.intersection(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            );

            // Escape clears/collapses search first; next Escape closes the overview.
            if keyval == gdk::Key::Escape && mods.is_empty() {
                if !imp.search_entry.text().is_empty() || imp.search_btn.is_active() {
                    ov.collapse_and_clear_search();
                    ov.focus_selected_or_search();
                } else {
                    ov.close();
                }
                return glib::Propagation::Stop;
            }

            // Ctrl+F / Ctrl+L inside overview reveals and focuses the tab search bar.
            if mods == gdk::ModifierType::CONTROL_MASK
                && matches!(keyval.to_lower(), gdk::Key::f | gdk::Key::l)
            {
                ov.reveal_and_focus_search();
                return glib::Propagation::Stop;
            }

            let focused_widget = ov.root().and_then(|r| RootExt::focus(&r));
            let in_search = focused_widget.as_ref().is_some_and(|w| {
                w == imp.search_entry.upcast_ref::<gtk::Widget>()
                    || w.is_ancestor(&imp.search_entry)
            });
            let focused_card = focused_widget.as_ref().and_then(|w| {
                w.clone()
                    .downcast::<OverviewTabCard>()
                    .ok()
                    .or_else(|| {
                        w.ancestor(OverviewTabCard::static_type())
                            .and_downcast::<OverviewTabCard>()
                    })
            });

            if matches!(keyval, gdk::Key::Return | gdk::Key::KP_Enter) && mods.is_empty() {
                if let Some(ref card) = focused_card {
                    ov.activate_card(card);
                    return glib::Propagation::Stop;
                }
                if in_search {
                    let visible = ov.visible_ordered_cards();
                    if let Some(first) = visible.first() {
                        ov.activate_card(first);
                        return glib::Propagation::Stop;
                    }
                }
            }

            if keyval == gdk::Key::space
                && mods.is_empty()
                && !in_search
                && let Some(ref card) = focused_card
            {
                ov.activate_card(card);
                return glib::Propagation::Stop;
            }

            // Grid arrow navigation
            if mods.is_empty()
                && matches!(
                    keyval,
                    gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down
                )
            {
                if in_search {
                    if keyval == gdk::Key::Down {
                        let visible = ov.visible_ordered_cards();
                        if let Some(first) = visible.first() {
                            let _ = first.grab_focus();
                            return glib::Propagation::Stop;
                        }
                    }
                    return glib::Propagation::Proceed;
                }

                let visible = ov.visible_ordered_cards();
                if visible.is_empty() {
                    return glib::Propagation::Proceed;
                }

                let Some(cur_card) = focused_card else {
                    let _ = visible[0].grab_focus();
                    return glib::Propagation::Stop;
                };
                let Some(cur_idx) = visible.iter().position(|c| c == &cur_card) else {
                    let _ = visible[0].grab_focus();
                    return glib::Propagation::Stop;
                };

                match keyval {
                    gdk::Key::Left => {
                        if cur_idx > 0 {
                            let _ = visible[cur_idx - 1].grab_focus();
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Right => {
                        if cur_idx + 1 < visible.len() {
                            let _ = visible[cur_idx + 1].grab_focus();
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Up | gdk::Key::Down => {
                        if let Some(next_card) = find_vertical_neighbor(
                            &imp.flow_box,
                            &visible,
                            cur_idx,
                            keyval == gdk::Key::Down,
                        ) {
                            let _ = next_card.grab_focus();
                        } else if keyval == gdk::Key::Up && imp.search_revealer.reveals_child() {
                            let _ = imp.search_entry.grab_focus();
                        }
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            // 0-click type-to-search when focus is on a card rather than inside `SearchEntry`
            if !in_search
                && mods.is_empty()
                && let Some(ch) = keyval.to_unicode()
                && !ch.is_control()
                && ch != ' '
            {
                let mut cur_text = imp.search_entry.text().to_string();
                cur_text.push(ch);
                ov.reveal_and_focus_search();
                imp.search_entry.set_text(&cur_text);
                imp.search_entry.set_position(-1);
                return glib::Propagation::Stop;
            }

            glib::Propagation::Proceed
        });

        self.add_controller(key_ctrl);
    }
}

fn find_vertical_neighbor(
    flow_box: &gtk::FlowBox,
    visible: &[OverviewTabCard],
    cur_idx: usize,
    down: bool,
) -> Option<OverviewTabCard> {
    let cur_bounds = visible[cur_idx].compute_bounds(flow_box)?;
    let cur_cx = cur_bounds.x() + cur_bounds.width() * 0.5;
    let cur_cy = cur_bounds.y() + cur_bounds.height() * 0.5;
    let row_threshold = (cur_bounds.height() * 0.45).max(20.0);

    let mut best: Option<(f32, f32, OverviewTabCard)> = None;
    for (idx, candidate) in visible.iter().enumerate() {
        if idx == cur_idx {
            continue;
        }
        let Some(b) = candidate.compute_bounds(flow_box) else {
            continue;
        };
        let cy = b.y() + b.height() * 0.5;
        let dy = cy - cur_cy;
        if down && dy <= row_threshold {
            continue;
        }
        if !down && dy >= -row_threshold {
            continue;
        }
        let abs_dy = dy.abs();
        let abs_dx = ((b.x() + b.width() * 0.5) - cur_cx).abs();
        let replace = match best {
            None => true,
            Some((best_dy, best_dx, _)) => {
                // Group cards on the nearest adjacent row (within 24px vertical tolerance),
                // then pick the closest column horizontally.
                if (abs_dy - best_dy).abs() <= 24.0 {
                    abs_dx < best_dx
                } else {
                    abs_dy < best_dy
                }
            }
        };
        if replace {
            best = Some((abs_dy, abs_dx, candidate.clone()));
        }
    }
    best.map(|(_, _, card)| card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn overview_separates_pinned_tabs_filters_multi_token_queries_and_syncs_colors() {
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }

        let tab_view = adw::TabView::new();
        let pinned_page = tab_view.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
        pinned_page.set_title("Bookmarks");
        tab_view.set_page_pinned(&pinned_page, true);

        let p1 = tab_view.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
        p1.set_title("nvim");
        p1.set_tooltip("/workspace/alpha/src");

        let p2 = tab_view.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
        p2.set_title("cargo test");
        p2.set_tooltip("/workspace/beta");

        tab_view.set_selected_page(&p2);

        let overview = BoxxyTabOverview::new(&tab_view);
        let win = gtk::Window::builder()
            .default_width(1100)
            .default_height(720)
            .child(&overview)
            .build();
        win.set_visible(true);

        assert!(!overview.is_open());
        overview.open();
        assert!(overview.is_open());
        assert!(overview.is_visible());
        assert_eq!(overview.imp().title_label.text().as_str(), "2 Tabs");
        assert_eq!(overview.imp().flow_box.max_children_per_line(), 2);

        // Pinned `Bookmarks` renders in the pinned chip strip, NOT as a thumbnail card.
        assert!(overview.card_for_page(&pinned_page).is_none());
        assert!(overview.imp().pinned_box.is_visible());

        let c1 = overview.card_for_page(&p1).expect("card 1 exists");
        let c2 = overview.card_for_page(&p2).expect("card 2 exists");
        assert!(!c1.has_css_class("selected-card"));
        assert!(c2.has_css_class("selected-card"));

        c1.set_tab_color(crate::state::TabColor::Orange);
        c1.set_metadata("/workspace/alpha/src", 3, Some("Kuro"), "editor orange kuro");
        assert!(c1.color_dot().is_visible());
        assert!(c1.has_css_class("tab-orange"));

        // Multi-token search auto-reveals the search bar and matches across title + character + color
        assert!(!overview.imp().search_revealer.reveals_child());
        overview.search_entry().set_text("nvim kuro");
        assert!(overview.imp().search_revealer.reveals_child());
        assert!(overview.imp().search_btn.is_active());
        assert_eq!(overview.visible_ordered_cards(), vec![c1]);
        assert_eq!(overview.imp().flow_box.max_children_per_line(), 1);

        // Zero-match query switches to empty state cleanly
        overview.search_entry().set_text("nonexistent-token-xyz");
        assert!(overview.visible_ordered_cards().is_empty());
        assert_eq!(
            overview.imp().body_stack.visible_child_name().as_deref(),
            Some("empty")
        );

        // Close resets search and hides overview
        overview.close();
        assert!(!overview.is_open());
        assert!(!overview.is_visible());
        assert!(!overview.imp().search_btn.is_active());
        assert_eq!(overview.search_entry().text().as_str(), "");

        win.destroy();
    }

    #[gtk::test]
    fn preview_frame_enforces_16_by_10_aspect_and_captures_opaque_thumbnail() {
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }

        let tab_view = adw::TabView::new();
        let child = gtk::Box::new(gtk::Orientation::Vertical, 0);
        child.allocate(800, 500, -1, None);
        let page = tab_view.append(&child);
        page.set_title("alpha");

        let overview = BoxxyTabOverview::new(&tab_view);
        overview.open();
        assert_eq!(overview.imp().title_label.text().as_str(), "1 Tab");

        let (_, nat_h, _, _) = overview.measure(gtk::Orientation::Vertical, 1000);
        overview.allocate(1000, nat_h.max(640), -1, None);

        let card = overview.card_for_page(&page).expect("card exists");
        let preview_bounds = card
            .imp()
            .preview_frame
            .compute_bounds(&card)
            .expect("preview allocated");
        let expected_h = ((preview_bounds.width() as i32) * 10 / 16).max(110) as f32;
        assert!(
            (preview_bounds.height() - expected_h).abs() <= 2.0,
            "Expected 16:10 preview height ~{expected_h}, got {}",
            preview_bounds.height()
        );

        let bg = gdk::RGBA::new(0.10, 0.12, 0.16, 0.45);
        // Unpainted empty widget with no fallback must return `None` rather than overwriting
        // cached thumbnails with a blank solid-background box when `queue_draw()` is pending.
        assert!(thumbnail::capture_widget_thumbnail(&child, bg).is_none());

        // When `WidgetPaintable` is invalidated between VSync frames (e.g. `top` redraws),
        // the direct GSK fallback snapshot produces a crisp 16:10 opaque thumbnail.
        let captured = thumbnail::capture_widget_thumbnail_with_fallback(
            &child,
            None,
            |snap| {
                snap.append_color(
                    &gdk::RGBA::new(0.35, 0.85, 0.55, 1.0),
                    &gtk::graphene::Rect::new(0.0, 0.0, 200.0, 40.0),
                );
            },
            bg,
        )
        .expect("fallback snapshot produces thumbnail paintable");
        assert_eq!(
            gdk::prelude::PaintableExt::intrinsic_width(&captured),
            thumbnail::THUMBNAIL_LOGICAL_WIDTH as i32
        );
        assert_eq!(
            gdk::prelude::PaintableExt::intrinsic_height(&captured),
            thumbnail::THUMBNAIL_LOGICAL_HEIGHT as i32
        );
    }

    #[gtk::test]
    fn overview_and_tab_context_menu_work_when_headerbar_is_hidden() {
        let _ = adw::init();
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }

        let tab_view = adw::TabView::new();
        let c1 = gtk::Box::new(gtk::Orientation::Vertical, 0);
        c1.allocate(640, 400, -1, None);
        let p1 = tab_view.append(&c1);
        p1.set_title("alpha");

        let c2 = gtk::Box::new(gtk::Orientation::Vertical, 0);
        c2.allocate(640, 400, -1, None);
        let p2 = tab_view.append(&c2);
        p2.set_title("beta");

        // Build chromeless workspace hierarchy with hidden `content_header`
        let content_header = adw::HeaderBar::new();
        content_header.set_visible(false);
        let content_toolbar = adw::ToolbarView::new();
        content_toolbar.add_top_bar(&content_header);
        content_toolbar.set_content(Some(&tab_view));

        let overview = BoxxyTabOverview::new(&tab_view);
        let workspace_overlay = gtk::Overlay::new();
        workspace_overlay.set_child(Some(&content_toolbar));
        workspace_overlay.add_overlay(&overview);

        let win = gtk::Window::builder()
            .default_width(1024)
            .default_height(680)
            .child(&workspace_overlay)
            .build();
        win.set_visible(true);

        type RenamedSlot = Option<(adw::TabPage, Option<String>)>;
        type RecoloredSlot = Option<(adw::TabPage, crate::state::TabColor)>;
        let renamed: Rc<RefCell<RenamedSlot>> = Rc::new(RefCell::new(None));
        let recolored: Rc<RefCell<RecoloredSlot>> = Rc::new(RefCell::new(None));

        let renamed_cb = renamed.clone();
        let recolored_cb = recolored.clone();
        let tab_menu = crate::tab_menu::TabContextMenu::new(
            &workspace_overlay,
            &tab_view,
            crate::tab_menu::TabContextCallbacks {
                on_close_page: Box::new(|_| {}),
                on_move_to_new_window: Box::new(|_| {}),
                on_set_color: Box::new(move |page, color| {
                    *recolored_cb.borrow_mut() = Some((page, color));
                }),
                on_set_title: Box::new(move |page, title| {
                    *renamed_cb.borrow_mut() = Some((page, title));
                }),
                get_custom_title: Box::new(|_| None),
                get_cwd: Box::new(|_| Some("/workspace/synthetic".to_string())),
                on_menu_closed: Box::new(|| {}),
            },
        );
        {
            let menu_for_ov = tab_menu.clone();
            overview.set_on_context_menu(move |anchor, page| {
                menu_for_ov.popup_for_widget(anchor, page);
            });
        }

        assert!(!content_header.is_visible());
        overview.open();
        assert!(overview.is_open());
        assert_eq!(overview.visible_ordered_cards().len(), 2);
        assert!(overview.imp().new_tab_btn.is_visible());
        assert!(
            overview.imp().new_tab_btn.has_css_class("suggested-action"),
            "New Tab button in overview must carry suggested-action accent class"
        );

        overview.update_detached_badge(2, false);
        assert!(overview.imp().detached_btn.is_visible());
        assert_eq!(overview.imp().detached_count_lbl.text().as_str(), "2");

        let card1 = overview.card_for_page(&p1).expect("card 1");
        let thumb = thumbnail::capture_widget_thumbnail_with_fallback(
            &c1,
            None,
            |snap| {
                snap.append_color(
                    &gdk::RGBA::new(0.25, 0.70, 0.90, 1.0),
                    &gtk::graphene::Rect::new(0.0, 0.0, 180.0, 32.0),
                );
            },
            gdk::RGBA::new(0.1, 0.1, 0.12, 1.0),
        )
        .expect("thumbnail");
        card1.set_thumbnail(Some(thumb.upcast_ref()), false);
        assert!(card1.imp().preview_picture.paintable().is_some());

        // Right-click `TabContextMenu` works parented to `workspace_overlay` while headerbar is hidden
        tab_menu.popup_for_widget(&card1, &p1);
        assert!(tab_menu.popover().is_visible());

        tab_menu.title_entry().set_text("custom-shell");
        tab_menu.title_entry().emit_activate();
        assert_eq!(
            *renamed.borrow(),
            Some((p1.clone(), Some("custom-shell".to_string())))
        );

        // Pop open again and click the Blue swatch (index 1 after Default)
        tab_menu.popup_for_widget(&card1, &p1);
        let blue_swatch = tab_menu
            .color_box()
            .first_child()
            .and_then(|w| w.next_sibling())
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .expect("blue color swatch button");
        blue_swatch.emit_clicked();
        assert_eq!(
            *recolored.borrow(),
            Some((p1, crate::state::TabColor::Blue))
        );

        tab_menu.unparent();
        win.destroy();
    }

    #[gtk::test]
    fn overview_headerbar_matches_content_header_button_geometry() {
        let _ = adw::init();
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }

        let tab_view = adw::TabView::new();
        let page_child = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let page = tab_view.append(&page_child);
        page.set_title("shell");

        let content_header = adw::HeaderBar::builder().show_title(false).build();
        content_header.add_css_class("flat");
        content_header.add_css_class("terminal-header");
        content_header.add_css_class("content-header");
        let toggle_sidebar_btn = gtk::Button::builder()
            .icon_name("boxxy-dock-left-symbolic")
            .build();
        content_header.pack_start(&toggle_sidebar_btn);

        let content_toolbar = adw::ToolbarView::new();
        content_toolbar.add_top_bar(&content_header);
        content_toolbar.set_content(Some(&tab_view));

        let overview = BoxxyTabOverview::new(&tab_view);
        let top_bar = overview
            .imp()
            .header_chrome
            .first_child()
            .and_then(|w| w.downcast::<adw::HeaderBar>().ok())
            .expect("overview top bar must be an AdwHeaderBar");
        assert!(top_bar.has_css_class("flat"));
        assert!(top_bar.has_css_class("content-header"));
        assert!(top_bar.has_css_class("overview-top-bar"));

        let workspace_overlay = gtk::Overlay::new();
        workspace_overlay.set_child(Some(&content_toolbar));
        workspace_overlay.add_overlay(&overview);

        let win = gtk::Window::builder()
            .default_width(1024)
            .default_height(680)
            .child(&workspace_overlay)
            .build();
        win.set_visible(true);
        overview.open();

        let main_ctx = glib::MainContext::default();
        for _ in 0..8 {
            while main_ctx.iteration(false) {}
        }

        let content_btn_bounds = toggle_sidebar_btn
            .compute_bounds(&workspace_overlay)
            .expect("content header start button bounds");
        let overview_btn_bounds = overview
            .imp()
            .search_btn
            .compute_bounds(&workspace_overlay)
            .expect("overview header start button bounds");

        assert!(
            (content_btn_bounds.x() - overview_btn_bounds.x()).abs() <= 0.5,
            "start button X drifted: content={} vs overview={}",
            content_btn_bounds.x(),
            overview_btn_bounds.x()
        );
        assert!(
            (content_btn_bounds.y() - overview_btn_bounds.y()).abs() <= 0.5,
            "start button Y drifted: content={} vs overview={}",
            content_btn_bounds.y(),
            overview_btn_bounds.y()
        );

        win.destroy();
    }
}
