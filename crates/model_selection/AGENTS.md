# Model Selection Crate (`boxxy-model-selection`)

## Responsibility
The native Rune model selector: `SingleModelSelector`, `GlobalModelSelectorDialog`, and the lazy `GlobalModelSelectorHost`. The model types, the provider registry and live discovery are in `boxxy-models`, which has no UI.

## Module Layout
- **`src/lib.rs`**: Public API exports.
- **`src/ui/`**:
  - `selector.rs`, `selector_discovery.rs` & `selector_view.rs`: Native Rune `SingleModelSelectorState` & `single_model_selector_view[_with_lens]` supporting `Horizontal` (3-column) & `Vertical` layouts, title-case captions (`Provider`, `Model`, `Thinking Level`, `Provider Routing (Optional)`), `BoxxySelect`, searchable virtualized `BoxxyFilterDropdown`, OpenRouter 7-option thinking + full-width bottom `Provider Routing (Optional)` row, `PROVIDER_ENV_KEY_MAP` / `api_key_env` resolution, `refresh_chatgpt_models_if_selected()` / `refresh_copilot_models_if_selected()`, and `LiveDiscoveryStatus` badges.
  - `dialog.rs`, `dialog_view.rs` & `dialog_widgets.rs`: `GlobalModelSelectorHost` (lazy `Option<Box<GlobalModelSelectorState>>` dropped on close), `GlobalModelSelectorState`, `ModelDialogSavePayload`, and `global_model_selector_view[_with_lens]` (`760×594 pt` `kit_root` modal, `63 pt` taller per visible `Provider Routing` row and capped to the window, with centered equal-width 2-button ViewSwitcher `[Characters]` `[Dreams]`, recessed `window_bg` cards with `.border_layout()`, `34×34 pt` & `44×44 pt` borderless circular `PortraitImageCache` character avatars, `Default`/`Custom`/`Broken` pills, `BoxxySwitch` toggles, `Escape` / backdrop dismissal, and `"Manage APIs, Subscriptions and Search…"` save-and-jump semantics).
  - `tests.rs`: Unit and headless Rune `Runtime` tests across `1.0×` & `1.5×` scales (`Boxxy Dark` & `Boxxy Light`) verifying model filtering, OpenRouter thinking/routing ordering, mandatory Default gating, character avatars/overrides, `Escape` stacking, `Dreams` tab, and live discovery/OAuth account refreshes.

## Key Invariants
1. **UI Only:** Data and logic that the agent side needs too belong in `boxxy-models`. Import its types from there; this crate does not re-export them.
2. **Shared Discovery:** All selectors of a session share one `LiveModelsCache`, so they send at most one request per source.
3. **Shared Text Styles:** Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes. Avatar initials scale with the avatar.
