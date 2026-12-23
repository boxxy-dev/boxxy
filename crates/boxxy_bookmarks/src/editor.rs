//! The bookmark editor: a dialog with the bookmark's name, its script, and the variables the
//! script asks for. The app owns the state, saves the drafts and reports back.

mod colors;
mod generate;

use self::colors::ScriptColors;
use self::generate::Generator;
use crate::ScriptLanguage;
use crate::manager::keep_extension;
use crate::parser::BookmarkTemplate;
use crate::{Bookmark, BookmarkEntry};
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, ParsedPaletteStatic, boxxy_tokens, type_scale};
use rune::{El, Family, TextEdit, TextStyle, Tx, col, edit_access_opt, el, row, text, text_input};
use rune_kit::{CodeEditor, Kit};
use uuid::Uuid;

/// Default terminal font size in points (`Settings::font_size`).
const DEFAULT_SCRIPT_FONT_PT: f32 = 12.0;
const MIN_FONT_PT: f32 = 4.0;
const MAX_FONT_PT: f32 = 72.0;

const NAME_KEY: &str = "bm-editor-name";
const SCRIPT_KEY: &str = "bm-editor-script";
const VARIABLE: &str = "{{{variable}}}";

const MAX_WIDTH: f32 = 820.0;
const MAX_HEIGHT: f32 = 640.0;
/// Space kept around the dialog in a small window.
const WINDOW_MARGIN: f32 = 32.0;
const TITLE_HEIGHT: f32 = 42.0;
const NAME_HEIGHT: f32 = 52.0;
const VARIABLES_HEIGHT: f32 = 64.0;
const FOOTER_HEIGHT: f32 = 60.0;
const MIN_SCRIPT_HEIGHT: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookmarkEditorAction {
    /// The name or the script changed.
    Edited,
    InsertVariable,
    /// Asks first when there are unsaved changes.
    Close,
    KeepEditing,
    Discard,
    Save,
    ToggleGenerator,
    Generate,
}

/// What the app has to do after an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarkEditorRequest {
    Close,
    /// Answer with [`BookmarkEditorState::saved`].
    Save(BookmarkDraft),
    /// Answer with [`BookmarkEditorState::generated`].
    Generate {
        id: Uuid,
        prompt: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkDraft {
    /// `None` for a new bookmark.
    pub id: Option<Uuid>,
    pub name: String,
    pub script: String,
}

#[derive(Clone, Debug)]
pub struct BookmarkEditorState {
    id: Option<Uuid>,
    /// The script's file, or nothing for a new bookmark.
    filename: String,
    pub name: TextEdit,
    pub script: TextEdit,
    saved_name: String,
    saved_script: String,
    language: ScriptLanguage,
    placeholders: Vec<String>,
    /// The terminal's palette. `None` uses the colors of the app theme.
    palette: Option<ParsedPaletteStatic>,
    font: Family,
    base_font_pt: f32,
    font_pt: f32,
    saving: bool,
    error: Option<String>,
    asking_discard: bool,
    generator: Generator,
}

impl BookmarkEditorState {
    #[must_use]
    pub fn new_blank() -> Self {
        Self::with_text(None, String::new(), String::new(), String::new())
    }

    /// Edits a saved bookmark. A missing script starts empty.
    #[must_use]
    pub fn edit(entry: &BookmarkEntry) -> Self {
        let Bookmark {
            id, name, filename, ..
        } = entry.bookmark.clone();
        Self::with_text(Some(id), filename, name, entry.script_text().to_string())
    }

    fn with_text(id: Option<Uuid>, filename: String, name: String, script: String) -> Self {
        let mut state = Self {
            id,
            filename,
            name: TextEdit::new(name.clone()),
            script: TextEdit::new(script.clone()),
            saved_name: name,
            saved_script: script,
            language: ScriptLanguage::Bash,
            placeholders: Vec::new(),
            palette: None,
            font: Family::SystemMono,
            base_font_pt: DEFAULT_SCRIPT_FONT_PT,
            font_pt: DEFAULT_SCRIPT_FONT_PT,
            saving: false,
            error: None,
            asking_discard: false,
            generator: Generator::default(),
        };
        state.script.set_caret(0);
        state.refresh();
        state
    }

    /// Shows the script in the colors of the terminal's palette.
    #[must_use]
    pub const fn with_palette(mut self, palette: Option<ParsedPaletteStatic>) -> Self {
        self.palette = palette;
        self
    }

    /// Shows the script in the terminal's font and size, in points.
    #[must_use]
    pub fn with_font(mut self, font: Family, size_pt: f32) -> Self {
        self.font = font;
        self.base_font_pt = size_pt;
        self.font_pt = size_pt;
        self
    }

    /// The field that takes the keyboard when the editor opens.
    #[must_use]
    pub fn first_field(&self) -> &'static str {
        if self.name.text.trim().is_empty() {
            NAME_KEY
        } else {
            SCRIPT_KEY
        }
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.name.text != self.saved_name || self.script.text != self.saved_script
    }

    #[must_use]
    pub fn can_save(&self) -> bool {
        !self.saving && !self.name.text.trim().is_empty()
    }

    #[must_use]
    pub const fn language(&self) -> ScriptLanguage {
        self.language
    }

    #[must_use]
    pub fn placeholders(&self) -> &[String] {
        &self.placeholders
    }

    #[must_use]
    pub const fn font_pt(&self) -> f32 {
        self.font_pt
    }

    #[must_use]
    pub const fn is_asking_discard(&self) -> bool {
        self.asking_discard
    }

    /// Asks whether to throw the changes away.
    pub const fn ask_discard(&mut self) {
        self.asking_discard = true;
    }

    /// Makes the script's text this many points larger, or smaller below zero. `None` resets it.
    pub fn zoom(&mut self, points: Option<i32>) {
        self.font_pt = points.map_or(self.base_font_pt, |points| {
            (self.font_pt + points as f32).clamp(MIN_FONT_PT, MAX_FONT_PT)
        });
    }

    fn refresh(&mut self) {
        let named = keep_extension(&self.name.text, &self.filename);
        self.language = ScriptLanguage::detect(&named, &self.script.text);
        self.placeholders = BookmarkTemplate::parse(&self.script.text).placeholders;
    }

    pub fn apply_action(
        &mut self,
        action: BookmarkEditorAction,
        tx: &mut Tx,
    ) -> Option<BookmarkEditorRequest> {
        match action {
            BookmarkEditorAction::Edited => {
                self.error = None;
                self.refresh();
            }
            BookmarkEditorAction::InsertVariable => {
                let start = self.script.range().0;
                self.script.insert(VARIABLE);
                // The name is selected, so that typing replaces it.
                self.script
                    .set_selection(start + 3, start + VARIABLE.len() - 3);
                self.refresh();
                tx.focus(SCRIPT_KEY, false);
            }
            BookmarkEditorAction::Close if self.saving => {}
            BookmarkEditorAction::Close if self.is_dirty() => self.ask_discard(),
            BookmarkEditorAction::Close | BookmarkEditorAction::Discard => {
                return Some(BookmarkEditorRequest::Close);
            }
            BookmarkEditorAction::KeepEditing => self.asking_discard = false,
            BookmarkEditorAction::Save if self.can_save() => {
                self.saving = true;
                self.error = None;
                return Some(BookmarkEditorRequest::Save(BookmarkDraft {
                    id: self.id,
                    name: self.name.text.trim().to_string(),
                    script: self.script.text.to_string(),
                }));
            }
            BookmarkEditorAction::Save => {}
            BookmarkEditorAction::ToggleGenerator => self.toggle_generator(tx),
            BookmarkEditorAction::Generate => return self.start_generating(),
        }
        None
    }

    /// Takes the result of saving `draft`. Returns `true` when the editor can close, which it
    /// cannot after an error or when more was typed meanwhile.
    pub fn saved(&mut self, draft: BookmarkDraft, result: Result<Bookmark, String>) -> bool {
        self.saving = false;
        match result {
            Ok(bookmark) => {
                let done = self.name.text.trim() == draft.name && self.script.text == draft.script;
                self.id = Some(bookmark.id);
                self.filename = bookmark.filename;
                self.saved_name = draft.name;
                self.saved_script = draft.script;
                done
            }
            Err(err) => {
                self.error = Some(err);
                false
            }
        }
    }
}

/// The editor over a dimmed `window`, given as its width and height. `access` finds the state
/// again when a field changes; it is `None` once the editor is closed.
#[must_use]
pub fn bookmark_editor_view<S: 'static>(
    state: &BookmarkEditorState,
    window: [f32; 2],
    kit: &Kit,
    access: impl for<'s> Fn(&'s mut S) -> Option<&'s mut BookmarkEditorState> + Clone + 'static,
    on_action: impl Fn(&mut S, BookmarkEditorAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let width = (window[0] - WINDOW_MARGIN).clamp(0.0, MAX_WIDTH);
    let height = (window[1] - WINDOW_MARGIN).clamp(0.0, MAX_HEIGHT);
    let line = tok.border_width;
    let bars = TITLE_HEIGHT + NAME_HEIGHT + VARIABLES_HEIGHT + FOOTER_HEIGHT + 5.0 * line;
    let script_height = (height - bars).max(MIN_SCRIPT_HEIGHT);
    let separator = || el().w_full().h(line).fill(tok.ink_border);
    let press = |action: BookmarkEditorAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action, tx)
    };

    let title = if state.id.is_some() {
        "Edit Bookmark"
    } else {
        "New Bookmark"
    };
    let title_bar = row()
        .w_full()
        .h(TITLE_HEIGHT)
        .center()
        .child(text(title).font(type_scale::HEADING).color(tok.popover_fg));

    let name_access = access.clone();
    let name_border = if state.name.focused {
        tok.accent
    } else {
        tok.ink_border
    };
    let name_bar = row()
        .w_full()
        .h(NAME_HEIGHT)
        .px(16.0)
        .pb(10.0)
        .gap(8.0)
        .items_center()
        .child(boxxy_gpa::icon_el(
            state.language.icon_name(),
            20.0,
            tok.popover_fg,
        ))
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .px(10.0)
                .py(7.0)
                .radius(kit.radius.md)
                .fill(tok.card_bg)
                .border(tok.border_width, name_border)
                .child(
                    text_input(&state.name, type_scale::BODY)
                        .key(NAME_KEY)
                        .label("Bookmark name")
                        .placeholder(
                            "Script name (e.g. deploy.sh or backup.py)...",
                            tok.card_fg.alpha(0.5),
                        )
                        .single_line()
                        .w_full()
                        .color(tok.card_fg)
                        .on_edit_opt(edit_access_opt(move |s: &mut S| {
                            name_access(s).map(|e| &mut e.name)
                        }))
                        .on_input_change(press(BookmarkEditorAction::Edited)),
                ),
        )
        .child(
            el().key("bm-editor-language")
                .px(10.0)
                .py(2.0)
                .radius(99.0)
                .fill(tok.popover_fg.alpha(0.08))
                .child(
                    text(state.language.badge_label())
                        .font(type_scale::em(0.82, 600.0))
                        .color(tok.popover_fg),
                ),
        )
        .child(
            generate::generate_button(state, kit)
                .on_press(press(BookmarkEditorAction::ToggleGenerator)),
        );

    let script_access = access.clone();
    let language = state.language;
    let colors = match &state.palette {
        Some(palette) if tok.is_dark => ScriptColors::from_palette(&palette.dark),
        Some(palette) => ScriptColors::from_palette(&palette.light),
        None => ScriptColors::from_theme(&tok),
    };
    let font_px = type_scale::px_from_pt(state.font_pt);
    let script = CodeEditor::new(&state.script)
        .key(SCRIPT_KEY)
        .label("Script")
        .plain()
        .height(script_height)
        .style(
            TextStyle::new(font_px, 400.0)
                .family(state.font)
                .lh((font_px * 1.4).round()),
        )
        .scroll_bar_styled(tok.overlay_scrollbar())
        .caret_color(colors.text)
        .highlight_spans(move |script| colors.spans(language, script))
        .highlight_key(format!("{language:?}{colors:?}"))
        .on_edit_opt(edit_access_opt(move |s: &mut S| {
            script_access(s).map(|e| &mut e.script)
        }))
        .on_change(press(BookmarkEditorAction::Edited))
        .build(&colors.kit(kit));

    let footer = row()
        .w_full()
        .h(FOOTER_HEIGHT)
        .px(16.0)
        .gap(10.0)
        .items_center()
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .shrink()
                .children(state.error.as_ref().map(|err| {
                    text(format!("Could not save: {err}"))
                        .key("bm-editor-error")
                        .role("alert")
                        .shrink()
                        .max_lines(2)
                        .font(type_scale::CAPTION)
                        .color(tok.destructive_text)
                })),
        )
        .child(
            TactileButton::new("bm-editor-cancel", "Cancel")
                .build(kit)
                .on_press(press(BookmarkEditorAction::Close)),
        )
        .child(
            TactileButton::new("bm-editor-save", "Save Bookmark")
                .tone(TactileTone::Suggested)
                .disabled(!state.can_save())
                .build(kit)
                .on_press(press(BookmarkEditorAction::Save)),
        );

    let dialog = col()
        .key("bm-editor")
        .size(width, height)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .clip_rounded(12.0)
        .child(title_bar)
        .child(name_bar)
        .child(separator())
        .child(
            el().w_full()
                .h(script_height)
                .fill(colors.background)
                .child(script),
        )
        .child(separator())
        .child(variables_bar(
            state,
            kit,
            press(BookmarkEditorAction::InsertVariable),
        ))
        .child(separator())
        .child(footer);

    let backdrop = |key: &str| {
        el().key(key.to_string())
            .absolute(0.0, 0.0)
            .size(window[0], window[1])
            .center()
    };
    // Workaround for https://github.com/anomalyco/rune/issues/11879: of two modals side by side,
    // Rune may take the lower one for the topmost, which leaves the discard question without keys
    // and clicks. A modal inside another is always above it, so the whole layer is the modal.
    // Once that is fixed, `role`, `label` and `modal_tx` can go back to `bm-editor`.
    let mut layers = el()
        .key("bm-editor-layer")
        .role("dialog")
        .label(title)
        .modal_tx(false, press(BookmarkEditorAction::Close))
        .absolute(0.0, 0.0)
        .size(window[0], window[1])
        .dialog_motion()
        .child(
            backdrop("bm-editor-backdrop")
                .dialog_scrim(&tok)
                .child(dialog),
        );
    if let Some(popover) = generate::generate_popover(state, kit, access, on_action.clone()) {
        layers = layers.child(popover);
    }
    if state.asking_discard {
        let question = discard_question(
            kit,
            press(BookmarkEditorAction::KeepEditing),
            press(BookmarkEditorAction::Discard),
        );
        layers = layers.child(
            backdrop("bm-discard-backdrop")
                .dialog_layer(&tok)
                .child(question),
        );
    }
    layers
}

fn variables_bar<S: 'static>(
    state: &BookmarkEditorState,
    kit: &Kit,
    on_insert: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let dim = tok.popover_fg.alpha(0.65);
    let hint = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(
            text("Template Variables:")
                .font(type_scale::CAPTION_HEADING)
                .color(tok.popover_fg),
        )
        .child(
            text(
                "Use {{{name}}} anywhere in your script to prompt for values before running (e.g. ssh {{{user}}}@{{{host}}}).",
            )
            .shrink()
            .truncate()
            .font(type_scale::CAPTION)
            .color(dim),
        );
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .gap(4.0)
        .justify_center()
        .child(hint);
    if !state.placeholders.is_empty() {
        let chips = state.placeholders.iter().map(|name| {
            el().key(format!("bm-variable-{name}"))
                .shrink()
                .min_w(0.0)
                .px(7.0)
                .py(1.0)
                .radius(6.0)
                .fill(tok.secondary_subtle)
                .border(1.0, tok.secondary_readable.alpha(0.28))
                .child(
                    text(format!("{{{{{{{name}}}}}}}"))
                        .shrink()
                        .truncate()
                        .font(type_scale::em(0.82, 600.0).mono())
                        .color(tok.secondary_readable),
                )
        });
        words = words.child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(
                    text("Detected inputs:")
                        .font(type_scale::CAPTION)
                        .color(dim),
                )
                .children(chips),
        );
    }
    row()
        .w_full()
        .h(VARIABLES_HEIGHT)
        .px(16.0)
        .gap(12.0)
        .items_center()
        .child(boxxy_gpa::icon_el(
            "boxxy-build-circle-symbolic",
            16.0,
            tok.accent,
        ))
        .child(words)
        .child(
            TactileButton::new("bm-editor-insert", "Insert {{{var}}}")
                .icon("boxxy-plus-symbolic")
                .compact_btn()
                .build(kit)
                .help("Insert a {{{variable}}} template placeholder at the cursor")
                .on_press(on_insert),
        )
}

fn discard_question<S: 'static>(
    kit: &Kit,
    on_keep: impl Fn(&mut S, &mut Tx) + Clone + 'static,
    on_discard: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    col()
        .key("bm-discard-card")
        .role("alertdialog")
        .label("Discard Unsaved Changes?")
        .modal_tx(false, on_keep.clone())
        .w(420.0)
        .px(18.0)
        .py(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(
            text("Discard Unsaved Changes?")
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            text("You have unsaved edits to this bookmark. Closing now will discard them.")
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.85)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .items_center()
                .child(
                    TactileButton::new("bm-discard-keep", "Keep Editing")
                        .build(kit)
                        .on_press(on_keep),
                )
                .child(
                    TactileButton::new("bm-discard-confirm", "Discard")
                        .tone(TactileTone::Destructive)
                        .build(kit)
                        .on_press(on_discard),
                ),
        )
}
