//! Shared surface chrome: Boxxy's squared scroll bar and the motion and dimming of dialogs.

use rune::{Color, Curve, Easing, El, Spring, Transition, el};
use rune_kit::ScrollBar;

use crate::kit_bridge::{BoxxyTokens, SIDEBAR_PADDING};
use crate::surface::Surface;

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
    /// Fills and outlines this element as `surface`, with its shadow.
    fn surface(self, tok: &BoxxyTokens, surface: Surface) -> El;

    /// An outline from the color at the top to the one at the bottom, such as
    /// [`BoxxyTokens::control_edge`].
    fn edge(self, width: f32, colors: (Color, Color)) -> El;

    /// Boxxy's vertical overlay scroll bar over this scroll viewport.
    #[track_caller]
    fn boxxy_scroll_bar(self, tok: &BoxxyTokens) -> El;

    /// [`Self::boxxy_scroll_bar`] for a list in the window's sidebar. The viewport reaches to the
    /// sidebar's edge, so that the bar is beside the rows and not on them. Its content needs
    /// [`SIDEBAR_PADDING`] at the end, and the viewport no `w_full`.
    #[track_caller]
    fn sidebar_scroll_bar(self, tok: &BoxxyTokens) -> El;

    /// Dims what is behind this full-size layer. Call it before adding the dialog.
    fn dialog_scrim(self, tok: &BoxxyTokens) -> El;

    /// Zooms and fades this layer in and out as a dialog. It has to be the outermost element that
    /// goes away when the dialog closes: elements inside a leaving parent don't play their exit.
    fn dialog_motion(self, tok: &BoxxyTokens) -> El;

    /// For every element between the one with [`Self::dialog_motion`] and the dialog. It would fade
    /// in by default, and a glass dialog can't blur the window until its parents are done fading.
    /// [`Self::dialog_scrim`] includes it.
    fn around_dialog(self, tok: &BoxxyTokens) -> El;

    /// [`Self::dialog_scrim`] and [`Self::dialog_motion`], for a layer that holds one dialog.
    fn dialog_layer(self, tok: &BoxxyTokens) -> El;
}

impl BoxxyChrome for El {
    fn surface(self, tok: &BoxxyTokens, which: Surface) -> El {
        let look = tok.surface_look(which);
        let mut surface = self.fill(look.fill);
        if let Some((width, top, bottom)) = look.border {
            surface = surface.edge(width, (top, bottom));
        }
        if let Some(blur) = look.blur {
            surface = surface.backdrop_blur(blur);
        }
        if let Some(shadow) = look.shadow {
            surface = surface.box_shadow(shadow);
        }
        if tok.blurs_dialogs() && which.is_dialog() {
            surface = zoom(surface, dialog_zoom());
        }
        surface
    }

    fn edge(self, width: f32, (top, bottom): (Color, Color)) -> El {
        if top == bottom {
            self.border(width, top)
        } else {
            self.border_gradient(width, top, bottom)
        }
    }

    #[track_caller]
    fn boxxy_scroll_bar(self, tok: &BoxxyTokens) -> El {
        let (rest, ink) = (tok.ink_border.alpha(0.55), tok.ink_border);
        let radius = tok.scrollbar_radius;
        // `ScrollBarStyle` has no radius or thumb border, so they are set on the built bar.
        self.scroll_bar_styled(tok.overlay_scrollbar())
            .bind_path(move |_, bind| {
                for bar in &mut bind.children {
                    if has_key(bar, "scroll-bar") {
                        let track = std::mem::replace(bar, el());
                        *bar = track.radius(radius).hover_group();
                        shape_thumb(bar, radius, rest, ink);
                    }
                }
            })
    }

    #[track_caller]
    fn sidebar_scroll_bar(self, tok: &BoxxyTokens) -> El {
        self.mr(-SIDEBAR_PADDING).boxxy_scroll_bar(tok)
    }

    fn dialog_scrim(self, tok: &BoxxyTokens) -> El {
        let bleed = Some(-SCRIM_BLEED);
        let scrim = el()
            .key("dialog-scrim")
            .pin(bleed, bleed, bleed, bleed)
            .fill(tok.dialog_dim());
        self.around_dialog(tok).child(if tok.blurs_dialogs() {
            scrim.transition(Transition::opacity())
        } else {
            scrim
        })
    }

    fn dialog_motion(self, tok: &BoxxyTokens) -> El {
        let leaving = dialog_zoom();
        zoom(
            self,
            if tok.blurs_dialogs() {
                Transition::asymmetric(Transition::identity(), leaving)
            } else {
                leaving
            },
        )
    }

    fn around_dialog(self, tok: &BoxxyTokens) -> El {
        if tok.blurs_dialogs() {
            self.transition(Transition::identity())
        } else {
            self
        }
    }

    fn dialog_layer(self, tok: &BoxxyTokens) -> El {
        self.dialog_scrim(tok).dialog_motion(tok)
    }
}

fn dialog_zoom() -> Transition {
    Transition::scale(DIALOG_SCALE).allow_small_scale()
}

fn zoom(e: El, transition: Transition) -> El {
    e.transition(transition).transition_motion(
        Spring::from_omega_zeta(DIALOG_STIFFNESS.sqrt(), DIALOG_DAMPING),
        Curve::tween(DIALOG_EXIT_SECS, Easing::EASE_IN),
    )
}

fn has_key(e: &El, key: &str) -> bool {
    e.key.to_string_opt().as_deref() == Some(key)
}

fn shape_thumb(parent: &mut El, radius: f32, rest: rune::Color, ink: rune::Color) {
    for child in &mut parent.children {
        if has_key(child, "thumb") {
            let thumb = std::mem::replace(child, el());
            *child = thumb.radius(radius).border(1.0, rest).group_border(ink);
        } else {
            shape_thumb(child, radius, rest, ink);
        }
    }
}
