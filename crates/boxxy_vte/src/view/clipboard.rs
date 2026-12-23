//! Clipboard copy/paste and OS file / `text/uri-list` / plain-text drag-and-drop
//! helpers for `TerminalView`.
//!
//! Uses Boxxy's xterm/Ghostty C0 sanitization + bracketed paste encoding,
//! passive TUI selection fallback (`extract_tui_selection` + `OSC 52`), and
//! POSIX single-quote shell escaping (including leading `-` flag protection,
//! empty `''`, non-ASCII alphanumeric preservation, `#` comment stripping,
//! and `file://` percent-decoded local path conversion).

use std::path::Path;

use crate::engine::term::{RenderState, TermMode};
use crate::terminal::backend::encode_paste_bytes;

/// Encodes `text` for pasting into the PTY according to active `TermMode`.
#[must_use]
pub fn encode_paste_for_mode(text: &str, mode: TermMode) -> Vec<u8> {
    encode_paste_bytes(text, mode.contains(TermMode::BRACKETED_PASTE))
}

/// Resolves the text to copy on `Copy` (`Ctrl+Shift+C` / context menu):
/// 1. Native terminal selection (`RenderState::selection_text()`)
/// 2. Passive TUI mouse-drag selection (`RenderState::extract_tui_selection`)
/// 3. Most recent `OSC 52` clipboard store payload (`last_osc52`).
#[must_use]
pub fn resolve_copy_text(
    state: &RenderState,
    tui_drag: Option<((usize, usize), (usize, usize))>,
    last_osc52: Option<&str>,
) -> Option<String> {
    if let Some(native) = state.selection_text() {
        return Some(native);
    }
    if let Some((start, end)) = tui_drag
        && let Some(extracted) = state.extract_tui_selection(start, end)
    {
        return Some(extracted);
    }
    last_osc52
        .filter(|s| !s.is_empty())
        .map(std::string::ToString::to_string)
}

#[inline]
fn is_shell_safe_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '/' | '.' | '_' | '-' | '+' | '@' | ':' | ',' | '%')
        || (!c.is_ascii() && c.is_alphanumeric())
}

/// Quotes a filesystem path or argument for safe POSIX shell insertion (100% parity with
/// `gtk-boxxy/dnd.rs::shell_quote_str`):
/// - Empty string -> `"''"`
/// - Paths starting with `'-'` (e.g. `"-flag.txt"`) -> `"'-flag.txt'"` (prevents CLI flag injection)
/// - Paths containing only shell-safe ASCII (`A-Za-z0-9/._-+@:,%`) or non-ASCII alphanumerics
///   are returned verbatim
/// - All other paths are single-quoted with embedded `'` escaped as `'\''`.
#[must_use]
pub fn quote_posix_path(path: &str) -> String {
    if path.is_empty() {
        return "''".to_string();
    }
    if !path.starts_with('-') && path.chars().all(is_shell_safe_char) {
        return path.to_string();
    }
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// Formats one or more dropped OS file paths as space-separated POSIX-quoted arguments.
#[must_use]
pub fn format_dropped_files<P: AsRef<Path>>(paths: &[P]) -> String {
    let mut parts = Vec::with_capacity(paths.len());
    for p in paths {
        parts.push(quote_posix_path(&p.as_ref().to_string_lossy()));
    }
    parts.join(" ")
}

/// Formats a dropped text payload (`El::on_drop_text`), converting `text/uri-list` or
/// newline-delimited `file://` URIs (with `#` comments stripped and `%XX` UTF-8 decoded)
/// into space-separated POSIX-quoted local filesystem paths, and passing ordinary text
/// through unchanged.
#[must_use]
pub fn format_dropped_text(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }

    let uri_lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();

    if !uri_lines.is_empty() && uri_lines.iter().all(|line| line.starts_with("file://")) {
        let mut parts = Vec::with_capacity(uri_lines.len());
        for uri in uri_lines {
            if let Some(local_path) = file_uri_to_local_path(uri) {
                parts.push(quote_posix_path(&local_path));
            } else {
                parts.push(quote_posix_path(uri));
            }
        }
        return (!parts.is_empty()).then(|| parts.join(" "));
    }

    Some(text.to_string())
}

fn file_uri_to_local_path(uri: &str) -> Option<String> {
    let after_scheme = uri.strip_prefix("file://")?;
    let path_part = if after_scheme.starts_with('/') {
        after_scheme
    } else if after_scheme.starts_with("localhost/") {
        &after_scheme["localhost".len()..]
    } else if let Some(slash_idx) = after_scheme.find('/') {
        &after_scheme[slash_idx..]
    } else {
        return None;
    };
    Some(percent_decode_utf8(path_part))
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_shell_quoting_handles_spaces_quotes_flags_empty_and_non_ascii() {
        assert_eq!(quote_posix_path("/tmp/foo.txt"), "/tmp/foo.txt");
        assert_eq!(
            quote_posix_path("/opt/app-1.0/bin/run+debug@2x.sh"),
            "/opt/app-1.0/bin/run+debug@2x.sh"
        );
        assert_eq!(quote_posix_path("/tmp/日本語.rs"), "/tmp/日本語.rs");
        assert_eq!(
            quote_posix_path("/tmp/my file's name.png"),
            "'/tmp/my file'\\''s name.png'"
        );
        assert_eq!(
            quote_posix_path("/tmp/$HOME;echo_test"),
            "'/tmp/$HOME;echo_test'"
        );
        assert_eq!(quote_posix_path("-flag.txt"), "'-flag.txt'");
        assert_eq!(quote_posix_path(""), "''");
        assert_eq!(
            format_dropped_files(&["/a/b.rs", "/a/c d.rs"]),
            "/a/b.rs '/a/c d.rs'"
        );
    }

    #[test]
    fn dropped_text_converts_file_uri_lists_and_preserves_plain_strings() {
        let uri_list = "# comment\r\nfile:///tmp/project/image.png\r\nfile://workstation/tmp/My%20Docs/-flag.md\r\n";
        assert_eq!(
            format_dropped_text(uri_list).as_deref(),
            Some("/tmp/project/image.png '/tmp/My Docs/-flag.md'")
        );
        assert_eq!(
            format_dropped_text("https://example.com/docs?a=1&b=2").as_deref(),
            Some("https://example.com/docs?a=1&b=2")
        );
        assert_eq!(
            format_dropped_text("echo hello").as_deref(),
            Some("echo hello")
        );
        assert_eq!(format_dropped_text(""), None);
    }

    #[test]
    fn bracketed_paste_helper_wraps_when_mode_enabled() {
        assert_eq!(
            encode_paste_for_mode("echo hi\n", TermMode::BRACKETED_PASTE),
            b"\x1b[200~echo hi\n\x1b[201~"
        );
        assert_eq!(
            encode_paste_for_mode("echo hi\n", TermMode::NONE),
            b"echo hi\r"
        );
    }
}
