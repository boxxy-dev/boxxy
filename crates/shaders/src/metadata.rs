use crate::error::ShaderError;
use crate::types::{AnimationKind, SafetyBadge, ShaderCategory, ShaderMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path};

const HEADER_OPEN: &str = "/*!";
const HEADER_TAG: &str = "boxxy-shader";
const HEADER_CLOSE: &str = "*/";

/// Default parameter block inside `/*! boxxy-shader ... */`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ShaderDefaults {
    pub brightness: Option<f32>,
    pub animation_speed: Option<f32>,
    pub text_opacity: Option<f32>,
    pub auto_dim_under_text: Option<bool>,
    pub auto_dim_strength: Option<f32>,
    pub channel0: Option<String>,
    pub channel1: Option<String>,
    pub channel2: Option<String>,
    pub channel3: Option<String>,
    pub uniforms: BTreeMap<String, toml::Value>,
}

impl ShaderDefaults {
    #[must_use]
    pub fn channel(&self, index: usize) -> Option<&str> {
        match index {
            0 => self.channel0.as_deref(),
            1 => self.channel1.as_deref(),
            2 => self.channel2.as_deref(),
            3 => self.channel3.as_deref(),
            _ => None,
        }
    }
}

const fn default_true() -> bool {
    true
}

/// Optional TOML metadata parsed from a `/*! boxxy-shader ... */` header comment.
///
/// Plain Ghostty and Shadertoy `.glsl` files without this header load seamlessly
/// via [`ShaderMetadata::fallback_for_stem`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShaderMetadata {
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
    pub category: Option<ShaderCategory>,
    pub mode: Option<ShaderMode>,
    pub animation: Option<AnimationKind>,
    pub settle_seconds: f32,
    #[serde(default = "default_true")]
    pub passthrough_when_settled: bool,
    pub premultiplied: Option<bool>,
    pub transparent_backdrop: bool,
    pub badges: Vec<SafetyBadge>,
    pub defaults: ShaderDefaults,
}

impl Default for ShaderMetadata {
    fn default() -> Self {
        Self {
            name: String::from("Custom Shader"),
            author: None,
            description: None,
            version: None,
            category: None,
            mode: None,
            animation: None,
            settle_seconds: 0.85,
            passthrough_when_settled: true,
            premultiplied: None,
            transparent_backdrop: false,
            badges: Vec::new(),
            defaults: ShaderDefaults::default(),
        }
    }
}

impl ShaderMetadata {
    #[must_use]
    pub fn fallback_for_stem(stem: &str) -> Self {
        Self {
            name: humanize_shader_stem(stem),
            ..Self::default()
        }
    }
}

/// Humanizes a snake/kebab filename stem (e.g. `"cursor_blaze"` -> `"Cursor Blaze"`).
#[must_use]
pub fn humanize_shader_stem(stem: &str) -> String {
    let words: Vec<String> = stem
        .split(['_', '-', ' '])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let lower = part.to_ascii_lowercase();
            match lower.as_str() {
                "crt" => "CRT".to_string(),
                "rgb" => "RGB".to_string(),
                "bg" => "Background".to_string(),
                "vhs" => "VHS".to_string(),
                _ => {
                    let mut chars = part.chars();
                    chars.next().map_or_else(String::new, |first| {
                        let mut out = first.to_uppercase().to_string();
                        out.push_str(chars.as_str());
                        out
                    })
                }
            }
        })
        .collect();
    if words.is_empty() {
        "Custom Shader".to_string()
    } else {
        words.join(" ")
    }
}

/// Validates a channel texture URI or relative file path declared in metadata or settings.
///
/// Permits `builtin://noise/<name>` URIs and clean relative asset paths within `<config_dir>/shaders/`,
/// rejecting parent traversal (`..`), absolute paths, backslashes, and control characters.
///
/// # Errors
/// Returns [`ShaderError::MetadataParse`] if the channel specification violates path hygiene.
pub fn validate_channel_source(spec: &str) -> Result<(), ShaderError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(ShaderError::MetadataParse(
            "channel source cannot be empty".to_string(),
        ));
    }
    if trimmed.bytes().any(|b| b == 0 || b < 0x20) {
        return Err(ShaderError::MetadataParse(
            "channel source contains control characters".to_string(),
        ));
    }
    if let Some(noise_id) = trimmed.strip_prefix("builtin://noise/") {
        if crate::noise::is_supported_builtin_noise(noise_id) {
            return Ok(());
        }
        return Err(ShaderError::MetadataParse(format!(
            "unknown builtin noise '{trimmed}' (expected value-128, value-256, fbm-256, fbm-512, or cellular-256)"
        )));
    }
    if trimmed.contains("://") || trimmed.contains('\\') {
        return Err(ShaderError::MetadataParse(format!(
            "unsupported channel URI or path separator in '{trimmed}'"
        )));
    }

    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(ShaderError::MetadataParse(format!(
            "channel texture path '{trimmed}' must be relative to the shaders directory"
        )));
    }
    let mut saw_normal = false;
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                let Some(s) = seg.to_str() else {
                    return Err(ShaderError::MetadataParse(
                        "non-UTF8 path segment".to_string(),
                    ));
                };
                if s.starts_with('.') {
                    return Err(ShaderError::MetadataParse(format!(
                        "hidden path segment '{s}' is not permitted in channel textures"
                    )));
                }
                saw_normal = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ShaderError::MetadataParse(format!(
                    "path traversal is not permitted in channel texture '{trimmed}'"
                )));
            }
        }
    }
    if !saw_normal {
        return Err(ShaderError::MetadataParse(format!(
            "invalid channel texture path '{trimmed}'"
        )));
    }
    Ok(())
}

/// Parses an optional `/*! boxxy-shader ... */` TOML metadata block from `source`.
///
/// If no `/*! boxxy-shader` header is present, returns `Ok((fallback_for_stem(fallback_stem), false))`.
///
/// # Errors
/// Returns [`ShaderError::MetadataParse`] if a `/*! boxxy-shader` header is malformed,
/// unclosed, or contains invalid TOML / unsafe channel paths.
pub fn parse_shader_metadata(
    source: &str,
    fallback_stem: &str,
) -> Result<(ShaderMetadata, bool), ShaderError> {
    let Some(open_idx) = source.find(HEADER_OPEN) else {
        return Ok((ShaderMetadata::fallback_for_stem(fallback_stem), false));
    };

    let after_open = &source[open_idx + HEADER_OPEN.len()..];
    let trimmed_start = after_open.trim_start_matches([' ', '\t']);
    let Some(after_tag) = trimmed_start.strip_prefix(HEADER_TAG) else {
        // Another doc comment (`/*! ... */`) unrelated to `boxxy-shader`.
        return Ok((ShaderMetadata::fallback_for_stem(fallback_stem), false));
    };
    if after_tag
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace() && c != '*')
    {
        return Ok((ShaderMetadata::fallback_for_stem(fallback_stem), false));
    }

    let Some(close_rel) = after_tag.find(HEADER_CLOSE) else {
        return Err(ShaderError::MetadataParse(
            "unterminated `/*! boxxy-shader ... */` comment block".to_string(),
        ));
    };

    let toml_body = &after_tag[..close_rel];
    let mut meta: ShaderMetadata =
        toml::from_str(toml_body).map_err(|e| ShaderError::MetadataParse(e.to_string()))?;

    if meta.name.trim().is_empty() {
        meta.name = humanize_shader_stem(fallback_stem);
    }
    if !meta.settle_seconds.is_finite() || meta.settle_seconds <= 0.0 {
        meta.settle_seconds = 0.85;
    } else {
        meta.settle_seconds = meta.settle_seconds.clamp(0.05, 30.0);
    }
    if let Some(b) = meta.defaults.brightness {
        meta.defaults.brightness = Some(b.clamp(0.05, 1.0));
    }
    if let Some(s) = meta.defaults.animation_speed {
        meta.defaults.animation_speed = Some(s.clamp(0.0, 10.0));
    }
    for idx in 0..4 {
        if let Some(ch) = meta.defaults.channel(idx) {
            validate_channel_source(ch)?;
        }
    }

    Ok((meta, true))
}
