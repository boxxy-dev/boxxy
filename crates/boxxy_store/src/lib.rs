#![allow(clippy::redundant_pub_crate)]

//! Boxxy Store client, local package provenance & update detector, SHA-256-verified
//! atomic package installer across Characters v2, Themes v2, and Skills v2, and the
//! native Rune `BoxxyStoreDialog` & unified `Asset Updates` browser (`feature = "ui"`).

pub mod client;
pub mod installer;
pub mod receipt;
pub mod schema;
#[cfg(feature = "ui")]
pub mod ui;
pub mod updater;

pub use client::{CatalogSource, FetchedCatalog, StoreClient, StoreError};
pub use installer::{
    InstallKind, InstallOutcome, RESERVED_CHARACTER_IDS, RESERVED_CHARACTER_SLUGS,
    RESERVED_SKILL_SLUGS, RESERVED_THEME_SLUGS, classify_catalog_items, classify_catalog_items_in,
    classify_skill_catalog_items, classify_skill_catalog_items_in, classify_theme_catalog_items,
    classify_theme_catalog_items_in, format_byte_size, has_any_non_reserved_installed_character,
    has_any_non_reserved_installed_character_in, has_any_non_reserved_installed_skill,
    has_any_non_reserved_installed_skill_in, has_any_non_reserved_installed_theme,
    has_any_non_reserved_installed_theme_in, install_character_tarball,
    install_character_tarball_in, install_skill_tarball, install_skill_tarball_in,
    install_theme_tarball, install_theme_tarball_in, is_reserved_character_slug, is_store_theme,
    is_store_theme_in, remove_installed_character, remove_installed_character_in,
    remove_installed_skill, remove_installed_skill_in, remove_installed_theme,
    remove_installed_theme_in, validate_skill_store_slug, validate_theme_store_slug,
};
pub use receipt::{
    LocalPackageInventory, STORE_RECEIPT_FILENAME, StoreReceipt, USER_OVERRIDE_FILES,
    compute_local_package_inventory, sha256_hex,
};
pub use schema::{
    CANONICAL_CHARACTERS_WEB_URL, CANONICAL_SKILLS_WEB_URL, CANONICAL_STORE_WEB_URL,
    CANONICAL_THEMES_WEB_URL, ChangedAspect, CharacterAssetUrls, CharacterCatalogItem,
    CharacterDownloadSpec, CharactersCatalog, DEFAULT_STORE_BASE_URL, LocalInstallState,
    PackageDownloadSpec, SkillCatalogItem, SkillCategoryMeta, SkillsCatalog, StoreCategoryMeta,
    StoreIndex, ThemeCatalogItem, ThemeResolvedColors, ThemesCatalog, UniverseMeta,
    active_store_base_url, append_cache_buster, format_changed_aspects,
    normalize_store_url_with_base,
};
pub use updater::{
    STORE_CHARACTERS_PROVIDER_ID, STORE_SKILLS_PROVIDER_ID, STORE_THEMES_PROVIDER_ID,
    StoreCharactersProvider, StoreSkillsProvider, StoreThemesProvider,
};

#[cfg(feature = "ui")]
pub use ui::{
    BoxxyStoreDialog, CatalogLoad, CharacterQuestion, CharactersState, SkillQuestion, SkillsState,
    StatusFilter, StoreAction, StoreDialogState, StoreHostSignal, StoreImage, StoreOpenRequest,
    StoreSkillHost, StoreTab, StoreThemeHost, ThemeModeFilter, ThemeQuestion, ThemesState,
    UpdateCounts, UpdateRow, UpdateStage, UpdatesState, demo_store_state, store_dialog_view,
    store_dialog_view_with_search, store_question_view, theme_mini_preview,
    theme_token_swatch_grid, theme_token_swatches,
};
