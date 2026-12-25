//! Static JSON registry schemas (`v1/store.json`, `v1/characters.json`, `v1/themes.json`,
//! `v1/skills.json`), URL normalizers, and local installation/update classification types.

use boxxy_claw_protocol::skill_loader::skill_category_display_name;
use boxxy_themes::app_theme::AppThemeColors;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Default live GitHub Pages base URL for the static `boxxy-store` registry.
pub const DEFAULT_STORE_BASE_URL: &str = "https://boxxy-dev.github.io/boxxy-store";

/// Public web storefront hub URL (`boxxy.dev/store/`).
pub const CANONICAL_STORE_WEB_URL: &str = "https://boxxy.dev/store/";

/// Public web characters catalog URL (`boxxy.dev/store/characters/`).
pub const CANONICAL_CHARACTERS_WEB_URL: &str = "https://boxxy.dev/store/characters/";

/// Public web themes catalog URL (`boxxy.dev/store/themes/`).
pub const CANONICAL_THEMES_WEB_URL: &str = "https://boxxy.dev/store/themes/";

/// Public web skills catalog URL (`boxxy.dev/store/skills/`).
pub const CANONICAL_SKILLS_WEB_URL: &str = "https://boxxy.dev/store/skills/";

/// Resolved 18-token Boxxy App Theme color palette inside `v1/themes.json`.
pub type ThemeResolvedColors = AppThemeColors;

/// Known canonical origins emitted by `boxxy-store/scripts/build_index.py` that should
/// transparently remap to [`active_store_base_url`] when overridden or mirrored.
const KNOWN_STORE_ORIGINS: &[&str] = &[
    "https://store.boxxy.dev",
    "https://boxxy-dev.github.io/boxxy-store",
];

/// Resolves the active store base URL (consulting `$BOXXY_STORE_URL` before falling back
/// to [`DEFAULT_STORE_BASE_URL`]), trimmed of trailing slashes.
#[must_use]
pub fn active_store_base_url() -> String {
    boxxy_sys_utils::env::store_url().map_or_else(
        || DEFAULT_STORE_BASE_URL.to_string(),
        |raw| raw.trim_end_matches('/').to_string(),
    )
}

/// Rewrites canonical `boxxy-store` origins (`https://store.boxxy.dev/...` or
/// `https://boxxy-dev.github.io/boxxy-store/...`) and relative registry paths to `base_url`.
#[must_use]
pub fn normalize_store_url_with_base(raw_url: &str, base_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let base = base_url.trim().trim_end_matches('/');

    for origin in KNOWN_STORE_ORIGINS {
        if let Some(rest) = trimmed.strip_prefix(origin)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return format!("{base}{rest}");
        }
    }

    if trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("file://")
    {
        return trimmed.to_string();
    }

    let rel = trimmed.trim_start_matches('/');
    format!("{base}/{rel}")
}

/// Appends a short content-hash cache-buster (`?v=<sha256[..12]>`) to HTTP(S) asset URLs so
/// CDN caches never serve stale `AVATAR.png` or `portrait.webp` after an artwork-only update.
#[must_use]
pub fn append_cache_buster(url: &str, sha256: &str) -> String {
    let trimmed_url = url.trim();
    let trimmed_sha = sha256.trim();
    if (!trimmed_url.starts_with("https://") && !trimmed_url.starts_with("http://"))
        || trimmed_sha.len() < 12
        || !trimmed_sha.chars().all(|c| c.is_ascii_hexdigit())
    {
        return trimmed_url.to_string();
    }
    let short = &trimmed_sha[..12];
    let sep = if trimmed_url.contains('?') { '&' } else { '?' };
    format!("{trimmed_url}{sep}v={short}")
}

/// Top-level `v1/store.json` manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoreIndex {
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub categories: HashMap<String, StoreCategoryMeta>,
}

/// Per-category entry in `v1/store.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoreCategoryMeta {
    pub status: String,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub index_url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// Characters catalog (`v1/characters.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharactersCatalog {
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub catalog_sha256: String,
    #[serde(default)]
    pub universes: Vec<UniverseMeta>,
    #[serde(default)]
    pub items: Vec<CharacterCatalogItem>,
}

/// Active universe metadata in `v1/characters.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UniverseMeta {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub count: usize,
}

/// Single character package entry in `v1/characters.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterCatalogItem {
    pub slug: String,
    pub id: String,
    pub display_name: String,
    pub duties: String,
    #[serde(default)]
    pub description: String,
    pub personality: String,
    #[serde(default)]
    pub greetings: Vec<String>,
    pub version: String,
    pub package_sha256: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    pub assets: CharacterAssetUrls,
    pub download: PackageDownloadSpec,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub universe: Option<String>,
    #[serde(default)]
    pub universe_slug: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub min_boxxy_version: Option<String>,
    #[serde(default)]
    pub change_summary: Option<String>,
}

fn default_accent_color() -> String {
    "#8035D4".to_string()
}

impl CharacterCatalogItem {
    /// Returns the public web detail deep-link (`https://boxxy.dev/store/characters/#<slug>`).
    #[must_use]
    pub fn web_detail_url(&self) -> String {
        format!("{CANONICAL_CHARACTERS_WEB_URL}#{}", self.slug)
    }

    /// Lowercase search haystack covering display name, slug, duties, description, universe,
    /// authors, and tags for 0ms client-side filtering.
    #[must_use]
    pub fn build_search_haystack(&self) -> String {
        let mut out = String::with_capacity(256);
        out.push_str(&self.display_name);
        out.push(' ');
        out.push_str(&self.slug);
        out.push(' ');
        out.push_str(&self.duties);
        out.push(' ');
        out.push_str(&self.description);
        if let Some(ref u) = self.universe {
            out.push(' ');
            out.push_str(u);
        }
        for author in &self.authors {
            out.push(' ');
            out.push_str(author);
        }
        for tag in &self.tags {
            out.push(' ');
            out.push_str(tag);
        }
        out.to_lowercase()
    }
}

/// Content-addressed preview image URLs and checksums for a character entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterAssetUrls {
    pub avatar_url: String,
    pub avatar_sha256: String,
    #[serde(default)]
    pub avatar_size: u64,
    pub portrait_url: String,
    pub portrait_sha256: String,
    #[serde(default)]
    pub portrait_size: u64,
}

/// Archive download metadata and per-file SHA-256 manifest shared across Store package categories.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackageDownloadSpec {
    pub tar_gz_url: String,
    pub tar_gz_sha256: String,
    #[serde(default)]
    pub tar_gz_size: u64,
    #[serde(default)]
    pub zip_url: String,
    #[serde(default)]
    pub zip_sha256: String,
    #[serde(default)]
    pub zip_size: u64,
    #[serde(default)]
    pub uncompressed_size: u64,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub file_sha256: BTreeMap<String, String>,
}

/// Backwards-compatible alias for [`PackageDownloadSpec`].
pub type CharacterDownloadSpec = PackageDownloadSpec;

/// Themes catalog (`v1/themes.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemesCatalog {
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub catalog_sha256: String,
    #[serde(default)]
    pub items: Vec<ThemeCatalogItem>,
}

/// Single Themes v2 package entry in `v1/themes.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeCatalogItem {
    pub slug: String,
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub name: String,
    pub mode: String,
    /// `"tactile"`, `"soft"` or `"glass"`, as in `THEME.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default)]
    pub description: String,
    pub version: String,
    pub package_sha256: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub colors: ThemeResolvedColors,
    #[serde(default)]
    pub preview_dots: Vec<String>,
    pub download: PackageDownloadSpec,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub min_boxxy_version: Option<String>,
    #[serde(default)]
    pub recommended_palette: Option<String>,
    /// Slug of the same theme in the other mode.
    #[serde(default)]
    pub partner_theme: Option<String>,
    #[serde(default)]
    pub change_summary: Option<String>,
}

impl ThemeCatalogItem {
    /// Human-readable display title (preferring `display_name`, then `name`, then `slug`).
    #[must_use]
    pub fn effective_name(&self) -> &str {
        let dn = self.display_name.trim();
        if !dn.is_empty() {
            return dn;
        }
        let n = self.name.trim();
        if !n.is_empty() {
            return n;
        }
        &self.slug
    }

    /// Returns `true` when `mode` is `"dark"` (or anything other than `"light"`).
    #[must_use]
    pub fn is_dark(&self) -> bool {
        !self.mode.trim().eq_ignore_ascii_case("light")
    }

    #[must_use]
    pub fn theme_style(&self) -> boxxy_themes::ThemeStyle {
        self.style
            .as_deref()
            .and_then(boxxy_themes::ThemeStyle::from_name)
            .unwrap_or_default()
    }

    /// Returns a hex-sanitized copy of `colors`, falling back to built-in `Boxxy Dark` / `Boxxy Light`
    /// tokens if any untrusted JSON string failed hex validation.
    #[must_use]
    pub fn sanitized_colors(&self) -> ThemeResolvedColors {
        if let Some(clean) = self.colors.sanitize() {
            return clean;
        }
        let builtins = boxxy_themes::app_theme::builtin_app_themes();
        let want_dark = self.is_dark();
        if let Some(found) = builtins.iter().find(|t| t.is_dark == want_dark) {
            return found.colors.clone();
        }
        builtins
            .into_iter()
            .next()
            .map_or_else(|| self.colors.clone(), |t| t.colors)
    }

    /// Returns the public web detail deep-link (`https://boxxy.dev/store/themes/#<slug>`).
    #[must_use]
    pub fn web_detail_url(&self) -> String {
        format!("{CANONICAL_THEMES_WEB_URL}#{}", self.slug)
    }

    /// Lowercase search haystack covering name, slug, mode, description, recommended palette,
    /// authors, and tags for 0ms client-side filtering.
    #[must_use]
    pub fn build_search_haystack(&self) -> String {
        let mut out = String::with_capacity(256);
        out.push_str(self.effective_name());
        out.push(' ');
        out.push_str(&self.slug);
        out.push(' ');
        out.push_str(&self.mode);
        out.push(' ');
        out.push_str(&self.description);
        if let Some(ref pal) = self.recommended_palette {
            out.push(' ');
            out.push_str(pal);
        }
        for author in &self.authors {
            out.push(' ');
            out.push_str(author);
        }
        for tag in &self.tags {
            out.push(' ');
            out.push_str(tag);
        }
        out.to_lowercase()
    }
}

/// Skills catalog (`v1/skills.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillsCatalog {
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub catalog_sha256: String,
    #[serde(default)]
    pub categories: Vec<SkillCategoryMeta>,
    #[serde(default)]
    pub items: Vec<SkillCatalogItem>,
}

/// Active skill category metadata in `v1/skills.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillCategoryMeta {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub count: usize,
}

/// Single Skills v2 package entry in `v1/skills.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillCatalogItem {
    pub slug: String,
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub category_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub skill_description: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub instructions_preview: String,
    #[serde(default)]
    pub instructions_lines: usize,
    #[serde(default)]
    pub instructions_bytes: usize,
    pub version: String,
    pub package_sha256: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub download: PackageDownloadSpec,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub min_boxxy_version: Option<String>,
    #[serde(default)]
    pub change_summary: Option<String>,
}

impl SkillCatalogItem {
    /// Human-readable display title (preferring `display_name`, then `name`, then `slug`).
    #[must_use]
    pub fn effective_name(&self) -> &str {
        let dn = self.display_name.trim();
        if !dn.is_empty() {
            return dn;
        }
        let n = self.name.trim();
        if !n.is_empty() {
            return n;
        }
        &self.slug
    }

    /// Human-readable category badge text (e.g. `"Development"`, `"DevOps"`).
    #[must_use]
    pub fn effective_category_name(&self) -> &str {
        let cn = self.category_name.trim();
        if !cn.is_empty() {
            return cn;
        }
        if let Some(known) = skill_category_display_name(&self.category) {
            return known;
        }
        let cat = self.category.trim();
        if !cat.is_empty() {
            return cat;
        }
        "Workflow"
    }

    /// Primary description text (preferring `description`, falling back to `skill_description`).
    #[must_use]
    pub fn effective_description(&self) -> &str {
        let desc = self.description.trim();
        if !desc.is_empty() {
            return desc;
        }
        self.skill_description.trim()
    }

    /// Returns the public web detail deep-link (`https://boxxy.dev/store/skills/#<slug>`).
    #[must_use]
    pub fn web_detail_url(&self) -> String {
        format!("{CANONICAL_SKILLS_WEB_URL}#{}", self.slug)
    }

    /// Lowercase search haystack covering name, slug, category, descriptions, triggers,
    /// authors, and tags for 0ms client-side filtering.
    #[must_use]
    pub fn build_search_haystack(&self) -> String {
        let mut out = String::with_capacity(320);
        out.push_str(self.effective_name());
        out.push(' ');
        out.push_str(&self.slug);
        out.push(' ');
        out.push_str(&self.category);
        out.push(' ');
        out.push_str(self.effective_category_name());
        out.push(' ');
        out.push_str(&self.description);
        out.push(' ');
        out.push_str(&self.skill_description);
        for trig in &self.triggers {
            out.push(' ');
            out.push_str(trig);
        }
        for author in &self.authors {
            out.push(' ');
            out.push_str(author);
        }
        for tag in &self.tags {
            out.push(' ');
            out.push_str(tag);
        }
        out.to_lowercase()
    }
}

/// High-level package facets that changed between the installed version and upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangedAspect {
    /// `CHARACTER.toml` changed (personality prompt, duties, or greetings).
    Persona,
    /// `THEME.toml` changed (color tokens, mode, or display name).
    Colors,
    /// `SKILL.md` changed (workflow instructions or frontmatter triggers).
    Instructions,
    /// `manifest.toml` or `LICENSE` changed (tags, description, pairing, attribution).
    Metadata,
    /// Square `avatar` image changed.
    Avatar,
    /// Landscape `16:9` `portrait` image changed.
    Portrait,
}

/// Formats a human-friendly change summary (e.g. `"Persona and artwork updated"` or `"Instructions and metadata updated"`).
#[must_use]
pub fn format_changed_aspects(aspects: &[ChangedAspect]) -> String {
    let has_colors = aspects.contains(&ChangedAspect::Colors);
    let has_instructions = aspects.contains(&ChangedAspect::Instructions);
    let has_persona = aspects.contains(&ChangedAspect::Persona);
    let has_artwork =
        aspects.contains(&ChangedAspect::Avatar) || aspects.contains(&ChangedAspect::Portrait);
    let has_meta = aspects.contains(&ChangedAspect::Metadata);

    if has_colors {
        return if has_meta {
            "Colors and metadata updated".to_string()
        } else {
            "Color tokens updated".to_string()
        };
    }

    if has_instructions {
        return if has_meta {
            "Instructions and metadata updated".to_string()
        } else {
            "Instructions updated".to_string()
        };
    }

    match (has_persona, has_artwork, has_meta) {
        (true, true, _) => "Persona and artwork updated".to_string(),
        (true, false, true) => "Persona and metadata updated".to_string(),
        (true, false, false) => "Persona updated".to_string(),
        (false, true, true) => "Artwork and metadata updated".to_string(),
        (false, true, false) => {
            if aspects.contains(&ChangedAspect::Portrait)
                && !aspects.contains(&ChangedAspect::Avatar)
            {
                "Portrait artwork updated".to_string()
            } else if aspects.contains(&ChangedAspect::Avatar)
                && !aspects.contains(&ChangedAspect::Portrait)
            {
                "Avatar artwork updated".to_string()
            } else {
                "Artwork updated".to_string()
            }
        }
        (false, false, true) => "Metadata updated".to_string(),
        (false, false, false) => "Package updated".to_string(),
    }
}

/// Evaluated local status of a remote Store package against the local config directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalInstallState {
    /// Not present in the local package directory.
    NotInstalled,
    /// Requires a newer Boxxy Terminal release (`min_boxxy_version`).
    Incompatible { required_version: String },
    /// Installed locally and matches the upstream Store version (`modified_locally` is `true`
    /// when the user hand-edited local package files while upstream remained unchanged).
    Installed {
        local_slug: String,
        version: String,
        modified_locally: bool,
    },
    /// Installed locally and a newer upstream version or `package_sha256` is available.
    UpdateAvailable {
        local_slug: String,
        installed_version: String,
        new_version: String,
        changed_aspects: Vec<ChangedAspect>,
        modified_locally: bool,
    },
}

impl LocalInstallState {
    #[must_use]
    pub const fn is_installed(&self) -> bool {
        matches!(self, Self::Installed { .. } | Self::UpdateAvailable { .. })
    }

    #[must_use]
    pub const fn has_update(&self) -> bool {
        matches!(self, Self::UpdateAvailable { .. })
    }

    #[must_use]
    pub const fn local_slug(&self) -> Option<&str> {
        match self {
            Self::Installed { local_slug, .. } | Self::UpdateAvailable { local_slug, .. } => {
                Some(local_slug.as_str())
            }
            Self::NotInstalled | Self::Incompatible { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_normalization_rewrites_canonical_origins_and_preserves_custom_hosts() {
        let mirror = "https://mirror.example.com/boxxy-store/";
        assert_eq!(
            normalize_store_url_with_base("https://store.boxxy.dev/v1/characters.json", mirror),
            "https://mirror.example.com/boxxy-store/v1/characters.json"
        );
        assert_eq!(
            normalize_store_url_with_base(
                "https://boxxy-dev.github.io/boxxy-store/assets/characters/alpha/AVATAR.png",
                "http://127.0.0.1:9123"
            ),
            "http://127.0.0.1:9123/assets/characters/alpha/AVATAR.png"
        );
        assert_eq!(
            normalize_store_url_with_base("v1/store.json", mirror),
            "https://mirror.example.com/boxxy-store/v1/store.json"
        );
        assert_eq!(
            normalize_store_url_with_base("https://cdn.example.org/custom.tar.gz", mirror),
            "https://cdn.example.org/custom.tar.gz"
        );
    }

    #[test]
    fn cache_buster_and_aspect_summaries_format_cleanly() {
        let sha = "cb6bf7821f35dfcd31ca5b0ba681dcc0485eefa60b51c00ed1f57397935547df";
        assert_eq!(
            append_cache_buster("https://example.com/AVATAR.png", sha),
            "https://example.com/AVATAR.png?v=cb6bf7821f35"
        );
        assert_eq!(
            append_cache_buster("https://example.com/AVATAR.png?raw=1", sha),
            "https://example.com/AVATAR.png?raw=1&v=cb6bf7821f35"
        );
        assert_eq!(
            format_changed_aspects(&[ChangedAspect::Persona, ChangedAspect::Portrait]),
            "Persona and artwork updated"
        );
        assert_eq!(
            format_changed_aspects(&[ChangedAspect::Portrait]),
            "Portrait artwork updated"
        );
        assert_eq!(
            format_changed_aspects(&[ChangedAspect::Colors, ChangedAspect::Metadata]),
            "Colors and metadata updated"
        );
        assert_eq!(
            format_changed_aspects(&[ChangedAspect::Colors]),
            "Color tokens updated"
        );
        assert_eq!(
            format_changed_aspects(&[ChangedAspect::Instructions, ChangedAspect::Metadata]),
            "Instructions and metadata updated"
        );
        assert_eq!(
            format_changed_aspects(&[ChangedAspect::Instructions]),
            "Instructions updated"
        );
    }
}
