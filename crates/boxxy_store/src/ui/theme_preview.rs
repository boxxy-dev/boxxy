#![allow(clippy::many_single_char_names, clippy::suboptimal_flops)]

//! Zero-image, zero-`GtkCssProvider` GSK `snapshot()` Live Mini-UI Preview widget for Boxxy Themes.
//!
//! Renders a miniature neo-brutalist Boxxy Terminal window (headerbar, active/inactive tabs,
//! sidebar with selected navigation pill, main card with the 3-color identity triad buttons/chips,
//! floating context-menu popover, `2px` `ink_border` outlines, and hard offset `shadow`) directly
//! from [`AppThemeColors`].

use boxxy_themes::app_theme::{AppThemeColors, builtin_app_themes, sanitize_hex_color};
use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene::{Rect, Size};
use gtk4::gsk::RoundedRect;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use std::cell::Cell;

const MIN_PREVIEW_HEIGHT: i32 = 148;
const MAX_PREVIEW_HEIGHT: i32 = 196;

#[derive(Clone, Copy)]
struct ParsedThemeRgba {
    window_bg: gdk::RGBA,
    window_fg: gdk::RGBA,
    sidebar_bg: gdk::RGBA,
    sidebar_fg: gdk::RGBA,
    card_bg: gdk::RGBA,
    card_fg: gdk::RGBA,
    headerbar_bg: gdk::RGBA,
    headerbar_fg: gdk::RGBA,
    popover_bg: gdk::RGBA,
    popover_fg: gdk::RGBA,
    accent: gdk::RGBA,
    accent_fg: gdk::RGBA,
    secondary: gdk::RGBA,
    secondary_fg: gdk::RGBA,
    highlight: gdk::RGBA,
    highlight_fg: gdk::RGBA,
    ink_border: gdk::RGBA,
    shadow: gdk::RGBA,
}

impl ParsedThemeRgba {
    fn from_colors(c: &AppThemeColors) -> Self {
        Self {
            window_bg: parse_hex(&c.window_bg),
            window_fg: parse_hex(&c.window_fg),
            sidebar_bg: parse_hex(&c.sidebar_bg),
            sidebar_fg: parse_hex(&c.sidebar_fg),
            card_bg: parse_hex(&c.card_bg),
            card_fg: parse_hex(&c.card_fg),
            headerbar_bg: parse_hex(&c.headerbar_bg),
            headerbar_fg: parse_hex(&c.headerbar_fg),
            popover_bg: parse_hex(&c.popover_bg),
            popover_fg: parse_hex(&c.popover_fg),
            accent: parse_hex(&c.accent),
            accent_fg: parse_hex(&c.accent_fg),
            secondary: parse_hex(&c.secondary),
            secondary_fg: parse_hex(&c.secondary_fg),
            highlight: parse_hex(&c.highlight),
            highlight_fg: parse_hex(&c.highlight_fg),
            ink_border: parse_hex(&c.ink_border),
            shadow: parse_hex(&c.shadow),
        }
    }
}

fn parse_hex(raw: &str) -> gdk::RGBA {
    let safe = sanitize_hex_color(raw).unwrap_or_else(|| "#1d1d20".to_string());
    let mut rgba = gdk::RGBA::parse(&safe).unwrap_or(gdk::RGBA::BLACK);
    rgba.set_alpha(1.0);
    rgba
}

fn with_alpha(mut c: gdk::RGBA, alpha: f32) -> gdk::RGBA {
    c.set_alpha(alpha.clamp(0.0, 1.0));
    c
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> RoundedRect {
    let radius = Size::new(r, r);
    RoundedRect::new(Rect::new(x, y, w, h), radius, radius, radius, radius)
}

fn fill_rounded(snapshot: &gtk::Snapshot, rect: &RoundedRect, color: &gdk::RGBA) {
    snapshot.push_rounded_clip(rect);
    snapshot.append_color(color, rect.bounds());
    snapshot.pop();
}

#[allow(clippy::too_many_arguments)]
fn draw_tactile_box(
    snapshot: &gtk::Snapshot,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    fill: &gdk::RGBA,
    ink: &gdk::RGBA,
    border_w: f32,
    shadow: Option<(&gdk::RGBA, f32, f32)>,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if let Some((sh_col, dx, dy)) = shadow {
        let sh_rr = rounded_rect(x + dx, y + dy, w, h, radius);
        fill_rounded(snapshot, &sh_rr, sh_col);
    }
    let rr = rounded_rect(x, y, w, h, radius);
    fill_rounded(snapshot, &rr, fill);
    if border_w > 0.0 {
        snapshot.append_border(
            &rr,
            &[border_w, border_w, border_w, border_w],
            &[*ink, *ink, *ink, *ink],
        );
    }
}

mod imp {
    #[allow(clippy::wildcard_imports)]
    use super::*;

    pub struct ThemeMiniPreview {
        pub(super) palette: Cell<ParsedThemeRgba>,
    }

    impl Default for ThemeMiniPreview {
        fn default() -> Self {
            let default_colors = builtin_app_themes()
                .into_iter()
                .next()
                .expect("builtin themes non-empty")
                .colors;
            Self {
                palette: Cell::new(ParsedThemeRgba::from_colors(&default_colors)),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ThemeMiniPreview {
        const NAME: &'static str = "BoxxyStoreThemeMiniPreview";
        type Type = super::ThemeMiniPreview;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for ThemeMiniPreview {}

    impl WidgetImpl for ThemeMiniPreview {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (260, 420, -1, -1),
                gtk::Orientation::Vertical => {
                    let h = if for_size > 0 {
                        ((for_size * 7) / 18).clamp(MIN_PREVIEW_HEIGHT, MAX_PREVIEW_HEIGHT)
                    } else {
                        172
                    };
                    (MIN_PREVIEW_HEIGHT, h, -1, -1)
                }
                _ => (260, 172, -1, -1),
            }
        }

        #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let full_w = self.obj().width() as f32;
            let full_h = self.obj().height() as f32;
            if full_w < 60.0 || full_h < 60.0 {
                return;
            }

            let c = self.palette.get();

            // Inset miniature window inside the preview frame so its hard offset shadow breathes cleanly.
            let pad_x = 12.0_f32;
            let pad_y = 10.0_f32;
            let win_x = pad_x;
            let win_y = pad_y;
            let win_w = (full_w - pad_x * 2.0 - 4.0).max(40.0);
            let win_h = (full_h - pad_y * 2.0 - 5.0).max(40.0);
            let win_r = 10.0_f32;

            // Outer drop shadow for the miniature window
            let win_shadow = rounded_rect(win_x + 4.0, win_y + 5.0, win_w, win_h, win_r);
            fill_rounded(snapshot, &win_shadow, &c.shadow);

            let win_rr = rounded_rect(win_x, win_y, win_w, win_h, win_r);
            snapshot.push_rounded_clip(&win_rr);

            // 1. Base window canvas
            snapshot.append_color(&c.window_bg, &Rect::new(win_x, win_y, win_w, win_h));

            // Layout metrics
            let header_h = 30.0_f32;
            let sidebar_w = (win_w * 0.27).clamp(84.0, 140.0).round();
            let body_y = win_y + header_h;
            let body_h = (win_h - header_h).max(20.0);

            // 2. Left Sidebar surface + right ink divider
            snapshot.append_color(&c.sidebar_bg, &Rect::new(win_x, body_y, sidebar_w, body_h));
            snapshot.append_color(
                &c.ink_border,
                &Rect::new(win_x + sidebar_w - 2.0, body_y, 2.0, body_h),
            );

            // 3. Top Headerbar surface + bottom ink divider
            snapshot.append_color(&c.headerbar_bg, &Rect::new(win_x, win_y, win_w, header_h));
            snapshot.append_color(
                &c.ink_border,
                &Rect::new(win_x, win_y + header_h - 2.0, win_w, 2.0),
            );

            // Headerbar controls: left sidebar toggle button
            draw_tactile_box(
                snapshot,
                win_x + 8.0,
                win_y + 6.0,
                17.0,
                16.0,
                5.0,
                &c.card_bg,
                &c.ink_border,
                1.5,
                Some((&c.shadow, 1.5, 1.5)),
            );
            fill_rounded(
                snapshot,
                &rounded_rect(win_x + 12.0, win_y + 13.0, 9.0, 2.0, 1.0),
                &with_alpha(c.headerbar_fg, 0.80),
            );

            // Active tab (`accent`) and inactive tab (`card_bg`)
            let tab1_x = win_x + 34.0;
            let tab_w = ((win_w - 110.0) * 0.36).clamp(52.0, 108.0);
            draw_tactile_box(
                snapshot,
                tab1_x,
                win_y + 5.0,
                tab_w,
                18.0,
                5.0,
                &c.accent,
                &c.ink_border,
                1.5,
                None,
            );
            fill_rounded(
                snapshot,
                &rounded_rect(tab1_x + 8.0, win_y + 12.5, (tab_w - 16.0).max(12.0), 3.0, 1.5),
                &with_alpha(c.accent_fg, 0.85),
            );

            let tab2_x = tab1_x + tab_w + 5.0;
            draw_tactile_box(
                snapshot,
                tab2_x,
                win_y + 5.0,
                tab_w,
                18.0,
                5.0,
                &c.card_bg,
                &c.ink_border,
                1.5,
                None,
            );
            fill_rounded(
                snapshot,
                &rounded_rect(tab2_x + 8.0, win_y + 12.5, (tab_w - 20.0).max(10.0), 3.0, 1.5),
                &with_alpha(c.card_fg, 0.55),
            );

            // Right window control buttons
            for i in 0..2_u8 {
                let bx = win_x + win_w - 44.0 + f32::from(i) * 19.0;
                draw_tactile_box(
                    snapshot,
                    bx,
                    win_y + 6.0,
                    15.0,
                    15.0,
                    4.5,
                    &c.card_bg,
                    &c.ink_border,
                    1.5,
                    Some((&c.shadow, 1.0, 1.5)),
                );
            }

            // 4. Sidebar rows: selected accent pill, 2 muted rows, and bottom highlight Store CTA
            let sb_pad = 8.0_f32;
            let sb_inner_w = (sidebar_w - sb_pad * 2.0 - 2.0).max(32.0);
            draw_tactile_box(
                snapshot,
                win_x + sb_pad,
                body_y + 8.0,
                sb_inner_w,
                18.0,
                6.0,
                &c.accent,
                &c.ink_border,
                1.5,
                Some((&c.shadow, 1.5, 2.0)),
            );
            fill_rounded(
                snapshot,
                &rounded_rect(win_x + sb_pad + 7.0, body_y + 15.5, sb_inner_w * 0.58, 3.0, 1.5),
                &with_alpha(c.accent_fg, 0.88),
            );

            for (row_idx, frac) in [(0_u8, 0.68_f32), (1_u8, 0.50_f32)] {
                let ry = body_y + 34.0 + f32::from(row_idx) * 16.0;
                if ry + 10.0 < win_y + win_h - 24.0 {
                    fill_rounded(
                        snapshot,
                        &rounded_rect(win_x + sb_pad + 5.0, ry, sb_inner_w * frac, 3.5, 1.75),
                        &with_alpha(c.sidebar_fg, 0.45),
                    );
                }
            }

            // Bottom sidebar highlight CTA pill ("Boxxy Store")
            if body_h >= 78.0 {
                let cta_y = win_y + win_h - 24.0;
                draw_tactile_box(
                    snapshot,
                    win_x + sb_pad,
                    cta_y,
                    sb_inner_w,
                    16.0,
                    8.0,
                    &c.highlight,
                    &c.ink_border,
                    1.5,
                    Some((&c.shadow, 1.5, 2.0)),
                );
                fill_rounded(
                    snapshot,
                    &rounded_rect(
                        win_x + sb_pad + sb_inner_w * 0.22,
                        cta_y + 6.5,
                        sb_inner_w * 0.56,
                        3.0,
                        1.5,
                    ),
                    &with_alpha(c.highlight_fg, 0.88),
                );
            }

            // 5. Main Content Area: card + 3-color identity triad + floating popover sample
            let content_x = win_x + sidebar_w + 12.0;
            let content_w = (win_x + win_w - content_x - 12.0).max(60.0);
            let card_h = (body_h - 22.0).clamp(58.0, 94.0);
            let card_y = body_y + 10.0;

            // Main elevated content card (`card_bg`)
            let main_card_w = (content_w * 0.72).max(90.0);
            draw_tactile_box(
                snapshot,
                content_x,
                card_y,
                main_card_w,
                card_h,
                8.0,
                &c.card_bg,
                &c.ink_border,
                2.0,
                Some((&c.shadow, 2.5, 3.0)),
            );

            // Simulated heading & caption inside main card
            fill_rounded(
                snapshot,
                &rounded_rect(content_x + 11.0, card_y + 11.0, main_card_w * 0.46, 4.5, 2.0),
                &with_alpha(c.card_fg, 0.86),
            );
            fill_rounded(
                snapshot,
                &rounded_rect(content_x + 11.0, card_y + 21.0, main_card_w * 0.72, 3.0, 1.5),
                &with_alpha(c.card_fg, 0.42),
            );
            fill_rounded(
                snapshot,
                &rounded_rect(content_x + 11.0, card_y + 28.0, main_card_w * 0.54, 3.0, 1.5),
                &with_alpha(c.window_fg, 0.30),
            );

            // 3-Color Identity Triad pills inside main card: Accent CTA, Secondary Tag, Highlight Badge
            let pills_y = card_y + card_h - 25.0;
            let p1_w = (main_card_w * 0.28).clamp(34.0, 62.0);
            let p2_w = (main_card_w * 0.24).clamp(30.0, 54.0);
            let p3_w = (main_card_w * 0.22).clamp(28.0, 50.0);

            draw_tactile_box(
                snapshot,
                content_x + 11.0,
                pills_y,
                p1_w,
                16.0,
                7.0,
                &c.accent,
                &c.ink_border,
                1.5,
                Some((&c.shadow, 1.5, 2.0)),
            );
            fill_rounded(
                snapshot,
                &rounded_rect(content_x + 17.0, pills_y + 6.5, (p1_w - 12.0).max(8.0), 3.0, 1.5),
                &with_alpha(c.accent_fg, 0.88),
            );

            let p2_x = content_x + 11.0 + p1_w + 7.0;
            draw_tactile_box(
                snapshot,
                p2_x,
                pills_y + 1.0,
                p2_w,
                14.0,
                7.0,
                &c.secondary,
                &c.ink_border,
                1.5,
                None,
            );
            fill_rounded(
                snapshot,
                &rounded_rect(p2_x + 6.0, pills_y + 6.5, (p2_w - 12.0).max(6.0), 3.0, 1.5),
                &with_alpha(c.secondary_fg, 0.88),
            );

            let p3_x = p2_x + p2_w + 6.0;
            if p3_x + p3_w < content_x + main_card_w - 6.0 {
                draw_tactile_box(
                    snapshot,
                    p3_x,
                    pills_y + 1.0,
                    p3_w,
                    14.0,
                    7.0,
                    &c.highlight,
                    &c.ink_border,
                    1.5,
                    None,
                );
                fill_rounded(
                    snapshot,
                    &rounded_rect(p3_x + 6.0, pills_y + 6.5, (p3_w - 12.0).max(6.0), 3.0, 1.5),
                    &with_alpha(c.highlight_fg, 0.88),
                );
            }

            // 6. Floating miniature Popover card on the right (`popover_bg` + inner `card_bg` strip)
            let pop_w = (content_w * 0.32).clamp(64.0, 108.0);
            let pop_h = 54.0_f32;
            let pop_x = content_x + content_w - pop_w - 2.0;
            let pop_y = (body_y + body_h - pop_h - 10.0).max(body_y + 14.0);
            if pop_x > content_x + 36.0 {
                draw_tactile_box(
                    snapshot,
                    pop_x,
                    pop_y,
                    pop_w,
                    pop_h,
                    7.0,
                    &c.popover_bg,
                    &c.ink_border,
                    1.8,
                    Some((&c.shadow, 3.0, 3.5)),
                );
                // Inner linked strip (`card_bg`) demonstrating popover_bg vs card_bg contrast
                draw_tactile_box(
                    snapshot,
                    pop_x + 6.0,
                    pop_y + 6.0,
                    pop_w - 12.0,
                    14.0,
                    4.0,
                    &c.card_bg,
                    &c.ink_border,
                    1.2,
                    None,
                );
                // Hovered menu row (`accent`)
                draw_tactile_box(
                    snapshot,
                    pop_x + 6.0,
                    pop_y + 24.0,
                    pop_w - 12.0,
                    12.0,
                    4.0,
                    &c.accent,
                    &c.ink_border,
                    1.2,
                    None,
                );
                // Normal menu item bar (`popover_fg`)
                fill_rounded(
                    snapshot,
                    &rounded_rect(pop_x + 9.0, pop_y + 41.5, (pop_w - 24.0).max(12.0), 3.0, 1.5),
                    &with_alpha(c.popover_fg, 0.65),
                );
            }

            snapshot.pop();

            // Outer 2px ink outline around the miniature window
            snapshot.append_border(
                &win_rr,
                &[2.0, 2.0, 2.0, 2.0],
                &[c.ink_border, c.ink_border, c.ink_border, c.ink_border],
            );
        }
    }
}

glib::wrapper! {
    pub struct ThemeMiniPreview(ObjectSubclass<imp::ThemeMiniPreview>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for ThemeMiniPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeMiniPreview {
    #[must_use]
    pub fn new() -> Self {
        let obj: Self = glib::Object::new();
        obj.add_css_class("store-theme-preview-frame");
        obj.set_hexpand(true);
        obj
    }

    pub fn set_colors(&self, colors: &AppThemeColors) {
        self.imp()
            .palette
            .set(ParsedThemeRgba::from_colors(colors));
        self.queue_draw();
    }
}
