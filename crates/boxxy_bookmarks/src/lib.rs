pub mod editor;
pub mod manager;
pub mod parser;
pub mod sidebar;
pub mod tab;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Supported script languages for bookmarks, used to select icons, syntax
/// highlighting, and file extensions consistently across the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptLanguage {
    Bash,
    Python,
}

impl ScriptLanguage {
    /// Detects the script language from a bookmark's name/filename and script body.
    /// Also tolerates common comma typos like `script,py`.
    #[must_use]
    pub fn detect(name_or_filename: &str, script: &str) -> Self {
        let lower_name = name_or_filename.trim().to_ascii_lowercase();
        let trimmed_script = script.trim_start();

        if lower_name.ends_with(".py")
            || lower_name.ends_with(",py")
            || trimmed_script.starts_with("#!/usr/bin/env python")
            || trimmed_script.starts_with("#!/usr/bin/python")
            || trimmed_script.starts_with("```python")
        {
            Self::Python
        } else {
            Self::Bash
        }
    }

    #[must_use]
    pub const fn icon_name(self) -> &'static str {
        match self {
            Self::Bash => "console",
            Self::Python => "python",
        }
    }

    #[must_use]
    pub const fn sourceview_lang_id(self) -> &'static str {
        match self {
            Self::Bash => "sh",
            Self::Python => "python",
        }
    }

    #[must_use]
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Bash => "Bash (.sh)",
            Self::Python => "Python (.py)",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Bash => "Bash",
            Self::Python => "Python",
        }
    }

    #[must_use]
    pub const fn default_extension(self) -> &'static str {
        match self {
            Self::Bash => ".sh",
            Self::Python => ".py",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bookmark {
    pub id: Uuid,
    pub name: String,
    pub filename: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub script: String,
}

impl Bookmark {
    #[must_use]
    pub fn new(name: String, script: String, filename: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            name,
            filename,
            script,
        }
    }

    #[must_use]
    pub fn language(&self, script: &str) -> ScriptLanguage {
        if !self.filename.is_empty() {
            ScriptLanguage::detect(&self.filename, script)
        } else {
            ScriptLanguage::detect(&self.name, script)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_python_by_extension_or_shebang() {
        assert_eq!(
            ScriptLanguage::detect("deploy.py", "print('hi')"),
            ScriptLanguage::Python
        );
        assert_eq!(
            ScriptLanguage::detect("test,py", "print('hi')"),
            ScriptLanguage::Python
        );
        assert_eq!(
            ScriptLanguage::detect("runner", "#!/usr/bin/env python3\nimport sys"),
            ScriptLanguage::Python
        );
        assert_eq!(
            ScriptLanguage::detect("backup.sh", "#!/bin/bash\necho ok"),
            ScriptLanguage::Bash
        );
    }

    #[gtk4::test]
    fn bookmarks_ui_files_parse_with_sidebar_buttons_and_tab_close_controls() {
        let _ = libadwaita::init();

        let sidebar_ui = include_str!("../../../resources/ui/bookmarks_sidebar.ui");
        let sidebar_builder = gtk4::Builder::from_string(sidebar_ui);
        assert!(sidebar_builder.object::<gtk4::Button>("empty_open_tab_btn").is_some());
        assert!(sidebar_builder.object::<gtk4::Button>("empty_new_btn").is_some());
        assert!(sidebar_builder.object::<gtk4::Button>("footer_open_tab_btn").is_some());
        assert!(sidebar_builder.object::<gtk4::Button>("footer_new_btn").is_some());

        let tab_ui = include_str!("../../../resources/ui/bookmarks_tab.ui");
        let tab_builder = gtk4::Builder::from_string(tab_ui);
        assert!(tab_builder.object::<gtk4::Button>("header_new_btn").is_some());
        assert!(tab_builder.object::<gtk4::Button>("header_close_btn").is_some());
        assert!(tab_builder.object::<gtk4::Button>("empty_close_btn").is_some());

        let editor_ui = include_str!("../../../resources/ui/bookmark_editor.ui");
        let editor_builder = gtk4::Builder::from_string(editor_ui);
        let dialog = editor_builder
            .object::<libadwaita::Dialog>("editor_dialog")
            .expect("editor_dialog parses");
        assert!(gtk4::prelude::WidgetExt::has_css_class(&dialog, "bookmark-editor-dialog"));
    }
}
