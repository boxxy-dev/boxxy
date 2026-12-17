//! Character catalog DTOs, active lease claims, peer lookup queries, and lock-free UI/daemon caches.

mod cache;

pub use cache::{
    CHARACTER_CACHE, CLAIMS_CACHE, MCP_STATUS_CACHE, find_first_available_character,
    get_available_characters, has_available_character, load_coherent_registry,
    subscribe_mcp_status_changes, subscribe_registry_changes, update_caches,
    update_catalog_preserving_claims, update_mcp_status_cache,
};

use crate::str_utils::eq_case_insensitive;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Reserved character ID for ephemeral `/incognito` overlay sessions.
pub const INCOGNITO_CHARACTER_ID: &str = "__incognito__";

/// Slug used for the built-in Incognito persona.
pub const INCOGNITO_CHARACTER_SLUG: &str = "inco-gnito";

/// Display name shown in the overlay, badge, and sidebar during `/incognito`.
pub const INCOGNITO_DISPLAY_NAME: &str = "Inco Gnito";

/// Signature stealth violet color for `Inco Gnito`.
pub const INCOGNITO_COLOR: &str = "#7C5CFF";

/// Subtitle description shown in the sidebar during `/incognito`.
pub const INCOGNITO_DUTIES: &str = "Private Chat • No context sent • Nothing saved";

/// Returns `true` if `id_or_name` identifies the built-in `/incognito` persona.
#[must_use]
pub fn is_incognito_character(id_or_name: &str) -> bool {
    let trimmed = id_or_name.trim();
    trimmed == INCOGNITO_CHARACTER_ID
        || trimmed.eq_ignore_ascii_case(INCOGNITO_CHARACTER_SLUG)
        || trimmed.eq_ignore_ascii_case(INCOGNITO_DISPLAY_NAME)
}

/// Finds the first character in `catalog` that is not claimed in `claims`
/// by a terminal pane (optionally ignoring a claim held by `exclude_holder_id`).
#[must_use]
pub fn find_first_available_in<'a>(
    catalog: &'a [CharacterInfo],
    claims: &[CharacterClaim],
    exclude_holder_id: Option<&str>,
) -> Option<&'a CharacterInfo> {
    catalog.iter().find(|info| {
        !claims.iter().any(|claim| {
            claim.holder_kind == HolderKind::Pane
                && claim.character_id == info.config.id
                && exclude_holder_id.is_none_or(|excluded| claim.holder_id != excluded)
        })
    })
}

/// Returns all characters in `catalog` that are not claimed in `claims`
/// by a terminal pane (optionally ignoring a claim held by `exclude_holder_id`).
#[must_use]
pub fn find_available_characters_in<'a>(
    catalog: &'a [CharacterInfo],
    claims: &[CharacterClaim],
    exclude_holder_id: Option<&str>,
) -> Vec<&'a CharacterInfo> {
    catalog
        .iter()
        .filter(|info| {
            !claims.iter().any(|claim| {
                claim.holder_kind == HolderKind::Pane
                    && claim.character_id == info.config.id
                    && exclude_holder_id.is_none_or(|excluded| claim.holder_id != excluded)
            })
        })
        .collect()
}

/// Looks up a character in `catalog` by exact `character_id` first, then by case-insensitive
/// matches on `name` or `display_name` in `fallback_names`.
///
/// Unlike [`resolve_character`], returns `None` when the character is not in `catalog`
/// (e.g., it was deleted), allowing historical rows to preserve the deleted character's
/// original name and render an initials avatar.
#[must_use]
pub fn find_character_exact<'a>(
    catalog: &'a [CharacterInfo],
    character_id: &str,
    fallback_names: &[&str],
) -> Option<&'a CharacterInfo> {
    if !character_id.is_empty()
        && let Some(found) = catalog.iter().find(|c| c.config.id == character_id)
    {
        return Some(found);
    }

    for name in fallback_names {
        let trimmed = name.trim();
        if !trimmed.is_empty()
            && let Some(found) = catalog.iter().find(|c| {
                eq_case_insensitive(&c.config.name, trimmed)
                    || eq_case_insensitive(&c.config.display_name, trimmed)
            })
        {
            return Some(found);
        }
    }

    None
}

/// Resolves a character from `catalog` by `character_id`, falling back to `fallback_names`
/// or the first catalog entry.
#[must_use]
pub fn resolve_character<'a>(
    catalog: &'a [CharacterInfo],
    character_id: &str,
    fallback_names: &[&str],
) -> Option<&'a CharacterInfo> {
    find_character_exact(catalog, character_id, fallback_names).or_else(|| catalog.first())
}

/// What kind of entity holds a character claim.
#[repr(u8)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum HolderKind {
    /// A terminal pane in the UI. The `holder_id` equals the `pane_id`.
    Pane = 0,
    /// An external desktop companion surface (e.g. GNOME Shell quick-chat).
    Companion = 1,
}

impl HolderKind {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl From<HolderKind> for u8 {
    fn from(kind: HolderKind) -> Self {
        kind.as_u8()
    }
}

impl TryFrom<u8> for HolderKind {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Pane),
            1 => Ok(Self::Companion),
            _ => Err(format!("Unknown HolderKind variant: {value}")),
        }
    }
}

/// A single live claim of a character by some holder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterClaim {
    /// Opaque lifecycle/ownership identifier. For `HolderKind::Pane` this is
    /// string-equal to the pane's `pane_id`. Surface-specific tools that
    /// genuinely need a pane should match on `holder_kind == Pane` first and
    /// then use this value as a `pane_id`.
    pub holder_id: String,
    pub holder_kind: HolderKind,
    pub character_id: String,
    pub session_id: String,
    /// Petname (Red Pony Protocol) for swarm peer addressing. Stable per
    /// `holder_id` across character swaps within a single daemon run.
    pub petname: String,
    /// The bus-unique name of the client that owns this lease (e.g. `":1.42"`).
    /// Used by the daemon for `NameOwnerChanged`-driven cleanup; the UI ignores it.
    pub owner_bus_name: String,
}

/// One coherent snapshot of registry state. Sent on initial fetch and on every
/// push update.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistrySnapshot {
    /// Carried in every snapshot so a reconnecting UI can rebuild its full mirror in one round trip.
    pub catalog: Vec<CharacterInfo>,
    pub claims: Vec<CharacterClaim>,
    /// Monotonic, incremented per emitted snapshot. UI uses it to drop
    /// out-of-order signals that arrive after a reconnect.
    pub revision: u64,
}

/// Typed claim error so the UI can show specific feedback (or recover) instead
/// of relying on a desktop-notification side effect.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ClaimError {
    AlreadyTaken {
        holder_id: String,
        holder_kind: HolderKind,
        holder_display_name: String,
    },
    UnknownCharacter {
        character_id: String,
    },
    /// The original character was removed from disk; daemon picked a
    /// replacement. The UI re-issues the call with `to_id`.
    Migrated {
        from_id: String,
        to_id: String,
    },
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyTaken {
                holder_id,
                holder_display_name,
                ..
            } => write!(
                f,
                "Character is already claimed by {holder_display_name} ({holder_id})"
            ),
            Self::UnknownCharacter { character_id } => {
                write!(f, "Unknown character ID: {character_id}")
            }
            Self::Migrated { from_id, to_id } => {
                write!(f, "Character {from_id} was migrated to {to_id}")
            }
        }
    }
}

impl std::error::Error for ClaimError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaimedSession {
    pub session_id: String,
    pub claim: CharacterClaim,
}

/// Returned by `claim_startup_token()`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartupToken {
    pub daemon_version: String,
    pub initial_revision: u64,
    #[serde(default)]
    pub telemetry_session_id: String,
}

/// Used by swarm peer discovery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PeerQuery {
    ByCharacterId(String),
    ByCharacterDisplayName(String),
    ByPetname(String),
    ByHolderId(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerInfo {
    pub holder_id: String,
    pub holder_kind: HolderKind,
    pub session_id: String,
    pub character_id: String,
    pub character_display_name: String,
    pub petname: String,
}

/// Schema version assigned to legacy `CHARACTER.toml`-only directories.
pub const CHARACTER_SCHEMA_VERSION_V1: u32 = 1;

/// Canonical schema version for Characters v2 (`manifest.toml` + `CHARACTER.toml` + `portrait`).
pub const CHARACTER_SCHEMA_VERSION_V2: u32 = 2;

const fn default_manifest_schema_version() -> u32 {
    CHARACTER_SCHEMA_VERSION_V2
}

/// Package-level metadata, credits, asset declarations, and theme defaults loaded from `manifest.toml`.
///
/// Optional on disk so v1 directories containing only `CHARACTER.toml` continue loading without changes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterManifest {
    #[serde(default = "default_manifest_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub package: CharacterPackageMeta,
    #[serde(default)]
    pub assets: CharacterAssetsSpec,
    #[serde(default)]
    pub theme: CharacterThemeSpec,
}

impl Default for CharacterManifest {
    fn default() -> Self {
        Self {
            schema_version: CHARACTER_SCHEMA_VERSION_V2,
            package: CharacterPackageMeta::default(),
            assets: CharacterAssetsSpec::default(),
            theme: CharacterThemeSpec::default(),
        }
    }
}

/// Community attribution, versioning, and compatibility metadata under `[package]` in `manifest.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterPackageMeta {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_boxxy_version: Option<String>,
}

/// Relative asset file references under `[assets]` in `manifest.toml`.
///
/// All paths are validated to stay strictly inside the character package directory (`no ..`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterAssetsSpec {
    /// Square `1:1` avatar (`256×256` recommended; `.png` or `.webp`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// Landscape `16:9` portrait (`768×432` recommended; `.webp` or `.png`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<String>,
    /// Reserved for Characters v3 `Live2D` `.model3.json` rigs (ignored at runtime in v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live2d_model: Option<String>,
    /// Reserved for Characters v3 expression sprite directories (ignored at runtime in v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expressions_dir: Option<String>,
}

/// Presentation and color defaults under `[theme]` in `manifest.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterThemeSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
}

/// Represents the static configuration of a Character, loaded from a `CHARACTER.toml` file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterConfig {
    /// Stable UUID — persists even when the character is renamed or its directory moved.
    /// Written to `CHARACTER.toml` on first load if absent.
    pub id: String,
    /// Directory slug (derived from the subdirectory name, not read from TOML).
    #[serde(default)]
    pub name: String,
    /// Human-readable name displayed in the UI.
    pub display_name: String,
    /// CSS hex color used for UI branding (e.g., `"#7B61FF"`).
    pub color: String,
    /// High-level description of the character's role, injected into the system prompt.
    pub duties: String,
    /// Behavioral guidelines for the character, injected into the system prompt.
    pub personality: String,
    /// Optional zero-token empty-state welcome lines shown in the character picker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub greetings: Vec<String>,
}

/// A group of sessions whose recorded `character_id` no longer matches any character
/// in the loaded catalog — i.e., the character was deleted or its UUID changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrphanGroup {
    /// The UUID that was recorded when these sessions were created.
    pub character_id: String,
    /// The display name as recorded at session-creation time (used for UI labelling).
    pub character_display_name: String,
    /// IDs of sessions in this group.
    pub session_ids: Vec<String>,
}

/// Represents the current runtime status of a Character.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum CharacterStatus {
    /// The character is not currently active in any pane.
    Available,
    /// The character is currently active in a specific terminal pane.
    Active {
        /// The unique ID of the pane where this character is active.
        pane_id: String,
    },
}

/// A consolidated view of a Character's configuration and its current status.
/// This is the primary DTO sent across D-Bus for UI synchronization.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterInfo {
    /// The static configuration loaded from disk.
    pub config: CharacterConfig,
    /// The dynamic status managed by the daemon.
    pub status: CharacterStatus,
    /// Indicates whether a valid square avatar (`avatar.png` / `AVATAR.png` / `custom_avatar.png`) was found.
    pub has_avatar: bool,
    /// Indicates whether a valid `16:9` landscape portrait (`portrait.webp` / `portrait.png`) was found.
    #[serde(default)]
    pub has_portrait: bool,
    /// Resolved relative path inside `<characters_dir>/<name>/` for the active avatar file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_rel_path: Option<String>,
    /// Resolved relative path inside `<characters_dir>/<name>/` for the active portrait file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_rel_path: Option<String>,
    /// Optional Characters v2 package manifest (`version`, `authors`, `description`, `[assets]`, `[theme]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<CharacterManifest>,
    /// Human-readable name of the character's resolved AI model (custom override or global default),
    /// populated by `boxxy-agent` when building a `RegistrySnapshot`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_label: Option<String>,
}

impl CharacterInfo {
    /// Creates a new `CharacterInfo` instance with `CharacterStatus::Available`.
    #[must_use]
    pub const fn new(config: CharacterConfig, has_avatar: bool) -> Self {
        Self {
            config,
            status: CharacterStatus::Available,
            has_avatar,
            has_portrait: false,
            avatar_rel_path: None,
            portrait_rel_path: None,
            manifest: None,
            model_label: None,
        }
    }

    /// Selects a deterministic non-empty greeting from `config.greetings` using `seed`
    /// (e.g. a pane's `host_id`), keeping the displayed quote stable across UI refreshes
    /// within the same pane while varying naturally across different panes.
    #[must_use]
    pub fn deterministic_greeting(&self, seed: &str) -> Option<&str> {
        let count = self
            .config
            .greetings
            .iter()
            .filter(|g| !g.trim().is_empty())
            .count();
        if count == 0 {
            return None;
        }
        // FNV-1a 64-bit hash so greeting selection is platform- and run-deterministic.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in seed.as_bytes().iter().chain(self.config.id.as_bytes()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        let target = usize::try_from(hash % (count as u64)).unwrap_or(0);
        self.config
            .greetings
            .iter()
            .map(|g| g.trim())
            .filter(|g| !g.is_empty())
            .nth(target)
    }

    /// Formats concise package attribution (e.g. `"v2.0.0 · by Boxxy Team"`) when `manifest.toml`
    /// provides version or author metadata.
    #[must_use]
    pub fn package_attribution(&self) -> Option<String> {
        let meta = &self.manifest.as_ref()?.package;
        let ver = meta.version.trim();
        let authors: Vec<&str> = meta
            .authors
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .collect();

        match (!ver.is_empty(), !authors.is_empty()) {
            (true, true) => {
                let ver_prefixed = if ver.starts_with('v') || ver.starts_with('V') {
                    ver.to_string()
                } else {
                    format!("v{ver}")
                };
                Some(format!("{ver_prefixed} · by {}", authors.join(", ")))
            }
            (true, false) => {
                if ver.starts_with('v') || ver.starts_with('V') {
                    Some(ver.to_string())
                } else {
                    Some(format!("v{ver}"))
                }
            }
            (false, true) => Some(format!("by {}", authors.join(", "))),
            (false, false) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_catalog() -> Vec<CharacterInfo> {
        vec![
            CharacterInfo::new(
                CharacterConfig {
                    id: "uuid-a".to_string(),
                    name: "levi-kujo".to_string(),
                    display_name: "levi".to_string(),
                    color: "#204A87".to_string(),
                    duties: "Kernel".to_string(),
                    personality: "Direct".to_string(),
                    greetings: vec!["State the objective.".to_string()],
                },
                false,
            ),
            CharacterInfo::new(
                CharacterConfig {
                    id: "uuid-b".to_string(),
                    name: "kuro".to_string(),
                    display_name: "Kürö".to_string(),
                    color: "#B31825".to_string(),
                    duties: "Arch".to_string(),
                    personality: "Sardonic".to_string(),
                    greetings: Vec::new(),
                },
                false,
            ),
        ]
    }

    #[test]
    fn resolve_character_priority_and_unicode_case_matching() {
        let catalog = sample_catalog();

        // 1. Exact UUID match wins even when Character A is first in the list
        let resolved = resolve_character(&catalog, "uuid-b", &["kuro"]).unwrap();
        assert_eq!(resolved.config.id, "uuid-b");

        // 2. Fallback by Unicode display name when UUID is stale
        let by_unicode_name = resolve_character(&catalog, "missing-uuid", &["kürö"]).unwrap();
        assert_eq!(by_unicode_name.config.id, "uuid-b");

        // 3. Fallback to first available character when deleted and no name matches
        let fallback = resolve_character(&catalog, "deleted-uuid", &["deleted-char"]).unwrap();
        assert_eq!(fallback.config.id, "uuid-a");

        // 4. Exact lookup returns None for deleted characters
        assert!(find_character_exact(&catalog, "deleted-uuid", &["deleted-char"]).is_none());
    }

    #[test]
    fn find_first_available_and_coherent_cache_deduplication() {
        let catalog = sample_catalog();
        let claims = vec![CharacterClaim {
            holder_id: "pane-1".to_string(),
            holder_kind: HolderKind::Pane,
            character_id: "uuid-a".to_string(),
            session_id: "sess-1".to_string(),
            petname: "red-pony".to_string(),
            owner_bus_name: ":1.1".to_string(),
        }];

        // uuid-a is claimed by pane-1, so uuid-b is returned
        let free = find_first_available_in(&catalog, &claims, None).unwrap();
        assert_eq!(free.config.id, "uuid-b");

        // Excluding pane-1 makes uuid-a available to pane-1 itself
        let free_for_pane1 = find_first_available_in(&catalog, &claims, Some("pane-1")).unwrap();
        assert_eq!(free_for_pane1.config.id, "uuid-a");

        // Initial seed with revision == 0 bumps the monotonic watch generation
        let mut rx = subscribe_registry_changes();
        let before_gen = *rx.borrow_and_update();
        update_caches(catalog.clone(), claims.clone(), 0);
        assert!(rx.has_changed().unwrap());
        let first_gen = *rx.borrow_and_update();
        assert_eq!(first_gen, before_gen.wrapping_add(1));

        // Identical snapshot is deduplicated (no Arc churn, no spurious watch notification)
        update_caches(catalog.clone(), claims.clone(), 0);
        assert!(!rx.has_changed().unwrap());

        // Daemon revision update stores new revision and advances watch generation
        update_caches(catalog.clone(), claims.clone(), 42);
        assert!(rx.has_changed().unwrap());
        let (snap_cat, snap_claims, rev) = load_coherent_registry();
        assert_eq!(rev, 42);
        assert_eq!(*snap_cat, catalog);
        assert_eq!(*snap_claims, claims);
        assert_eq!(
            find_first_available_character(None).map(|c| c.config.id),
            Some("uuid-b".to_string())
        );

        // Local catalog update preserves `CharacterStatus::Active` from coherent claims
        let mut edited_catalog = catalog;
        edited_catalog[0].config.color = "#FFAA00".to_string();
        edited_catalog[0].status = CharacterStatus::Available;
        update_catalog_preserving_claims(edited_catalog);
        let refreshed = CHARACTER_CACHE.load();
        assert_eq!(refreshed[0].config.color, "#FFAA00");
        assert_eq!(
            refreshed[0].status,
            CharacterStatus::Active {
                pane_id: "pane-1".to_string()
            }
        );

        // HolderKind wire round-trip
        assert_eq!(
            HolderKind::try_from(u8::from(HolderKind::Pane)),
            Ok(HolderKind::Pane)
        );
        assert_eq!(
            HolderKind::try_from(u8::from(HolderKind::Companion)),
            Ok(HolderKind::Companion)
        );
        assert!(HolderKind::try_from(99).is_err());

        // Companion claims do not block terminal pane availability queries
        let cat_for_comp = sample_catalog();
        let companion_claims = vec![CharacterClaim {
            holder_id: "companion:1".to_string(),
            holder_kind: HolderKind::Companion,
            character_id: "uuid-a".to_string(),
            session_id: "sess-comp".to_string(),
            petname: "swift-fox".to_string(),
            owner_bus_name: ":1.9".to_string(),
        }];
        let free_with_companion =
            find_first_available_in(&cat_for_comp, &companion_claims, None).unwrap();
        assert_eq!(free_with_companion.config.id, "uuid-a");
    }
}
