//! Draws Spotlight without a display:
//! `cargo run -p boxxy-spotlight --example scenes -- --scene chat --snap chat.png`.

use boxxy_claw_protocol::character_loader::bundled_default_portrait;
use boxxy_claw_ui::character_style::CHARACTER_IMAGES;

fn main() {
    for (slug, path) in boxxy_spotlight::demo::portrait_paths() {
        if let Some(bytes) = bundled_default_portrait(&slug)
            && let Ok(image) = boxxy_assets::image::decode_character_asset_rgba(bytes)
        {
            CHARACTER_IMAGES.insert_pixels(
                path,
                rune::Pixels::from_rgba(image.width, image.height, image.rgba),
            );
        }
    }
    boxxy_spotlight::demo::app().run();
}
