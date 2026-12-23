# Asset Updater Crate (`boxxy-asset-updater`)

## Responsibility
Provides the 100% GTK-free **Updating Assets Factory** (`AssetUpdateProvider`, `AssetUpdateRegistry`), shared `ETag`-cached GitHub Releases client (`GitHubReleaseClient`), config-scoped dismissal & `ETag` state store (`<config_dir>/cache/asset_updates_state.json`), and process-wide reactive coordinator (`AssetUpdateService`).

Keeping this crate below `boxxy-store` and `boxxy-preferences` guarantees an acyclic workspace dependency graph: adding a new updatable asset category (`StoreThemes`, `StoreSkills`, `StoreShaders`, `CosmicCompanion`, or third-party `Plugins`) requires only implementing `AssetUpdateProvider` and registering it in `AssetUpdateRegistry`.

The providers live in the crates that own the assets: `boxxy-store` for Store packages and `boxxy-preferences` (`src/integrations/`) for the GNOME ones.

## Module Layout
- **`src/model.rs`**: Core DTOs (`AssetKey`, `AssetCategory`, `AssetIcon`, `ManualManageTarget`, `PostUpdateAction`, `AvailableAssetUpdate`, `ApplyOutcome`, `UpdateSnapshot`, `UpdateError`) and shared `SemVer` compatibility helpers (`parse_semver_triplet`, `satisfies_min_version`).
- **`src/provider.rs`**: `#[async_trait] AssetUpdateProvider` trait, `CheckTrigger` (`Background` vs `Manual`), `CheckContext`, and `ProgressSink`.
- **`src/registry.rs`**: `AssetUpdateRegistry` and `AssetUpdateRegistryBuilder`.
- **`src/github.rs`**: `GitHubReleaseClient` with HTTP `ETag` / `If-None-Match` (`304 Not Modified`) zero-quota caching, `429`/`403` rate-limit backoff (`Retry-After` / `X-RateLimit-Reset`), `GH_TOKEN`/`GITHUB_TOKEN` auth with unauthenticated fallback, optional `release-manifest.json` hydration, bounded streaming downloads, and SHA-256 verification.
- **`src/store.rs`**: `AssetUpdateStateStore` persisting `ETag` entries and per-asset dismissed target revisions atomically to `<config_dir>/cache/asset_updates_state.json` (automatically tracking runtime `get_config_dir()` changes).
- **`src/service.rs`**: `AssetUpdateService` with single-flight `check_all`, concurrent `has_installed_assets()` zero-network fast path, per-asset `in_flight_applies` lock, `Semaphore(2)` bounded batch updates, `broadcast::Sender<AssetUpdateEvent>`, `notify_asset_mutated` out-of-band sync, and `Once`-guarded background poller (`25s` startup delay with `6h` cross-restart cooldown + `12h + 0..10m` jitter, bypassable via `BOXXY_ASSET_UPDATES_FORCE=1`).
