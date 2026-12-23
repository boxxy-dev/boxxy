//! Libadwaita `AdwEntryRow` & `AdwPasswordEntryRow` parity rows ([`BoxedEntryRow`] and
//! [`BoxedPasswordRow`]) for embedding inside [`crate::BoxedList`].
//!
//! Features a stacked caption label above a borderless [`rune_kit::TextInput`] (`.plain()`),
//! aligned pixel-for-pixel (`14.0 pt` left inset) with [`crate::BoxedRow`], plus compact trailing
//! Edit `✎` (focuses input), Reveal `👁` toggle (`BoxedPasswordRow`), and optional destructive
//! Trash `🗑` action buttons, `Enter` commit, and `Escape` blur/cancel.

#![forbid(unsafe_code)]

use std::rc::Rc;

use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Anim, Color, El, Key, KeyEvent, TextEdit, Tx, TxHandler, col, el, icon, row, text};
use rune_kit::{Kit, State, TextInput};

/// Convenient bundle for a [`BoxedPasswordRow`] field (`TextEdit` + reveal toggle state).
#[derive(Clone, Debug, Default)]
pub struct PasswordFieldState {
    pub edit: TextEdit,
    pub revealed: bool,
}

impl PasswordFieldState {
    #[must_use]
    pub fn new(initial: impl Into<String>) -> Self {
        Self {
            edit: TextEdit::new(initial.into()),
            revealed: false,
        }
    }

    pub const fn toggle_revealed(&mut self) {
        self.revealed = !self.revealed;
    }
}

fn build_row_icon_btn<S: 'static>(
    key: String,
    a11y_label: &str,
    icon_el: El,
    hover_fill: Color,
    press_fill: Color,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut btn = el()
        .key(key)
        .role("button")
        .label(a11y_label.to_string())
        .focusable(!disabled)
        .size(28.0, 28.0)
        .center()
        .radius(6.0)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .press_motion(Anim::INSTANT, Anim::INSTANT)
        .child(icon_el);

    if disabled {
        btn = btn.opacity(0.45);
    } else {
        btn = btn
            .hover_fill(hover_fill)
            .press_fill(press_fill)
            .on_press(TxHandler::new(on_press));
    }
    btn
}

/// Inline editable entry row (`AdwEntryRow` parity) for use inside a [`crate::BoxedList`].
pub struct BoxedEntryRow<S: 'static> {
    key: String,
    title: String,
    placeholder: String,
    input: TextInput,
    focused: bool,
    is_empty: bool,
    mono: bool,
    read_only: bool,
    disabled: bool,
    invalid: bool,
    show_edit_btn: bool,
    on_edit_click: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    on_commit: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    on_cancel: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    on_delete: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    delete_label: String,
    extra_trailing: Option<El>,
}

impl<S: 'static> BoxedEntryRow<S> {
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        edit: &TextEdit,
        on_edit: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        let title_str = title.into();
        let input = TextInput::new(edit)
            .plain()
            .width(None)
            .height(22.0)
            .label(title_str.clone())
            .on_edit(on_edit);
        Self {
            key: key.into(),
            title: title_str,
            placeholder: String::new(),
            input,
            focused: edit.focused,
            is_empty: edit.text.is_empty(),
            mono: false,
            read_only: false,
            disabled: false,
            invalid: false,
            show_edit_btn: true,
            on_edit_click: None,
            on_commit: None,
            on_cancel: None,
            on_delete: None,
            delete_label: "Remove".to_string(),
            extra_trailing: None,
        }
    }

    /// Variant backed by a fallible [`TextInput::on_edit_opt`] lens for dynamic map/list rows.
    #[must_use]
    pub fn new_opt(
        key: impl Into<String>,
        title: impl Into<String>,
        edit: &TextEdit,
        on_edit: impl for<'a> Fn(&'a mut S) -> Option<&'a mut TextEdit> + 'static,
    ) -> Self {
        let title_str = title.into();
        let input = TextInput::new(edit)
            .plain()
            .width(None)
            .height(22.0)
            .label(title_str.clone())
            .on_edit_opt(on_edit);
        Self {
            key: key.into(),
            title: title_str,
            placeholder: String::new(),
            input,
            focused: edit.focused,
            is_empty: edit.text.is_empty(),
            mono: false,
            read_only: false,
            disabled: false,
            invalid: false,
            show_edit_btn: true,
            on_edit_click: None,
            on_commit: None,
            on_cancel: None,
            on_delete: None,
            delete_label: "Remove".to_string(),
            extra_trailing: None,
        }
    }

    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    #[must_use]
    pub const fn mono(mut self, mono: bool) -> Self {
        self.mono = mono;
        self
    }

    #[must_use]
    pub const fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub const fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    #[must_use]
    pub const fn show_edit_button(mut self, show: bool) -> Self {
        self.show_edit_btn = show;
        self
    }

    #[must_use]
    pub fn on_edit_button(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_edit_click = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn on_change(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.input = self.input.on_change(f);
        self
    }

    #[must_use]
    pub fn on_commit(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn on_cancel(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn on_delete(
        mut self,
        label: impl Into<String>,
        f: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.delete_label = label.into();
        self.on_delete = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn trailing(mut self, trailing: El) -> Self {
        self.extra_trailing = Some(trailing);
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let field_key = format!("{}-field", self.key);
        let caption_color = if self.invalid && !self.disabled {
            tok.destructive_text
        } else if self.focused && !self.disabled {
            tok.accent
        } else {
            tok.card_fg.alpha(0.68)
        };

        let collapsed = !self.focused && self.is_empty;
        let effective_placeholder = if collapsed {
            String::new()
        } else {
            self.placeholder
        };

        let mut input = self
            .input
            .placeholder(effective_placeholder)
            .read_only(self.read_only)
            .invalid(self.invalid);
        if collapsed {
            input = input.height(40.0);
        }
        if self.disabled {
            input = input.state(State::Disabled);
        }
        if self.mono {
            input = input.text_style(type_scale::BODY.mono());
        }
        if let Some(commit_cb) = self.on_commit {
            input = input.on_submit(move |s: &mut S, tx: &mut Tx| {
                commit_cb(s, tx);
            });
        }
        let cancel_cb = self.on_cancel;
        input = input.on_key_preview(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                if let Some(ref cb) = cancel_cb {
                    cb(s, tx);
                }
                tx.blur();
                return true;
            }
            false
        });

        // `.pl(6.0)` on outer row + `.pl(8.0)` on caption aligns both caption and TextInput's
        // internal 8 pt plain inset to exact `14.0 pt`, matching `BoxedRow`.
        // When `!focused && is_empty`, collapse to a single vertically centered body-sized label
        // (`AdwEntryRow` parity) with the transparent `TextInput` pinned across `left` so clicking
        // anywhere on the row (or pressing `✎`) focuses it seamlessly.
        let left = if collapsed {
            let title_color = if self.invalid && !self.disabled {
                tok.destructive_text
            } else {
                tok.card_fg.alpha(0.85)
            };
            col()
                .grow(1.0)
                .min_w(0.0)
                .min_h(40.0)
                .justify_center()
                .instant_changes()
                .child(
                    row().pl(8.0).items_center().a11y_hidden().child(
                        text(self.title.as_str())
                            .shrink()
                            .truncate()
                            .font(type_scale::BODY)
                            .color(title_color),
                    ),
                )
                .child(
                    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .child(input.build(kit).key(field_key.clone())),
                )
        } else {
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .instant_changes()
                .child(
                    row().pl(8.0).a11y_hidden().child(
                        text(self.title.as_str())
                            .shrink()
                            .truncate()
                            .font(type_scale::SUBTITLE)
                            .color(caption_color),
                    ),
                )
                .child(input.build(kit).key(field_key.clone()))
        };

        let mut actions = row().items_center().gap(4.0);
        if let Some(extra) = self.extra_trailing {
            actions = actions.child(extra);
        }
        if self.show_edit_btn {
            let focus_target = field_key;
            let edit_hook = self.on_edit_click;
            let edit_ic = boxxy_gpa::icon_el(
                "boxxy-document-edit-symbolic",
                14.0,
                tok.card_fg.alpha(0.82),
            );
            actions = actions.child(build_row_icon_btn(
                format!("{}-edit", self.key),
                "Edit",
                edit_ic,
                tok.surface_hover,
                tok.accent,
                self.disabled,
                move |s: &mut S, tx: &mut Tx| {
                    if let Some(ref cb) = edit_hook {
                        cb(s, tx);
                    }
                    tx.focus(focus_target.clone(), true);
                },
            ));
        }
        if let Some(del_cb) = self.on_delete {
            let del_ic =
                boxxy_gpa::icon_el("boxxy-user-trash-symbolic", 14.5, tok.destructive_text);
            actions = actions.child(build_row_icon_btn(
                format!("{}-delete", self.key),
                &self.delete_label,
                del_ic,
                tok.destructive_bg.alpha(0.18),
                tok.destructive_bg.alpha(0.30),
                self.disabled,
                move |s: &mut S, tx: &mut Tx| {
                    del_cb(s, tx);
                },
            ));
        }

        row()
            .key(self.key)
            .w_full()
            .min_h(54.0)
            .pl(6.0)
            .pr(10.0)
            .py(7.0)
            .gap(8.0)
            .items_center()
            .justify_between()
            .fill(Color::TRANSPARENT)
            .child(left)
            .child(actions)
    }
}

/// Masked password / API key row (`AdwPasswordEntryRow` parity) with Edit `✎`, Reveal `👁`,
/// and optional destructive Trash `🗑` action buttons for use inside a [`crate::BoxedList`].
pub struct BoxedPasswordRow<S: 'static> {
    key: String,
    title: String,
    placeholder: String,
    input: TextInput,
    focused: bool,
    is_empty: bool,
    revealed: bool,
    read_only: bool,
    disabled: bool,
    invalid: bool,
    show_edit_btn: bool,
    on_toggle_reveal: Rc<dyn Fn(&mut S, &mut Tx)>,
    on_edit_click: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    on_commit: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    on_cancel: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    on_delete: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
    delete_label: String,
}

impl<S: 'static> BoxedPasswordRow<S> {
    /// Creates a [`BoxedPasswordRow`] bound directly to a [`PasswordFieldState`] lens.
    #[must_use]
    pub fn from_state(
        key: impl Into<String>,
        title: impl Into<String>,
        state: &PasswordFieldState,
        access: impl for<'a> Fn(&'a mut S) -> &'a mut PasswordFieldState + Clone + 'static,
    ) -> Self {
        let edit_access = access.clone();
        let reveal_access = access;
        Self::new(
            key,
            title,
            &state.edit,
            state.revealed,
            move |s: &mut S| &mut edit_access(s).edit,
            move |s: &mut S, _tx: &mut Tx| reveal_access(s).toggle_revealed(),
        )
    }

    /// Creates a [`BoxedPasswordRow`] from explicit `edit`, `revealed` flag, edit lens, and
    /// reveal-toggle handler.
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        edit: &TextEdit,
        revealed: bool,
        on_edit: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
        on_toggle_reveal: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        let title_str = title.into();
        let input = TextInput::new(edit)
            .plain()
            .secure()
            .revealed(revealed)
            .width(None)
            .height(22.0)
            .label(title_str.clone())
            .on_edit(on_edit);
        Self {
            key: key.into(),
            title: title_str,
            placeholder: String::new(),
            input,
            focused: edit.focused,
            is_empty: edit.text.is_empty(),
            revealed,
            read_only: false,
            disabled: false,
            invalid: false,
            show_edit_btn: true,
            on_toggle_reveal: Rc::new(on_toggle_reveal),
            on_edit_click: None,
            on_commit: None,
            on_cancel: None,
            on_delete: None,
            delete_label: "Remove".to_string(),
        }
    }

    /// Variant backed by a fallible [`TextInput::on_edit_opt`] lens for dynamic map/list rows.
    #[must_use]
    pub fn new_opt(
        key: impl Into<String>,
        title: impl Into<String>,
        edit: &TextEdit,
        revealed: bool,
        on_edit: impl for<'a> Fn(&'a mut S) -> Option<&'a mut TextEdit> + 'static,
        on_toggle_reveal: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        let title_str = title.into();
        let input = TextInput::new(edit)
            .plain()
            .secure()
            .revealed(revealed)
            .width(None)
            .height(22.0)
            .label(title_str.clone())
            .on_edit_opt(on_edit);
        Self {
            key: key.into(),
            title: title_str,
            placeholder: String::new(),
            input,
            focused: edit.focused,
            is_empty: edit.text.is_empty(),
            revealed,
            read_only: false,
            disabled: false,
            invalid: false,
            show_edit_btn: true,
            on_toggle_reveal: Rc::new(on_toggle_reveal),
            on_edit_click: None,
            on_commit: None,
            on_cancel: None,
            on_delete: None,
            delete_label: "Remove".to_string(),
        }
    }

    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    #[must_use]
    pub const fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub const fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    #[must_use]
    pub const fn show_edit_button(mut self, show: bool) -> Self {
        self.show_edit_btn = show;
        self
    }

    #[must_use]
    pub fn on_edit_button(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_edit_click = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn on_change(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.input = self.input.on_change(f);
        self
    }

    #[must_use]
    pub fn on_commit(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn on_cancel(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn on_delete(
        mut self,
        label: impl Into<String>,
        f: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.delete_label = label.into();
        self.on_delete = Some(Rc::new(f));
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let field_key = format!("{}-field", self.key);
        let caption_color = if self.invalid && !self.disabled {
            tok.destructive_text
        } else if self.focused && !self.disabled {
            tok.accent
        } else {
            tok.card_fg.alpha(0.68)
        };

        let collapsed = !self.focused && self.is_empty;
        let effective_placeholder = if collapsed {
            String::new()
        } else {
            self.placeholder
        };

        let mut input = self
            .input
            .placeholder(effective_placeholder)
            .read_only(self.read_only)
            .invalid(self.invalid);
        if collapsed {
            input = input.height(40.0);
        }
        if self.disabled {
            input = input.state(State::Disabled);
        }
        if self.revealed {
            input = input.text_style(type_scale::BODY.mono());
        }
        if let Some(commit_cb) = self.on_commit {
            input = input.on_submit(move |s: &mut S, tx: &mut Tx| {
                commit_cb(s, tx);
            });
        }
        let cancel_cb = self.on_cancel;
        input = input.on_key_preview(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                if let Some(ref cb) = cancel_cb {
                    cb(s, tx);
                }
                tx.blur();
                return true;
            }
            false
        });

        let left = if collapsed {
            let title_color = if self.invalid && !self.disabled {
                tok.destructive_text
            } else {
                tok.card_fg.alpha(0.85)
            };
            col()
                .grow(1.0)
                .min_w(0.0)
                .min_h(40.0)
                .justify_center()
                .instant_changes()
                .child(
                    row().pl(8.0).items_center().a11y_hidden().child(
                        text(self.title.as_str())
                            .shrink()
                            .truncate()
                            .font(type_scale::BODY)
                            .color(title_color),
                    ),
                )
                .child(
                    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .child(input.build(kit).key(field_key.clone())),
                )
        } else {
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .instant_changes()
                .child(
                    row().pl(8.0).a11y_hidden().child(
                        text(self.title.as_str())
                            .shrink()
                            .truncate()
                            .font(type_scale::SUBTITLE)
                            .color(caption_color),
                    ),
                )
                .child(input.build(kit).key(field_key.clone()))
        };

        let mut actions = row().items_center().gap(4.0);
        if self.show_edit_btn {
            let focus_target = field_key;
            let edit_hook = self.on_edit_click;
            let edit_ic = boxxy_gpa::icon_el(
                "boxxy-document-edit-symbolic",
                14.0,
                tok.card_fg.alpha(0.82),
            );
            actions = actions.child(build_row_icon_btn(
                format!("{}-edit", self.key),
                "Edit",
                edit_ic,
                tok.surface_hover,
                tok.accent,
                self.disabled,
                move |s: &mut S, tx: &mut Tx| {
                    if let Some(ref cb) = edit_hook {
                        cb(s, tx);
                    }
                    tx.focus(focus_target.clone(), true);
                },
            ));
        }

        let eye_glyph = if self.revealed {
            kit.glyph.eye_off
        } else {
            kit.glyph.eye
        };
        let eye_label = if self.revealed {
            "Hide secret"
        } else {
            "Reveal secret"
        };
        let reveal_cb = self.on_toggle_reveal;
        actions = actions.child(build_row_icon_btn(
            format!("{}-reveal", self.key),
            eye_label,
            icon(eye_glyph, 15.0).color(tok.card_fg.alpha(0.85)),
            tok.surface_hover,
            tok.accent,
            self.disabled,
            move |s: &mut S, tx: &mut Tx| {
                reveal_cb(s, tx);
            },
        ));

        if let Some(del_cb) = self.on_delete {
            let del_ic =
                boxxy_gpa::icon_el("boxxy-user-trash-symbolic", 14.5, tok.destructive_text);
            actions = actions.child(build_row_icon_btn(
                format!("{}-delete", self.key),
                &self.delete_label,
                del_ic,
                tok.destructive_bg.alpha(0.18),
                tok.destructive_bg.alpha(0.30),
                self.disabled,
                move |s: &mut S, tx: &mut Tx| {
                    del_cb(s, tx);
                },
            ));
        }

        row()
            .key(self.key)
            .w_full()
            .min_h(54.0)
            .pl(6.0)
            .pr(10.0)
            .py(7.0)
            .gap(8.0)
            .items_center()
            .justify_between()
            .fill(Color::TRANSPARENT)
            .child(left)
            .child(actions)
    }
}
