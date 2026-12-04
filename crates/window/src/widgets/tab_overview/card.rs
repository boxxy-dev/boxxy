use adw::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::RefCell;

use crate::state::TabColor;

mod aspect_imp {
    use super::*;

    #[derive(Default)]
    pub struct PreviewAspectFrame {
        pub child: RefCell<Option<gtk::Widget>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PreviewAspectFrame {
        const NAME: &'static str = "BoxxyOverviewPreviewFrame";
        type Type = super::PreviewAspectFrame;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("taboverviewpreview");
        }
    }

    impl ObjectImpl for PreviewAspectFrame {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for PreviewAspectFrame {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                (176, 272, -1, -1)
            } else {
                let w = if for_size > 0 { for_size } else { 272 };
                let h = ((w * 10) / 16).max(110);
                (h, h, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(ref child) = *self.child.borrow() {
                child.size_allocate(&gtk::Allocation::new(0, 0, width, height), baseline);
            }
        }
    }
}

glib::wrapper! {
    pub struct PreviewAspectFrame(ObjectSubclass<aspect_imp::PreviewAspectFrame>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for PreviewAspectFrame {
    fn default() -> Self {
        glib::Object::builder().build()
    }
}

impl PreviewAspectFrame {
    pub fn set_child(&self, child: &impl IsA<gtk::Widget>) {
        if let Some(old) = self.imp().child.borrow_mut().take() {
            old.unparent();
        }
        let w: &gtk::Widget = child.upcast_ref();
        w.set_parent(self);
        *self.imp().child.borrow_mut() = Some(w.clone());
    }
}

mod card_imp {
    use super::*;

    #[derive(Default)]
    pub struct OverviewTabCard {
        pub root_box: gtk::Box,
        pub color_dot: gtk::Box,
        pub indicator_image: gtk::Image,
        pub bell_image: gtk::Image,
        pub category_image: gtk::Image,
        pub title_label: gtk::Label,
        pub close_btn: gtk::Button,
        pub preview_frame: PreviewAspectFrame,
        pub preview_picture: gtk::Picture,
        pub placeholder_icon: gtk::Image,
        pub claw_pill: gtk::Box,
        pub claw_dot: gtk::Box,
        pub claw_label: gtk::Label,
        pub splits_pill: gtk::Label,
        pub cwd_label: gtk::Label,
        pub page: RefCell<Option<adw::TabPage>>,
        pub page_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub search_corpus: RefCell<String>,
        pub extra_keywords: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for OverviewTabCard {
        const NAME: &'static str = "BoxxyOverviewTabCard";
        type Type = super::OverviewTabCard;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("taboverviewcard");
            klass.set_accessible_role(gtk::AccessibleRole::Tab);
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for OverviewTabCard {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_focusable(true);
            obj.set_cursor_from_name(Some("pointer"));

            self.root_box.set_orientation(gtk::Orientation::Vertical);
            self.root_box.set_spacing(6);
            self.root_box.set_hexpand(true);

            // 1. Header bar: [color_dot · claw/timer · bell] ... [category · title] ... [×]
            let header_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            header_row.add_css_class("overview-card-header");
            header_row.set_valign(gtk::Align::Center);

            let start_badges = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            start_badges.set_valign(gtk::Align::Center);

            self.color_dot.add_css_class("tab-color-dot");
            self.color_dot.set_valign(gtk::Align::Center);
            self.color_dot.set_halign(gtk::Align::Center);
            self.color_dot.set_visible(false);

            self.indicator_image.set_pixel_size(16);
            self.indicator_image.set_visible(false);

            self.bell_image.set_pixel_size(16);
            self.bell_image.add_css_class("tab-bell-icon");
            self.bell_image.set_visible(false);

            start_badges.append(&self.color_dot);
            start_badges.append(&self.indicator_image);
            start_badges.append(&self.bell_image);

            let title_group = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            title_group.set_hexpand(true);
            title_group.set_halign(gtk::Align::Fill);
            title_group.set_valign(gtk::Align::Center);

            self.category_image.set_pixel_size(16);
            self.category_image.set_valign(gtk::Align::Center);
            self.category_image.set_visible(false);

            self.title_label.set_single_line_mode(true);
            self.title_label
                .set_ellipsize(gtk::pango::EllipsizeMode::End);
            self.title_label.set_xalign(0.0);
            self.title_label.set_hexpand(true);
            self.title_label.set_valign(gtk::Align::Center);
            self.title_label.add_css_class("overview-card-title");

            title_group.append(&self.category_image);
            title_group.append(&self.title_label);

            self.close_btn.set_icon_name("boxxy-window-close-symbolic");
            self.close_btn
                .set_css_classes(&["flat", "image-button", "tab-close-btn", "overview-close-btn"]);
            self.close_btn.set_valign(gtk::Align::Center);
            self.close_btn.set_focus_on_click(false);
            self.close_btn.set_tooltip_text(Some("Close Tab"));

            header_row.append(&start_badges);
            header_row.append(&title_group);
            header_row.append(&self.close_btn);

            // 2. 16:10 Thumbnail Preview + Passive Metadata Badges
            let preview_overlay = gtk::Overlay::new();
            preview_overlay.set_hexpand(true);
            preview_overlay.set_vexpand(true);

            self.preview_picture
                .set_content_fit(gtk::ContentFit::Cover);
            self.preview_picture.set_can_shrink(true);
            self.preview_picture.set_hexpand(true);
            self.preview_picture.set_vexpand(true);
            preview_overlay.set_child(Some(&self.preview_picture));

            self.placeholder_icon
                .set_icon_name(Some("utilities-terminal-symbolic"));
            self.placeholder_icon.set_pixel_size(32);
            self.placeholder_icon.set_halign(gtk::Align::Center);
            self.placeholder_icon.set_valign(gtk::Align::Center);
            self.placeholder_icon.set_can_target(false);
            self.placeholder_icon
                .add_css_class("overview-placeholder-icon");
            preview_overlay.add_overlay(&self.placeholder_icon);

            let overlay_badges = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            overlay_badges.set_halign(gtk::Align::End);
            overlay_badges.set_valign(gtk::Align::End);
            overlay_badges.set_margin_end(8);
            overlay_badges.set_margin_bottom(8);
            overlay_badges.set_can_target(false);

            self.claw_pill
                .set_orientation(gtk::Orientation::Horizontal);
            self.claw_pill.set_spacing(5);
            self.claw_pill.set_valign(gtk::Align::Center);
            self.claw_pill.add_css_class("overview-meta-pill");
            self.claw_pill.set_visible(false);

            self.claw_dot.add_css_class("overview-claw-dot");
            self.claw_dot.set_valign(gtk::Align::Center);
            self.claw_label.set_single_line_mode(true);
            self.claw_label
                .set_ellipsize(gtk::pango::EllipsizeMode::End);
            self.claw_label.set_max_width_chars(18);
            self.claw_pill.append(&self.claw_dot);
            self.claw_pill.append(&self.claw_label);

            self.splits_pill.set_single_line_mode(true);
            self.splits_pill.add_css_class("overview-meta-pill");
            self.splits_pill.add_css_class("monospace");
            self.splits_pill.set_visible(false);

            overlay_badges.append(&self.claw_pill);
            overlay_badges.append(&self.splits_pill);
            preview_overlay.add_overlay(&overlay_badges);

            self.preview_frame.set_child(&preview_overlay);

            // 3. Footer CWD / host line
            self.cwd_label.set_single_line_mode(true);
            self.cwd_label
                .set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            self.cwd_label.set_xalign(0.0);
            self.cwd_label
                .set_css_classes(&["overview-card-cwd", "dim-label", "monospace"]);

            self.root_box.append(&header_row);
            self.root_box.append(&self.preview_frame);
            self.root_box.append(&self.cwd_label);
            self.root_box.set_parent(&*obj);
        }

        fn dispose(&self) {
            self.obj().unbind_page();
            if self.root_box.parent().is_some() {
                self.root_box.unparent();
            }
        }
    }

    impl WidgetImpl for OverviewTabCard {}
}

glib::wrapper! {
    pub struct OverviewTabCard(ObjectSubclass<card_imp::OverviewTabCard>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl OverviewTabCard {
    #[must_use]
    pub fn new(tab_view: &adw::TabView, page: &adw::TabPage) -> Self {
        let obj: Self = glib::Object::builder().build();
        obj.bind_page(tab_view, page);
        obj
    }

    #[must_use]
    pub fn page(&self) -> Option<adw::TabPage> {
        self.imp().page.borrow().clone()
    }

    pub fn unbind_page(&self) {
        let imp = self.imp();
        if let Some(page) = imp.page.borrow_mut().take() {
            for h in imp.page_handlers.borrow_mut().drain(..) {
                page.disconnect(h);
            }
        }
    }

    #[must_use]
    pub fn category_image(&self) -> &gtk::Image {
        &self.imp().category_image
    }

    #[must_use]
    pub fn indicator_image(&self) -> &gtk::Image {
        &self.imp().indicator_image
    }

    #[must_use]
    pub fn bell_image(&self) -> &gtk::Image {
        &self.imp().bell_image
    }

    #[must_use]
    pub fn color_dot(&self) -> &gtk::Box {
        &self.imp().color_dot
    }

    #[must_use]
    pub fn title_label(&self) -> &gtk::Label {
        &self.imp().title_label
    }

    #[must_use]
    pub fn cwd_label(&self) -> &gtk::Label {
        &self.imp().cwd_label
    }

    #[must_use]
    pub fn is_point_on_close_button(&self, x: f64, y: f64) -> bool {
        let close_btn = &self.imp().close_btn;
        if !close_btn.is_visible() {
            return false;
        }
        self.pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|hit| hit == *close_btn || hit.is_ancestor(close_btn))
    }

    pub fn set_selected(&self, selected: bool) {
        if selected {
            self.set_state_flags(gtk::StateFlags::SELECTED, false);
            self.add_css_class("selected-card");
        } else {
            self.unset_state_flags(gtk::StateFlags::SELECTED);
            self.remove_css_class("selected-card");
        }
    }

    pub fn set_tab_color(&self, color: TabColor) {
        let target_cls = color.as_css_class();
        for c in TabColor::all() {
            if let Some(cls) = c.as_css_class()
                && Some(cls) != target_cls
                && self.has_css_class(cls)
            {
                self.remove_css_class(cls);
            }
        }
        if let Some(cls) = target_cls
            && !self.has_css_class(cls)
        {
            self.add_css_class(cls);
        }
        let show_dot = target_cls.is_some();
        let dot = &self.imp().color_dot;
        if dot.is_visible() != show_dot {
            dot.set_visible(show_dot);
        }
    }

    pub fn set_thumbnail(&self, paintable: Option<&gdk::Paintable>, is_placeholder: bool) {
        let imp = self.imp();
        imp.preview_picture.set_paintable(paintable);
        imp.placeholder_icon
            .set_visible(paintable.is_none() || is_placeholder);
    }

    pub fn set_metadata(
        &self,
        cwd_display: &str,
        pane_count: usize,
        claw_summary: Option<&str>,
        extra_search_terms: &str,
    ) {
        let imp = self.imp();
        if imp.cwd_label.text() != cwd_display {
            imp.cwd_label.set_label(cwd_display);
        }

        if pane_count > 1 {
            let text = format!("{pane_count} panes");
            if imp.splits_pill.text() != text {
                imp.splits_pill.set_label(&text);
            }
            imp.splits_pill.set_visible(true);
        } else {
            imp.splits_pill.set_visible(false);
        }

        if let Some(agent_text) = claw_summary.filter(|s| !s.trim().is_empty()) {
            if imp.claw_label.text() != agent_text {
                imp.claw_label.set_label(agent_text);
            }
            imp.claw_pill.set_visible(true);
        } else {
            imp.claw_pill.set_visible(false);
        }

        if imp.extra_keywords.borrow().as_str() != extra_search_terms {
            *imp.extra_keywords.borrow_mut() = extra_search_terms.to_string();
        }
        self.rebuild_search_corpus();
    }

    #[must_use]
    pub fn matches_query(&self, query_lower: &str) -> bool {
        let trimmed = query_lower.trim();
        if trimmed.is_empty() {
            return true;
        }
        let corpus = self.imp().search_corpus.borrow();
        trimmed.split_whitespace().all(|tok| corpus.contains(tok))
    }

    pub fn sync_from_page(&self) {
        let imp = self.imp();
        let Some(page) = imp.page.borrow().clone() else {
            return;
        };
        imp.title_label.set_label(page.title().as_str());
        if let Some(tt) = page.tooltip()
            && !tt.is_empty()
        {
            self.set_tooltip_markup(Some(tt.as_str()));
            if imp.cwd_label.text().is_empty() {
                let unescaped = unescape_basic_markup(tt.as_str());
                imp.cwd_label.set_label(&shorten_home_path(&unescaped));
            }
        } else {
            self.set_tooltip_markup(None);
        }
        self.rebuild_search_corpus();
    }

    fn rebuild_search_corpus(&self) {
        let imp = self.imp();
        let title = imp.title_label.text();
        let cwd = imp.cwd_label.text();
        let tooltip = self
            .imp()
            .page
            .borrow()
            .as_ref()
            .and_then(|p| p.tooltip())
            .map_or_else(String::new, |s| s.to_string());
        let extra = imp.extra_keywords.borrow();
        let combined = format!("{title} {cwd} {tooltip} {extra}").to_lowercase();
        *imp.search_corpus.borrow_mut() = combined;
    }

    fn bind_page(&self, tab_view: &adw::TabView, page: &adw::TabPage) {
        let imp = self.imp();
        *imp.page.borrow_mut() = Some(page.clone());

        let mut handlers = Vec::with_capacity(2);
        for prop in ["title", "tooltip"] {
            let card_weak = self.downgrade();
            handlers.push(page.connect_notify_local(Some(prop), move |_, _| {
                if let Some(card) = card_weak.upgrade() {
                    card.sync_from_page();
                }
            }));
        }
        *imp.page_handlers.borrow_mut() = handlers;
        self.sync_from_page();

        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        imp.close_btn.connect_clicked(move |_| {
            if let (Some(tv), Some(p)) = (tv_weak.upgrade(), page_weak.upgrade()) {
                tv.close_page(&p);
            }
        });
    }
}

mod pinned_imp {
    use super::*;

    #[derive(Default)]
    pub struct PinnedOverviewChip {
        pub row: gtk::Box,
        pub icon_img: gtk::Image,
        pub title_label: gtk::Label,
        pub close_btn: gtk::Button,
        pub page: RefCell<Option<adw::TabPage>>,
        pub page_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PinnedOverviewChip {
        const NAME: &'static str = "BoxxyPinnedOverviewChip";
        type Type = super::PinnedOverviewChip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("taboverviewpinned");
            klass.set_accessible_role(gtk::AccessibleRole::Tab);
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for PinnedOverviewChip {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_focusable(true);
            obj.set_cursor_from_name(Some("pointer"));

            self.row.set_orientation(gtk::Orientation::Horizontal);
            self.row.set_spacing(6);
            self.row.set_valign(gtk::Align::Center);

            self.icon_img.set_pixel_size(16);
            self.icon_img.set_valign(gtk::Align::Center);

            self.title_label.set_single_line_mode(true);
            self.title_label.set_valign(gtk::Align::Center);

            self.close_btn.set_icon_name("boxxy-window-close-symbolic");
            self.close_btn
                .set_css_classes(&["flat", "image-button", "tab-close-btn", "overview-close-btn"]);
            self.close_btn.set_valign(gtk::Align::Center);
            self.close_btn.set_focus_on_click(false);
            self.close_btn.set_tooltip_text(Some("Close Tab"));

            self.row.append(&self.icon_img);
            self.row.append(&self.title_label);
            self.row.append(&self.close_btn);
            self.row.set_parent(&*obj);
        }

        fn dispose(&self) {
            self.obj().unbind_page();
            if self.row.parent().is_some() {
                self.row.unparent();
            }
        }
    }

    impl WidgetImpl for PinnedOverviewChip {}
}

glib::wrapper! {
    pub struct PinnedOverviewChip(ObjectSubclass<pinned_imp::PinnedOverviewChip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PinnedOverviewChip {
    #[must_use]
    pub fn new(tab_view: &adw::TabView, page: &adw::TabPage) -> Self {
        let obj: Self = glib::Object::builder().build();
        obj.bind_page(tab_view, page);
        obj
    }

    pub fn unbind_page(&self) {
        let imp = self.imp();
        if let Some(page) = imp.page.borrow_mut().take() {
            for h in imp.page_handlers.borrow_mut().drain(..) {
                page.disconnect(h);
            }
        }
    }

    #[must_use]
    pub fn is_point_on_close_button(&self, x: f64, y: f64) -> bool {
        let close_btn = &self.imp().close_btn;
        self.pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|hit| hit == *close_btn || hit.is_ancestor(close_btn))
    }

    pub fn set_selected(&self, selected: bool) {
        if selected {
            self.set_state_flags(gtk::StateFlags::SELECTED, false);
            self.add_css_class("selected-card");
        } else {
            self.unset_state_flags(gtk::StateFlags::SELECTED);
            self.remove_css_class("selected-card");
        }
    }

    pub fn sync_from_page(&self) {
        let imp = self.imp();
        let Some(page) = imp.page.borrow().clone() else {
            return;
        };
        if let Some(icon) = page.icon() {
            imp.icon_img.set_from_gicon(&icon);
            imp.icon_img.set_visible(true);
        } else {
            imp.icon_img.set_visible(false);
        }
        imp.title_label.set_label(page.title().as_str());
    }

    fn bind_page(&self, tab_view: &adw::TabView, page: &adw::TabPage) {
        let imp = self.imp();
        *imp.page.borrow_mut() = Some(page.clone());

        let mut handlers = Vec::with_capacity(2);
        for prop in ["title", "icon"] {
            let chip_weak = self.downgrade();
            handlers.push(page.connect_notify_local(Some(prop), move |_, _| {
                if let Some(chip) = chip_weak.upgrade() {
                    chip.sync_from_page();
                }
            }));
        }
        *imp.page_handlers.borrow_mut() = handlers;
        self.sync_from_page();

        let tv_weak = tab_view.downgrade();
        let page_weak = page.downgrade();
        imp.close_btn.connect_clicked(move |_| {
            if let (Some(tv), Some(p)) = (tv_weak.upgrade(), page_weak.upgrade()) {
                tv.close_page(&p);
            }
        });
    }
}

#[must_use]
pub fn shorten_home_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "~".to_string();
    }
    if let Some(home) = std::env::var_os("HOME")
        && let Some(home_str) = home.to_str()
        && !home_str.is_empty()
        && let Some(rest) = trimmed.strip_prefix(home_str)
    {
        if rest.is_empty() {
            return "~".to_string();
        }
        if rest.starts_with('/') {
            return format!("~{rest}");
        }
    }
    trimmed.to_string()
}

fn unescape_basic_markup(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}
