//! Syntax highlighting powered by `rune-highlights` (190 languages, pre-translated native lexers),
//! incremental streaming lexing, monochrome shell mode, and global code-block collapse policy.

use crate::cache::{get_cached_highlight, insert_cached_highlight};
use crate::parser::markdown::normalize_fence_language;
use rune::Color;
use rune_highlights::{HighlightSession, Highlighter, Lang, Token};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Blocks `> 200` lines split into `CODE_CHUNK_LINES`-line chunks so off-screen chunks are culled.
pub const VIRTUALIZE_LINE_THRESHOLD: usize = 200;
pub const CODE_CHUNK_LINES: usize = 100;
/// Settled fenced code blocks exceeding this line count auto-collapse into a compact 1-line bar
/// when `always_expand_code_blocks()` is `false`.
pub const AUTO_COLLAPSE_CODE_LINES: usize = 12;

const MAX_HIGHLIGHT_LINE_BYTES: usize = 2_048;
const MAX_HIGHLIGHT_TOTAL_BYTES: usize = 500_000;

static ALWAYS_EXPAND_CODE_BLOCKS: AtomicBool = AtomicBool::new(false);
static CODE_BLOCKS_POLICY_GEN: AtomicU64 = AtomicU64::new(1);

/// Updates the global fenced-code-block visibility policy (`Ctrl+Shift+D` / `/code` / Preferences).
pub fn set_always_expand_code_blocks(always_expand: bool) {
    let prev = ALWAYS_EXPAND_CODE_BLOCKS.swap(always_expand, Ordering::Relaxed);
    if prev != always_expand {
        CODE_BLOCKS_POLICY_GEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Returns `true` when all fenced code blocks should render expanded regardless of line count.
#[must_use]
pub fn always_expand_code_blocks() -> bool {
    ALWAYS_EXPAND_CODE_BLOCKS.load(Ordering::Relaxed)
}

#[must_use]
pub fn code_blocks_policy_generation() -> u64 {
    CODE_BLOCKS_POLICY_GEN.load(Ordering::Relaxed)
}

/// Returns true if `lang` is a shell/terminal snippet language rendered in clean monochrome.
#[must_use]
pub fn is_shell_language(lang: &str) -> bool {
    let norm = normalize_fence_language(lang);
    matches!(
        norm.as_str(),
        "bash" | "sh" | "shell" | "zsh" | "fish" | "console" | "terminal"
    )
}

/// Strips at most one trailing fence newline (`\r\n` or `\n`) emitted by `CommonMark` parsers
/// so code cards do not display a phantom empty bottom line while keeping raw source for Copy.
#[must_use]
pub fn strip_trailing_fence_newline(code: &str) -> &str {
    code.strip_suffix("\r\n")
        .or_else(|| code.strip_suffix('\n'))
        .unwrap_or(code)
}

/// Compact byte-range foreground color span for native Rune `Span` construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub start_byte: u32,
    pub end_byte: u32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl SyntaxSpan {
    #[must_use]
    pub fn color(self) -> Color {
        Color::srgb_u8(self.r, self.g, self.b)
    }
}

/// Cached syntax-highlighted metadata for a code block's display text.
/// Stores coalesced foreground color byte spans plus `\n` byte offsets for O(1) chunk slicing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightedCode {
    pub spans: Box<[SyntaxSpan]>,
    pub newline_offsets: Box<[u32]>,
}

impl HighlightedCode {
    #[must_use]
    pub const fn line_count(&self, is_empty_text: bool) -> usize {
        if is_empty_text {
            0
        } else {
            self.newline_offsets.len() + 1
        }
    }

    /// Returns `(byte_start, byte_end)` for a `[start_line, end_line)` slice of `display_code`.
    #[must_use]
    pub fn line_byte_range(
        &self,
        display_code: &str,
        start_line: usize,
        end_line: usize,
    ) -> (usize, usize) {
        let byte_start = if start_line == 0 {
            0
        } else {
            self.newline_offsets
                .get(start_line - 1)
                .map_or(display_code.len(), |&pos| {
                    (pos as usize + 1).min(display_code.len())
                })
        };
        let byte_end = if end_line == 0 {
            0
        } else {
            self.newline_offsets
                .get(end_line - 1)
                .map_or(display_code.len(), |&pos| {
                    (pos as usize).min(display_code.len())
                })
        };
        (byte_start, byte_end.max(byte_start))
    }
}

thread_local! {
    static THREAD_HIGHLIGHTER: RefCell<Highlighter> = RefCell::new(Highlighter::new());
}

/// Maps a `rune-highlights` Zed capture token to a luminance-clamped RGB color for dark/light cards.
#[must_use]
pub fn token_rgb(token: Token, is_dark: bool) -> Option<(u8, u8, u8)> {
    let name = token.name();
    if name.is_empty() {
        return None;
    }
    let base = if name.starts_with("comment") {
        if is_dark {
            (140, 148, 160)
        } else {
            (108, 115, 126)
        }
    } else if name.starts_with("keyword") || name.starts_with("storage") {
        if is_dark {
            (198, 148, 245)
        } else {
            (136, 57, 178)
        }
    } else if name.starts_with("string") || name.starts_with("char") {
        if is_dark {
            (152, 214, 134)
        } else {
            (42, 126, 62)
        }
    } else if name.starts_with("number")
        || name.starts_with("constant")
        || name.starts_with("boolean")
    {
        if is_dark {
            (245, 185, 113)
        } else {
            (176, 92, 24)
        }
    } else if name.starts_with("function") || name.starts_with("method") {
        if is_dark {
            (125, 196, 228)
        } else {
            (24, 108, 168)
        }
    } else if name.starts_with("type")
        || name.starts_with("constructor")
        || name.starts_with("namespace")
        || name.starts_with("module")
    {
        if is_dark {
            (242, 205, 125)
        } else {
            (158, 102, 18)
        }
    } else if name.starts_with("attribute")
        || name.starts_with("tag")
        || name.starts_with("property")
        || name.starts_with("field")
    {
        if is_dark {
            (238, 142, 152)
        } else {
            (174, 46, 66)
        }
    } else if name.starts_with("operator") || name.starts_with("punctuation.special") {
        if is_dark {
            (138, 216, 214)
        } else {
            (20, 124, 132)
        }
    } else {
        return None;
    };
    Some(adjust_syntax_fg(base.0, base.1, base.2, is_dark))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn adjust_syntax_fg(r: u8, g: u8, b: u8, is_dark: bool) -> (u8, u8, u8) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let lum = 0.299 * rf + 0.587 * gf + 0.114 * bf;

    if is_dark {
        let min_lum = 0.62_f32;
        if lum < min_lum {
            let t = ((min_lum - lum) / (1.0 - lum).max(0.01)).clamp(0.0, 1.0);
            let nr = ((rf + (1.0 - rf) * t) * 255.0).round() as u8;
            let ng = ((gf + (1.0 - gf) * t) * 255.0).round() as u8;
            let nb = ((bf + (1.0 - bf) * t) * 255.0).round() as u8;
            return (nr, ng, nb);
        }
    } else {
        let max_lum = 0.42_f32;
        if lum > max_lum {
            let target_lum = 0.08_f32;
            let t = ((lum - max_lum) / (lum - target_lum).max(0.01)).clamp(0.0, 1.0);
            let nr = ((rf * (1.0 - t) + 0.05 * t) * 255.0).round() as u8;
            let ng = ((gf * (1.0 - t) + 0.06 * t) * 255.0).round() as u8;
            let nb = ((bf * (1.0 - t) + 0.08 * t) * 255.0).round() as u8;
            return (nr, ng, nb);
        }
    }
    (r, g, b)
}

#[must_use]
pub fn scan_newline_offsets(text: &str) -> Vec<u32> {
    let mut offsets = Vec::new();
    for (idx, &b) in text.as_bytes().iter().enumerate() {
        if b == b'\n'
            && let Ok(pos) = u32::try_from(idx)
        {
            offsets.push(pos);
        }
    }
    offsets
}

fn has_minified_line(text: &str) -> bool {
    text.lines().any(|l| l.len() > MAX_HIGHLIGHT_LINE_BYTES)
}

/// Resolves a normalized fence language to a `rune_highlights::Lang`.
#[must_use]
pub fn resolve_lang(lang: &str) -> Lang {
    let norm = normalize_fence_language(lang);
    if norm.is_empty() || is_shell_language(&norm) {
        return Lang::PLAIN;
    }
    Lang::from_name_or_auto(&norm)
}

/// Computes (or retrieves from `HIGHLIGHT_CACHE`) coalesced `HighlightedCode` spans for `display_code`.
#[must_use]
pub fn get_or_highlight_code(
    lang: &str,
    display_code: &str,
    is_dark: bool,
) -> Arc<HighlightedCode> {
    if let Some(hit) = get_cached_highlight(lang, display_code, is_dark) {
        return hit;
    }
    let computed = compute_highlighted_code(lang, display_code, is_dark);
    insert_cached_highlight(lang, display_code, is_dark, computed.clone());
    computed
}

/// Computes coalesced `HighlightedCode` spans and `\n` offsets for `display_code`.
#[must_use]
pub fn compute_highlighted_code(
    lang: &str,
    display_code: &str,
    is_dark: bool,
) -> Arc<HighlightedCode> {
    let newline_offsets = scan_newline_offsets(display_code);

    if display_code.is_empty()
        || is_shell_language(lang)
        || display_code.len() > MAX_HIGHLIGHT_TOTAL_BYTES
        || u32::try_from(display_code.len()).is_err()
        || has_minified_line(display_code)
    {
        return Arc::new(HighlightedCode {
            spans: Box::new([]),
            newline_offsets: newline_offsets.into_boxed_slice(),
        });
    }

    let resolved = resolve_lang(lang);
    if resolved == Lang::PLAIN {
        return Arc::new(HighlightedCode {
            spans: Box::new([]),
            newline_offsets: newline_offsets.into_boxed_slice(),
        });
    }

    let runs = THREAD_HIGHLIGHTER.with(|hl| hl.borrow_mut().highlight(resolved, display_code));
    let mut spans: Vec<SyntaxSpan> = Vec::with_capacity(runs.len());
    for (range, token) in runs {
        if let Some((r, g, b)) = token_rgb(token, is_dark) {
            #[allow(clippy::cast_possible_truncation)]
            let start = range.start as u32;
            #[allow(clippy::cast_possible_truncation)]
            let end = range.end as u32;
            if start < end {
                if let Some(last) = spans.last_mut()
                    && last.end_byte == start
                    && last.r == r
                    && last.g == g
                    && last.b == b
                {
                    last.end_byte = end;
                } else {
                    spans.push(SyntaxSpan {
                        start_byte: start,
                        end_byte: end,
                        r,
                        g,
                        b,
                    });
                }
            }
        }
    }

    Arc::new(HighlightedCode {
        spans: spans.into_boxed_slice(),
        newline_offsets: newline_offsets.into_boxed_slice(),
    })
}

/// Incremental streaming code lexer backed by `rune_highlights::HighlightSession`.
pub struct StreamCodeLexer {
    lang: Lang,
    is_dark: bool,
    session: HighlightSession,
    end_line: usize,
    end_byte: usize,
}

impl StreamCodeLexer {
    #[must_use]
    pub fn new(lang: &str, is_dark: bool, initial: &str) -> Self {
        let resolved = resolve_lang(lang);
        let mut session = HighlightSession::new(resolved, initial);
        session.flush();
        let (end_line, end_byte) = advance_line_byte(0, 0, initial);
        Self {
            lang: resolved,
            is_dark,
            session,
            end_line,
            end_byte,
        }
    }

    /// Appends newly streamed text and lexes only the newly appended suffix.
    pub fn append(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let pos = rune_highlights::LineBytePos {
            line: self.end_line,
            byte: self.end_byte,
        };
        let _ = self
            .session
            .apply_edit(rune_highlights::SessionEdit::from_line_bytes(
                pos, pos, delta,
            ));
        let (next_line, next_byte) = advance_line_byte(self.end_line, self.end_byte, delta);
        self.end_line = next_line;
        self.end_byte = next_byte;
        self.session.flush();
    }

    #[must_use]
    pub const fn lang(&self) -> Lang {
        self.lang
    }

    /// Collects syntax spans for `line_idx` (0-based) relative to the start of that line.
    #[must_use]
    pub fn line_spans(&mut self, line_idx: usize) -> Vec<SyntaxSpan> {
        let mut tokens = Vec::new();
        let _ = self.session.line_tokens_into(line_idx, &mut tokens);
        let mut out = Vec::with_capacity(tokens.len());
        for (range, tok) in tokens {
            if let Some((r, g, b)) = token_rgb(tok, self.is_dark) {
                #[allow(clippy::cast_possible_truncation)]
                out.push(SyntaxSpan {
                    start_byte: range.start as u32,
                    end_byte: range.end as u32,
                    r,
                    g,
                    b,
                });
            }
        }
        out
    }
}

fn advance_line_byte(mut line: usize, mut byte: usize, text: &str) -> (usize, usize) {
    for b in text.bytes() {
        if b == b'\n' {
            line += 1;
            byte = 0;
        } else {
            byte += 1;
        }
    }
    (line, byte)
}
