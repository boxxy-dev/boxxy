use serde::Deserialize;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct PaletteColors {
    primary: Option<PrimaryColors>,
    cursor: Option<CursorColors>,
    normal: Option<ColorSet>,
    bright: Option<ColorSet>,
    selection: Option<SelectionColors>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct PrimaryColors {
    background: Option<String>,
    foreground: Option<String>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct CursorColors {
    cursor: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct ColorSet {
    black: Option<String>,
    red: Option<String>,
    green: Option<String>,
    yellow: Option<String>,
    blue: Option<String>,
    magenta: Option<String>,
    cyan: Option<String>,
    white: Option<String>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct SelectionColors {
    background: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct TomlTheme {
    colors: Option<PaletteColors>,
}

#[derive(PartialEq, Eq)]
struct PaletteVariant {
    background: String,
    foreground: String,
    cursor: String,
    colors: [String; 16],
}

struct ParsedPalette {
    name: String,
    id: String,
    light: PaletteVariant,
    dark: PaletteVariant,
}

fn main() {
    let out_dir = env::var_os("OUT_DIR").unwrap();
    let dest_path = PathBuf::from(out_dir).join("generated_themes.rs");

    let resources_dir = PathBuf::from("../../resources");
    let palettes_dir = resources_dir.join("palettes");

    println!("cargo:rerun-if-changed=../../resources/palettes");

    let mut palette_files: Vec<_> = fs::read_dir(&palettes_dir)
        .expect("resources/palettes not found")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .collect();

    palette_files.sort_by_key(std::fs::DirEntry::file_name);

    let mut consts_code = String::with_capacity(256 * 1024);
    let mut array_code = String::with_capacity(64 * 1024);
    array_code.push_str("pub static THEMES: &[ParsedPaletteStatic] = &[\n");

    let mut idx = 0usize;
    for entry in palette_files {
        let path = entry.path();
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let content = fs::read_to_string(&path).unwrap();

        if let Some(parsed) = parse_toml_theme(&stem, &content) {
            if parsed.light == parsed.dark {
                let cname = format!("PALETTE_VARIANT_{idx}");
                write_variant_const(&mut consts_code, &cname, &parsed.dark);
                let _ = writeln!(
                    array_code,
                    "    ParsedPaletteStatic {{ name: {:?}, id: {:?}, light: {cname}, dark: {cname} }},",
                    parsed.name, parsed.id
                );
            } else {
                let light_name = format!("PALETTE_VARIANT_{idx}_LIGHT");
                let dark_name = format!("PALETTE_VARIANT_{idx}_DARK");
                write_variant_const(&mut consts_code, &light_name, &parsed.light);
                write_variant_const(&mut consts_code, &dark_name, &parsed.dark);
                let _ = writeln!(
                    array_code,
                    "    ParsedPaletteStatic {{ name: {:?}, id: {:?}, light: {light_name}, dark: {dark_name} }},",
                    parsed.name, parsed.id
                );
            }
            idx += 1;
        } else {
            eprintln!("Warning: Failed to parse theme {stem}");
        }
    }

    array_code.push_str("];\n");
    consts_code.push('\n');
    consts_code.push_str(&array_code);

    fs::write(&dest_path, consts_code).unwrap();
}

fn write_variant_const(out: &mut String, const_name: &str, v: &PaletteVariant) {
    let _ = write!(
        out,
        "const {const_name}: PaletteVariantStatic = PaletteVariantStatic {{ background: {:?}, foreground: {:?}, cursor: {:?}, colors: [",
        v.background, v.foreground, v.cursor
    );
    for (i, c) in v.colors.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{c:?}");
    }
    out.push_str("] };\n");
}

fn parse_toml_theme(stem: &str, content: &str) -> Option<ParsedPalette> {
    let theme: TomlTheme = toml::from_str(content).ok()?;
    let colors = theme.colors?;

    let primary = colors.primary?;
    let bg = primary.background.unwrap_or_else(|| "#000000".to_string());
    let fg = primary.foreground.unwrap_or_else(|| "#ffffff".to_string());

    let cursor = colors
        .cursor
        .and_then(|c| c.cursor)
        .unwrap_or_else(|| fg.clone());

    let mut palette_colors: [String; 16] = std::array::from_fn(|_| "#000000".to_string());

    if let Some(normal) = colors.normal {
        palette_colors[0] = normal.black.unwrap_or_else(|| "#000000".to_string());
        palette_colors[1] = normal.red.unwrap_or_else(|| "#000000".to_string());
        palette_colors[2] = normal.green.unwrap_or_else(|| "#000000".to_string());
        palette_colors[3] = normal.yellow.unwrap_or_else(|| "#000000".to_string());
        palette_colors[4] = normal.blue.unwrap_or_else(|| "#000000".to_string());
        palette_colors[5] = normal.magenta.unwrap_or_else(|| "#000000".to_string());
        palette_colors[6] = normal.cyan.unwrap_or_else(|| "#000000".to_string());
        palette_colors[7] = normal.white.unwrap_or_else(|| "#000000".to_string());
    }

    if let Some(bright) = colors.bright {
        palette_colors[8] = bright.black.unwrap_or_else(|| "#000000".to_string());
        palette_colors[9] = bright.red.unwrap_or_else(|| "#000000".to_string());
        palette_colors[10] = bright.green.unwrap_or_else(|| "#000000".to_string());
        palette_colors[11] = bright.yellow.unwrap_or_else(|| "#000000".to_string());
        palette_colors[12] = bright.blue.unwrap_or_else(|| "#000000".to_string());
        palette_colors[13] = bright.magenta.unwrap_or_else(|| "#000000".to_string());
        palette_colors[14] = bright.cyan.unwrap_or_else(|| "#000000".to_string());
        palette_colors[15] = bright.white.unwrap_or_else(|| "#000000".to_string());
    }

    let variant = PaletteVariant {
        background: bg.clone(),
        foreground: fg.clone(),
        cursor: cursor.clone(),
        colors: palette_colors.clone(),
    };

    Some(ParsedPalette {
        name: stem.to_string(),
        id: stem.to_string(),
        light: PaletteVariant {
            background: bg,
            foreground: fg,
            cursor,
            colors: palette_colors,
        },
        dark: variant,
    })
}
