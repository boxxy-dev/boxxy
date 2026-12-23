//! What is typed into the "Add / Edit MCP Server" subpage, and how it becomes a server in the
//! settings.

use std::collections::HashMap;

use boxxy_core_widgets::SelectState;
use boxxy_mcp::config::{BackoffConfig, McpServerConfig, McpTransport};
use rune::TextEdit;

use super::{PreferencesSubpage, PreferencesUiState};

const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_MAX_RETRIES: u32 = 3;

/// A server as the editor leaves it. The settings that the editor does not show are kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerDraft {
    /// The server that is edited, or `None` for a new one.
    pub index: Option<usize>,
    pub name: String,
    pub transport: McpTransport,
    pub always_inline: bool,
}

impl McpServerDraft {
    pub(super) fn save(self, servers: &mut Vec<McpServerConfig>) {
        let index = self.index.filter(|&i| i < servers.len());
        let name = unique_name(servers, &self.name, index);
        if let Some(index) = index {
            let server = &mut servers[index];
            server.name = name;
            server.transport = self.transport;
            server.always_inline = self.always_inline;
        } else {
            servers.push(McpServerConfig {
                name,
                transport: self.transport,
                enabled: true,
                always_inline: self.always_inline,
                timeout_ms: DEFAULT_TIMEOUT_MS,
                max_retries: DEFAULT_MAX_RETRIES,
                backoff: BackoffConfig::default(),
            });
        }
    }
}

/// The fields of the editor.
#[derive(Clone, Default)]
pub struct McpEditorFields {
    /// The server that the fields were filled from, while the editor is open.
    open: Option<Option<usize>>,
    pub name: TextEdit,
    pub transport_select: SelectState,
    pub is_http: bool,
    pub command: TextEdit,
    pub args: TextEdit,
    pub env: TextEdit,
    pub url: TextEdit,
    pub headers: TextEdit,
    pub always_inline: bool,
    /// Saving failed, so fields without a usable value are marked.
    pub show_errors: bool,
}

impl McpEditorFields {
    /// Fills the fields when the editor comes up. They keep their text while it slides away.
    pub(super) fn sync(&mut self, state: &PreferencesUiState) {
        let open = match state.subpage {
            PreferencesSubpage::McpEditor { index } => Some(index),
            _ => None,
        };
        if open == self.open {
            return;
        }
        self.open = open;
        if let Some(index) = open {
            *self = Self::of(index.and_then(|i| state.settings.mcp_servers.get(i)));
            self.open = open;
        }
    }

    fn of(server: Option<&McpServerConfig>) -> Self {
        let mut fields = Self::default();
        if let Some(server) = server {
            fields.name = TextEdit::new(&server.name);
            fields.always_inline = server.always_inline;
            match &server.transport {
                McpTransport::Stdio { command, args, env } => {
                    fields.command = TextEdit::new(command);
                    fields.args = TextEdit::new(args.join(", "));
                    fields.env = TextEdit::new(format_pairs(env));
                }
                McpTransport::Http { url, headers, .. } => {
                    fields.is_http = true;
                    fields.url = TextEdit::new(url);
                    fields.headers = TextEdit::new(format_pairs(headers));
                }
            }
        }
        let end = fields.name.text.len();
        fields.name.set_caret(end);
        fields.name.focused = true;
        fields
    }

    #[must_use]
    pub fn is_name_valid(&self) -> bool {
        !self.name.text.trim().is_empty()
    }

    /// Whether the command or the URL, whichever is in use, can work.
    #[must_use]
    pub fn is_target_valid(&self) -> bool {
        if self.is_http {
            let url = self.url.text.trim();
            url.starts_with("http://") || url.starts_with("https://")
        } else {
            !self.command.text.trim().is_empty()
        }
    }

    /// The server to save, or what is missing.
    pub fn draft(&self, index: Option<usize>) -> Result<McpServerDraft, &'static str> {
        if !self.is_name_valid() || !self.is_target_valid() {
            return Err(if self.is_http {
                "Enter a Server Name and a valid http:// or https:// URL."
            } else {
                "Enter a Server Name and a Command to run."
            });
        }
        let transport = if self.is_http {
            McpTransport::Http {
                url: self.url.text.trim().to_string(),
                headers: parse_pairs(&self.headers.text),
                streamable: true,
            }
        } else {
            McpTransport::Stdio {
                command: self.command.text.trim().to_string(),
                args: self
                    .args
                    .text
                    .split(',')
                    .map(str::trim)
                    .filter(|arg| !arg.is_empty())
                    .map(str::to_string)
                    .collect(),
                env: parse_pairs(&self.env.text),
            }
        };
        Ok(McpServerDraft {
            index,
            name: self.name.text.trim().to_string(),
            transport,
            always_inline: self.always_inline,
        })
    }
}

/// `desired`, numbered if a server other than `skip` already has that name.
fn unique_name(servers: &[McpServerConfig], desired: &str, skip: Option<usize>) -> String {
    let base = desired.trim();
    let base = if base.is_empty() { "MCP Server" } else { base };
    let is_taken = |name: &str| {
        servers
            .iter()
            .enumerate()
            .any(|(i, server)| Some(i) != skip && server.name == name)
    };
    let mut name = base.to_string();
    let mut counter = 1usize;
    while is_taken(&name) {
        name = format!("{base} ({counter})");
        counter += 1;
    }
    name
}

/// Reads `KEY=VAL, KEY=VAL`. A value may contain `=`.
fn parse_pairs(raw: &str) -> HashMap<String, String> {
    raw.split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .filter(|(key, _)| !key.is_empty())
        .collect()
}

fn format_pairs(pairs: &HashMap<String, String>) -> String {
    let mut pairs: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    pairs.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> McpServerConfig {
        let mut servers = Vec::new();
        McpServerDraft {
            index: None,
            name: name.to_string(),
            transport: McpTransport::Http {
                url: "https://example.com/mcp".to_string(),
                headers: HashMap::new(),
                streamable: true,
            },
            always_inline: false,
        }
        .save(&mut servers);
        servers.remove(0)
    }

    #[test]
    fn names_stay_unique() {
        let servers = [server("docs"), server("docs (1)")];
        assert_eq!(unique_name(&servers, "docs", None), "docs (2)");
        assert_eq!(unique_name(&servers, "docs", Some(0)), "docs");
        assert_eq!(unique_name(&servers, "   ", None), "MCP Server");
    }

    #[test]
    fn pairs_keep_equals_signs_in_values() {
        let pairs = parse_pairs(" Authorization = Bearer abc=123 , X-Env = staging , invalid ");
        assert_eq!(
            format_pairs(&pairs),
            "Authorization=Bearer abc=123, X-Env=staging"
        );
    }

    #[test]
    fn editing_keeps_the_settings_that_are_not_shown() {
        let mut servers = vec![McpServerConfig {
            enabled: false,
            timeout_ms: 5_000,
            max_retries: 9,
            ..server("docs")
        }];
        let mut fields = McpEditorFields::of(servers.first());
        assert!(fields.is_http);
        fields.name = TextEdit::new("manuals");
        fields.is_http = false;
        assert!(fields.draft(Some(0)).is_err(), "there is no command yet");
        fields.command = TextEdit::new(" uvx ");
        fields.args = TextEdit::new("docs-mcp, , --fast");
        fields.draft(Some(0)).unwrap().save(&mut servers);

        let saved = &servers[0];
        assert_eq!(saved.name, "manuals");
        assert_eq!(
            saved.transport,
            McpTransport::Stdio {
                command: "uvx".to_string(),
                args: vec!["docs-mcp".to_string(), "--fast".to_string()],
                env: HashMap::new(),
            }
        );
        assert!(!saved.enabled);
        assert_eq!((saved.timeout_ms, saved.max_retries), (5_000, 9));
    }
}
