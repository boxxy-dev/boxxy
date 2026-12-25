//! Boxxy neo-brutalist tactile and flush widget primitives built on Rune & `BoxxyTokens`.
//!
//! Enforces the exact Shadow vs. Non-Shadow visual hierarchy and unified `HeaderBar` / tactile
//! button geometry from `crates/themes/BOXXY_THEME_API.md` §4–5.

#![forbid(unsafe_code)]

use boxxy_themes::{BoxxyTokens, ThemeStyle, boxxy_tokens, type_scale};
use rune::{Anim, Color, Curve, Easing, El, Spring, col, el, row, text};
use rune_kit::Kit;

use crate::labeled_row::{labeled_row, row_labels};

/// Semantic tone for [`TactileButton`] and [`PillCtaButton`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TactileTone {
    /// Standard card-surface tactile button (`card_bg` / `card_fg`, hover `surface_hover`).
    #[default]
    Default,
    /// Primary interaction action (`accent` / `accent_fg`).
    Suggested,
    /// Supporting identity action (`secondary` / `secondary_fg`, e.g. Claw `Okay`).
    Secondary,
    /// Attention / discovery action (`highlight` / `highlight_fg`, e.g. `Boxxy Store`).
    Highlight,
    /// Destructive / dangerous action (`destructive_bg` / `destructive_fg`).
    Destructive,
    /// Embedded flush sub-button (`border: none`, `box_shadow: none`).
    Flat,
}

/// Width of a [`TactileSize::HeaderIcon`] button (`24pt` inner + `8pt` horizontal padding).
pub const HEADER_ICON_WIDTH: f32 = 40.0;
/// Height of a [`TactileSize::HeaderIcon`] button (`24pt` inner + `4pt` vertical padding).
pub const HEADER_ICON_HEIGHT: f32 = 32.0;

/// Side of a [`TactileSize::Icon`] button, and height of every other small control in a row.
pub const ICON_BUTTON_SIZE: f32 = 28.0;

/// Geometry preset for [`TactileButton`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TactileSize {
    /// Standard tactile button (`min_h: 34pt` = `24pt` inner + `5pt` vertical padding, `12pt` horizontal).
    #[default]
    Standard,
    /// Compact modifier (`.compact-btn`: `min_h: 24pt` = `20pt` inner + `2pt` vertical, `8pt` horizontal).
    Compact,
    /// Unified `40×32pt` `HeaderBar` / dialog icon button.
    HeaderIcon,
    /// `28×28pt` icon button at the end of a row (`−`, `+`, remove).
    Icon,
    /// Top-level mode switcher (`min_h: 48pt`) with the icon stacked above a bold label.
    Switcher,
}

impl TactileTone {
    fn colors(self, tok: &BoxxyTokens, selected: bool) -> (Color, Color, Color, Color) {
        if selected && self != Self::Flat {
            return if tok.style == ThemeStyle::Soft {
                toned(tok, tok.accent, tok.accent_fg)
            } else {
                (tok.accent, tok.accent_fg, tok.accent, tok.accent)
            };
        }
        match self {
            Self::Destructive if tok.style == ThemeStyle::Soft => {
                toned(tok, tok.destructive_bg, tok.destructive_fg)
            }
            Self::Default => toned(tok, tok.control_bg, tok.card_fg),
            Self::Suggested => toned(tok, tok.accent, tok.accent_fg),
            Self::Secondary => (
                tok.secondary,
                tok.secondary_fg,
                tok.hover_on(tok.secondary, tok.secondary_fg),
                tok.secondary,
            ),
            Self::Highlight => (
                tok.highlight,
                tok.highlight_fg,
                tok.hover_on(tok.highlight, tok.highlight_fg),
                tok.highlight,
            ),
            Self::Destructive => (
                tok.destructive_bg,
                tok.destructive_fg,
                tok.destructive_bg,
                tok.destructive_bg,
            ),
            Self::Flat => (
                Color::TRANSPARENT,
                tok.card_fg,
                tok.surface_hover,
                tok.surface_press,
            ),
        }
    }
}

/// Fill, text, hover and press colors of a control filled with `fill`.
fn toned(tok: &BoxxyTokens, fill: Color, fg: Color) -> (Color, Color, Color, Color) {
    (fill, fg, tok.hover_on(fill, fg), tok.press_on(fill, fg))
}

/// Tactile neo-brutalist button with `2pt` `ink_border`, `(2,3)` hard offset shadow,
/// instant 0-lag hover snap, and `(1,1)` physical press depression.
#[derive(Clone, Debug)]
pub struct TactileButton {
    key: String,
    label: Option<String>,
    icon_name: Option<String>,
    icon_color: Option<Color>,
    a11y_label: Option<String>,
    tone: TactileTone,
    size: TactileSize,
    selected: bool,
    disabled: bool,
    shadowless: bool,
    header_fg: Option<Color>,
}

impl TactileButton {
    #[must_use]
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: Some(label.into()),
            icon_name: None,
            icon_color: None,
            a11y_label: None,
            tone: TactileTone::Default,
            size: TactileSize::Standard,
            selected: false,
            disabled: false,
            shadowless: false,
            header_fg: None,
        }
    }

    /// Creates a `40×32pt` `HeaderBar` / dialog icon button (`BOXXY_THEME_API.md` §5.4).
    #[must_use]
    pub fn header_icon(
        key: impl Into<String>,
        icon_name: impl Into<String>,
        a11y_label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: None,
            icon_name: Some(icon_name.into()),
            icon_color: None,
            a11y_label: Some(a11y_label.into()),
            tone: TactileTone::Default,
            size: TactileSize::HeaderIcon,
            selected: false,
            disabled: false,
            shadowless: false,
            header_fg: None,
        }
    }

    /// Creates the standard `28×28pt` icon button for the end of a row.
    #[must_use]
    pub fn icon_only(
        key: impl Into<String>,
        icon_name: impl Into<String>,
        a11y_label: impl Into<String>,
    ) -> Self {
        Self {
            size: TactileSize::Icon,
            ..Self::header_icon(key, icon_name, a11y_label)
        }
    }

    /// Colors only the icon, e.g. red for a trash can.
    #[must_use]
    pub const fn icon_color(mut self, color: Color) -> Self {
        self.icon_color = Some(color);
        self
    }

    #[must_use]
    pub fn icon(mut self, icon_name: impl Into<String>) -> Self {
        self.icon_name = Some(icon_name.into());
        self
    }

    #[must_use]
    pub const fn tone(mut self, tone: TactileTone) -> Self {
        self.tone = tone;
        self
    }

    #[must_use]
    pub const fn compact_btn(mut self) -> Self {
        self.size = TactileSize::Compact;
        self
    }

    /// Stacks the icon above the label for top-level mode switchers (`Claw` | `Bookmarks` | `Colors`).
    #[must_use]
    pub const fn switcher(mut self) -> Self {
        self.size = TactileSize::Switcher;
        self
    }

    #[must_use]
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Disables the drop shadow while preserving the `2pt` ink border (e.g. flush tabs/strips).
    #[must_use]
    pub const fn flush(mut self) -> Self {
        self.shadowless = true;
        self
    }

    /// For a button in a header bar whose text is `fg`. The soft style then only fills it on hover.
    #[must_use]
    pub const fn in_header(mut self, fg: Color) -> Self {
        self.header_fg = Some(fg);
        self
    }

    #[must_use]
    pub fn a11y_label(mut self, label: impl Into<String>) -> Self {
        self.a11y_label = Some(label.into());
        self
    }

    /// Builds the button [`El`] without a press handler (caller may chain `.on_press(...)`).
    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let bare_fg = self.header_fg.filter(|_| {
            tok.style == ThemeStyle::Soft && self.tone == TactileTone::Default && !self.selected
        });
        let (fill, fg, hover_fill, press_fill) = match bare_fg {
            Some(fg) => (
                Color::TRANSPARENT,
                fg,
                tok.bare_hover(fg),
                tok.bare_press(fg),
            ),
            None => self.tone.colors(&tok, self.selected),
        };
        let is_flat = self.tone == TactileTone::Flat || bare_fg.is_some();

        let mut content = if self.size == TactileSize::Switcher {
            col().w_full().min_w(0.0).items_center().center().gap(2.0)
        } else {
            row().items_center().center().gap(6.0)
        };
        if let Some(ref ic) = self.icon_name {
            let icon_size = match self.size {
                TactileSize::Compact | TactileSize::Icon => 14.0,
                TactileSize::Standard | TactileSize::HeaderIcon | TactileSize::Switcher => 16.0,
            };
            content = content.child(boxxy_gpa::icon_el(
                ic,
                icon_size,
                self.icon_color.unwrap_or(fg),
            ));
        }
        if let Some(text_label) = self.label.as_deref().filter(|l| !l.is_empty()) {
            let font = match self.size {
                TactileSize::Compact
                | TactileSize::Standard
                | TactileSize::HeaderIcon
                | TactileSize::Icon => type_scale::HEADING,
                TactileSize::Switcher => type_scale::em(0.75, 700.0),
            };
            content = content.child(text(text_label).shrink().truncate().font(font).color(fg));
        }

        let accessible_name = self
            .a11y_label
            .or(self.label)
            .unwrap_or_else(|| self.key.clone());

        let mut btn = el()
            .key(self.key)
            .role("button")
            .label(accessible_name)
            .focusable(!self.disabled)
            .radius(kit.radius.md)
            .fill(fill)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .center()
            .child(content);

        btn = match self.size {
            TactileSize::Standard => btn.min_h(34.0).px(12.0).py(5.0),
            TactileSize::Compact => btn.min_h(24.0).px(8.0).py(2.0),
            TactileSize::HeaderIcon => btn.size(HEADER_ICON_WIDTH, HEADER_ICON_HEIGHT),
            TactileSize::Icon => btn.size(ICON_BUTTON_SIZE, ICON_BUTTON_SIZE),
            TactileSize::Switcher => btn.min_h(48.0).px(4.0).py(5.0),
        };

        if !is_flat {
            btn = btn.border(tok.border_width, tok.control_border);
            if !self.shadowless {
                btn = btn.box_shadow(tok.shadow_control);
            }
        }

        if self.disabled {
            btn = btn.opacity(0.48);
        } else {
            btn = btn.hover_fill(hover_fill).press_fill(press_fill);
            if !is_flat && !self.shadowless {
                btn = btn.press_offset(tok.press_shift, tok.press_shift);
            }
        }

        btn
    }
}

/// Prominent dialog footer CTA button (`Done`, `Save`, `Apply`, `Cancel`, `Boxxy Store`).
///
/// Uses boxy-rounded `10pt` corners, `32pt` min-height, `7pt 22pt` padding, and elevated `(3,4)`
/// hard-edge offset shadow.
#[derive(Clone, Debug)]
pub struct PillCtaButton {
    key: String,
    label: String,
    icon_name: Option<String>,
    tone: TactileTone,
    disabled: bool,
}

impl PillCtaButton {
    #[must_use]
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon_name: None,
            tone: TactileTone::Suggested,
            disabled: false,
        }
    }

    #[must_use]
    pub fn icon(mut self, icon_name: impl Into<String>) -> Self {
        self.icon_name = Some(icon_name.into());
        self
    }

    #[must_use]
    pub const fn tone(mut self, tone: TactileTone) -> Self {
        self.tone = tone;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let (fill, fg, hover_fill, press_fill) = self.tone.colors(&tok, false);

        let mut content = row().items_center().center().gap(6.0);
        if let Some(ref ic) = self.icon_name {
            content = content.child(boxxy_gpa::icon_el(ic, 16.0, fg));
        }
        content = content.child(
            text(self.label.as_str())
                .shrink()
                .font(type_scale::HEADING)
                .color(fg),
        );

        let mut btn = el()
            .key(self.key)
            .role("button")
            .label(self.label)
            .focusable(!self.disabled)
            .items_center()
            .justify_center()
            .min_w(72.0)
            .min_h(34.0)
            .px(22.0)
            .py(6.0)
            .radius(kit.radius.lg)
            .fill(fill)
            .border(tok.border_width, tok.control_border)
            .box_shadow(tok.shadow_card)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .child(content);

        if self.disabled {
            btn = btn.opacity(0.48);
        } else {
            btn = btn
                .hover_fill(hover_fill)
                .press_fill(press_fill)
                .press_offset(tok.press_shift, tok.press_shift);
        }

        btn
    }
}

/// Horizontal segmented control bar casting a single outer `(2,3)` hard shadow with flush
/// `2pt` inner `ink_border` dividers and zero per-segment shadows (`BOXXY_THEME_API.md` §4).
#[derive(Default)]
pub struct LinkedStrip {
    key: String,
    segments: Vec<El>,
}

impl LinkedStrip {
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            segments: Vec::new(),
        }
    }

    /// Appends a flush segment [`El`] to the strip.
    #[must_use]
    pub fn segment(mut self, seg: El) -> Self {
        self.segments.push(seg);
        self
    }

    /// Appends a text/icon segment styled for inside a [`LinkedStrip`].
    #[must_use]
    pub fn button_segment(
        self,
        key: impl Into<String>,
        label: impl Into<String>,
        icon_name: Option<&str>,
        active: bool,
        kit: &Kit,
    ) -> Self {
        let tok = boxxy_tokens(kit);
        let (fill, fg) = if active {
            (tok.accent, tok.accent_fg)
        } else {
            (tok.control_bg, tok.card_fg)
        };
        let label_str = label.into();
        let mut inner = row().items_center().center().gap(5.0);
        if let Some(ic) = icon_name {
            inner = inner.child(boxxy_gpa::icon_el(ic, 15.0, fg));
        }
        if !label_str.is_empty() {
            inner = inner.child(
                text(label_str.as_str())
                    .shrink()
                    .font(type_scale::HEADING)
                    .color(fg),
            );
        }
        let seg = el()
            .key(key.into())
            .role("button")
            .label(label_str)
            .focusable(true)
            .min_h(30.0)
            .px(12.0)
            .py(5.0)
            .fill(fill)
            .hover_fill(tok.hover_on(fill, fg))
            .press_fill(tok.press_on(fill, fg))
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .child(inner);
        self.segment(seg)
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let inner_radius = (kit.radius.md - tok.border_width).max(0.0);
        let mut inner = row().items_center().clip_rounded(inner_radius);

        let count = self.segments.len();
        for (idx, seg) in self.segments.into_iter().enumerate() {
            inner = inner.child(seg);
            if idx + 1 < count {
                inner = inner.child(el().w(tok.border_width).h_full().fill(tok.ink_border));
            }
        }

        row()
            .key(self.key)
            .items_center()
            .radius(kit.radius.md)
            .fill(tok.control_bg)
            .border(tok.border_width, tok.control_border)
            .border_layout()
            .box_shadow(tok.shadow_control)
            .child(inner)
    }
}

/// Structured neo-brutalist preference group container (`8pt` radius, `2pt` `ink_border` with
/// `.border_layout()`, `(2,3)` hard shadow, inner `6pt` rounded clip, and recessed `1.5pt` grooves).
#[derive(Default)]
pub struct BoxedList {
    key: String,
    below: Option<Color>,
    rows: Vec<El>,
}

impl BoxedList {
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            below: None,
            rows: Vec::new(),
        }
    }

    /// The background the list is on, if it is not `window_bg`.
    #[must_use]
    pub const fn below(mut self, color: Color) -> Self {
        self.below = Some(color);
        self
    }

    #[must_use]
    pub fn row(mut self, item: El) -> Self {
        self.rows.push(item);
        self
    }

    #[must_use]
    pub fn rows(mut self, items: impl IntoIterator<Item = El>) -> Self {
        self.rows.extend(items);
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let groove = tok.ink_border.alpha(0.55);
        let inner_radius = (kit.radius.md - tok.border_width).max(0.0);
        let inner_key = format!("{}-inner", self.key);

        let mut inner = col().key(inner_key).w_full().clip_rounded(inner_radius);
        let count = self.rows.len();
        for (idx, item) in self.rows.into_iter().enumerate() {
            inner = inner.child(item);
            if idx + 1 < count {
                inner = inner.child(el().w_full().h(tok.thin_border).fill(groove));
            }
        }

        col()
            .key(self.key)
            .w_full()
            .radius(kit.radius.md)
            .fill(tok.panel(tok.card_bg, self.below.unwrap_or(tok.window_bg)))
            .border(tok.border_width, tok.panel_border)
            .border_layout()
            .box_shadow(tok.shadow_control)
            .child(inner)
    }
}

/// Standard row inside a [`BoxedList`] with title, optional subtitle, and trailing widget slot.
pub struct BoxedRow {
    key: String,
    title: String,
    subtitle: Option<String>,
    trailing: Option<El>,
    activatable: bool,
}

impl BoxedRow {
    #[must_use]
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            subtitle: None,
            trailing: None,
            activatable: false,
        }
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    #[must_use]
    pub fn trailing(mut self, trailing: El) -> Self {
        self.trailing = Some(trailing);
        self
    }

    #[must_use]
    pub const fn activatable(mut self, activatable: bool) -> Self {
        self.activatable = activatable;
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let labels = row_labels(&self.title, self.subtitle.as_deref(), kit);
        let mut r = match self.trailing {
            Some(trailing) => labeled_row(labels, trailing),
            None => row().w_full().child(labels),
        }
        .key(self.key)
        .px(14.0)
        .py(10.0)
        .fill(Color::TRANSPARENT);
        if self.activatable {
            r = r
                .role("button")
                .label(self.title)
                .focusable(true)
                .hover_fill(tok.window_bg)
                .hover_motion(Anim::INSTANT, Anim::INSTANT);
        }
        r
    }
}

const SWITCH_SLIDE: Curve = Curve::tween(0.15, Easing::EASE_OUT);
const SWITCH_COLOR_SPRING: Spring = Spring::new(0.15, 0.0);

/// Neo-brutalist pill toggle switch (`46×26 pt` pill track, `2 pt` `ink_border`,
/// `18×18 pt` circular knob that slides over) matching `boxxy/inputs.css`.
#[derive(Clone, Debug)]
pub struct BoxxySwitch {
    key: String,
    value: bool,
    a11y_label: Option<String>,
    disabled: bool,
}

impl BoxxySwitch {
    #[must_use]
    pub fn new(key: impl Into<String>, value: bool) -> Self {
        Self {
            key: key.into(),
            value,
            a11y_label: None,
            disabled: false,
        }
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn a11y_label(mut self, label: impl Into<String>) -> Self {
        self.a11y_label = Some(label.into());
        self
    }

    /// Builds the switch [`El`] without a press handler (caller may chain `.on_press(...)`).
    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let track_fill = if self.value { tok.accent } else { tok.trough };
        let track_hover = if self.value {
            tok.accent
        } else {
            tok.trough.mix(tok.accent, 0.16)
        };
        let knob_fill = if self.value {
            tok.window_bg
        } else {
            tok.card_fg
        };

        let knob = el()
            .size(18.0, 18.0)
            .radius(9999.0)
            .fill(knob_fill)
            .border(tok.thin_border, tok.control_border)
            .motion(SWITCH_COLOR_SPRING)
            .frame_motion(SWITCH_SLIDE);

        let accessible_name = self.a11y_label.unwrap_or_else(|| self.key.clone());

        let mut track = row()
            .key(self.key)
            .role("switch")
            .checked(self.value)
            .label(accessible_name)
            .focusable(!self.disabled)
            .size(46.0, 26.0)
            .px(2.0)
            .radius(9999.0)
            .items_center()
            .fill(track_fill)
            .border(tok.border_width, tok.control_border)
            .border_layout()
            .motion(SWITCH_COLOR_SPRING)
            .frame_motion(Anim::INSTANT)
            .hover_motion(Anim::INSTANT, Anim::INSTANT);

        if self.disabled {
            track = track.opacity(0.48);
        } else {
            track = track.hover_fill(track_hover);
        }

        if self.value {
            track.justify_end().child(knob)
        } else {
            track.justify_start().child(knob)
        }
    }

    /// Builds the switch [`El`] and attaches `on_toggle` strictly when `!self.disabled`.
    #[must_use]
    pub fn build_with_toggle<S: 'static>(
        self,
        kit: &Kit,
        on_toggle: impl Fn(&mut S) + 'static,
    ) -> El {
        let disabled = self.disabled;
        let el = self.build(kit);
        if disabled { el } else { el.on_press(on_toggle) }
    }
}

/// GPU-painted circular color swatch with `2pt` `ink_border` and optional active ring.
#[derive(Clone, Debug)]
pub struct ColorDot {
    key: String,
    color: Color,
    size: f32,
    selected: bool,
    a11y_label: Option<String>,
}

impl ColorDot {
    #[must_use]
    pub fn new(key: impl Into<String>, color: Color) -> Self {
        Self {
            key: key.into(),
            color,
            size: 20.0,
            selected: false,
            a11y_label: None,
        }
    }

    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    #[must_use]
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    #[must_use]
    pub fn a11y_label(mut self, label: impl Into<String>) -> Self {
        self.a11y_label = Some(label.into());
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let dot = el()
            .key(self.key.clone())
            .size(self.size, self.size)
            .radius(self.size * 0.5)
            .fill(self.color)
            .border(tok.border_width, tok.ink_border);

        let dot = if let Some(label) = self.a11y_label {
            dot.role("button").label(label).focusable(true)
        } else {
            dot
        };

        if self.selected {
            el().key(format!("{}-ring", self.key))
                .size(self.size + 6.0, self.size + 6.0)
                .center()
                .radius(f32::midpoint(self.size, 6.0))
                .border(2.0, tok.accent)
                .child(dot)
        } else {
            dot
        }
    }
}
