//! The text fields, pickers and dropdowns of the Preferences pages.

use std::collections::BTreeMap;

use boxxy_core_widgets::{ColorSwatchPickerState, PasswordFieldState, SelectState};
use rune::TextEdit;

use super::{
    McpEditorFields, PreferencesCategory, PreferencesSubpage, PreferencesUiState, pages_shaders,
};

/// Stateful Rune widget handles (`TextEdit`, `ColorSwatchPickerState`,
/// `PasswordFieldState`) owned directly on [`PreferencesDialogHost`] (or `BootstrapState`) for
/// live Rune `EditLens` bindings.
#[derive(Clone, Default)]
pub struct PreferencesLiveControls {
    pub search_edit: TextEdit,
    pub accent_picker: ColorSwatchPickerState,
    pub cursor_picker: ColorSwatchPickerState,
    pub cursor_shape_select: SelectState,
    pub image_preview_select: SelectState,
    pub font_search: TextEdit,
    font_chooser_open: bool,
    pub api_key_fields: BTreeMap<String, PasswordFieldState>,
    pub add_provider_keys: BTreeMap<String, PasswordFieldState>,
    pub ollama_url_edit: TextEdit,
    pub llamacpp_url_edit: TextEdit,
    pub custom_ep_url_edits: BTreeMap<usize, TextEdit>,
    pub new_ep_name_edit: TextEdit,
    pub new_ep_url_edit: TextEdit,
    pub custom_command_edit: TextEdit,
    pub custom_regex_edit: TextEdit,
    pub vibe_dir_edit: TextEdit,
    pub user_name_edit: TextEdit,
    /// The pickers of the Characters page that were used, by key.
    pub character_colors: BTreeMap<String, ColorSwatchPickerState>,
    /// Filters the Shortcuts page.
    pub shortcut_search: TextEdit,
    pub mcp_editor: McpEditorFields,
    /// The color controls of the effect on show.
    pub shader_colors: BTreeMap<String, ColorSwatchPickerState>,
    /// The category shown, and whether one of its subpages covers it.
    shown: Option<(PreferencesCategory, bool)>,
    page_scroll: f32,
    restore_page_scroll: bool,
}

impl PreferencesLiveControls {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Starts over for a dialog that has just opened, ready to type into the search field.
    pub fn open(&mut self, state: &PreferencesUiState, system_dark: bool) {
        self.reset();
        self.sync_from_state(state, system_dark);
        self.search_edit.focused = true;
    }

    /// A dropdown or color popover is open and takes Escape itself.
    #[must_use]
    pub fn is_list_open(&self) -> bool {
        self.cursor_shape_select.is_open()
            || self.image_preview_select.is_open()
            || self.cursor_picker.open
            || self.shader_colors.values().any(|picker| picker.open)
            || self.character_colors.values().any(|picker| picker.open)
            || self.mcp_editor.transport_select.is_open()
    }

    /// Empties the shortcut filter when it is being typed into. Returns `false` when Escape is not
    /// for it.
    pub fn clear_shortcut_search(&mut self) -> bool {
        if !self.shortcut_search.focused || self.shortcut_search.text.is_empty() {
            return false;
        }
        self.shortcut_search = TextEdit::new("");
        self.shortcut_search.focused = true;
        true
    }

    /// Follows the scroll position of a category's page. Returns the position to go back to when
    /// the page has just returned from a subpage, which unmounts it.
    pub(super) fn page_scrolled(&mut self, y: f32) -> Option<f32> {
        if self.shown.is_some_and(|(_, covered)| covered) {
            return None;
        }
        if std::mem::take(&mut self.restore_page_scroll) {
            return Some(self.page_scroll);
        }
        self.page_scroll = y;
        None
    }

    pub fn sync_from_state(&mut self, state: &PreferencesUiState, system_dark: bool) {
        let base = state.resolve_active_base_theme(system_dark);
        let effective_accent = state
            .settings
            .custom_accent_color
            .as_deref()
            .unwrap_or(&base.colors.accent);
        self.accent_picker.sync_hex_str(effective_accent);

        self.mcp_editor.sync(state);

        let covered = state.subpage != PreferencesSubpage::None;
        let shown = Some((state.active_category, covered));
        let before = std::mem::replace(&mut self.shown, shown);
        if before != shown {
            self.restore_page_scroll = !covered && before == Some((state.active_category, true));
            if before.is_some_and(|(category, _)| category != state.active_category) {
                self.shortcut_search = TextEdit::new("");
            }
        }

        let s = &state.settings;
        self.cursor_picker.sync_hex_str(&s.cursor_color);
        if self.search_edit.text != state.search_query {
            self.search_edit = TextEdit::new(&state.search_query);
        }
        let colors = pages_shaders::colors(state);
        self.shader_colors
            .retain(|key, _| colors.iter().any(|(shown, _)| shown == key));
        for (key, color) in colors {
            self.shader_colors
                .entry(key)
                .or_default()
                .sync_hex_str(&color);
        }
        let chooser_open = state.font_chooser.is_some();
        if chooser_open != std::mem::replace(&mut self.font_chooser_open, chooser_open) {
            self.font_search = TextEdit::new("");
            self.font_search.focused = chooser_open;
        }
        if !self.ollama_url_edit.focused && self.ollama_url_edit.text != s.ollama_base_url {
            self.ollama_url_edit = TextEdit::new(&s.ollama_base_url);
        }
        if !self.llamacpp_url_edit.focused && self.llamacpp_url_edit.text != s.llama_cpp_base_url {
            self.llamacpp_url_edit = TextEdit::new(&s.llama_cpp_base_url);
        }

        let user_name = &s.user_profile.display_name;
        if !self.user_name_edit.focused && self.user_name_edit.text != *user_name {
            self.user_name_edit = TextEdit::new(user_name);
        }
        if !self.custom_command_edit.focused && self.custom_command_edit.text != s.custom_command {
            self.custom_command_edit = TextEdit::new(&s.custom_command);
        }
        if !self.custom_regex_edit.focused && self.custom_regex_edit.text != s.custom_regex {
            self.custom_regex_edit = TextEdit::new(&s.custom_regex);
        }

        // Sync configured & built-in provider password fields without disturbing focused editors.
        let mut all_provider_names: Vec<String> = boxxy_models::get_providers()
            .into_iter()
            .map(|p| p.name().to_string())
            .collect();
        for extra in ["Tavily", "llama.cpp"] {
            all_provider_names.push(extra.to_string());
        }
        for k in s.api_keys.keys() {
            if !all_provider_names.contains(k) {
                all_provider_names.push(k.clone());
            }
        }
        for pname in all_provider_names {
            let direct = s.api_keys.get(&pname).map_or("", String::as_str);
            let entry = self
                .api_key_fields
                .entry(pname.clone())
                .or_insert_with(|| PasswordFieldState::new(direct));
            if !entry.edit.focused && entry.edit.text != direct {
                entry.edit = TextEdit::new(direct);
            }
            self.add_provider_keys.entry(pname).or_default();
        }

        self.custom_ep_url_edits
            .retain(|&idx, _| idx < s.openai_compatible_endpoints.len());
        for (idx, ep) in s.openai_compatible_endpoints.iter().enumerate() {
            let entry = self
                .custom_ep_url_edits
                .entry(idx)
                .or_insert_with(|| TextEdit::new(&ep.base_url));
            if !entry.focused && entry.text != ep.base_url {
                *entry = TextEdit::new(&ep.base_url);
            }
        }
    }
}
