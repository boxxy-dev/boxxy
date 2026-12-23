//! Shared surface chrome: Boxxy's squared scroll bar and the motion and dimming of dialogs.

use rune::{Curve, Easing, El, Spring, Transition, el};
use rune_kit::ScrollBar;

use crate::kit_bridge::BoxxyTokens;

/// `--boxxy-radius-xs`, the corner radius of scroll bar thumbs and troughs.
const SCROLLBAR_RADIUS: f32 = 2.0;

/// `AdwFloatingSheet`: sheets open from this scale on a spring of this stiffness and damping.
const DIALOG_SCALE: f32 = 0.8;
const DIALOG_STIFFNESS: f32 = 500.0;
const DIALOG_DAMPING: f32 = 0.62;
/// When that spring first reaches zero, which is where Adwaita ends a closing sheet.
const DIALOG_EXIT_SECS: f32 = 0.13;

/// How far the dimming reaches past its layer on each side, so that its edges stay out of sight
/// while the layer is scaled down.
const SCRIM_BLEED: f32 = 1000.0;

pub trait BoxxyChrome {
    /// Boxxy's vertical overlay scroll bar over this scroll viewport.
    #[track_caller]
    fn boxxy_scroll_bar(self, tok: &BoxxyTokens) -> El;

    /// Dims what is behind this full-size layer. Call it before adding the dialog.
    fn dialog_scrim(self, tok: &BoxxyTokens) -> El;

    /// Zooms and fades this layer in and out as a dialog. It has to be the outermost element that
    /// goes away when the dialog closes: elements inside a leaving parent don't play their exit.
    fn dialog_motion(self) -> El;

    /// [`Self::dialog_scrim`] and [`Self::dialog_motion`], for a layer that holds one dialog.
    fn dialog_layer(self, tok: &BoxxyTokens) -> El;
}

impl BoxxyChrome for El {
    #[track_caller]
    fn boxxy_scroll_bar(self, tok: &BoxxyTokens) -> El {
        let (rest, ink) = (tok.ink_border.alpha(0.55), tok.ink_border);
        // `ScrollBarStyle` has no radius or thumb border, so they are set on the built bar.
        self.scroll_bar_styled(tok.overlay_scrollbar())
            .bind_path(move |_, bind| {
                for bar in &mut bind.children {
                    if has_key(bar, "scroll-bar") {
                        let track = std::mem::replace(bar, el());
                        *bar = track.radius(SCROLLBAR_RADIUS).hover_group();
                        square_thumb(bar, rest, ink);
                    }
                }
            })
    }

    fn dialog_scrim(self, tok: &BoxxyTokens) -> El {
        let bleed = Some(-SCRIM_BLEED);
        self.child(
            el().key("dialog-scrim")
                .pin(bleed, bleed, bleed, bleed)
                .fill(tok.dialog_dim()),
        )
    }

    fn dialog_motion(self) -> El {
        self.transition(Transition::scale(DIALOG_SCALE).allow_small_scale())
            .transition_motion(
                Spring::from_omega_zeta(DIALOG_STIFFNESS.sqrt(), DIALOG_DAMPING),
                Curve::tween(DIALOG_EXIT_SECS, Easing::EASE_IN),
            )
    }

    fn dialog_layer(self, tok: &BoxxyTokens) -> El {
        self.dialog_scrim(tok).dialog_motion()
    }
}

fn has_key(e: &El, key: &str) -> bool {
    e.key.to_string_opt().as_deref() == Some(key)
}

fn square_thumb(parent: &mut El, rest: rune::Color, ink: rune::Color) {
    for child in &mut parent.children {
        if has_key(child, "thumb") {
            let thumb = std::mem::replace(child, el());
            *child = thumb
                .radius(SCROLLBAR_RADIUS)
                .border(1.0, rest)
                .group_border(ink);
        } else {
            square_thumb(child, rest, ink);
        }
    }
}
