//! Native Rune UI for `SingleModelSelector` and `GlobalModelSelectorDialog`.

pub mod dialog;
pub mod dialog_view;
mod dialog_widgets;
pub mod selector;
mod selector_discovery;
pub mod selector_view;

#[cfg(test)]
mod tests;

pub use dialog::{
    GlobalModelSelectorHost, GlobalModelSelectorState, ModelDialogAction, ModelDialogOutcome,
    ModelDialogSavePayload, ModelDialogTab, OverrideBadgeState,
};
pub use dialog_view::{global_model_selector_view, global_model_selector_view_with_lens};
pub use selector::{
    LiveDiscoveryStatus, SelectorAction, SelectorLayout, SelectorOptions, SingleModelSelectorState,
    resolve_provider_api_key,
};
pub use selector_view::{
    single_model_selector_popover, single_model_selector_view, single_model_selector_view_with_lens,
};
