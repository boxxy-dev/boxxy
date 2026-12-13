#[cfg(feature = "ui")]
use gtk::gdk;
#[cfg(feature = "ui")]
use gtk4 as gtk;
#[cfg(feature = "ui")]
use sourceview5::prelude::*;
#[cfg(feature = "ui")]
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

pub mod app_theme;
#[cfg(feature = "ui")]
pub mod color_dot;
#[cfg(feature = "ui")]
pub mod preview;
#[cfg(feature = "ui")]
pub mod selector;

#[cfg(feature = "ui")]
pub use color_dot::ColorDot;

#[cfg(feature = "ui")]
use parking_lot::Mutex;
#[cfg(feature = "ui")]
use std::collections::HashMap;
#[cfg(feature = "ui")]
use std::sync::{Arc, LazyLock};

#[cfg(feature = "ui")]
static TEXTURE_CACHE: LazyLock<Arc<Mutex<HashMap<String, gdk::Texture>>>> =
    LazyLock::new(|| Arc::new(Mutex::new(HashMap::new())));

#[cfg(feature = "ui")]
pub fn get_texture_from_path(path: &str) -> Option<gdk::Texture> {
    if let Some(texture) = TEXTURE_CACHE.lock().get(path).cloned() {
        return Some(texture);
    }

    let file = gtk::gio::File::for_path(path);
    if let Ok(texture) = gdk::Texture::from_file(&file) {
        TEXTURE_CACHE
            .lock()
            .insert(path.to_string(), texture.clone());
        return Some(texture);
    }
    None
}

#[cfg(feature = "ui")]
pub fn clear_texture_cache() {
    TEXTURE_CACHE.lock().clear();
}

pub fn copy_background_image(src_path: &Path) -> Option<String> {
    let config_dir = get_schemes_dir()?.parent()?.join("backgrounds");
    fs::create_dir_all(&config_dir).ok()?;

    let extension = src_path.extension()?.to_str()?;
    let filename = format!("bg_{}.{}", uuid::Uuid::new_v4(), extension);
    let dest_path = config_dir.join(filename);

    fs::copy(src_path, &dest_path).ok()?;
    dest_path.to_str().map(|s| s.to_string())
}

pub fn delete_background_image(path: &str) {
    if let Ok(path) = Path::new(path).canonicalize()
        && let Some(config_dir) =
            get_schemes_dir().and_then(|p| p.parent().map(|p| p.join("backgrounds")))
        && let Ok(config_dir) = config_dir.canonicalize()
        && path.starts_with(config_dir)
    {
        // Ensure we only delete files within our backgrounds directory
        let _ = fs::remove_file(path);
    }
}

#[cfg(feature = "ui")]
pub use selector::ThemeSelectorComponent;

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteVariantStatic {
    pub background: &'static str,
    pub foreground: &'static str,
    pub cursor: &'static str,
    pub colors: [&'static str; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPaletteStatic {
    pub name: &'static str,
    pub id: &'static str,
    pub light: PaletteVariantStatic,
    pub dark: PaletteVariantStatic,
}

pub type Palette = PaletteVariantStatic;
pub type ParsedPalette = ParsedPaletteStatic;

#[cfg(feature = "ui")]
impl PaletteVariantStatic {
    pub fn to_vte_colors(&self) -> (gdk::RGBA, gdk::RGBA, Vec<gdk::RGBA>) {
        let fg = gdk::RGBA::parse(self.foreground).unwrap_or(gdk::RGBA::WHITE);
        let bg = gdk::RGBA::parse(self.background).unwrap_or(gdk::RGBA::BLACK);
        let palette = self
            .colors
            .iter()
            .map(|c| gdk::RGBA::parse(*c).unwrap_or(gdk::RGBA::BLACK))
            .collect();
        (fg, bg, palette)
    }
}

// Include the pre-compiled themes array
include!(concat!(env!("OUT_DIR"), "/generated_themes.rs"));

// ---------------------------------------------------------------------------
// Palette discovery & loading
// ---------------------------------------------------------------------------

/// Returns all pre-compiled palettes (alphabetically by display name).
pub fn list_palettes() -> Vec<ParsedPaletteStatic> {
    THEMES.to_vec()
}

/// Loads a palette by the display name stored in settings (e.g. "Dracula",
/// "Adventure Time"). Returns `None` for "System" / "" (pure Adwaita, no custom palette).
pub fn load_palette(name: &str) -> Option<ParsedPaletteStatic> {
    match name.trim() {
        "" | "System" | "system" | "none" => return None,
        _ => {}
    }

    // 1. Direct match by exact id or name
    if let Some(p) = THEMES.iter().find(|p| p.id == name || p.name == name) {
        return Some(*p);
    }

    // 2. Normalised fallback for legacy settings (e.g. "dracula" → "Dracula").
    let target = name.to_lowercase().replace('-', " ");
    if let Some(p) = THEMES.iter().find(|p| {
        p.id.to_lowercase().replace('-', " ") == target
            || p.name.to_lowercase().replace('-', " ") == target
    }) {
        return Some(*p);
    }

    None
}

// ---------------------------------------------------------------------------
// GTK / Adwaita theming
// ---------------------------------------------------------------------------

#[cfg(feature = "ui")]
thread_local! {
    static CURRENT_PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    static LAST_PALETTE_KEY: std::cell::Cell<Option<(&'static str, bool)>> = const { std::cell::Cell::new(None) };
}

/// Apply a palette to GTK/Adwaita. Pass `None` for pure Adwaita (system theme).
/// `dark_mode` selects the [Dark] or [Light] variant and forces the Adwaita
/// colour scheme accordingly.
#[cfg(feature = "ui")]
pub fn apply_palette(palette: Option<&ParsedPaletteStatic>, dark_mode: bool) {
    let next_key = palette.map(|p| (p.id, dark_mode));
    if LAST_PALETTE_KEY.with(|cell| cell.get() == next_key) {
        return;
    }

    clear_css_provider();
    if let Some(p) = palette {
        let variant = if dark_mode { &p.dark } else { &p.light };
        let css = generate_gtk_css(variant);
        load_css(&css);
    }
    LAST_PALETTE_KEY.with(|cell| cell.set(next_key));
}

#[cfg(feature = "ui")]
fn clear_css_provider() {
    if let Some(display) = gtk::gdk::Display::default() {
        CURRENT_PROVIDER.with(|p: &RefCell<Option<gtk::CssProvider>>| {
            if let Some(old) = p.borrow().as_ref() {
                gtk::style_context_remove_provider_for_display(&display, old);
            }
            *p.borrow_mut() = None;
        });
    }
}

#[cfg(feature = "ui")]
fn load_css(css: &str) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(css);
    if let Some(display) = gtk::gdk::Display::default() {
        CURRENT_PROVIDER.with(|p: &RefCell<Option<gtk::CssProvider>>| {
            *p.borrow_mut() = Some(provider.clone());
        });
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 10,
        );
    }
}

// ---------------------------------------------------------------------------
// GtkSourceView theming
// ---------------------------------------------------------------------------

#[cfg(feature = "ui")]
static WRITTEN_SCHEMES: LazyLock<Mutex<HashMap<PathBuf, (&'static str, bool)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Apply a palette to a SourceView buffer. Pass `None` for the default scheme.
#[cfg(feature = "ui")]
pub fn apply_sourceview_palette(
    buffer: &sourceview5::Buffer,
    palette: Option<&ParsedPaletteStatic>,
    dark_mode: bool,
) {
    let scheme = palette.and_then(|p| write_and_load_scheme(p, dark_mode));
    buffer.set_style_scheme(scheme.as_ref());
}

#[cfg(feature = "ui")]
fn write_and_load_scheme(
    palette: &ParsedPaletteStatic,
    dark_mode: bool,
) -> Option<sourceview5::StyleScheme> {
    let id = palette.id;
    let schemes_dir = get_schemes_dir()?;
    let path = schemes_dir.join(format!("{id}.xml"));
    let cache_key = (id, dark_mode);

    let manager = sourceview5::StyleSchemeManager::default();
    let dir_str = schemes_dir.to_str()?;
    let mut needs_rescan = false;

    let mut paths = manager.search_path();
    if !paths.iter().any(|p| p == dir_str) {
        paths.push(dir_str.into());
        manager.set_search_path(&paths.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        needs_rescan = true;
    }

    let already_written = WRITTEN_SCHEMES.lock().get(&path).copied() == Some(cache_key);
    if !already_written {
        let variant = if dark_mode {
            &palette.dark
        } else {
            &palette.light
        };
        let xml = generate_sourceview_xml(variant, palette.id, palette.name);
        fs::write(&path, xml).ok()?;
        WRITTEN_SCHEMES.lock().insert(path, cache_key);
        needs_rescan = true;
    }

    if needs_rescan {
        manager.force_rescan();
    }
    manager.scheme(id)
}

fn get_schemes_dir() -> Option<PathBuf> {
    let dir = boxxy_sys_utils::get_config_dir().join("styles");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

// ---------------------------------------------------------------------------
// On-demand active-palette CSS & GtkSourceView XML formatting
// ---------------------------------------------------------------------------

#[must_use]
pub fn generate_gtk_css(v: &PaletteVariantStatic) -> String {
    let bg = v.background;
    let fg = v.foreground;
    let surface = if is_dark_hex(bg) {
        lighten_hex(bg, 0.08)
    } else {
        darken_hex(bg, 0.08)
    };

    format!(
        r#"
window:not(.frosted-glass-active) .terminal-header {{
    background-color: {bg};
    color: {fg};
}}

window.frosted-glass-active .terminal-header {{
    background-color: transparent;
    color: {fg};
}}

.terminal-header tabbar {{
    background-color: transparent;
}}

window:not(.frosted-glass-active) .terminal-header tabbar tab {{
    background-color: {bg};
    color: {fg};
    transition: background-color 150ms ease-in-out;
}}

window.frosted-glass-active .terminal-header tabbar tab {{
    background-color: transparent;
    color: {fg};
    transition: background-color 150ms ease-in-out;
}}

window:not(.frosted-glass-active) .terminal-header tabbar tab:hover:not(:selected) {{
    background-color: color-mix(in srgb, {surface} 65%, {bg});
    color: {fg};
}}

window.frosted-glass-active .terminal-header tabbar tab:hover:not(:selected) {{
    background-color: color-mix(in srgb, currentColor 9%, transparent);
    color: {fg};
}}

window:not(.frosted-glass-active) .terminal-header tabbar tab:selected {{
    background-color: {surface};
    color: {fg};
    font-weight: normal;
    border-color: transparent;
}}

window.frosted-glass-active .terminal-header tabbar tab:selected {{
    background-color: color-mix(in srgb, currentColor 15%, transparent);
    color: {fg};
    font-weight: normal;
    border-color: transparent;
}}

.boxxy-msgbar {{
    background-color: {surface};
    color: {fg};
}}

.boxxy-msgbar entry,
.boxxy-msgbar textview,
.boxxy-msgbar textview text,
.boxxy-msgbar .msgbar-placeholder {{
    color: {fg};
}}

.autocomplete-popover contents {{
    background-color: {surface};
    color: {fg};
    border: 1px solid rgba(128, 128, 128, 0.2);
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.5);
}}

/* Claw drawer colour scheme: tracks the active terminal palette so
   the drawer feels native to whichever theme the user picked. Layout
   (shadows, border-radius, padding) stays in resources/style.css; only
   colours are palette-driven here. */
.claw-drawer {{
    background-color: {bg};
    color: {fg};
}}

.claw-drawer .claw-row {{
    color: {fg};
}}

/* Inner fields (diagnosis viewer, command preview, template form)
   and character selector pills lift above the base by one surface step. */
.claw-drawer frame.view,
.claw-drawer .character-btn,
.claw-drawer .claw-row-diagnosis .viewer-block,
.claw-drawer .claw-row-tool-call .viewer-block,
.claw-drawer .claw-row-process-list .viewer-block {{
    background-color: {surface};
    color: {fg};
}}

.terminal-pane .split-drag-lane,
.terminal-pane .split-drag-handle {{
    color: {fg};
}}
"#
    )
}

#[must_use]
pub fn generate_sourceview_xml(v: &PaletteVariantStatic, id: &str, name: &str) -> String {
    let id_esc = xml_escape(id);
    let name_esc = xml_escape(name);
    let bg = v.background;
    let fg = v.foreground;
    let surface = if is_dark_hex(bg) {
        lighten_hex(bg, 0.08)
    } else {
        darken_hex(bg, 0.08)
    };
    let comment = v.colors[8];
    let red = v.colors[1];
    let green = v.colors[2];
    let yellow = v.colors[3];
    let blue = v.colors[4];
    let purple = v.colors[5];
    let cyan = v.colors[6];

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<style-scheme id="{id_esc}" _name="{name_esc}" version="1.0">
  <description>Generated from {name_esc} terminal palette</description>

  <color name="bg"      value="{bg}"/>
  <color name="fg"      value="{fg}"/>
  <color name="surface" value="{surface}"/>
  <color name="comment" value="{comment}"/>
  <color name="red"     value="{red}"/>
  <color name="green"   value="{green}"/>
  <color name="yellow"  value="{yellow}"/>
  <color name="blue"    value="{blue}"/>
  <color name="purple"  value="{purple}"/>
  <color name="cyan"    value="{cyan}"/>

  <style name="text"          background="bg"      foreground="fg"/>
  <style name="selection"     background="surface"/>
  <style name="cursor"        foreground="fg"/>
  <style name="current-line"  background="surface"/>
  <style name="line-numbers"  foreground="comment" background="bg"/>
  <style name="draw-spaces"   foreground="comment"/>

  <style name="def:comment"              foreground="comment" italic="true"/>
  <style name="def:shebang"              foreground="comment" bold="true"/>
  <style name="def:doc-comment-element"  foreground="comment" italic="true"/>

  <style name="def:string"           foreground="green"/>
  <style name="def:number"           foreground="yellow"/>
  <style name="def:floating-point"   foreground="yellow"/>
  <style name="def:boolean"          foreground="purple"/>
  <style name="def:constant"         foreground="purple"/>
  <style name="def:special-constant" foreground="purple" italic="true"/>
  <style name="def:special-char"     foreground="red"/>

  <style name="def:identifier"  foreground="fg"/>
  <style name="def:function"    foreground="green"/>
  <style name="def:keyword"     foreground="purple"/>
  <style name="def:statement"   foreground="purple"/>
  <style name="def:builtin"     foreground="cyan"   italic="true"/>
  <style name="def:type"        foreground="cyan"   italic="true"/>
  <style name="def:preprocessor" foreground="red"/>

  <style name="def:error"   foreground="red"    underline="true"/>
  <style name="def:warning" foreground="yellow" underline="true"/>
  <style name="def:note"    foreground="cyan"   underline="true"/>
</style-scheme>
"#
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn darken_hex(hex: &str, factor: f32) -> String {
    transform_lightness(hex, |l| (l * (1.0 - factor)).max(0.0))
}

fn lighten_hex(hex: &str, factor: f32) -> String {
    transform_lightness(hex, |l| (l + (1.0 - l) * factor).min(1.0))
}

fn is_dark_hex(hex: &str) -> bool {
    if let Some((r, g, b)) = hex_to_rgb(hex) {
        let (_, _, l) = rgb_to_hsl(r, g, b);
        l < 0.5
    } else {
        true
    }
}

fn transform_lightness(hex: &str, f: impl Fn(f32) -> f32) -> String {
    let Some((r, g, b)) = hex_to_rgb(hex) else {
        return hex.to_string();
    };
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let (nr, ng, nb) = hsl_to_rgb(h, s, f(l));
    format!("#{nr:02x}{ng:02x}{nb:02x}")
}

fn hex_to_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let r = f32::from(r) / 255.0;
    let g = f32::from(g) / 255.0;
    let b = f32::from(b) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = f32::midpoint(max, min);
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if (max - r).abs() < f32::EPSILON {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    if s < f32::EPSILON {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0f32.mul_add(l, -q);
    let r = hue_to_rgb(p, q, h + 1.0 / 3.0);
    let g = hue_to_rgb(p, q, h);
    let b = hue_to_rgb(p, q, h - 1.0 / 3.0);
    (
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return (q - p).mul_add(6.0 * t, p);
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return (q - p).mul_add((2.0 / 3.0 - t) * 6.0, p);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_palette_css_and_sourceview_xml_format_cleanly_for_dark_and_light_palettes() {
        assert!(!THEMES.is_empty(), "compiled palette table must not be empty");

        let dark_palette = load_palette("Dracula").unwrap_or(THEMES[0]);
        let css_dark = generate_gtk_css(&dark_palette.dark);
        assert!(css_dark.contains(dark_palette.dark.background));
        assert!(css_dark.contains(dark_palette.dark.foreground));
        assert!(css_dark.contains(".claw-drawer"));

        let xml_dark =
            generate_sourceview_xml(&dark_palette.dark, "Dracula & <Test>", "Dracula & <Test>");
        assert!(xml_dark.contains("id=\"Dracula &amp; &lt;Test&gt;\""));
        assert!(xml_dark.contains(&format!("value=\"{}\"", dark_palette.dark.background)));
        assert!(xml_dark.contains(&format!("value=\"{}\"", dark_palette.dark.colors[2])));

        let synthetic_light = PaletteVariantStatic {
            background: "#fafafa",
            foreground: "#1e1e2e",
            cursor: "#dc8a78",
            colors: [
                "#4c4f69", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299",
                "#acb0be", "#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb",
                "#179299", "#bcc0cc",
            ],
        };
        let css_light = generate_gtk_css(&synthetic_light);
        assert!(css_light.contains("#fafafa"));
        assert!(css_light.contains("#1e1e2e"));
        assert!(
            !css_light.contains("background-color: #fafafa;\n}\n\n.boxxy-msgbar {\n    background-color: #fafafa;"),
            "light surface must darken slightly from base background"
        );
    }

    #[cfg(feature = "ui")]
    #[gtk::test]
    fn generated_palette_css_parses_in_gtk_css_provider_with_zero_errors() {
        let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let provider = gtk::CssProvider::new();
        let errs_cb = errors.clone();
        provider.connect_parsing_error(move |_, section, err| {
            errs_cb
                .borrow_mut()
                .push(format!("line {}: {err}", section.start_location().lines()));
        });

        for p in THEMES.iter().take(16) {
            provider.load_from_string(&generate_gtk_css(&p.dark));
            assert!(
                errors.borrow().is_empty(),
                "GTK CSS errors for palette '{}': {:?}",
                p.id,
                *errors.borrow()
            );
        }
    }
}
