//! "Generate with AI": the popover that asks what the script should do, and its answer.

use boxxy_core_widgets::{TactileButton, TactileTone, boxxy_spinner};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{
    Align, El, ScrollSpec, Side, TextEdit, Tx, col, edit_access_opt, el, row, text, text_input,
};
use rune_kit::Kit;
use uuid::Uuid;

use super::{BookmarkEditorAction, BookmarkEditorRequest, BookmarkEditorState};
use crate::ScriptLanguage;

pub(super) const BUTTON_KEY: &str = "bm-editor-ai";
const PROMPT_KEY: &str = "bm-ai-prompt";
const PROMPT_HEIGHT: f32 = 100.0;

#[derive(Clone, Debug)]
pub(super) struct Generator {
    open: bool,
    prompt: TextEdit,
    /// The request being answered.
    running: Option<Uuid>,
    error: Option<String>,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            open: false,
            prompt: TextEdit::new(""),
            running: None,
            error: None,
        }
    }
}

impl Generator {
    fn can_start(&self) -> bool {
        self.running.is_none() && !self.prompt.text.trim().is_empty()
    }
}

impl BookmarkEditorState {
    pub fn toggle_generator(&mut self, tx: &mut Tx) {
        self.generator.open = !self.generator.open;
        if self.generator.open {
            tx.focus(PROMPT_KEY, false);
        }
    }

    #[must_use]
    pub const fn is_generating(&self) -> bool {
        self.generator.running.is_some()
    }

    pub(super) fn start_generating(&mut self) -> Option<BookmarkEditorRequest> {
        if !self.generator.can_start() {
            return None;
        }
        let id = Uuid::new_v4();
        self.generator.running = Some(id);
        self.generator.error = None;
        Some(BookmarkEditorRequest::Generate {
            id,
            prompt: self.generator.prompt.text.trim().to_string(),
        })
    }

    /// Puts a generated script in place of the current one, which undo brings back. An answer to
    /// a request this editor did not make is ignored.
    pub fn generated(&mut self, id: Uuid, result: Result<String, String>) {
        if self.generator.running != Some(id) {
            return;
        }
        self.generator.running = None;
        let script = match result.map(|answer| strip_fences(&answer).to_string()) {
            Ok(script) if script.is_empty() => Err("the model sent no script".to_string()),
            other => other,
        };
        match script {
            Ok(script) => {
                self.script.set_selection(0, self.script.text.len());
                self.script.insert(&script);
                self.script.set_caret(0);
                if self.name.text.trim().is_empty() {
                    let ext = ScriptLanguage::detect("", &script).default_extension();
                    self.name = TextEdit::new(format!("custom_script{ext}"));
                }
                self.generator.open = false;
                self.generator.prompt = TextEdit::new("");
                self.refresh();
            }
            Err(err) => {
                self.generator.error = Some(err);
                self.generator.open = true;
            }
        }
    }
}

/// The script inside a Markdown code fence, or the whole answer when there is none.
fn strip_fences(answer: &str) -> &str {
    let answer = answer.trim();
    let Some(fenced) = answer.strip_prefix("```") else {
        return answer;
    };
    let body = fenced.split_once('\n').map_or("", |(_, body)| body);
    let body = body.trim_end();
    body.strip_suffix("```").unwrap_or(body).trim()
}

/// The button in the editor's name bar.
pub(super) fn generate_button(state: &BookmarkEditorState, kit: &Kit) -> El {
    let label = if state.is_generating() {
        "Generating..."
    } else {
        "Generate with AI"
    };
    TactileButton::new(BUTTON_KEY, label)
        .icon("boxxy-ai-slop-symbolic")
        .selected(state.generator.open)
        .build(kit)
        .help("Generate script using AI")
        .expanded(state.generator.open)
}

/// The open popover. Belongs next to the dialog, so that the dialog does not clip it.
pub(super) fn generate_popover<S: 'static>(
    state: &BookmarkEditorState,
    kit: &Kit,
    access: impl for<'s> Fn(&'s mut S) -> Option<&'s mut BookmarkEditorState> + 'static,
    on_action: impl Fn(&mut S, BookmarkEditorAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    let generator = &state.generator;
    if !generator.open {
        return None;
    }
    let tok = boxxy_tokens(kit);
    let running = state.is_generating();
    let press = |action: BookmarkEditorAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action, tx)
    };
    let border = if generator.prompt.focused {
        tok.accent
    } else {
        tok.ink_border
    };
    let prompt = text_input(&generator.prompt, type_scale::BODY)
        .key(PROMPT_KEY)
        .label("What the script should do")
        .w_full()
        .min_h(PROMPT_HEIGHT - 16.0)
        .color(tok.card_fg)
        .read_only(running)
        .on_edit_opt(edit_access_opt(move |s: &mut S| {
            access(s).map(|e| &mut e.generator.prompt)
        }));
    let mut submit = row().items_center().gap(8.0).child(
        TactileButton::new("bm-ai-submit", "Generate Script")
            .tone(TactileTone::Suggested)
            .disabled(!generator.can_start())
            .build(kit)
            .on_press(press(BookmarkEditorAction::Generate)),
    );
    if running {
        submit = submit.child(boxxy_spinner(20.0).key("bm-ai-spinner"));
    }

    let card = col()
        .key("bm-ai-popover")
        .role("dialog")
        .label("Generate Script with AI")
        .modal_tx(true, press(BookmarkEditorAction::ToggleGenerator))
        .w(368.0)
        .px(14.0)
        .py(14.0)
        .gap(10.0)
        .radius(kit.radius.md)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(
            text("Generate Script with AI")
                .font(type_scale::HEADING)
                .color(tok.popover_fg),
        )
        .child(
            text("Describe what this script should do. Boxxy will automatically add {{{variable}}} placeholders for dynamic inputs.")
                .shrink()
                .wrap()
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.65)),
        )
        .child(
            el().key("bm-ai-field")
                .w_full()
                .h(PROMPT_HEIGHT)
                .radius(kit.radius.md)
                .fill(tok.card_bg)
                .border(tok.border_width, border)
                .child(
                    col()
                        .key("bm-ai-scroll")
                        .w_full()
                        .h_full()
                        .min_h(0.0)
                        .px(8.0)
                        .py(8.0)
                        .scroll(ScrollSpec::default())
                        .child(prompt),
                ),
        )
        .children(generator.error.as_ref().map(|err| {
            text(format!("Generation failed: {err}"))
                .key("bm-ai-error")
                .role("alert")
                .shrink()
                .wrap()
                .max_lines(4)
                .font(type_scale::CAPTION)
                .color(tok.destructive_text)
        }))
        .child(row().w_full().justify_center().child(submit));
    Some(card.anchored_fit(BUTTON_KEY, Side::Bottom, Align::End, 6.0))
}

#[cfg(test)]
mod tests {
    use super::strip_fences;

    #[test]
    fn code_fences_are_removed() {
        assert_eq!(strip_fences(" ls -l\n"), "ls -l");
        assert_eq!(
            strip_fences("```bash\n#!/bin/bash\nls\n```\n"),
            "#!/bin/bash\nls"
        );
        assert_eq!(strip_fences("```\nls"), "ls");
        assert_eq!(strip_fences("```\n```"), "");
        assert_eq!(strip_fences("echo '```'"), "echo '```'");
    }
}
