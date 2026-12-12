#![allow(clippy::redundant_pub_crate)]

//! Boxxy Store client, local package provenance & update detector, SHA-256-verified
//! atomic package installer, and optional GTK4/Libadwaita Store browser dialog (`ui` feature).

pub mod client;
pub mod installer;
pub mod receipt;
pub mod schema;
pub mod updater;

#[cfg(feature = "ui")]
pub mod ui;

pub use client::{CatalogSource, FetchedCatalog, StoreClient, StoreError};
pub use installer::{
    InstallKind, InstallOutcome, RESERVED_CHARACTER_IDS, RESERVED_CHARACTER_SLUGS,
    classify_catalog_items, classify_catalog_items_in, format_byte_size,
    has_any_non_reserved_installed_character, has_any_non_reserved_installed_character_in,
    install_character_tarball, install_character_tarball_in, is_reserved_character_slug,
    remove_installed_character, remove_installed_character_in,
};
pub use receipt::{
    LocalPackageInventory, STORE_RECEIPT_FILENAME, StoreReceipt, USER_OVERRIDE_FILES,
    compute_local_package_inventory, sha256_hex,
};
pub use schema::{
    CANONICAL_CHARACTERS_WEB_URL, CANONICAL_STORE_WEB_URL, ChangedAspect, CharacterAssetUrls,
    CharacterCatalogItem, CharacterDownloadSpec, CharactersCatalog, DEFAULT_STORE_BASE_URL,
    LocalInstallState, StoreCategoryMeta, StoreIndex, UniverseMeta, active_store_base_url,
    append_cache_buster, format_changed_aspects, normalize_store_url_with_base,
};
pub use updater::{STORE_CHARACTERS_PROVIDER_ID, StoreCharactersProvider};

#[cfg(feature = "ui")]
pub use ui::BoxxyStoreDialog;
