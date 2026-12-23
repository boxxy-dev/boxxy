//! The colors of the script: the terminal's palette, or the app theme when it has none.

use boxxy_themes::{BoxxyTokens, PaletteVariantStatic, parse_rune_color};
use rune::{Color, Span};
use rune_highlights::{Highlighter, Token};
use rune_kit::Kit;

use crate::ScriptLanguage;

/// Comments closer to the background than this contrast are drawn as dimmed text instead.
const MIN_COMMENT_CONTRAST: f32 = 1.8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ScriptColors {
    pub(super) background: Color,
    pub(super) text: Color,
    /// Comments, line numbers and the placeholder.
    comment: Color,
    string: Color,
    number: Color,
    keyword: Color,
    function: Color,
    /// Types and built-in commands.
    builtin: Color,
    constant: Color,
    escape: Color,
    /// The bookmark's own `{{{variables}}}`.
    placeholder: Color,
}

impl ScriptColors {
    /// The same roles as GTK Boxxy gives a terminal palette.
    pub(super) fn from_palette(palette: &PaletteVariantStatic) -> Self {
        let text = parse_rune_color(palette.foreground, Color::WHITE);
        let background = parse_rune_color(palette.background, Color::BLACK);
        let ansi = |n: usize| parse_rune_color(palette.colors[n], text);
        let comment = if contrast(ansi(8), background) < MIN_COMMENT_CONTRAST {
            text.alpha(0.55)
        } else {
            ansi(8)
        };
        Self {
            background,
            text,
            comment,
            string: ansi(2),
            number: ansi(3),
            keyword: ansi(5),
            function: ansi(2),
            builtin: ansi(6),
            constant: ansi(5),
            escape: ansi(1),
            placeholder: ansi(3),
        }
    }

    pub(super) fn from_theme(tok: &BoxxyTokens) -> Self {
        Self {
            background: tok.window_bg,
            text: tok.window_fg,
            comment: tok.window_fg.alpha(0.5),
            string: tok.success_text,
            number: tok.highlight_readable,
            keyword: tok.accent,
            function: tok.secondary_readable,
            builtin: tok.secondary_readable,
            constant: tok.highlight_readable,
            escape: tok.success_text,
            placeholder: tok.highlight_readable,
        }
    }

    /// `kit` with the colors that the code editor takes from it.
    pub(super) fn kit(&self, kit: &Kit) -> Kit {
        let mut kit = kit.clone();
        kit.dark = self.background.luminance() < self.text.luminance();
        kit.c.text_base = self.text;
        kit.c.text_faint = self.comment;
        kit.c.layer_01 = self.background;
        kit.c.border_muted = self.text.alpha(0.12);
        // The current line.
        kit.c.hover = self.text.alpha(0.08);
        kit
    }

    /// Colors for the script's syntax, then for its `{{{variables}}}` on top.
    pub(super) fn spans(&self, language: ScriptLanguage, script: &str) -> Vec<Span> {
        let mut highlighter = Highlighter::new();
        let mut spans: Vec<Span> = highlighter
            .highlight(language.highlight_lang(), script)
            .into_iter()
            .filter_map(|(range, token)| {
                Some(Span::new(range.start, range.end).color(self.token(token)?))
            })
            .collect();
        let mut from = 0;
        while let Some(open) = script[from..].find("{{{").map(|at| from + at) {
            let Some(len) = script[open..].find("}}}") else {
                break;
            };
            from = open + len + 3;
            spans.push(Span::new(open, from).color(self.placeholder));
        }
        spans
    }

    fn token(&self, token: Token) -> Option<Color> {
        let name = token.name();
        let is = |kinds: &[&str]| kinds.iter().any(|kind| name.starts_with(kind));
        if is(&["comment"]) {
            Some(self.comment)
        } else if is(&["string.escape", "escape"]) {
            Some(self.escape)
        } else if is(&["string"]) {
            Some(self.string)
        } else if is(&["number"]) {
            Some(self.number)
        } else if is(&["constant", "boolean"]) {
            Some(self.constant)
        } else if is(&["keyword"]) {
            Some(self.keyword)
        } else if name.contains("builtin") || is(&["type"]) {
            Some(self.builtin)
        } else if is(&["function"]) {
            Some(self.function)
        } else {
            None
        }
    }
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_palette_keeps_comments_readable() {
        for palette in boxxy_themes::palettes::THEMES {
            for variant in [&palette.dark, &palette.light] {
                let colors = ScriptColors::from_palette(variant);
                let comment = colors.background.mix(
                    Color {
                        a: 1.0,
                        ..colors.comment
                    },
                    colors.comment.a,
                );
                // Some palettes have little contrast even for their text.
                let floor = contrast(colors.text, colors.background).min(1.5);
                let got = contrast(comment, colors.background);
                assert!(got >= floor * 0.8, "{}: {got} of {floor}", palette.id);
            }
        }
    }

    #[test]
    fn a_script_uses_the_palette() {
        let palette = boxxy_themes::load_palette("Dracula").expect("palette").dark;
        let colors = ScriptColors::from_palette(&palette);
        let script = "# note\necho \"hi\" {{{who}}}";
        let spans = colors.spans(ScriptLanguage::Bash, script);
        let color_at = |byte: u32| {
            let covers = |s: &&Span| s.start <= byte && byte < s.end;
            spans.iter().rev().find(covers).and_then(|s| s.color)
        };
        assert_eq!(color_at(2), Some(colors.comment));
        assert_eq!(color_at(13), Some(colors.string));
        assert_eq!(color_at(21), Some(colors.placeholder));
    }
}
