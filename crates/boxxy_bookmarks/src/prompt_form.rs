//! Runtime `{{{variable}}}` prompt form for `TerminalOverlay` (`OverlayMode::Bookmark`),
//! producing a rendered script ready to run in a pane.

use crate::parser::BookmarkTemplate;
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{El, ScrollSpec, TextEdit, col, el, row, text, text_input};
use rune_kit::Kit;
use std::collections::HashMap;

/// Final rendered script ready to run in a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedBookmarkScript {
    pub filename: String,
    pub script: String,
}

/// Interactive actions emitted by [`bookmark_prompt_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarkPromptAction {
    FieldChanged { name: String, value: String },
    Submit,
    Cancel,
}

/// Pure-Rust MVU state for filling `{{{variable}}}` placeholders at runtime.
#[derive(Clone, Debug)]
pub struct BookmarkPromptState {
    pub bookmark_name: String,
    pub filename: String,
    pub template: BookmarkTemplate,
    pub values: HashMap<String, String>,
    pub edits: HashMap<String, TextEdit>,
    pub last_rendered: Option<RenderedBookmarkScript>,
}

impl BookmarkPromptState {
    #[must_use]
    pub fn new(bookmark_name: String, filename: String, raw_script: &str) -> Self {
        let template = BookmarkTemplate::parse(raw_script);
        let mut values = HashMap::with_capacity(template.placeholders.len());
        let mut edits = HashMap::with_capacity(template.placeholders.len());
        for var in &template.placeholders {
            values.insert(var.clone(), String::new());
            edits.insert(var.clone(), TextEdit::new(""));
        }
        Self {
            bookmark_name,
            filename,
            template,
            values,
            edits,
            last_rendered: None,
        }
    }

    #[must_use]
    pub fn rendered_preview(&self) -> String {
        self.template.render_map(&self.values)
    }

    pub fn apply_action(&mut self, action: BookmarkPromptAction) -> Option<RenderedBookmarkScript> {
        match action {
            BookmarkPromptAction::FieldChanged { name, value } => {
                self.values.insert(name.clone(), value.clone());
                let mut ed = TextEdit::new(&value);
                let end = ed.text.len();
                ed.set_caret(end);
                self.edits.insert(name, ed);
                None
            }
            BookmarkPromptAction::Submit => {
                let out = RenderedBookmarkScript {
                    filename: self.filename.clone(),
                    script: self.rendered_preview(),
                };
                self.last_rendered = Some(out.clone());
                Some(out)
            }
            BookmarkPromptAction::Cancel => None,
        }
    }
}

/// Renders the runtime `{{{variable}}}` prompt form inside `TerminalOverlay` (`OverlayMode::Bookmark`).
#[must_use]
pub fn bookmark_prompt_view<S: 'static>(
    state: &BookmarkPromptState,
    kit: &Kit,
    on_action: impl Fn(&mut S, BookmarkPromptAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let mut fields = col().w_full().gap(8.0);
    for var in &state.template.placeholders {
        let ed = state
            .edits
            .get(var)
            .cloned()
            .unwrap_or_else(|| TextEdit::new(""));
        fields = fields.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    el().px(7.0)
                        .py(3.0)
                        .radius(5.0)
                        .fill(tok.highlight_subtle)
                        .border(tok.thin_border, tok.control_border)
                        .child(
                            text(format!("{{{{{{{var}}}}}}}"))
                                .font(type_scale::HEADING)
                                .color(tok.highlight_readable),
                        ),
                )
                .child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .px(8.0)
                        .py(5.0)
                        .radius(6.0)
                        .fill(tok.field(tok.card_bg, tok.popover_bg))
                        .border(
                            tok.border_width,
                            tok.field_border_or(tok.ink_border, ed.focused),
                        )
                        .child(
                            text_input(&ed, type_scale::BODY)
                                .key(format!("bm-prompt-field-{var}"))
                                .w_full()
                                .color(tok.card_fg)
                                .placeholder(format!("Value for {var}…"), tok.card_fg.alpha(0.5)),
                        ),
                ),
        );
    }

    let on_cancel = on_action.clone();
    let on_run = on_action;
    col()
        .key("bm-prompt-form")
        .w_full()
        .px(14.0)
        .py(12.0)
        .gap(10.0)
        .radius(10.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(
            text(format!("Run Bookmark: {}", state.bookmark_name))
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            col()
                .key("bm-prompt-fields-scroll")
                .w_full()
                .max_h(260.0)
                .min_h(0.0)
                .shrink()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(fields)
                .boxxy_scroll_bar(&tok),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    TactileButton::new("bm-prompt-cancel", "Cancel")
                        .build(kit)
                        .on_press(move |s: &mut S| on_cancel(s, BookmarkPromptAction::Cancel)),
                )
                .child(
                    TactileButton::new("bm-prompt-run", "Run Script")
                        .tone(TactileTone::Suggested)
                        .build(kit)
                        .on_press(move |s: &mut S| on_run(s, BookmarkPromptAction::Submit)),
                ),
        )
}
