//! What the large parts of a window are made of. Widgets name the [`Surface`] they are and draw it
//! with [`crate::BoxxyChrome::surface`]; how it looks in each style is decided only here.

// A new style must not fall into the branch of another one.
#![deny(clippy::wildcard_enum_match_arm)]

use rune::{BackdropBlur, Color, Shadow};

use crate::app_theme::ThemeStyle;
use crate::kit_bridge::BoxxyTokens;
use crate::style_tokens::{GLASS_CONTENT, GLASS_DIALOG, GLASS_POPUP, GLASS_SIDEBAR, see_through};

/// Blur behind glass, in points, and how much livelier the blurred colors are.
pub(crate) const GLASS_BLUR: f32 = 22.0;
const GLASS_SATURATION: f32 = 1.6;

/// A part of the window that others are drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    /// The sidebar of the main window.
    Sidebar,
    /// The sidebar of a dialog, in a [`Self::DialogFrame`].
    DialogSidebar,
    /// The rest of such a dialog.
    DialogContent,
    /// The header bar of a dialog. The main window's one may continue the terminal instead, see
    /// [`BoxxyTokens::with_header_like`].
    Header,
    /// Menus, suggestions, search bars and other small cards over the content.
    Popup,
    /// Dialogs and questions. Their layer needs [`crate::BoxxyChrome::dialog_motion`].
    Dialog,
    /// A dialog whose parts fill themselves, such as one with a sidebar.
    DialogFrame,
    /// Short messages at the bottom of the window.
    Toast,
    /// A button that floats over scrolling content.
    FloatingButton,
}

/// How to draw a [`Surface`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceLook {
    pub fill: Color,
    /// Width of the outline, and its color at the top and at the bottom.
    pub border: Option<(f32, Color, Color)>,
    pub shadow: Option<Shadow>,
    /// Blurs what is behind a see-through `fill`.
    pub blur: Option<BackdropBlur>,
}

impl Surface {
    pub(crate) const fn is_dialog(self) -> bool {
        matches!(self, Self::Dialog | Self::DialogFrame)
    }
}

impl BoxxyTokens {
    #[must_use]
    pub fn surface_look(&self, surface: Surface) -> SurfaceLook {
        let flat = |fill| SurfaceLook {
            fill,
            border: None,
            shadow: None,
            blur: None,
        };
        let raised = |fill, shadow| SurfaceLook {
            fill,
            border: Some((self.border_width, self.ink_border, self.ink_border)),
            shadow: Some(shadow),
            blur: None,
        };
        let tactile_or_soft = match surface {
            Surface::Sidebar | Surface::DialogSidebar => flat(self.sidebar_bg),
            Surface::DialogContent => flat(self.window_bg),
            Surface::Header => flat(self.headerbar_bg),
            Surface::Popup | Surface::Dialog => raised(self.popover_bg, self.shadow_popover),
            Surface::DialogFrame => raised(self.window_bg, self.shadow_popover),
            Surface::Toast => raised(self.popover_bg, self.shadow_card),
            Surface::FloatingButton => raised(self.popover_bg, self.shadow_control),
        };
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => tactile_or_soft,
            ThemeStyle::Glass => self.glass(surface, tactile_or_soft),
        }
    }

    fn glass(&self, surface: Surface, solid: SurfaceLook) -> SurfaceLook {
        let glass = |fg, alpha| see_through(solid.fill, fg, alpha);
        // Only the parts that lie on others blur, so that nothing is blurred twice.
        let (blurs, fill) = match surface {
            Surface::Sidebar => (self.over_desktop, glass(self.sidebar_fg, GLASS_SIDEBAR)),
            Surface::DialogSidebar => (self.can_blur, glass(self.sidebar_fg, GLASS_SIDEBAR)),
            Surface::DialogContent => (self.can_blur, glass(self.window_fg, GLASS_CONTENT)),
            Surface::Header => (self.can_blur, glass(self.headerbar_fg, GLASS_CONTENT)),
            Surface::Dialog => (self.can_blur, glass(self.popover_fg, GLASS_DIALOG)),
            Surface::DialogFrame => (self.can_blur, Color::TRANSPARENT),
            Surface::Popup | Surface::Toast | Surface::FloatingButton => {
                (self.can_blur, self.popup_fill())
            }
        };
        let lies_on_others = solid.border.is_some();
        SurfaceLook {
            fill: if blurs { fill } else { solid.fill },
            border: solid.border.map(|(width, ..)| {
                let (top, bottom) = self.large_glass_edge();
                (width, top, bottom)
            }),
            shadow: solid.shadow,
            blur: (blurs && lies_on_others)
                .then(|| BackdropBlur::new(GLASS_BLUR).saturate(GLASS_SATURATION)),
        }
    }

    /// The fill of popups, see-through where they blur what is behind them.
    pub(crate) fn popup_fill(&self) -> Color {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => self.popover_bg,
            ThemeStyle::Glass if self.can_blur => {
                see_through(self.popover_bg, self.popover_fg, GLASS_POPUP)
            }
            ThemeStyle::Glass => self.popover_bg,
        }
    }

    /// Blur behind popups that `rune_kit` draws.
    pub(crate) const fn popup_blur(&self) -> f32 {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => 0.0,
            ThemeStyle::Glass => {
                if self.can_blur {
                    GLASS_BLUR
                } else {
                    0.0
                }
            }
        }
    }
}
