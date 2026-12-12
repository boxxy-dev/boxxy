# Boxxy Store Crate (`boxxy-store`)

## Responsibility
Provides the static registry client, local package provenance & update detector, SHA-256-verified atomic `.tar.gz` package installer, and optional GTK4/Libadwaita **Boxxy Store** browser dialog (`BoxxyStoreDialog`, gated behind `default = ["ui"]`).

Keeping the core (`schema`, `receipt`, `client`, `installer`) 100% GTK-free allows headless unit testing (`--no-default-features`) and direct reuse by future `boxxy-cli` `+store` actions.

## Module Layout

```text
src/
├── lib.rs             # Public exports
├── schema.rs          # Serde DTOs for v1/store.json & v1/characters.json, URL normalizers & ChangedAspect
├── receipt.rs         # .store-receipt.json provenance persistence & local package_sha256 / file_sha256 inventory
├── client.rs          # Pooled reqwest client, <config_dir>/cache/store/ JSON & SHA-256 image cache, offline fallback
├── installer/
│   ├── mod.rs         # LocalInstallState classification, tar hardening, RENAME_EXCHANGE swap & safe removal
│   └── tests.rs       # Synthetic archive, provenance, metadata-update & security rejection unit tests
├── updater.rs         # StoreCharactersProvider (boxxy-asset-updater AssetUpdateProvider adapter)
└── ui/                # #[cfg(feature = "ui")]
    ├── mod.rs
    ├── banner.rs      # HeightForWidth 16:9 StorePortraitBanner & generation-guarded async GdkTexture cache
    ├── detail.rs      # Right-hand character detail view, tags, greetings, prompt preview & action controls
    ├── dialog.rs      # BoxxyStoreDialog controller (Characters, Themes & Asset Updates in resources/ui/store_dialog.ui)
    └── updates.rs     # Unified Asset Updates tab controller (Store packages, Desktop Integrations & batch updates)
```

## Key Invariants & Security

- **Origin Normalization & `BOXXY_STORE_URL`:** `active_store_base_url()` reads `boxxy_sys_utils::env::store_url()` (`BOXXY_STORE_URL` in `ENV_SPECS`) before falling back to `https://boxxy-dev.github.io/boxxy-store`, normalizing `https://store.boxxy.dev/` and `https://boxxy-dev.github.io/boxxy-store/` prefixes transparently. Local `file://` URLs are permitted strictly when the client itself was constructed with a `file://` base root and stay confined to that directory.
- **Config-Scoped Cache (`<config_dir>/cache/store/`):** Uses `boxxy_sys_utils::get_config_dir().join("cache").join("store")` so `--dev`, `--instance`, `--ephemeral`, `--config-dir`, unit tests, and Flatpak never collide. `v1/characters.json` is re-downloaded only when `v1/store.json`'s `categories.characters.sha256` changes, falling back to `CatalogSource::OfflineCache` offline. Preview images are SHA-256-verified before atomic disk caching under `assets/<sha256>.{png,webp}` with single-flight request deduplication.
- **Receipt-Backed Update Provenance (`.store-receipt.json`):** Installed packages record `installed_version`, `installed_package_sha256`, and `installed_file_sha256` in `<characters_dir>/<slug>/.store-receipt.json` (dot-prefixed so `character_loader`, `character_watcher`, and `package_sha256` ignore it). Local `package_sha256` excludes `custom.toml`, `custom_avatar.*`, `custom_portrait.*`, and dotfiles, distinguishing genuine upstream updates (including metadata-only or artwork-only updates where `version` was not bumped) from local user edits to `CHARACTER.toml`.
- **Hardened Extraction & Zero-Gap `RENAME_EXCHANGE` Updates:** Archives are size-capped (`<= 4 MiB` compressed, `<= 8 MiB` uncompressed), SHA-256-verified before decompression, unpacked into `<characters_dir>/.store-staging/<uuid>/<slug>/` (rejecting symlinks, non-regular entries, traversal components, and undeclared files, and verifying per-file `file_sha256`, `validate_character_package_dir`, and `boxxy_assets::image::decode_character_asset_rgba`), enriched with preserved `custom.*` user overrides, and swapped into `<characters_dir>/<slug>/` via Linux `renameat2(RENAME_EXCHANGE)` (falling back to `.store-backup-*` swap when unsupported) so `boxxy-agent` never observes a missing character folder.
- **UI Thread Safety (`ui/`):** Uses `Cell<bool>` re-entrancy guards, generation-stamped `Weak` async callbacks, `set_use_markup(false)` on all remote strings, and live `subscribe_registry_changes()` updates.
