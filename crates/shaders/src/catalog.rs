use crate::compiler::{CompiledShader, compile_shader_source};
use crate::controls::ShaderControlSpec;
use crate::error::{ShaderDiagnostic, ShaderError};
use crate::introspection::ShaderCapabilities;
use crate::metadata::ShaderMetadata;
use crate::noise::{GeneratedNoiseTexture, generate_builtin_noise};
use crate::types::{
    AnimationKind, MAX_SHADER_SOURCE_BYTES, SafetyBadge, ShaderCategory, ShaderMode,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// Prefix identifying built-in embedded shaders (e.g. `"bundled:bg_boxxy_aurora"`).
pub const BUNDLED_PREFIX: &str = "bundled:";

/// Static descriptor for a built-in embedded GLSL shader.
#[derive(Debug, Clone, Copy)]
pub struct BundledShaderEntry {
    pub id: &'static str,
    pub slug: &'static str,
    pub source: &'static str,
}

pub const BUNDLED_SHADERS: &[BundledShaderEntry] = &[
    BundledShaderEntry {
        id: "bundled:bg_boxxy_aurora",
        slug: "bg_boxxy_aurora",
        source: include_str!("../bundled/bg_boxxy_aurora.glsl"),
    },
    BundledShaderEntry {
        id: "bundled:bg_starfield",
        slug: "bg_starfield",
        source: include_str!("../bundled/bg_starfield.glsl"),
    },
    BundledShaderEntry {
        id: "bundled:crt_classic",
        slug: "crt_classic",
        source: include_str!("../bundled/crt_classic.glsl"),
    },
    BundledShaderEntry {
        id: "bundled:command_glitch",
        slug: "command_glitch",
        source: include_str!("../bundled/command_glitch.glsl"),
    },
    BundledShaderEntry {
        id: "bundled:cursor_blaze",
        slug: "cursor_blaze",
        source: include_str!("../bundled/cursor_blaze.glsl"),
    },
    BundledShaderEntry {
        id: "bundled:cursor_sparks",
        slug: "cursor_sparks",
        source: include_str!("../bundled/cursor_sparks.glsl"),
    },
];

/// Origin of a discovered shader entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShaderOrigin {
    Bundled,
    UserFile(PathBuf),
}

/// Lightweight summary returned by catalog scans for Preferences and `+shader list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShaderSummary {
    /// Canonical identifier (`"bundled:<slug>"` or relative filename `"my_shader.glsl"`).
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub category: ShaderCategory,
    pub default_mode: ShaderMode,
    pub animation: AnimationKind,
    pub badges: Vec<SafetyBadge>,
    pub origin: ShaderOrigin,
    pub controls: Vec<ShaderControlSpec>,
    pub capabilities: Option<ShaderCapabilities>,
    pub valid: bool,
    pub diagnostics: Vec<ShaderDiagnostic>,
}

const SHADERS_README: &str = r#"# Boxxy Terminal Shaders

Drop any Ghostty or Shadertoy `.glsl` fragment shader (`void mainImage(out vec4 fragColor, in vec2 fragCoord)`) into this directory!

## Supported Uniforms
- **Shadertoy:** `iResolution`, `iTime`, `iTimeDelta`, `iFrameRate`, `iFrame`, `iChannelTime[4]`, `iChannelResolution[4]`, `iMouse`, `iDate`, `iChannel0..3`
- **Ghostty Terminal & Cursor:** `iCurrentCursor`, `iPreviousCursor`, `iCurrentCursorColor`, `iPreviousCursorColor`, `iCurrentCursorStyle`, `iPreviousCursorStyle`, `iCursorVisible`, `iTimeCursorChange`, `iTimeFocus`, `iFocus`, `iPalette[256]`, `iBackgroundColor`, `iForegroundColor`, `iCursorColor`, `iCursorText`, `iSelectionForegroundColor`, `iSelectionBackgroundColor`
- **Boxxy Native (`BoxxyExt`):** `iBoxxyAccentColor`, `iBoxxySecondaryColor`, `iBoxxyHighlightColor`, `iBoxxyCharacterColor`, `iBoxxyClawState`, `iTimeKeyPress`, `iCommand` (`OSC 133`), `iProgress` (`OSC 9;4`), `iScroll`, `iPreviousFrame`

## Optional Metadata & Dynamic Preferences Controls
Add a `/*! boxxy-shader ... */` TOML block and `// control ...` comments to generate live UI sliders in the Shaders dialog of Preferences:

```glsl
/*! boxxy-shader
name = "My Custom Shader"
category = "background" # "background" | "postprocess" | "cursor"
mode = "background"     # "background" | "full_content"
*/

// control slider min=0.1 max=3.0 step=0.05 label="Wave Speed"
uniform float uWaveSpeed;
```

Validate shaders from your terminal at any time with:
```bash
boxxy-terminal +shader lint
```
"#;

/// Returns `<config_dir>/shaders` without performing any filesystem I/O.
#[must_use]
pub fn get_shaders_dir() -> PathBuf {
    boxxy_sys_utils::get_config_dir().join("shaders")
}

/// Ensures `<shaders_dir>` and its `README.md` exist on disk.
///
/// Blocks on the disk, so keep it off the UI thread.
///
/// # Errors
/// Returns an `io::Error` if `<shaders_dir>` cannot be created.
pub fn ensure_shaders_dir_in(shaders_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(shaders_dir)?;
    let readme = shaders_dir.join("README.md");
    if !readme.exists() {
        let _ = fs::write(&readme, SHADERS_README);
    }
    Ok(())
}

/// Shaders by ID, so that panes and settings changes share one compilation. Broken ones are `None`.
static COMPILED: LazyLock<Mutex<HashMap<String, Option<Arc<CompiledShader>>>>> =
    LazyLock::new(Mutex::default);

/// The compiled shader for an ID, or `None` when it is missing or broken.
#[must_use]
pub fn cached_shader(id: &str) -> Option<Arc<CompiledShader>> {
    let mut compiled = COMPILED.lock();
    if let Some(known) = compiled.get(id) {
        return known.clone();
    }
    let shader = load_and_compile_shader(id)
        .inspect_err(|err| log::warn!("Could not load the shader {id}: {err}"))
        .ok()
        .map(Arc::new);
    compiled.insert(id.to_string(), shader.clone());
    shader
}

/// Forgets every compiled shader, after files in the shaders folder changed.
pub fn clear_shader_cache() {
    COMPILED.lock().clear();
}

/// Larger channel pictures are scaled down to this.
const CHANNEL_SPEC: boxxy_assets::image::ThumbnailSpec =
    boxxy_assets::image::ThumbnailSpec::new(2048, 2048);

fn load_channel(source: &str, shaders_dir: &Path) -> Option<GeneratedNoiseTexture> {
    if source.starts_with("builtin://") {
        return generate_builtin_noise(source);
    }
    let path = resolve_safe_shader_file(shaders_dir, source)
        .inspect_err(|err| log::warn!("Shader picture {source}: {err}"))
        .ok()?;
    let bytes = fs::read(&path)
        .inspect_err(|err| log::warn!("Shader picture {source}: {err}"))
        .ok()?;
    let image = boxxy_assets::image::generate_thumbnail(&bytes, CHANNEL_SPEC)
        .inspect_err(|err| log::warn!("Shader picture {source}: {err}"))
        .ok()?;
    Some(GeneratedNoiseTexture {
        width: image.thumb_width,
        height: image.thumb_height,
        rgba8: image.rgba_bytes.clone(),
    })
}

fn with_channels(mut shader: CompiledShader, shaders_dir: &Path) -> CompiledShader {
    for (index, slot) in shader.channels.iter_mut().enumerate() {
        *slot = shader
            .metadata
            .defaults
            .channel(index)
            .and_then(|source| load_channel(source, shaders_dir))
            .map(Arc::new);
    }
    shader
}

/// Resolves a shader ID (`"bundled:<slug>"`, bare `<slug>`, or user filename `"foo.glsl"`)
/// and loads + compiles it.
///
/// # Errors
/// Returns [`ShaderError`] if the ID is unsafe, missing on disk, or fails compilation.
pub fn load_and_compile_shader(id: &str) -> Result<CompiledShader, ShaderError> {
    load_and_compile_shader_in(id, &get_shaders_dir())
}

/// Test-friendly variant of [`load_and_compile_shader`] rooted at `shaders_dir`.
///
/// # Errors
/// Returns [`ShaderError`] if path validation, file reading, or compilation fails.
pub fn load_and_compile_shader_in(
    id: &str,
    shaders_dir: &Path,
) -> Result<CompiledShader, ShaderError> {
    let trimmed = id.trim();
    if let Some(slug) = trimmed.strip_prefix(BUNDLED_PREFIX) {
        if let Some(entry) = BUNDLED_SHADERS.iter().find(|b| b.slug == slug) {
            return compile_shader_source(entry.id, entry.source, false)
                .map(|shader| with_channels(shader, shaders_dir));
        }
        return Err(ShaderError::InvalidPath {
            path: PathBuf::from(trimmed),
            reason: format!("unknown bundled shader '{slug}'"),
        });
    }

    // Also allow bare bundled slug convenience (`"cursor_blaze"` -> `"bundled:cursor_blaze"`)
    // if no user file shadows it.
    let candidate_rel = if Path::new(trimmed)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("glsl"))
    {
        trimmed.to_string()
    } else {
        format!("{trimmed}.glsl")
    };

    let safe_path = resolve_safe_shader_file(shaders_dir, &candidate_rel)?;
    if !safe_path.exists()
        && let Some(entry) = BUNDLED_SHADERS
            .iter()
            .find(|b| b.slug == trimmed.strip_suffix(".glsl").unwrap_or(trimmed))
    {
        return compile_shader_source(entry.id, entry.source, false)
            .map(|shader| with_channels(shader, shaders_dir));
    }

    let source = read_bounded_shader_file(&safe_path)?;
    compile_shader_source(&candidate_rel, &source, true)
        .map(|shader| with_channels(shader, shaders_dir))
}

/// Resolves a relative asset/shader path strictly inside `shaders_dir`, rejecting `..`,
/// absolute paths, hidden files, and symlinks escaping `shaders_dir`.
///
/// # Errors
/// Returns [`ShaderError::InvalidPath`] if the path is unsafe.
pub fn resolve_safe_shader_file(shaders_dir: &Path, rel: &str) -> Result<PathBuf, ShaderError> {
    let p = Path::new(rel);
    if p.is_absolute() || rel.contains('\\') || rel.bytes().any(|b| b == 0 || b < 0x20) {
        return Err(ShaderError::InvalidPath {
            path: p.to_path_buf(),
            reason: "must be a clean relative path inside the shaders folder".to_string(),
        });
    }

    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let Some(s) = seg.to_str() else {
                    return Err(ShaderError::InvalidPath {
                        path: p.to_path_buf(),
                        reason: "non-UTF8 path segment".to_string(),
                    });
                };
                if s.starts_with('.') {
                    return Err(ShaderError::InvalidPath {
                        path: p.to_path_buf(),
                        reason: "hidden files are not permitted".to_string(),
                    });
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ShaderError::InvalidPath {
                    path: p.to_path_buf(),
                    reason: "path traversal (`..`) is not permitted".to_string(),
                });
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(ShaderError::InvalidPath {
            path: p.to_path_buf(),
            reason: "empty shader filename".to_string(),
        });
    }

    let joined = shaders_dir.join(&clean);
    if joined.exists()
        && let (Ok(canon_root), Ok(canon_target)) =
            (fs::canonicalize(shaders_dir), fs::canonicalize(&joined))
        && !canon_target.starts_with(&canon_root)
    {
        return Err(ShaderError::InvalidPath {
            path: p.to_path_buf(),
            reason: "symlink escapes shaders directory".to_string(),
        });
    }

    Ok(joined)
}

/// Reads a `.glsl` file after checking metadata size (`<= 1 MiB`) before allocating.
///
/// # Errors
/// Returns [`ShaderError`] on I/O failure or oversized files.
pub fn read_bounded_shader_file(path: &Path) -> Result<String, ShaderError> {
    let meta = fs::metadata(path).map_err(|source| ShaderError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.len() > MAX_SHADER_SOURCE_BYTES as u64 {
        return Err(ShaderError::SourceTooLarge {
            actual: usize::try_from(meta.len()).unwrap_or(usize::MAX),
            max: MAX_SHADER_SOURCE_BYTES,
        });
    }
    fs::read_to_string(path).map_err(|source| ShaderError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Discovers all bundled and user `.glsl` shaders in `<config_dir>/shaders/`.
#[must_use]
pub fn discover_shader_catalog() -> Vec<ShaderSummary> {
    let dir = get_shaders_dir();
    let _ = ensure_shaders_dir_in(&dir);
    discover_shader_catalog_in(&dir)
}

/// Discovers all bundled shaders plus user `.glsl` files in `shaders_dir`.
#[must_use]
pub fn discover_shader_catalog_in(shaders_dir: &Path) -> Vec<ShaderSummary> {
    let mut out = Vec::with_capacity(BUNDLED_SHADERS.len() + 8);

    for entry in BUNDLED_SHADERS {
        out.push(summarize_source(
            entry.id,
            entry.slug,
            entry.source,
            ShaderOrigin::Bundled,
            false,
        ));
    }

    if let Ok(read_dir) = fs::read_dir(shaders_dir) {
        let mut user_files: Vec<(String, PathBuf)> = read_dir
            .flatten()
            .filter_map(|ent| {
                let path = ent.path();
                let name = ent.file_name().to_str()?.to_string();
                if name.starts_with('.') {
                    return None;
                }
                if !path
                    .extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|e| e.eq_ignore_ascii_case("glsl"))
                {
                    return None;
                }
                if ent.file_type().ok()?.is_dir() {
                    return None;
                }
                Some((name, path))
            })
            .collect();
        user_files.sort_by(|a, b| a.0.cmp(&b.0));

        for (file_name, path) in user_files {
            if resolve_safe_shader_file(shaders_dir, &file_name).is_err() {
                continue;
            }
            let stem = file_name.strip_suffix(".glsl").unwrap_or(&file_name);
            match read_bounded_shader_file(&path) {
                Ok(src) => {
                    out.push(summarize_source(
                        &file_name,
                        stem,
                        &src,
                        ShaderOrigin::UserFile(path),
                        true,
                    ));
                }
                Err(err) => {
                    let meta = ShaderMetadata::fallback_for_stem(stem);
                    out.push(ShaderSummary {
                        id: file_name,
                        name: meta.name,
                        author: None,
                        description: None,
                        category: ShaderCategory::Background,
                        default_mode: ShaderMode::Background,
                        animation: AnimationKind::Static,
                        badges: Vec::new(),
                        origin: ShaderOrigin::UserFile(path),
                        controls: Vec::new(),
                        capabilities: None,
                        valid: false,
                        diagnostics: vec![ShaderDiagnostic::error(err.to_string(), None, None)],
                    });
                }
            }
        }
    }

    out
}

/// Summarizes and validates an arbitrary `.glsl` file on disk (used by `+shader lint <file>`).
#[must_use]
pub fn summarize_shader_path(path: &Path) -> ShaderSummary {
    let file_name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("shader.glsl");
    let stem = path.file_stem().and_then(OsStr::to_str).unwrap_or("shader");
    match read_bounded_shader_file(path) {
        Ok(src) => summarize_source(
            file_name,
            stem,
            &src,
            ShaderOrigin::UserFile(path.to_path_buf()),
            false,
        ),
        Err(err) => ShaderSummary {
            id: file_name.to_string(),
            name: crate::metadata::humanize_shader_stem(stem),
            author: None,
            description: None,
            category: ShaderCategory::Background,
            default_mode: ShaderMode::Background,
            animation: AnimationKind::Static,
            badges: Vec::new(),
            origin: ShaderOrigin::UserFile(path.to_path_buf()),
            controls: Vec::new(),
            capabilities: None,
            valid: false,
            diagnostics: vec![ShaderDiagnostic::error(err.to_string(), None, None)],
        },
    }
}

fn summarize_source(
    id: &str,
    stem: &str,
    source: &str,
    origin: ShaderOrigin,
    allow_driver_fallback: bool,
) -> ShaderSummary {
    match compile_shader_source(id, source, allow_driver_fallback) {
        Ok(compiled) => {
            let has_ch0 = compiled.metadata.defaults.channel0.is_some();
            let default_mode = compiled.capabilities.effective_mode(
                &compiled.metadata,
                crate::types::ShaderExecutionMode::Auto,
                has_ch0,
            );
            let category = compiled.metadata.category.unwrap_or_else(|| {
                if compiled.capabilities.uses_cursor && !compiled.capabilities.samples_channel[0] {
                    ShaderCategory::Cursor
                } else if default_mode == ShaderMode::FullContent {
                    ShaderCategory::Postprocess
                } else {
                    ShaderCategory::Background
                }
            });
            let animation = compiled
                .capabilities
                .effective_animation(&compiled.metadata);
            ShaderSummary {
                id: id.to_string(),
                name: compiled.metadata.name,
                author: compiled.metadata.author,
                description: compiled.metadata.description,
                category,
                default_mode,
                animation,
                badges: compiled.metadata.badges,
                origin,
                controls: compiled.controls.specs,
                capabilities: Some(compiled.capabilities),
                valid: true,
                diagnostics: compiled.diagnostics,
            }
        }
        Err(err) => {
            let fallback_meta = crate::metadata::parse_shader_metadata(source, stem)
                .map_or_else(|_| ShaderMetadata::fallback_for_stem(stem), |(m, _)| m);
            let diagnostics = match err {
                ShaderError::GlslParse { diagnostics, .. }
                | ShaderError::Validation { diagnostics, .. } => diagnostics,
                ShaderError::ControlParse { line, message } => {
                    vec![ShaderDiagnostic::error(message, Some(line), None)]
                }
                other => vec![ShaderDiagnostic::error(other.to_string(), None, None)],
            };
            ShaderSummary {
                id: id.to_string(),
                name: fallback_meta.name,
                author: fallback_meta.author,
                description: fallback_meta.description,
                category: fallback_meta.category.unwrap_or(ShaderCategory::Background),
                default_mode: fallback_meta.mode.unwrap_or(ShaderMode::Background),
                animation: fallback_meta.animation.unwrap_or(AnimationKind::Static),
                badges: fallback_meta.badges,
                origin,
                controls: Vec::new(),
                capabilities: None,
                valid: false,
                diagnostics,
            }
        }
    }
}
