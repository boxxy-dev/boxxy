//! [`EditableAvatar`], the user's picture as a button to change it.

#![forbid(unsafe_code)]

use boxxy_themes::boxxy_tokens;
use rune::{Anim, Color, El, Pixels, TextStyle, el, text};
use rune_kit::Kit;

use crate::spinner::boxxy_spinner;

/// Standard [`EditableAvatar`] diameter in logical points (`52 pt`).
pub const EDITABLE_AVATAR_SIZE: f32 = 52.0;

/// Circular `52pt` user avatar with a pen badge. Pressing it changes the picture, and hovering over
/// a picture shows an `×` that removes it.
pub struct EditableAvatar {
    key: String,
    pixels: Option<Pixels>,
    initials: String,
    accent: Option<Color>,
    size: f32,
    loading: bool,
}

impl EditableAvatar {
    #[must_use]
    pub fn new(key: impl Into<String>, initials: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            pixels: None,
            initials: initials.into(),
            accent: None,
            size: EDITABLE_AVATAR_SIZE,
            loading: false,
        }
    }

    #[must_use]
    pub fn pixels(mut self, pixels: Option<Pixels>) -> Self {
        self.pixels = pixels;
        self
    }

    #[must_use]
    pub const fn accent(mut self, color: Color) -> Self {
        self.accent = Some(color);
        self
    }

    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Shows a spinner over the picture, which cannot be pressed meanwhile.
    #[must_use]
    pub const fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    #[must_use]
    pub fn build<S: 'static>(
        self,
        kit: &Kit,
        on_edit: impl Fn(&mut S) + 'static,
        on_remove: impl Fn(&mut S) + 'static,
    ) -> El {
        const BADGE: f32 = 26.0;
        /// How far the badges stick out of the picture.
        const OUT: f32 = 3.0;

        let tok = boxxy_tokens(kit);
        let radius = self.size * 0.5;
        let far = self.size - BADGE + OUT;
        let badge = |y: f32| {
            el().absolute(far, y)
                .size(BADGE, BADGE)
                .center()
                .radius(BADGE * 0.5)
                .fill(tok.card_bg)
                .border(tok.thin_border, tok.ink_border)
                .hover_motion(Anim::INSTANT, Anim::INSTANT)
                .group_motion(Anim::INSTANT, Anim::INSTANT)
        };

        let mut avatar = el()
            .key(format!("{}-edit", self.key))
            .role("button")
            .label("Change picture")
            .focusable(true)
            .size(self.size, self.size)
            .center()
            .radius(radius)
            .box_shadow(tok.shadow_control)
            .on_press(on_edit);
        avatar = if let Some(ref px) = self.pixels {
            avatar.pixels(px)
        } else {
            avatar.fill(self.accent.unwrap_or(tok.accent)).child(
                text(self.initials.as_str())
                    .font(TextStyle::new(self.size * 0.36, 700.0))
                    .color(tok.accent_fg),
            )
        };
        avatar = avatar.child(
            el().absolute(0.0, 0.0)
                .size(self.size, self.size)
                .radius(radius)
                .border(tok.border_width, tok.ink_border),
        );
        if !self.loading {
            avatar = avatar.child(badge(far).group_fill(tok.accent).a11y_hidden().child(
                boxxy_gpa::icon_el("boxxy-pencil", 15.0, tok.card_fg).group_color(tok.accent_fg),
            ));
        }

        let whole = el()
            .key(self.key.clone())
            .size(self.size, self.size)
            .hover_group()
            .child(avatar);
        if self.loading {
            return whole.child(
                el().key(format!("{}-loading", self.key))
                    .role("status")
                    .label("Loading picture")
                    .absolute(0.0, 0.0)
                    .size(self.size, self.size)
                    .center()
                    .radius(radius)
                    .fill(tok.card_bg.alpha(0.85))
                    .border(tok.border_width, tok.ink_border)
                    .on_press(|_: &mut S| {})
                    .focusable(false)
                    .child(boxxy_spinner(self.size * 0.55)),
            );
        }
        if self.pixels.is_none() {
            return whole;
        }
        whole.child(
            badge(-OUT)
                .key(format!("{}-remove", self.key))
                .role("button")
                .label("Remove picture")
                .focusable(true)
                .hover_fill(tok.destructive_bg)
                .group_opacity(0.0, 1.0)
                .on_press(on_remove)
                .child(boxxy_gpa::icon_el(
                    "boxxy-cross-small-symbolic",
                    15.0,
                    tok.card_fg,
                )),
        )
    }
}
