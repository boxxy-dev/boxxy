//! Boxxy neo-brutalist core Rune widgets: tactile controls, searchable/non-searchable dropdowns,
//! boxed entry & password rows, custom HSV/hex color swatch picker, zero-image theme preview
//! mockup, 16:9 portrait banners, anchored autocomplete popovers, editable avatars, interactive
//! square cropper, and `--playground` stories.

#![deny(unsafe_code)]

pub mod autocomplete;
pub mod avatar;
pub mod avatar_crop;
pub mod color_picker;
pub mod dialog_toast;
pub mod dropdown;
pub mod entry_row;
pub mod item_menu;
pub mod labeled_row;
pub mod option_row;
pub mod portrait;
pub mod search_field;
pub mod slider;
pub mod spinner;
pub mod stories;
pub mod tactile;
pub mod theme_preview;

pub use autocomplete::{
    AutocompleteItem, AutocompleteKeyOutcome, AutocompletePopover, AutocompleteState,
    autocomplete_row_key, autocomplete_scroll_key, splice_completion,
};
pub use avatar::{EDITABLE_AVATAR_SIZE, EditableAvatar};
pub use avatar_crop::{AvatarCropDialog, AvatarCropState, CropAction, CropHandle};
pub use color_picker::{ColorSwatchPicker, ColorSwatchPickerState};
pub use dialog_toast::DialogToast;
pub use dropdown::{BoxxyFilterDropdown, BoxxySelect};
pub use entry_row::{BoxedEntryRow, BoxedPasswordRow, PasswordFieldState};
pub use item_menu::{
    EditField, MenuLead, RenameLabels, item_menu, menu_item, rename_item, rename_row,
    row_menu_button, row_reveal,
};
pub use labeled_row::{labeled_row, row_labels};
pub use option_row::option_check;
pub use portrait::{
    PORTRAIT_BANNER_SIZE, PORTRAIT_STAT_TTL, PortraitBanner, PortraitImageCache,
    SIDEBAR_PORTRAIT_SIZE, SidebarPortraitFrame,
};
pub use rune_kit::headless::SelectOptionState;
pub use rune_kit::{
    ComboboxOption, ComboboxState, Hsv, Placement, SelectOption, SelectState, root as kit_root,
};
pub use search_field::{SearchLabels, search_field};
pub use slider::tactile_slider;
pub use spinner::boxxy_spinner;
pub use stories::{
    CORE_STORIES, CoreStoryEntry, install_core_stories, registered_story_names,
    sample_autocomplete_state, widget_gallery_view,
};
pub use tactile::{
    BoxedList, BoxedRow, BoxxySwitch, ColorDot, HEADER_ICON_HEIGHT, HEADER_ICON_WIDTH,
    ICON_BUTTON_SIZE, LinkedStrip, PillCtaButton, TactileButton, TactileSize, TactileTone,
};
pub use theme_preview::{ThemeMiniPreview, theme_mini_preview};

#[cfg(test)]
mod tests;
