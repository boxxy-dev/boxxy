use crate::error::ShaderError;
use crate::uniforms::{USER_CONTROLS_UBO_BYTES, UserControlsUbo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Maximum number of dynamic `// control` uniforms per shader.
pub const MAX_SHADER_CONTROLS: usize = 32;

/// Underlying GLSL uniform type for a `// control` declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlGlslType {
    Float,
    Int,
    Bool,
    Vec2,
    Vec3,
    Vec4,
}

impl ControlGlslType {
    #[must_use]
    pub const fn std140_align_and_size(self) -> (usize, usize) {
        match self {
            Self::Float | Self::Int | Self::Bool => (4, 4),
            Self::Vec2 => (8, 8),
            Self::Vec3 => (16, 12),
            Self::Vec4 => (16, 16),
        }
    }

    #[must_use]
    pub const fn ubo_member_glsl_type(self) -> &'static str {
        match self {
            Self::Float => "float",
            // `bool` inside std140 UBOs is represented as `int` (`0`/`1`) for Naga + GLES parity.
            Self::Int | Self::Bool => "int",
            Self::Vec2 => "vec2",
            Self::Vec3 => "vec3",
            Self::Vec4 => "vec4",
        }
    }
}

/// Slider curve mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SliderScale {
    #[default]
    Linear,
    Log,
}

/// Typed UI control widget specification parsed from `// control ...`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlKind {
    Slider {
        min: f32,
        max: f32,
        step: f32,
        scale: SliderScale,
        default: f32,
    },
    Int {
        min: i32,
        max: i32,
        step: i32,
        default: i32,
    },
    Checkbox {
        default: bool,
    },
    Color {
        has_alpha: bool,
        default: [f32; 4],
    },
    Select {
        options: Vec<String>,
        default: i32,
    },
}

/// Parsed `// control` uniform descriptor with precomputed `std140` UBO byte offset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShaderControlSpec {
    pub name: String,
    pub label: String,
    pub glsl_type: ControlGlslType,
    pub kind: ControlKind,
    /// 1-based line number of the `uniform <type> <name>;` statement in user source.
    pub uniform_line: u32,
    /// Byte offset inside [`UserControlsUbo`].
    pub byte_offset: usize,
}

/// Result of scanning a shader for `// control ...` declarations.
#[derive(Debug, Clone, Default)]
pub struct ParsedControls {
    pub specs: Vec<ShaderControlSpec>,
    /// 1-based line numbers of `uniform ...;` lines that should be hoisted into `UserControls`.
    pub hoisted_uniform_lines: Vec<u32>,
    /// Total occupied byte span in `UserControls` before trailing alignment padding.
    pub total_ubo_bytes: usize,
}

impl ParsedControls {
    /// Packs resolved control values (applying `overrides` over metadata/control defaults)
    /// into a `std140`-aligned [`UserControlsUbo`].
    #[must_use]
    pub fn pack_ubo(&self, overrides: &HashMap<String, serde_json::Value>) -> UserControlsUbo {
        let mut ubo = UserControlsUbo::default();
        let buf = ubo.as_bytes_mut();

        for spec in &self.specs {
            let ov = overrides.get(&spec.name);
            let off = spec.byte_offset;
            match (&spec.kind, spec.glsl_type) {
                (
                    ControlKind::Slider {
                        min, max, default, ..
                    },
                    ControlGlslType::Float,
                ) => {
                    let val = ov
                        .and_then(serde_json::Value::as_f64)
                        .map_or(*default, |v| v as f32)
                        .clamp(*min, *max);
                    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
                }
                (
                    ControlKind::Int {
                        min, max, default, ..
                    },
                    ControlGlslType::Int,
                ) => {
                    let val = ov
                        .and_then(serde_json::Value::as_i64)
                        .map_or(*default, |v| v as i32)
                        .clamp(*min, *max);
                    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
                }
                (ControlKind::Checkbox { default }, ControlGlslType::Bool) => {
                    let val: i32 = i32::from(ov.and_then(serde_json::Value::as_bool).unwrap_or(*default));
                    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
                }
                (ControlKind::Select { options, default }, ControlGlslType::Int) => {
                    let max_idx = (options.len().saturating_sub(1)) as i32;
                    let val = ov
                        .and_then(serde_json::Value::as_i64)
                        .map_or(*default, |v| v as i32)
                        .clamp(0, max_idx);
                    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
                }
                (ControlKind::Color { default, .. }, ControlGlslType::Vec3) => {
                    let rgba = ov
                        .and_then(value_to_rgba)
                        .unwrap_or(*default);
                    buf[off..off + 4].copy_from_slice(&rgba[0].clamp(0.0, 1.0).to_ne_bytes());
                    buf[off + 4..off + 8].copy_from_slice(&rgba[1].clamp(0.0, 1.0).to_ne_bytes());
                    buf[off + 8..off + 12].copy_from_slice(&rgba[2].clamp(0.0, 1.0).to_ne_bytes());
                }
                (ControlKind::Color { default, .. }, ControlGlslType::Vec4) => {
                    let rgba = ov
                        .and_then(value_to_rgba)
                        .unwrap_or(*default);
                    for (i, c) in rgba.iter().enumerate() {
                        buf[off + i * 4..off + (i + 1) * 4]
                            .copy_from_slice(&c.clamp(0.0, 1.0).to_ne_bytes());
                    }
                }
                _ => {}
            }
        }

        ubo
    }
}

/// Parses a `#RRGGBB` or `#RRGGBBAA` hex color into `[f32; 4]`.
#[must_use]
pub fn parse_hex_rgba(input: &str) -> Option<[f32; 4]> {
    let hex = input.trim().strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                1.0,
            ])
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some([
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                f32::from(a) / 255.0,
            ])
        }
        _ => None,
    }
}

/// Formats `[f32; 4]` as `#RRGGBB` or `#RRGGBBAA`.
#[must_use]
pub fn format_hex_rgba(rgba: [f32; 4], include_alpha: bool) -> String {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b, a) = (to_u8(rgba[0]), to_u8(rgba[1]), to_u8(rgba[2]), to_u8(rgba[3]));
    if include_alpha {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

fn value_to_rgba(val: &serde_json::Value) -> Option<[f32; 4]> {
    if let Some(hex_str) = val.as_str() {
        return parse_hex_rgba(hex_str);
    }
    if let Some(arr) = val.as_array()
        && (arr.len() == 3 || arr.len() == 4)
    {
        let red = arr[0].as_f64()? as f32;
        let green = arr[1].as_f64()? as f32;
        let blue = arr[2].as_f64()? as f32;
        let alpha = if arr.len() == 4 {
            arr[3].as_f64()? as f32
        } else {
            1.0
        };
        return Some([red, green, blue, alpha]);
    }
    None
}

fn toml_to_rgba(val: &toml::Value) -> Option<[f32; 4]> {
    if let Some(hex_str) = val.as_str() {
        return parse_hex_rgba(hex_str);
    }
    if let Some(arr) = val.as_array()
        && (arr.len() == 3 || arr.len() == 4)
    {
        let as_f32 = |item: &toml::Value| {
            item.as_float()
                .or_else(|| item.as_integer().map(|i| i as f64))
                .map(|f| f as f32)
        };
        let red = as_f32(&arr[0])?;
        let green = as_f32(&arr[1])?;
        let blue = as_f32(&arr[2])?;
        let alpha = if arr.len() == 4 { as_f32(&arr[3])? } else { 1.0 };
        return Some([red, green, blue, alpha]);
    }
    None
}

/// Parses `key=value` / `key="quoted value"` pairs from a `// control <kind> ...` line.
fn parse_kv_pairs(rest: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = rest[key_start..i].trim();
        if key.is_empty() || i >= bytes.len() || bytes[i] != b'=' {
            return Err(format!("expected `key=value` near '{}'", &rest[key_start..]));
        }
        i += 1; // skip '='
        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            if i >= bytes.len() {
                return Err(format!("unterminated quoted value for '{key}'"));
            }
            let s = &rest[val_start..i];
            i += 1;
            s.to_string()
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            rest[val_start..i].to_string()
        };
        map.insert(key.to_string(), val);
    }
    Ok(map)
}

fn parse_uniform_decl(line: &str) -> Option<(ControlGlslType, String, Option<String>)> {
    let code = line.split("//").next().unwrap_or(line).trim();
    let after_uniform = code.strip_prefix("uniform")?.trim_start();
    let semi_idx = after_uniform.find(';')?;
    let decl = after_uniform[..semi_idx].trim();

    let (lhs, inline_default) = if let Some((l, r)) = decl.split_once('=') {
        (l.trim(), Some(r.trim().to_string()))
    } else {
        (decl, None)
    };

    let mut parts = lhs.split_whitespace();
    let ty_str = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !is_valid_glsl_ident(name) {
        return None;
    }
    let glsl_ty = match ty_str {
        "float" => ControlGlslType::Float,
        "int" => ControlGlslType::Int,
        "bool" => ControlGlslType::Bool,
        "vec2" => ControlGlslType::Vec2,
        "vec3" => ControlGlslType::Vec3,
        "vec4" => ControlGlslType::Vec4,
        _ => return None,
    };
    Some((glsl_ty, name.to_string(), inline_default))
}

fn is_valid_glsl_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') || name.starts_with("gl_") || name.contains("__") {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[inline]
const fn align_up(offset: usize, align: usize) -> usize {
    (offset + align - 1) & !(align - 1)
}

/// Scans `source` for `// control ...` annotations paired with `uniform <type> <name>;`
/// statements, resolving defaults from `metadata_defaults` and assigning `std140` byte offsets.
///
/// # Errors
/// Returns [`ShaderError::ControlParse`] if a `// control` annotation has invalid syntax,
/// mismatched GLSL uniform type, duplicate uniform names, or exceeds [`USER_CONTROLS_UBO_BYTES`].
pub fn parse_shader_controls(
    source: &str,
    metadata_defaults: &BTreeMap<String, toml::Value>,
) -> Result<ParsedControls, ShaderError> {
    let mut pending_annotation: Option<(u32, String, BTreeMap<String, String>)> = None;
    let mut specs = Vec::new();
    let mut hoisted_lines = Vec::new();
    let mut current_offset = 0usize;

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let trimmed = raw_line.trim();

        if let Some(after_slash) = trimmed.strip_prefix("//") {
            let comment = after_slash.trim_start();
            if let Some(after_ctrl) = comment.strip_prefix("control")
                && (after_ctrl.is_empty() || after_ctrl.starts_with(char::is_whitespace))
            {
                let after_ctrl = after_ctrl.trim_start();
                let mut split = after_ctrl.splitn(2, char::is_whitespace);
                let kind_token = split.next().unwrap_or("");
                if kind_token.is_empty() {
                    return Err(ShaderError::ControlParse {
                        line: line_no,
                        message: "missing control widget kind (expected slider, int, checkbox, color, or select)".to_string(),
                    });
                }
                let kv_tail = split.next().unwrap_or("");
                let kvs = parse_kv_pairs(kv_tail).map_err(|message| ShaderError::ControlParse {
                    line: line_no,
                    message,
                })?;
                pending_annotation = Some((line_no, kind_token.to_string(), kvs));
            }
            continue;
        }

        if trimmed.is_empty() {
            continue;
        }

        let Some((ctrl_line, kind_token, kvs)) = pending_annotation.take() else {
            continue;
        };

        let Some((glsl_type, name, inline_default)) = parse_uniform_decl(trimmed) else {
            return Err(ShaderError::ControlParse {
                line: ctrl_line,
                message: "expected `uniform <float|int|bool|vec3|vec4> <name>;` directly following `// control`".to_string(),
            });
        };

        if specs.iter().any(|s: &ShaderControlSpec| s.name == name) {
            return Err(ShaderError::ControlParse {
                line: line_no,
                message: format!("duplicate control uniform '{name}'"),
            });
        }
        if specs.len() >= MAX_SHADER_CONTROLS {
            return Err(ShaderError::ControlParse {
                line: line_no,
                message: format!("shader exceeds maximum of {MAX_SHADER_CONTROLS} controls"),
            });
        }

        let label = kvs
            .get("label")
            .cloned()
            .unwrap_or_else(|| crate::metadata::humanize_shader_stem(name.trim_start_matches('u')));
        let meta_def = metadata_defaults.get(&name);

        let kind = build_control_kind(
            ctrl_line,
            &kind_token,
            glsl_type,
            &kvs,
            meta_def,
            inline_default.as_deref(),
        )?;

        let (align, size) = glsl_type.std140_align_and_size();
        let byte_offset = align_up(current_offset, align);
        // Reserve 16 bytes at the tail of UserControlsUbo for the std140 sentinel vec4.
        if byte_offset + size > USER_CONTROLS_UBO_BYTES - 16 {
            return Err(ShaderError::ControlParse {
                line: line_no,
                message: "control uniforms exceed 512-byte UserControls UBO budget".to_string(),
            });
        }
        current_offset = byte_offset + size;

        specs.push(ShaderControlSpec {
            name,
            label,
            glsl_type,
            kind,
            uniform_line: line_no,
            byte_offset,
        });
        hoisted_lines.push(line_no);
    }

    if let Some((ctrl_line, _, _)) = pending_annotation {
        return Err(ShaderError::ControlParse {
            line: ctrl_line,
            message: "dangling `// control` annotation with no following `uniform` statement"
                .to_string(),
        });
    }

    Ok(ParsedControls {
        specs,
        hoisted_uniform_lines: hoisted_lines,
        total_ubo_bytes: current_offset,
    })
}

#[allow(clippy::too_many_lines)]
fn build_control_kind(
    line: u32,
    kind_token: &str,
    glsl_type: ControlGlslType,
    kvs: &BTreeMap<String, String>,
    meta_def: Option<&toml::Value>,
    inline_def: Option<&str>,
) -> Result<ControlKind, ShaderError> {
    match kind_token {
        "slider" => {
            if glsl_type != ControlGlslType::Float {
                return Err(ShaderError::ControlParse {
                    line,
                    message: format!("`slider` requires `uniform float`, got `{}`", glsl_type.ubo_member_glsl_type()),
                });
            }
            let min: f32 = kvs
                .get("min")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
            let max: f32 = kvs
                .get("max")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1.0);
            if !min.is_finite() || !max.is_finite() || max <= min {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`slider` requires finite `min < max`".to_string(),
                });
            }
            let step: f32 = kvs
                .get("step")
                .and_then(|s| s.parse().ok())
                .filter(|&s: &f32| s.is_finite() && s > 0.0)
                .unwrap_or_else(|| ((max - min) / 100.0).max(0.001));
            let scale = match kvs.get("scale").map(String::as_str) {
                Some("log") if min > 0.0 => SliderScale::Log,
                _ => SliderScale::Linear,
            };
            let default = meta_def
                .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
                .map(|f| f as f32)
                .or_else(|| kvs.get("default").and_then(|s| s.parse().ok()))
                .or_else(|| inline_def.and_then(|s| s.parse().ok()))
                .unwrap_or_else(|| f32::midpoint(min, max))
                .clamp(min, max);
            Ok(ControlKind::Slider {
                min,
                max,
                step,
                scale,
                default,
            })
        }
        "int" => {
            if glsl_type != ControlGlslType::Int {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`int` control requires `uniform int`".to_string(),
                });
            }
            let min: i32 = kvs.get("min").and_then(|s| s.parse().ok()).unwrap_or(0);
            let max: i32 = kvs.get("max").and_then(|s| s.parse().ok()).unwrap_or(10);
            if max < min {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`int` control requires `min <= max`".to_string(),
                });
            }
            let step: i32 = kvs
                .get("step")
                .and_then(|s| s.parse().ok())
                .filter(|&s| s > 0)
                .unwrap_or(1);
            let default = meta_def
                .and_then(toml::Value::as_integer)
                .map(|i| i as i32)
                .or_else(|| kvs.get("default").and_then(|s| s.parse().ok()))
                .or_else(|| inline_def.and_then(|s| s.parse().ok()))
                .unwrap_or(min)
                .clamp(min, max);
            Ok(ControlKind::Int {
                min,
                max,
                step,
                default,
            })
        }
        "checkbox" => {
            if glsl_type != ControlGlslType::Bool {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`checkbox` control requires `uniform bool`".to_string(),
                });
            }
            let default = meta_def
                .and_then(toml::Value::as_bool)
                .or_else(|| kvs.get("default").and_then(|s| s.parse().ok()))
                .or_else(|| inline_def.and_then(|s| s.parse().ok()))
                .unwrap_or(false);
            Ok(ControlKind::Checkbox { default })
        }
        "color" => {
            if !matches!(glsl_type, ControlGlslType::Vec3 | ControlGlslType::Vec4) {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`color` control requires `uniform vec3` or `uniform vec4`"
                        .to_string(),
                });
            }
            let default = meta_def
                .and_then(toml_to_rgba)
                .or_else(|| kvs.get("default").and_then(|s| parse_hex_rgba(s)))
                .unwrap_or([0.486, 0.361, 1.0, 1.0]);
            Ok(ControlKind::Color {
                has_alpha: glsl_type == ControlGlslType::Vec4,
                default,
            })
        }
        "select" => {
            if glsl_type != ControlGlslType::Int {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`select` control requires `uniform int`".to_string(),
                });
            }
            let options: Vec<String> = kvs
                .get("options")
                .map_or_else(Vec::new, |s| {
                    s.split(',')
                        .map(str::trim)
                        .filter(|o| !o.is_empty())
                        .map(ToString::to_string)
                        .collect()
                });
            if options.is_empty() {
                return Err(ShaderError::ControlParse {
                    line,
                    message: "`select` control requires non-empty `options=\"A,B,...\"`"
                        .to_string(),
                });
            }
            let max_idx = (options.len() - 1) as i32;
            let default = meta_def
                .and_then(toml::Value::as_integer)
                .map(|i| i as i32)
                .or_else(|| kvs.get("default").and_then(|s| s.parse().ok()))
                .or_else(|| inline_def.and_then(|s| s.parse().ok()))
                .unwrap_or(0)
                .clamp(0, max_idx);
            Ok(ControlKind::Select { options, default })
        }
        other => Err(ShaderError::ControlParse {
            line,
            message: format!(
                "unsupported control kind '{other}' (expected slider, int, checkbox, color, or select)"
            ),
        }),
    }
}
