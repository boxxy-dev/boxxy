//! Zero-GTK neo-brutalist theme engine (`Boxxy Dark`, `Boxxy Light`, `Follow System`, Custom
//! Accent Overrides, Community **Themes v2** packages, legacy v1 `.toml`), [`rune_kit::Kit`] +
//! [`BoxxyTokens`] bridge, and 889 pre-compiled terminal ANSI palettes.

pub mod app_theme;
pub mod backgrounds;
pub mod chrome;
pub mod kit_bridge;
pub mod palettes;
mod style_tokens;
mod surface;
pub mod type_scale;

// Backward-compatible module alias.
pub use kit_bridge as rune_kit_bridge;

pub use app_theme::{ThemeStyle, effective_app_theme_id, resolve_effective_app_theme};
pub use backgrounds::{copy_background_image, delete_background_image};
pub use chrome::BoxxyChrome;
pub use kit_bridge::{
    BOXXY_BORDER_WIDTH, BOXXY_SCROLLBAR_END_INSET, BoxxyTokens, SIDEBAR_PADDING, boxxy_tokens,
    build_boxxy_kit, build_boxxy_kit_for_definition, build_boxxy_kit_styled, clear_kit_cache,
    hard_shadow, kit_over_desktop, kit_with_blur, kit_with_text_scale, mix_srgb, parse_rune_color,
};
pub use palettes::{
    Palette, PaletteVariantStatic, ParsedPalette, ParsedPaletteStatic, filter_palettes,
    list_palettes, load_palette,
};
pub use surface::{Surface, SurfaceLook};

#[cfg(test)]
mod tests;
