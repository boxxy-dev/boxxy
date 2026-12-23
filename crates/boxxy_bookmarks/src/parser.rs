//! `{{{variable}}}` placeholder parser and renderer for script bookmarks.

use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

static PLACEHOLDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\{([^}]+)\}\}\}").expect("valid bookmark placeholder regex"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkTemplate {
    pub raw_script: String,
    pub placeholders: Vec<String>,
}

impl BookmarkTemplate {
    #[must_use]
    pub fn parse(script: &str) -> Self {
        let mut placeholders = Vec::new();
        for cap in PLACEHOLDER_RE.captures_iter(script) {
            let name = cap[1].trim().to_string();
            if !name.is_empty() && !placeholders.contains(&name) {
                placeholders.push(name);
            }
        }
        Self {
            raw_script: script.to_string(),
            placeholders,
        }
    }

    /// Renders `{{{var}}}` placeholders from a comma-separated input string.
    #[must_use]
    pub fn render(&self, values_str: &str) -> String {
        let values: Vec<String> = values_str
            .split(',')
            .map(|s| s.trim().to_string())
            .collect();

        let mut map = HashMap::with_capacity(self.placeholders.len());
        for (i, name) in self.placeholders.iter().enumerate() {
            if let Some(val) = values.get(i) {
                map.insert(name.clone(), val.clone());
            }
        }
        self.render_map(&map)
    }

    /// Renders `{{{var}}}` placeholders from an explicit `name -> value` map (also tolerating
    /// whitespace inside braces like `{{{ user }}}`).
    #[must_use]
    pub fn render_map(&self, values: &HashMap<String, String>) -> String {
        PLACEHOLDER_RE
            .replace_all(&self.raw_script, |caps: &regex::Captures<'_>| {
                let key = caps[1].trim();
                values
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| caps[0].to_string())
            })
            .into_owned()
    }

    #[must_use]
    pub fn get_default_input(&self) -> String {
        self.placeholders.join(", ")
    }

    #[must_use]
    pub fn has_placeholders(&self) -> bool {
        !self.placeholders.is_empty()
    }
}
