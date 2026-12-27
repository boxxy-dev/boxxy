//! The menu of a tab: closing and moving it, its title and its color. Opened with a right-click
//! on the tab, in the strip or in the Tabs Overview.

#![forbid(unsafe_code)]

use boxxy_core_widgets::{EditField, MenuLead, item_menu, menu_item};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Align, Anim, Color, El, Side, TextEdit, Tx, col, el, row, text_input};
use rune_kit::{ColorPicker, Hsv, Kit};

use crate::shell::WindowTab;
use crate::tab_bar::TabBarAction;

const SWATCH_SIZE: f32 = 36.0;
const DOT_SIZE: f32 = 28.0;
const SWATCH_GAP: f32 = 8.0;
const SWATCHES_PER_ROW: usize = 6;
const TITLE_FIELD: &str = "tab-menu-title";

/// The color of a tab's dot: one of the nine tags, or any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabColor {
    Blue,
    Teal,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Purple,
    Slate,
    Custom([u8; 3]),
}

impl TabColor {
    /// The tags, without custom colors.
    pub const ALL: [Self; 9] = [
        Self::Blue,
        Self::Teal,
        Self::Green,
        Self::Yellow,
        Self::Orange,
        Self::Red,
        Self::Pink,
        Self::Purple,
        Self::Slate,
    ];

    #[must_use]
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Self::Blue => [0x35, 0x84, 0xe4],
            Self::Teal => [0x21, 0x90, 0xa4],
            Self::Green => [0x3a, 0x94, 0x4a],
            Self::Yellow => [0xc8, 0x88, 0x00],
            Self::Orange => [0xed, 0x5b, 0x00],
            Self::Red => [0xe6, 0x2d, 0x42],
            Self::Pink => [0xd5, 0x61, 0x99],
            Self::Purple => [0x91, 0x41, 0xac],
            Self::Slate => [0x6f, 0x83, 0x96],
            Self::Custom(rgb) => rgb,
        }
    }

    #[must_use]
    pub fn hex(self) -> String {
        let [r, g, b] = self.rgb();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Blue => "Blue",
            Self::Teal => "Teal",
            Self::Green => "Green",
            Self::Yellow => "Yellow",
            Self::Orange => "Orange",
            Self::Red => "Red",
            Self::Pink => "Pink",
            Self::Purple => "Purple",
            Self::Slate => "Slate",
            Self::Custom(_) => "Custom",
        }
    }
}

/// Where the tab was that the menu was opened on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabMenuPlace {
    #[default]
    Strip,
    Overview,
}

#[derive(Clone, Debug, Default)]
pub struct TabContextMenuState {
    pub open_tab_id: Option<String>,
    pub place: TabMenuPlace,
    /// The color in the picker, while it shows.
    pub picking: Option<Hsv>,
}

impl TabContextMenuState {
    pub fn open(&mut self, tab_id: String, place: TabMenuPlace) {
        *self = Self {
            open_tab_id: Some(tab_id),
            place,
            picking: None,
        };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Shows the picker, starting with the color the tab has, or hides it.
    pub fn toggle_picker(&mut self, current: Option<TabColor>) {
        let start = current.unwrap_or(TabColor::Blue).rgb();
        self.picking = match self.picking {
            Some(_) => None,
            None => Some(Hsv::from_srgb8(start)),
        };
    }
}

/// The open menu for `tab`. Belongs at the window's root, so that nothing clips it.
pub fn tab_context_menu_view<S, F>(
    menu: &TabContextMenuState,
    tab: &WindowTab,
    tab_count: usize,
    title: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, TabBarAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let id = || tab.meta.id.clone();
    let press = |action: TabBarAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    let item = |key, label, action, enabled: bool| {
        let item = menu_item(key, MenuLead::None, label, tok.popover_fg, &tok);
        if enabled {
            item.on_press(press(action))
        } else {
            item.disabled(true).opacity(0.45)
        }
    };
    let has_others = tab_count > 1;
    let mut list = item_menu("tab-menu", "Tab Options", kit)
        .child(item(
            "tab-menu-close",
            "Close Tab",
            TabBarAction::CloseTab(id()),
            true,
        ))
        .child(item(
            "tab-menu-close-others",
            "Close Other Tabs",
            TabBarAction::CloseOtherTabs(id()),
            has_others,
        ))
        .child(item(
            "tab-menu-new-window",
            "Move to New Window",
            TabBarAction::MoveTabToNewWindow(id()),
            has_others && !tab.meta.pinned,
        ));

    if !tab.is_non_terminal {
        if let Some(field) = title {
            list = list.child(title_row(tab, field, kit, &on_action));
        }
        list = list
            .child(
                el().w_full()
                    .h(tok.thin_border)
                    .my(4.0)
                    .fill(tok.ink_border.alpha(0.35)),
            )
            .child(swatches(tab, menu.picking.is_some(), &tok, &on_action));
        if let Some(hsv) = menu.picking {
            let (on_pick, tab_id) = (on_action.clone(), id());
            list = list.child(
                col().w_full().px(4.0).pt(6.0).pb(4.0).child(
                    ColorPicker::new(hsv)
                        .label("Custom Tab Color")
                        .size(256.0, 120.0)
                        .on_change(move |s: &mut S, hsv, tx: &mut Tx| {
                            on_pick(s, TabBarAction::PickTabColor(tab_id.clone(), hsv), tx);
                        })
                        .build(kit)
                        .key("tab-menu-picker"),
                ),
            );
        }
    }

    let anchor = match menu.place {
        TabMenuPlace::Strip => format!("tab-{}", tab.meta.id),
        TabMenuPlace::Overview => format!("ov-card-hdr-{}", tab.meta.id),
    };
    list.anchored_fit(anchor, Side::Bottom, Align::Center, 4.0)
        .modal_tx(true, press(TabBarAction::DismissContextMenu))
}

/// The field for a title of one's own. Enter saves it, and an empty one gives the automatic
/// title back.
fn title_row<S, F>(tab: &WindowTab, field: &EditField<'_, S>, kit: &Kit, on_action: &F) -> El
where
    S: 'static,
    F: Fn(&mut S, TabBarAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let border = tok.field_border(field.edit.focused);
    let save = {
        let (access, on_action, id) =
            (field.access.clone(), on_action.clone(), tab.meta.id.clone());
        move |s: &mut S, tx: &mut Tx| {
            let title = access(s).text.trim().to_string();
            let title = (!title.is_empty()).then_some(title);
            on_action(s, TabBarAction::RenameTab(id.clone(), title), tx);
            on_action(s, TabBarAction::DismissContextMenu, tx);
        }
    };
    let access = field.access.clone();
    let mut shell = row()
        .key("tab-menu-title-shell")
        .w_full()
        .h(34.0)
        .pl(10.0)
        .pr(5.0)
        .gap(4.0)
        .items_center()
        .radius(kit.radius.md)
        .fill(tok.field(tok.card_bg, tok.popover_bg))
        .border(tok.border_width, border)
        .child(
            text_input(field.edit, type_scale::BODY)
                .key(TITLE_FIELD)
                .label("Tab Title")
                .placeholder("Set Title", tok.card_fg.alpha(0.5))
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(tok.card_fg)
                .on_edit(rune::edit_access(move |s: &mut S| access(s)))
                .on_submit(save),
        );
    if let Some(cwd) = tab.cwd() {
        shell = shell.help(cwd.to_string());
    }
    if !field.edit.text.is_empty() || tab.meta.custom_title.is_some() {
        let (access, on_clear, id) = (field.access.clone(), on_action.clone(), tab.meta.id.clone());
        shell = shell.child(
            el().key("tab-menu-title-clear")
                .role("button")
                .label("Clear Title")
                .focusable(true)
                .press_on_return()
                .size(22.0, 22.0)
                .hit_slop(3.0)
                .center()
                .radius(11.0)
                .hover_fill(tok.surface_hover)
                .hover_group()
                .hover_motion(Anim::INSTANT, Anim::INSTANT)
                .child(
                    boxxy_gpa::icon_el("boxxy-edit-clear-symbolic", 14.0, tok.card_fg)
                        .group_color(tok.hover_fg),
                )
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    *access(s) = TextEdit::new("");
                    on_clear(s, TabBarAction::RenameTab(id.clone(), None), tx);
                    tx.focus(TITLE_FIELD, false);
                }),
        );
    }
    el().w_full().px(4.0).pt(4.0).child(shell)
}

/// No color, the tags, and the button for any other color.
fn swatches<S, F>(tab: &WindowTab, picking: bool, tok: &BoxxyTokens, on_action: &F) -> El
where
    S: 'static,
    F: Fn(&mut S, TabBarAction, &mut Tx) + Clone + 'static,
{
    let current = tab.meta.color;
    let dot = |color: Option<Color>| {
        el().size(DOT_SIZE, DOT_SIZE)
            .center()
            .radius(DOT_SIZE * 0.5)
            .fill(color.unwrap_or_else(|| tok.popover_fg.alpha(0.12)))
            .border(tok.border_width, tok.ink_border)
    };
    let swatch = |key: String, label: &str, selected: bool, dot: El, action: TabBarAction| {
        let on_action = on_action.clone();
        el().key(key)
            .role("button")
            .label(label)
            .help(label)
            .checked(selected)
            .focusable(true)
            .press_on_return()
            .size(SWATCH_SIZE, SWATCH_SIZE)
            .center()
            .radius(SWATCH_SIZE * 0.5)
            .border(
                2.0,
                if selected {
                    tok.popover_fg
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover_border(tok.popover_fg.alpha(if selected { 1.0 } else { 0.5 }))
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx))
            .child(dot)
    };
    let set = |color| TabBarAction::SetTabColor(tab.meta.id.clone(), color);
    let glyph = |name| boxxy_gpa::icon_el(name, 16.0, tok.popover_fg);

    let mut all = vec![swatch(
        "tab-menu-color-none".to_string(),
        "No Color",
        current.is_none(),
        dot(None).child(glyph("boxxy-cross-small-symbolic")),
        set(None),
    )];
    all.extend(TabColor::ALL.map(|color| {
        swatch(
            format!("tab-menu-color-{}", color.name()),
            color.name(),
            current == Some(color),
            dot(Some(parse_rune_color(&color.hex(), tok.accent))),
            set(Some(color)),
        )
    }));
    let custom = match current {
        Some(color @ TabColor::Custom(_)) => dot(Some(parse_rune_color(&color.hex(), tok.accent))),
        _ => dot(None).child(glyph("boxxy-plus-symbolic")),
    };
    all.push(
        swatch(
            "tab-menu-color-custom".to_string(),
            "Custom Color",
            matches!(current, Some(TabColor::Custom(_))),
            custom,
            TabBarAction::ToggleColorPicker,
        )
        .expanded(picking),
    );

    let mut rows = col().key("tab-menu-colors").px(4.0).py(2.0).gap(4.0);
    let mut all = all.into_iter().peekable();
    while all.peek().is_some() {
        rows = rows.child(
            row()
                .gap(SWATCH_GAP)
                .children(all.by_ref().take(SWATCHES_PER_ROW)),
        );
    }
    rows
}
