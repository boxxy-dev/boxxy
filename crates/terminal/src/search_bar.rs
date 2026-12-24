//! Lazy floating terminal Search Bar (`Ctrl+Shift+F` or Vi `/` / `?`) built on Rune.

#![forbid(unsafe_code)]

use boxxy_core_widgets::{TactileButton, TactileTone, option_check};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::Kit;

/// Actions emitted by [`search_bar_view`] back to the owning pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchBarAction {
    FocusInput,
    QueryChanged(String),
    FindPrevious,
    FindNext,
    ToggleMatchCase,
    ToggleWholeWords,
    ToggleRegex,
    ToggleOptionsPopover,
    Dismiss,
}

/// Side effect produced by [`SearchBarState::handle_focused_key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchBarKeyEffect {
    QueryUpdated,
    SubmitVi { forward: bool },
    FindPrevious,
    FindNext,
    Dismiss,
}

/// Pure-Rust state for a pane's lazily allocated Search Bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchBarState {
    pub open: bool,
    pub focused: bool,
    pub query: String,
    pub match_case: bool,
    pub whole_words: bool,
    pub use_regex: bool,
    pub options_open: bool,
    /// When `Some(forward)`, opened from Vi mode (`/` or `?`); pressing `Enter`
    /// jumps in that direction and hides the bar while keeping the active query
    /// so `n`/`N` keep navigating.
    pub vi_search_forward: Option<bool>,
    /// Optional match count summary `(current_1based, total)` for the HUD pill.
    pub match_summary: Option<(usize, usize)>,
}

impl SearchBarState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_standard(&mut self) {
        self.open = true;
        self.focused = true;
        self.vi_search_forward = None;
    }

    pub fn open_vi(&mut self, forward: bool) {
        self.open = true;
        self.focused = true;
        self.query.clear();
        self.match_summary = None;
        self.vi_search_forward = Some(forward);
    }

    pub fn dismiss(&mut self, clear_query: bool) {
        self.open = false;
        self.focused = false;
        self.options_open = false;
        self.vi_search_forward = None;
        if clear_query {
            self.query.clear();
            self.match_summary = None;
        }
    }

    /// Processes a keyboard event while the Search Bar owns input focus (`self.open && self.focused`).
    pub fn handle_focused_key(&mut self, ev: &KeyEvent) -> Option<SearchBarKeyEffect> {
        if !self.open || !self.focused {
            return None;
        }
        let mods = ev.mods;
        match &ev.key {
            Key::Escape if !mods.ctrl && !mods.alt && !mods.shift && !mods.logo => {
                Some(SearchBarKeyEffect::Dismiss)
            }
            Key::Enter if !mods.ctrl && !mods.alt && !mods.logo => {
                if let Some(forward) = self.vi_search_forward.take() {
                    self.open = false;
                    self.focused = false;
                    self.options_open = false;
                    Some(SearchBarKeyEffect::SubmitVi { forward })
                } else if mods.shift {
                    Some(SearchBarKeyEffect::FindNext)
                } else {
                    Some(SearchBarKeyEffect::FindPrevious)
                }
            }
            Key::Backspace if !mods.alt && !mods.logo => {
                if mods.ctrl {
                    let trimmed = self.query.trim_end_matches(|c: char| c.is_whitespace());
                    let new_len = trimmed
                        .rfind(|c: char| c.is_whitespace())
                        .map_or(0, |i| i + 1);
                    self.query.truncate(new_len);
                } else {
                    self.query.pop();
                }
                Some(SearchBarKeyEffect::QueryUpdated)
            }
            Key::Command('u') if mods.ctrl && !mods.alt && !mods.shift && !mods.logo => {
                self.query.clear();
                Some(SearchBarKeyEffect::QueryUpdated)
            }
            Key::Text(s) if mods.ctrl && !mods.alt && !mods.shift && !mods.logo && s == "u" => {
                self.query.clear();
                Some(SearchBarKeyEffect::QueryUpdated)
            }
            Key::Command('g' | 'G') if mods.ctrl && !mods.alt && !mods.logo => {
                if mods.shift {
                    Some(SearchBarKeyEffect::FindNext)
                } else {
                    Some(SearchBarKeyEffect::FindPrevious)
                }
            }
            Key::Text(s) if mods.ctrl && !mods.alt && !mods.logo && s.eq_ignore_ascii_case("g") => {
                if mods.shift {
                    Some(SearchBarKeyEffect::FindNext)
                } else {
                    Some(SearchBarKeyEffect::FindPrevious)
                }
            }
            Key::Text(s) if !mods.ctrl && !mods.alt && !mods.logo => {
                if !s.is_empty() && !s.chars().any(char::is_control) {
                    self.query.push_str(s);
                    Some(SearchBarKeyEffect::QueryUpdated)
                } else {
                    None
                }
            }
            Key::Command(ch) if !mods.ctrl && !mods.alt && !mods.logo && !ch.is_control() => {
                self.query.push(*ch);
                Some(SearchBarKeyEffect::QueryUpdated)
            }
            _ => None,
        }
    }

    /// Computes the effective query string to pass to `TerminalViewState::search_query`,
    /// honoring the alt-screen 2-char passive guard when `force_on_alt_screen` is false.
    #[must_use]
    pub fn effective_viewport_query(
        &self,
        is_alt_screen: bool,
        force_on_alt_screen: bool,
    ) -> Option<String> {
        if self.query.is_empty() {
            return None;
        }
        if !force_on_alt_screen && is_alt_screen && self.query.chars().nth(1).is_none() {
            return None;
        }
        Some(self.query.clone())
    }

    /// Escapes regex metacharacters for literal search queries.
    #[must_use]
    pub fn escape_regex(raw: &str) -> String {
        let mut escaped = String::with_capacity(raw.len() * 2);
        for c in raw.chars() {
            if "\\.*+?()|[]{}^$".contains(c) {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        escaped
    }

    /// Builds a compiled regex pattern string honoring `use_regex` and `whole_words`.
    #[must_use]
    pub fn compiled_pattern(&self) -> Option<String> {
        if self.query.is_empty() {
            return None;
        }
        let mut pat = if self.use_regex {
            self.query.clone()
        } else {
            Self::escape_regex(&self.query)
        };
        if self.whole_words {
            pat = format!("\\b{pat}\\b");
        }
        Some(pat)
    }
}

/// Renders the floating neo-brutalist Search Bar OSD for a pane.
pub fn search_bar_view<S, F>(
    state: &SearchBarState,
    key_prefix: &str,
    kit: &Kit,
    on_action: F,
) -> Option<El>
where
    S: 'static,
    F: Fn(&mut S, SearchBarAction, &mut Tx) + Clone + 'static,
{
    if !state.open {
        return None;
    }

    let tok = boxxy_tokens(kit);
    let placeholder = match state.vi_search_forward {
        Some(true) => "Search forward (/)",
        Some(false) => "Search backward (?)",
        None => "Search History",
    };

    let display_text = if state.query.is_empty() {
        placeholder.to_string()
    } else {
        state.query.clone()
    };
    let text_color = if state.query.is_empty() {
        tok.card_fg.alpha(0.55)
    } else {
        tok.card_fg
    };

    let on_focus = on_action.clone();
    let border_col = if state.focused {
        tok.accent
    } else {
        tok.ink_border
    };
    let mut input_row = row()
        .key(format!("{key_prefix}-input-box"))
        .w(240.0)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(tok.window_bg)
        .border(tok.border_width, border_col)
        .on_press(move |s: &mut S, tx: &mut Tx| on_focus(s, SearchBarAction::FocusInput, tx))
        .child(boxxy_gpa::gpa_el(
            "boxxy-edit-find-symbolic",
            None,
            0.0,
            14.0,
            tok.card_fg,
        ))
        .child(
            text(display_text)
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(text_color),
        );

    if let Some((cur, total)) = state.match_summary {
        input_row = input_row.child(
            text(format!("{cur}/{total}"))
                .font(type_scale::CAPTION)
                .color(tok.secondary_readable),
        );
    }

    let on_prev = on_action.clone();
    let prev_btn = TactileButton::new(format!("{key_prefix}-prev"), "↑")
        .compact_btn()
        .flush()
        .build(kit)
        .on_press(move |s: &mut S, tx: &mut Tx| on_prev(s, SearchBarAction::FindPrevious, tx));

    let on_next = on_action.clone();
    let next_btn = TactileButton::new(format!("{key_prefix}-next"), "↓")
        .compact_btn()
        .flush()
        .build(kit)
        .on_press(move |s: &mut S, tx: &mut Tx| on_next(s, SearchBarAction::FindNext, tx));

    let on_opts = on_action.clone();
    let opts_btn = TactileButton::new(format!("{key_prefix}-opts"), "Aa")
        .compact_btn()
        .selected(state.options_open || state.match_case || state.whole_words || state.use_regex)
        .flush()
        .build(kit)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            on_opts(s, SearchBarAction::ToggleOptionsPopover, tx);
        });

    let on_close = on_action.clone();
    let close_btn = TactileButton::new(format!("{key_prefix}-close"), "×")
        .compact_btn()
        .tone(TactileTone::Flat)
        .build(kit)
        .on_press(move |s: &mut S, tx: &mut Tx| on_close(s, SearchBarAction::Dismiss, tx));

    let bar = row()
        .key(format!("{key_prefix}-bar"))
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .items_center()
        .radius(10.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .label("Terminal Search Bar")
        .child(input_row)
        .child(prev_btn)
        .child(next_btn)
        .child(opts_btn)
        .child(close_btn);

    let mut wrapper = col()
        .key(format!("{key_prefix}-wrapper"))
        .gap(6.0)
        .items_end();

    if state.options_open {
        let on_mc = on_action.clone();
        let on_ww = on_action.clone();
        let on_rx = on_action;

        let opt_row = |key: &str, label: &str, active: bool| -> El {
            row()
                .key(key)
                .w_full()
                .px(8.0)
                .py(5.0)
                .gap(8.0)
                .items_center()
                .radius(6.0)
                .fill(if active { tok.accent } else { tok.card_bg })
                .border(1.5, tok.ink_border)
                .child(option_check(active, tok.accent_fg))
                .child(
                    text(label)
                        .shrink()
                        .font(type_scale::BODY)
                        .color(if active { tok.accent_fg } else { tok.card_fg }),
                )
        };

        let popover = col()
            .key(format!("{key_prefix}-options-popover"))
            .w(200.0)
            .px(8.0)
            .py(8.0)
            .gap(4.0)
            .radius(8.0)
            .fill(tok.popover_bg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_popover)
            .child(
                opt_row(
                    &format!("{key_prefix}-opt-case"),
                    "Match Case",
                    state.match_case,
                )
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    on_mc(s, SearchBarAction::ToggleMatchCase, tx);
                }),
            )
            .child(
                opt_row(
                    &format!("{key_prefix}-opt-words"),
                    "Whole Words",
                    state.whole_words,
                )
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    on_ww(s, SearchBarAction::ToggleWholeWords, tx);
                }),
            )
            .child(
                opt_row(
                    &format!("{key_prefix}-opt-regex"),
                    "Use Regular Expressions",
                    state.use_regex,
                )
                .on_press(move |s: &mut S, tx: &mut Tx| on_rx(s, SearchBarAction::ToggleRegex, tx)),
            );

        wrapper = wrapper.child(popover);
    }

    wrapper = wrapper.child(bar);
    Some(el().key(format!("{key_prefix}-anchor")).child(wrapper))
}
