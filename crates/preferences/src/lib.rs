pub mod integrations;
pub mod ui;

use boxxy_settings::Settings;

pub use integrations::{Integration, IntegrationJob, IntegrationResult, IntegrationRow};
pub use ui::{
    CharacterAction, CharacterJob, CharacterList, FontChooserAction, FontChooserState, FontFamily,
    PendingThemeRemoval, PreferencesAction, PreferencesCategory, PreferencesDialogHost,
    PreferencesHostSignal, PreferencesLiveControls, PreferencesSubpage, PreferencesUiState,
    SHORTCUT_CAPTURE_KEY, avatar_crop_focus, load_font_families, preferences_dialog_view,
    preferences_dialog_view_with_controls, preferences_dialog_view_with_lens,
};

/// Builds a cached [`rune_kit::Kit`] carrying [`boxxy_themes::BoxxyTokens`] from the given
/// [`Settings`] and OS dark/light preference.
#[must_use]
pub fn build_boxxy_kit(settings: &Settings, system_dark: bool) -> rune_kit::Kit {
    boxxy_themes::build_boxxy_kit_styled(
        &settings.app_theme_id,
        settings.follow_system_scheme,
        settings.custom_accent_color.as_deref(),
        settings
            .interface_style
            .style_name()
            .and_then(boxxy_themes::ThemeStyle::from_name),
        system_dark,
    )
}
