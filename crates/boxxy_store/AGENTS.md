# Boxxy Store Crate (`boxxy-store`)

## Responsibility
Provides the static registry client, local package provenance & update detector, SHA-256-verified atomic `.tar.gz` package installer across **Characters v2**, **Themes v2**, and **Skills v2**, `AssetUpdateProvider` adapters (`StoreCharactersProvider`, `StoreThemesProvider`, `StoreSkillsProvider`), and optional GTK4/Libadwaita **Boxxy Store** browser dialog (`BoxxyStoreDialog`, gated behind `default = ["ui"]`).

Keeping the core (`schema`, `receipt`, `client`, `installer`, `updater`) 100% GTK-free and `boxxy-preferences`-free (depending on `boxxy-themes` with `default-features = false`) allows headless unit testing (`--no-default-features`) and direct reuse by future `boxxy-cli` `+store` actions.

## Module Layout

```text
src/
├── lib.rs                 # Public exports
├── schema.rs              # Serde DTOs for v1/store.json, v1/characters.json, v1/themes.json & v1/skills.json, PackageDownloadSpec & ChangedAspect
├── receipt.rs             # .store-receipt.json provenance persistence & local package_sha256 / file_sha256 inventory
├── client.rs              # Pooled reqwest client, <config_dir>/cache/store/ JSON & SHA-256 image cache, offline fallback
├── installer/
│   ├── mod.rs             # Public facade, InstallOutcome & format_byte_size
│   ├── archive.rs         # Shared hardened .tar.gz extractor, per-file SHA-256 verifier, override copy & RENAME_EXCHANGE swap
│   ├── characters.rs      # Characters v2 LocalInstallState classification, image verification, install & safe removal
│   ├── themes.rs          # Themes v2 LocalInstallState classification, strict allowlist, <= 512 KiB/1 MiB install & safe removal
│   ├── skills.rs          # Skills v2 LocalInstallState classification, strict allowlist, <= 256 KiB/512 KiB install & safe removal
│   └── tests.rs           # Synthetic archive, provenance, color/instructions/metadata diff & security rejection unit tests
├── updater.rs             # StoreCharactersProvider, StoreThemesProvider & StoreSkillsProvider (boxxy-asset-updater adapters)
└── ui/                    # #[cfg(feature = "ui")]
    ├── mod.rs
    ├── common.rs          # Shared StatusFilter, StoreThemeHost / StoreSkillHost callbacks, row badges & portal-safe launchers
    ├── banner.rs          # HeightForWidth 16:9 StorePortraitBanner & generation-guarded async GdkTexture cache
    ├── detail.rs          # Right-hand character detail view, tags, greetings, prompt preview & action controls
    ├── theme_preview.rs   # Zero-image GSK snapshot() ThemeMiniPreview widget rendering miniature neo-brutalist chrome
    ├── theme_detail.rs    # Right-hand theme detail view, actions, 1-click palette pairing & 14-token copy-hex swatches
    ├── themes.rs          # Themes tab controller (catalog fetch, Dark/Light & status filters, Install & Apply, Update All)
    ├── skill_detail.rs    # Right-hand skill detail view, category/Pinned pills, enable/disable/folder actions, triggers & SKILL.md preview
    ├── skills.rs          # Skills tab controller (catalog fetch, category & status filters, Install/Update/Enable/Remove, Update All)
    ├── dialog.rs          # BoxxyStoreDialog controller (Characters, Themes, Skills & Asset Updates in resources/ui/store_dialog.ui)
    └── updates.rs         # Unified Asset Updates tab controller (Store packages, Desktop Integrations & batch updates)
```

## Key Invariants & Security

- **Origin Normalization & `BOXXY_STORE_URL`:** `active_store_base_url()` reads `boxxy_sys_utils::env::store_url()` (`BOXXY_STORE_URL` in `ENV_SPECS`) before falling back to `https://boxxy-dev.github.io/boxxy-store`, normalizing `https://store.boxxy.dev/` and `https://boxxy-dev.github.io/boxxy-store/` prefixes transparently. Local `file://` URLs are permitted strictly when the client itself was constructed with a `file://` base root and stay confined to that directory.
- **Config-Scoped Cache (`<config_dir>/cache/store/`):** Uses `boxxy_sys_utils::get_config_dir().join("cache").join("store")` so `--dev`, `--instance`, `--ephemeral`, `--config-dir`, unit tests, and Flatpak never collide. `v1/characters.json`, `v1/themes.json`, and `v1/skills.json` are re-downloaded only when `v1/store.json`'s corresponding category `sha256` changes, falling back to `CatalogSource::OfflineCache` offline. Preview images are SHA-256-verified before atomic disk caching under `assets/<sha256>.{png,webp}` with single-flight request deduplication, while Themes render live zero-image GSK `ThemeMiniPreview` mockups directly from hex-sanitized `AppThemeColors`.
- **Receipt-Backed Update Provenance (`.store-receipt.json`):** Installed packages record `installed_version`, `installed_package_sha256`, and `installed_file_sha256` in `<pkg_dir>/<slug>/.store-receipt.json` (dot-prefixed so loaders, watchers, and `package_sha256` ignore it). Local `package_sha256` excludes `custom.toml`, `custom_avatar.*`, `custom_portrait.*`, and dotfiles, distinguishing genuine upstream updates from local user edits to `CHARACTER.toml`, `THEME.toml`, or `SKILL.md`.
- **Hardened Extraction & Zero-Gap `RENAME_EXCHANGE` Updates:** Character archives (`<= 4 MiB` compressed / `<= 8 MiB` uncompressed), theme archives (`<= 512 KiB` compressed / `<= 1 MiB` uncompressed, restricted to `{"manifest.toml", "THEME.toml", "LICENSE"}`), and skill archives (`<= 256 KiB` compressed / `<= 512 KiB` uncompressed, restricted to `{"manifest.toml", "SKILL.md", "LICENSE"}` and rejecting `RESERVED_SKILL_SLUGS`) are SHA-256-verified before decompression, unpacked into `.store-staging/<uuid>/<slug>/` (rejecting symlinks, non-regular entries, traversal components, and undeclared files, and verifying per-file `file_sha256`, package manifests, UUIDs, 4 KiB skill YAML frontmatter bounds, and character artwork), enriched with preserved `custom.*` user overrides, and swapped into `<target_dir>/<slug>/` via Linux `renameat2(RENAME_EXCHANGE)` (falling back to `.store-backup-*` swap when unsupported). Theme installs/updates/removals immediately call `invalidate_community_theme_cache()`.
- **Decoupled Host Integration (`StoreThemeHost` & `StoreSkillHost`) & UI Safety:** `BoxxyStoreDialog` inspects and applies active themes, recommended terminal palettes, and `Settings.disabled_skills` state through `StoreThemeHost` and `StoreSkillHost` callbacks wired by `boxxy-window`, keeping `boxxy-store` acyclic and independent of `boxxy-preferences`. Uses `Cell<bool>` re-entrancy guards, generation-stamped `Weak` async callbacks, and `set_use_markup(false)` on all remote strings.
