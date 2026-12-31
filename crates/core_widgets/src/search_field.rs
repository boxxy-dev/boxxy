//! The search field above a list in the sidebar.

use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, Key, TextEdit, Tx, el, row};
use rune_kit::{Kit, TextInput};

use crate::EditField;

/// What one search field is called and which list it searches.
#[derive(Clone, Copy, Debug)]
pub struct SearchLabels<'a> {
    /// The key of the field. The bar and the clear button add `-bar` and `-clear`.
    pub key: &'a str,
    pub placeholder: &'a str,
    pub label: &'a str,
    /// The list that goes back to its top with every new text.
    pub scroll_key: &'static str,
}

/// The field with its icon and, once it has text, a clear button. Escape clears it, and lets go of
/// the keyboard when it is empty.
pub fn search_field<S: 'static>(
    labels: SearchLabels<'_>,
    field: &EditField<'_, S>,
    kit: &Kit,
    on_search: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let scroll_key = labels.scroll_key;
    let clear = {
        let (access, on_search) = (field.access.clone(), on_search.clone());
        move |s: &mut S, tx: &mut Tx| {
            let edit = access(s);
            let focused = edit.focused;
            *edit = TextEdit::new("");
            edit.focused = focused;
            on_search(s, String::new(), tx);
        }
    };
    let (access, read, peek) = (
        field.access.clone(),
        field.access.clone(),
        field.access.clone(),
    );
    let on_escape = clear.clone();
    let input = TextInput::new(field.edit)
        .plain()
        .width(None)
        .height(24.0)
        .text_style(type_scale::BODY.lh(20.0))
        .placeholder(labels.placeholder)
        .label(labels.label)
        .on_edit(move |s: &mut S| access(s))
        .on_change(move |s: &mut S, tx| {
            let query = read(s).text.clone();
            on_search(s, query, tx);
            tx.scroll_to(scroll_key, 0.0, 0.0);
        })
        .on_key_preview(move |s: &mut S, ev, tx| {
            let edit = peek(s);
            if ev.key != Key::Escape || edit.is_composing() {
                return false;
            }
            if edit.text.is_empty() {
                tx.blur();
            } else {
                on_escape(s, tx);
            }
            true
        })
        .build(kit)
        .key(labels.key.to_string())
        .grow(1.0)
        .min_w(0.0);
    let mut bar = row()
        .key(format!("{}-bar", labels.key))
        .w_full()
        .min_h(32.0)
        // The field adds its own space before the text.
        .px(9.0)
        .items_center()
        .radius(kit.radius.md)
        .fill(tok.field(tok.card_bg, tok.sidebar_bg))
        .border(tok.border_width, tok.field_border(field.edit.focused))
        .box_shadow(tok.shadow_entry)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-find-symbolic",
            13.5,
            tok.card_fg.alpha(0.68),
        ))
        .child(input);
    if !field.edit.text.is_empty() {
        bar = bar.child(
            el().key(format!("{}-clear", labels.key))
                .role("button")
                .label("Clear search")
                .focusable(true)
                .press_on_return()
                .size(20.0, 20.0)
                .hit_slop(4.0)
                .center()
                .radius(10.0)
                .hover_fill(tok.window_bg)
                .on_press(clear)
                .child(boxxy_gpa::icon_el(
                    "boxxy-entry-clear-symbolic",
                    11.5,
                    tok.card_fg.alpha(0.75),
                )),
        );
    }
    bar
}
