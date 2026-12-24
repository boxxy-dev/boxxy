use crate::engine::term::cell::{Cell, Flags};

/// Compiled regex rule for `Ctrl+hover` URL and path matching in terminal rows.
#[derive(Clone, Debug)]
pub struct MatchRule {
    pub id: i32,
    pub regex: regex::Regex,
    pub cursor_name: String,
}

/// Pure helper that matches regex rules against a single row of `Cell`s and maps
/// UTF-8 byte offsets back to terminal column indices, accurately handling
/// wide characters (`WIDE_CHAR` + `WIDE_CHAR_SPACER`) and combining marks (`zerowidth`).
#[must_use]
pub fn match_row_cells(
    row_cells: &[Cell],
    row: usize,
    col: usize,
    rules: &[MatchRule],
) -> (Option<String>, i32, Option<(usize, usize, usize)>) {
    let cols = row_cells.len();
    if col >= cols || rules.is_empty() {
        return (None, 0, None);
    }

    let mut line_text = String::with_capacity(cols);
    let mut byte_to_col: Vec<usize> = Vec::with_capacity(cols + 1);

    for (c, cell) in row_cells.iter().enumerate() {
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            // Wide-char spacer cells do not emit a separate character in the logical string.
            continue;
        }
        let start_byte = line_text.len();
        line_text.push(if cell.c == '\0' { ' ' } else { cell.c });
        if let Some(zw) = cell.zerowidth() {
            for &ch in zw {
                line_text.push(ch);
            }
        }
        let end_byte = line_text.len();
        byte_to_col.resize(end_byte, c);
        if end_byte == start_byte {
            byte_to_col.push(c);
        }
    }
    byte_to_col.push(cols); // sentinel

    for rule in rules {
        for m in rule.regex.find_iter(&line_text) {
            let trimmed_str = m.as_str().trim_end();
            if trimmed_str.is_empty() {
                continue;
            }
            let trimmed_end = m.start() + trimmed_str.len();
            let start_col = byte_to_col.get(m.start()).copied().unwrap_or(0);
            let last_col = byte_to_col
                .get(trimmed_end.saturating_sub(1))
                .copied()
                .unwrap_or_else(|| cols.saturating_sub(1));
            let end_col = if row_cells
                .get(last_col)
                .is_some_and(|cell| cell.flags.contains(Flags::WIDE_CHAR))
            {
                (last_col + 2).min(cols)
            } else {
                (last_col + 1).min(cols)
            };

            if col >= start_col && col < end_col {
                return (
                    Some(trimmed_str.to_string()),
                    rule.id,
                    Some((row, start_col, end_col)),
                );
            }
        }
    }

    (None, 0, None)
}

/// Built-in URL and path matchers compiled once per process via `regex::regex!`.
#[must_use]
pub fn builtin_match_regexes() -> [&'static regex::Regex; 3] {
    [
        // 1. HTTP / HTTPS URLs (excluding whitespace, box-drawing/Powerline PUA, and URL terminators)
        regex::regex!(
            r#"https?://[^\s)>\]'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]+"#
        ),
        // 2. file:// URIs
        regex::regex!(
            r#"file://[^\s)>\]'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]+"#
        ),
        // 3. Bare absolute / relative / home-relative Unix paths (with optional :line[:col] suffix)
        regex::regex!(
            r#"(?:(?:~|\.{1,2}|[A-Za-z0-9._-]+)/[^\s:,;)>\]|*?\\'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]*|/[^\s:,;)>\]|*?\\'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]+)(?::\d+(?::\d+)?)?"#
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::{MatchRule, builtin_match_regexes, match_row_cells};
    use crate::engine::term::cell::{Cell, Flags};

    fn default_rules() -> Vec<MatchRule> {
        builtin_match_regexes()
            .into_iter()
            .enumerate()
            .map(|(idx, re)| MatchRule {
                id: (idx + 1) as i32,
                regex: re.clone(),
                cursor_name: String::from("pointer"),
            })
            .collect()
    }

    fn row_from_str(s: &str, width: usize) -> Vec<Cell> {
        let mut cells = vec![Cell::default(); width];
        let mut col = 0;
        for ch in s.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            if col + cw > width {
                break;
            }
            cells[col].c = ch;
            if cw == 2 {
                cells[col].flags.insert(Flags::WIDE_CHAR);
                cells[col + 1].c = ' ';
                cells[col + 1].flags.insert(Flags::WIDE_CHAR_SPACER);
            }
            col += cw;
        }
        cells
    }

    #[test]
    fn match_row_cells_matches_relative_directory_path_in_full() {
        let rules = default_rules();
        let row = row_from_str("cd workspace/subdir/", 40);

        let (matched_start, _, bounds_start) = match_row_cells(&row, 0, 3, &rules);
        assert_eq!(matched_start.as_deref(), Some("workspace/subdir/"));
        assert_eq!(bounds_start, Some((0, 3, 20)));

        let (matched_end, _, bounds_end) = match_row_cells(&row, 0, 15, &rules);
        assert_eq!(matched_end.as_deref(), Some("workspace/subdir/"));
        assert_eq!(bounds_end, Some((0, 3, 20)));
    }

    #[test]
    fn match_row_cells_excludes_powerline_caps_and_leading_emoji_icons() {
        let rules = default_rules();
        let row = row_from_str("\u{E0B6}📁~/workspace/subdir\u{E0B4}", 40);

        let (matched, _, bounds) = match_row_cells(&row, 1, 5, &rules);
        assert_eq!(matched.as_deref(), Some("~/workspace/subdir"));
        assert_eq!(bounds, Some((1, 3, 21)));
    }
}
