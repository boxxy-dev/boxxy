# Boxxy Store Crate (`boxxy-store`)

## Responsibility
Provides the static registry client, local package provenance & update detector, SHA-256-verified atomic `.tar.gz` package installer across **Characters v2**, **Themes v2**, and **Skills v2**, `AssetUpdateProvider` adapters (`StoreCharactersProvider`, `StoreThemesProvider`, `StoreSkillsProvider`), and the native Rune **Boxxy Store** & unified **Asset Updates** browser dialog (`BoxxyStoreDialog`, gated behind `default = ["ui"]`).

Keeping the core (`schema`, `receipt`, `client`, `installer`, `updater`) 100% UI-free and `boxxy-preferences`-free allows headless unit testing (`--no-default-features`) and direct reuse by `boxxy-cli` `+store` actions.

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
└── ui/                    # #[cfg(feature = "ui")] Native Rune Store & Asset Updates UI
    ├── mod.rs             # StoreTab, StoreOpenRequest, StatusFilter, ThemeModeFilter, StoreThemeHost, StoreSkillHost, StoreAction, StoreDialogState, BoxxyStoreDialog
    ├── parts.rs           # What Characters and Themes share: cards, loading and error states, notice, filters, search field, row badges, question
    ├── theme_state.rs     # ThemesState: catalog, filters, selection, running jobs, questions, applying themes and palettes
    ├── theme_detail.rs    # Selected theme: ThemeMiniPreview, action bar, partner and palette bars, tags, color tokens, questions
    ├── theme_preview.rs   # Re-exports the shared ThemeMiniPreview & the 14-token click-to-copy swatches
    ├── character_state.rs # CharactersState (catalog, filters, pictures, busy jobs, questions) and the dialog's toast (`boxxy_core_widgets::DialogToast`)
    ├── characters.rs      # Characters tab: status/universe filters, search and avatar list
    ├── character_detail.rs # Selected character (16:9 picture, Install/Update/Remove, greetings, prompt)
    ├── themes.rs          # Themes tab: filter toolbar with a mode drop-down and the list
    ├── skill_state.rs     # SkillsState (catalog, filters, busy jobs, questions, which skills are disabled)
    ├── skills.rs          # Skills tab (status and category filters, search, list)
    ├── skill_detail.rs    # Selected skill (Install/Update/Enable/Disable/Remove, triggers, SKILL.md as plain text) and its questions
    ├── update_state.rs    # UpdatesState (one UpdateRow per asset with its UpdateStage, check marks, relogin notice)
    ├── updates.rs         # Asset Updates tab (groups by AssetCategory, check marks, per-row progress, footer batch button)
    ├── demo.rs            # demo_store_state for scenes, stories and tests
    ├── dialog.rs          # Top-level store_dialog_view shell (centered tabs with update badge, refresh, active tab, footer links + Done, toast) and store_question_view (the open question of any tab)
    └── tests.rs           # Headless Rune Runtime & local file:// synthetic Store mirror E2E tests
```

## Key Invariants & Security

- **Origin Normalization & `BOXXY_STORE_URL`:** `active_store_base_url()` reads `boxxy_sys_utils::env::store_url()` (`BOXXY_STORE_URL` in `ENV_SPECS`) before falling back to `https://boxxy-dev.github.io/boxxy-store`, normalizing `https://store.boxxy.dev/` and `https://boxxy-dev.github.io/boxxy-store/` prefixes transparently. Local `file://` URLs are permitted strictly when the client itself was constructed with a `file://` base root and stay confined to that directory.
- **Config-Scoped Cache (`<config_dir>/cache/store/`):** Uses `boxxy_sys_utils::get_config_dir().join("cache").join("store")` so `--dev`, `--instance`, `--ephemeral`, `--config-dir`, unit tests, and Flatpak never collide. `v1/characters.json`, `v1/themes.json`, and `v1/skills.json` are re-downloaded only when `v1/store.json`'s corresponding category `sha256` changes, falling back to `CatalogSource::OfflineCache` offline. Preview images are SHA-256-verified before atomic disk caching under `assets/<sha256>.{png,webp}` with single-flight request deduplication, while Themes render live zero-image GSK `ThemeMiniPreview` mockups directly from hex-sanitized `AppThemeColors`.
- **Receipt-Backed Update Provenance (`.store-receipt.json`):** Installed packages record `installed_version`, `installed_package_sha256`, and `installed_file_sha256` in `<pkg_dir>/<slug>/.store-receipt.json` (dot-prefixed so loaders, watchers, and `package_sha256` ignore it). Local `package_sha256` excludes `custom.toml`, `custom_avatar.*`, `custom_portrait.*`, and dotfiles, distinguishing genuine upstream updates from local user edits to `CHARACTER.toml`, `THEME.toml`, or `SKILL.md`.
- **Hardened Extraction & Zero-Gap `RENAME_EXCHANGE` Updates:** Character archives (`<= 4 MiB` compressed / `<= 8 MiB` uncompressed), theme archives (`<= 512 KiB` compressed / `<= 1 MiB` uncompressed, restricted to `{"manifest.toml", "THEME.toml", "LICENSE"}`), and skill archives (`<= 256 KiB` compressed / `<= 512 KiB` uncompressed, restricted to `{"manifest.toml", "SKILL.md", "LICENSE"}` and rejecting `RESERVED_SKILL_SLUGS`) are SHA-256-verified before decompression, unpacked into `.store-staging/<uuid>/<slug>/` (rejecting symlinks, non-regular entries, traversal components, and undeclared files, and verifying per-file `file_sha256`, package manifests, UUIDs, 4 KiB skill YAML frontmatter bounds, and character artwork), enriched with preserved `custom.*` user overrides, and swapped into `<target_dir>/<slug>/` via Linux `renameat2(RENAME_EXCHANGE)` (falling back to `.store-backup-*` swap when unsupported). Theme installs/updates/removals immediately call `invalidate_community_theme_cache()`.
- **Decoupled Host Integration (`StoreThemeHost` & `StoreSkillHost`) & UI Safety:** `BoxxyStoreDialog` inspects and applies active themes, recommended terminal palettes, and `Settings.disabled_skills` state through `StoreThemeHost` and `StoreSkillHost` callbacks wired by `boxxy-window`, keeping `boxxy-store` acyclic and independent of `boxxy-preferences`. Uses `Cell<bool>` re-entrancy guards, generation-stamped `Weak` async callbacks, and `set_use_markup(false)` on all remote strings.
- **Every Tab Is Host-Driven:** Actions only queue `StoreHostSignal`s. `crates/app/src/live_store*.rs` runs them off the UI thread and reports back through `show_*`, `*_failed`, `set_*_states`, `character_image_loaded` and `BoxxyStoreDialog::character_done` / `theme_done` / `skill_done`. Busy packages survive closing the dialog, so a job never starts twice.
- **Asset Update Rows Outlive the Snapshot:** `show_updates` merges what the service knows, so check marks, progress and finished rows stay until the next check (`updates_checked`). Packages with local edits start without a check mark and ask before their files are replaced. The service knows which updates are running, so a reopened dialog shows them. `ManageUpdate` with a `PreferencesPage` is handled by the host.
- **One Search Field:** The host's field edits the search of the tab on show (`StoreDialogState::search_text`).
- **Theme Pairs:** `partner_theme` links a dark and a light theme. `StoreThemeHost::follow_system` lets both follow the system, and then both count as active.
- **Escape Order:** While `StoreDialogState::takes_escape` is true, or the search has text, Escape belongs to that menu, question or field and not to the dialog.
- Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes. Mini theme previews scale with their box.
