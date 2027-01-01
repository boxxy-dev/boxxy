//! The menu behind a sidebar row's `⋮`: its card, its items, and an item that opens a name field.

use std::rc::Rc;

use boxxy_themes::{BoxxyChrome, BoxxyTokens, Surface, boxxy_tokens, type_scale};
use rune::{Anim, Color, El, HasPopup, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::Kit;

use crate::tactile::{TactileButton, TactileTone};

const MENU_WIDTH: f32 = 280.0;

type EditAccess<S> = Rc<dyn for<'s> Fn(&'s mut S) -> &'s mut TextEdit>;

/// A text field whose [`TextEdit`] the app owns.
pub struct EditField<'a, S> {
    pub edit: &'a TextEdit,
    pub access: EditAccess<S>,
}

impl<S> Clone for EditField<'_, S> {
    fn clone(&self) -> Self {
        Self {
            edit: self.edit,
            access: self.access.clone(),
        }
    }
}

impl<'a, S: 'static> EditField<'a, S> {
    pub fn new(
        edit: &'a TextEdit,
        access: impl for<'s> Fn(&'s mut S) -> &'s mut TextEdit + 'static,
    ) -> Self {
        Self {
            edit,
            access: Rc::new(access),
        }
    }
}

/// What a menu item starts with.
pub enum MenuLead<'a> {
    /// Just the label.
    None,
    Icon(&'a str),
    Picture(El),
}

/// The menu's empty card. The caller adds the items and anchors it.
#[must_use]
pub fn item_menu(key: &str, label: &str, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    col()
        .key(key.to_string())
        .role("menu")
        .label(label)
        .w(MENU_WIDTH)
        .px(6.0)
        .py(6.0)
        .gap(2.0)
        .radius(kit.radius.md)
        .surface(&tok, Surface::Popup)
}

/// Shows `part` of a row at the opacity `rest`, or `hovered` while the pointer is on the row or its
/// menu is open.
#[must_use]
pub fn row_reveal(part: El, menu_open: bool, rest: f32, hovered: f32) -> El {
    if menu_open {
        // The menu takes the pointer from the row, so a fade would start over from `rest`.
        part.group_opacity(hovered, hovered)
            .opacity_motion(Anim::INSTANT)
    } else {
        part.group_opacity(rest, hovered)
    }
}

/// The `⋮` of a row, in `color` until the pointer is on it. Without what a press does.
#[must_use]
pub fn row_menu_button(
    key: String,
    label: &str,
    menu_open: bool,
    color: Color,
    tok: &BoxxyTokens,
) -> El {
    let circle = el()
        .absolute(0.0, 0.0)
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(tok.window_bg);
    let mut icon = boxxy_gpa::icon_el(
        "boxxy-view-more-symbolic",
        16.0,
        if menu_open { tok.window_fg } else { color },
    )
    .group_color(tok.window_fg);
    if menu_open {
        icon = icon.text_color_motion(Anim::INSTANT);
    }
    el().key(key)
        .role("button")
        .label(label)
        .has_popup(HasPopup::Menu)
        .expanded(menu_open)
        .focusable(true)
        .press_on_return()
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .hover_group()
        // Not a hover fill, which would fade when the menu takes the pointer.
        .child(row_reveal(circle, menu_open, 0.0, 1.0))
        .child(icon)
}

#[must_use]
pub fn menu_item(
    key: &str,
    lead: MenuLead<'_>,
    label: &str,
    color: Color,
    tok: &BoxxyTokens,
) -> El {
    row()
        .key(key.to_string())
        .role("menuitem")
        .label(label)
        .focusable(true)
        .press_on_return()
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .hover_group()
        .hover_fill(tok.surface_hover)
        .children(match lead {
            MenuLead::None => None,
            MenuLead::Icon(name) => {
                Some(boxxy_gpa::icon_el(name, 16.0, color).group_color(tok.hover_fg))
            }
            MenuLead::Picture(picture) => Some(picture),
        })
        .child(
            text(label)
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(color)
                .group_color(tok.hover_fg),
        )
}

/// Names one rename item and the field under it. Keys start with `prefix`.
#[derive(Clone, Copy, Debug)]
pub struct RenameLabels<'a> {
    pub prefix: &'a str,
    pub item: &'a str,
    pub field: &'a str,
}

/// The item that shows and hides the name field, which starts with `current` selected.
pub fn rename_item<S: 'static>(
    labels: RenameLabels<'_>,
    current: &str,
    renaming: bool,
    field: &EditField<'_, S>,
    tok: &BoxxyTokens,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let (access, name) = (field.access.clone(), current.to_string());
    let field_key = format!("{}-rename-field", labels.prefix);
    menu_item(
        &format!("{}-menu-rename", labels.prefix),
        MenuLead::Icon("boxxy-document-edit-symbolic"),
        labels.item,
        tok.popover_fg,
        tok,
    )
    .expanded(renaming)
    .on_press(move |s: &mut S, tx: &mut Tx| {
        let mut edit = TextEdit::new(name.clone());
        edit.set_selection(0, name.len());
        *access(s) = edit;
        on_toggle(s, tx);
        if !renaming {
            tx.focus(field_key.clone(), true);
        }
    })
}

/// The name field and its save button. `on_save` gets the trimmed name, which may be empty.
pub fn rename_row<S: 'static>(
    labels: RenameLabels<'_>,
    field: &EditField<'_, S>,
    kit: &Kit,
    on_save: impl Fn(&mut S, String, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let save = {
        let access = field.access.clone();
        move |s: &mut S, tx: &mut Tx| {
            let name = access(s).text.trim().to_string();
            on_save(s, name, tx);
        }
    };
    let access = field.access.clone();
    let border = tok.field_border(field.edit.focused);
    row()
        .w_full()
        .px(4.0)
        .pt(2.0)
        .pb(4.0)
        .gap(6.0)
        .items_center()
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .px(10.0)
                .py(6.0)
                .radius(kit.radius.md)
                .fill(tok.field(tok.card_bg, tok.popover_bg))
                .border(tok.border_width, border)
                .child(
                    text_input(field.edit, type_scale::BODY)
                        .key(format!("{}-rename-field", labels.prefix))
                        .label(labels.field)
                        .placeholder(labels.field, tok.card_fg.alpha(0.5))
                        .single_line()
                        .w_full()
                        .color(tok.card_fg)
                        .autofocus()
                        .on_edit(rune::edit_access(move |s: &mut S| access(s)))
                        .on_submit(save.clone()),
                ),
        )
        .child(
            TactileButton::header_icon(
                format!("{}-rename-save", labels.prefix),
                "boxxy-object-select-symbolic",
                "Save Name",
            )
            .tone(TactileTone::Suggested)
            .build(kit)
            .help("Save Name")
            .on_press(save),
        )
}
