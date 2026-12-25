//! "Pick a Font" (`GtkFontDialog` parity): every installed family drawn in its own typeface, with
//! search, a monospace filter, a preview and the size. Nothing changes until Select.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use boxxy_core_widgets::{BoxxySwitch, TactileButton, TactileTone, tactile_slider};
use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use parking_lot::Mutex;
use rune::{
    Anim, Color, El, Family, GrowthSpec, Key, KeyEvent, KeyHandler, ScrollSpec, TextStyle, Tx, col,
    el, row, text,
};
use rune_kit::{Kit, TextInput};

use crate::ui::{PreferencesAction, PreferencesLiveControls};

/// Terminal font sizes in points.
pub const FONT_SIZES: std::ops::RangeInclusive<u16> = 6..=72;
const SAMPLE: &str = "The wizard quickly jinxed the gnomes before they vaporized. 0O 1lI {}";
const LIST_KEY: &str = "pref-font-list";
const ROW_H: f32 = 38.0;
/// Rune never forgets a family name it was given and stops at 512, so the list leaves room.
const MAX_PREVIEWED: usize = 256;

static PREVIEWED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// An installed font family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFamily {
    pub name: Arc<str>,
    pub monospace: bool,
}

/// Every installed family. The first call asks the system and must not run on the UI thread.
#[must_use]
pub fn load_font_families() -> Vec<FontFamily> {
    rune::text::installed_families()
        .iter()
        .map(|f| FontFamily {
            name: f.name().into(),
            monospace: f.monospace(),
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontChooserAction {
    Search(String),
    ToggleMonospace,
    Pick(Arc<str>),
    /// Moves the choice by a number of rows.
    Step(i32),
    SetSize(u16),
    Cancel,
    Select,
}

#[derive(Clone, Debug)]
pub struct FontChooserState {
    /// `None` while the system is being asked.
    families: Option<Vec<FontFamily>>,
    shown: Arc<[Arc<str>]>,
    query: String,
    pub monospace_only: bool,
    pub family: Arc<str>,
    pub size: u16,
    /// Counts changes to `shown`.
    revision: u64,
}

impl FontChooserState {
    #[must_use]
    pub fn new(family: &str, size: u16) -> Self {
        Self {
            families: None,
            shown: Arc::from([]),
            query: String::new(),
            monospace_only: true,
            family: family.into(),
            size: size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end()),
            revision: 0,
        }
    }

    pub fn set_families(&mut self, families: Vec<FontFamily>) {
        let current = families
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(&self.family));
        if let Some(current) = current {
            self.family = current.name.clone();
            // Some terminal fonts do not declare themselves monospaced.
            self.monospace_only &= current.monospace;
        }
        self.families = Some(families);
        self.refresh();
    }

    #[must_use]
    pub fn shown(&self) -> &[Arc<str>] {
        &self.shown
    }

    /// The scroll viewport and row of the chosen family, to scroll it into view.
    #[must_use]
    pub fn chosen_row(&self) -> (&'static str, String) {
        (LIST_KEY, row_key(&self.family))
    }

    fn refresh(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.shown = self
            .families
            .iter()
            .flatten()
            .filter(|f| f.monospace || !self.monospace_only)
            .filter(|f| f.name.to_lowercase().contains(&query))
            .map(|f| f.name.clone())
            .collect();
        self.revision += 1;
    }

    /// Applies everything but [`FontChooserAction::Cancel`] and [`FontChooserAction::Select`],
    /// which end the dialog.
    pub fn apply(&mut self, action: FontChooserAction) {
        match action {
            FontChooserAction::Search(query) => {
                self.query = query;
                self.refresh();
            }
            FontChooserAction::ToggleMonospace => {
                self.monospace_only = !self.monospace_only;
                self.refresh();
            }
            FontChooserAction::Pick(family) => self.family = family,
            FontChooserAction::Step(rows) => {
                let last = self.shown.len().saturating_sub(1);
                let next = match self.shown.iter().position(|f| *f == self.family) {
                    Some(at) => at.saturating_add_signed(rows as isize).min(last),
                    None => 0,
                };
                if let Some(family) = self.shown.get(next) {
                    self.family = family.clone();
                }
            }
            FontChooserAction::SetSize(size) => {
                self.size = size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
            }
            FontChooserAction::Cancel | FontChooserAction::Select => {}
        }
    }
}

fn row_key(family: &str) -> String {
    format!("pref-font-{family}")
}

/// The family for drawing its own name, or the interface font once too many were drawn.
fn preview_family(name: &str) -> Family {
    // The terminal draws this alias in the system's monospaced font.
    if name.eq_ignore_ascii_case("monospace") {
        return Family::SystemMono;
    }
    let mut previewed = PREVIEWED.lock();
    if !previewed.contains(name) {
        if previewed.len() >= MAX_PREVIEWED {
            return Family::Sans;
        }
        previewed.insert(name.to_string());
    }
    // The same list as the terminal's. A quoted name on its own is not read as a list.
    Family::intern(&format!("\"{name}\", ui-monospace"))
}

fn font_row<S: 'static>(
    family: &Arc<str>,
    chosen: bool,
    kit: &Kit,
    on_pick: impl Fn(&mut S, PreferencesAction) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let picked = family.clone();
    let (fill, hover, ink) = if chosen {
        (tok.accent, tok.accent, tok.accent_fg)
    } else {
        (Color::TRANSPARENT, tok.surface_hover, tok.card_fg)
    };
    row()
        .key(row_key(family))
        .role("option")
        .label(family.as_ref())
        .w_full()
        .h(ROW_H)
        .px(12.0)
        .items_center()
        .radius(6.0)
        .fill(fill)
        .hover_fill(hover)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .on_press(move |s: &mut S| {
            on_pick(
                s,
                PreferencesAction::FontChooser(FontChooserAction::Pick(picked.clone())),
            );
        })
        .child(
            text(family.as_ref())
                .shrink()
                .truncate()
                .font(TextStyle {
                    family: preview_family(family),
                    line_height: 24.0,
                    ..type_scale::BODY
                })
                .color(ink)
                .a11y_hidden(),
        )
}

fn font_list<S: 'static>(
    state: &FontChooserState,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let frame = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(tok.panel(tok.card_bg, tok.popover_bg))
        .border(tok.border_width, tok.panel_border)
        .border_layout();
    if state.shown.is_empty() {
        let message = if state.families.is_none() {
            "Loading fonts…"
        } else {
            "No fonts found"
        };
        return frame.items_center().justify_center().child(
            text(message)
                .font(type_scale::BODY)
                .color(tok.card_fg.alpha(0.66)),
        );
    }

    let (keys, rows) = (state.shown.clone(), state.shown.clone());
    let chosen = state.family.clone();
    let row_kit = kit.clone();
    let chosen_at = rows.iter().position(|f| *f == chosen);
    let version = (state.revision, chosen_at);
    frame.child(
        col()
            .key(LIST_KEY)
            .role("listbox")
            .label("Fonts")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .key("pref-font-rows")
                    .w_full()
                    .px(4.0)
                    .growth(GrowthSpec::default())
                    .virtual_rows_version(version)
                    .virtual_rows::<S>(
                        rows.len(),
                        ROW_H,
                        move |_, i| Cow::Owned(row_key(&keys[i])),
                        move |_, i| {
                            font_row(&rows[i], rows[i] == chosen, &row_kit, on_action.clone())
                        },
                    ),
            )
            .boxxy_scroll_bar(&tok),
    )
}

/// Renders the dialog over Preferences.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn font_chooser_view<S: 'static>(
    state: &FontChooserState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let send = {
        let on_action = on_action.clone();
        move |s: &mut S, action| on_action(s, PreferencesAction::FontChooser(action))
    };

    let button = |key: &str, label: &str, tone, action: FontChooserAction| {
        let send = send.clone();
        TactileButton::new(key, label)
            .tone(tone)
            .build(kit)
            .on_press(move |s: &mut S| send(s, action.clone()))
    };
    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(button(
            "pref-font-cancel",
            "Cancel",
            TactileTone::Default,
            FontChooserAction::Cancel,
        ))
        .child(
            text("Pick a Font")
                .font(type_scale::HEADING)
                .color(tok.popover_fg),
        )
        .child(button(
            "pref-font-select",
            "Select",
            TactileTone::Suggested,
            FontChooserAction::Select,
        ));

    let search = {
        let (edit, read, send) = (get_controls.clone(), get_controls, send.clone());
        row()
            .w_full()
            .min_h(34.0)
            .px(10.0)
            .gap(6.0)
            .items_center()
            .radius(8.0)
            .fill(tok.field(tok.window_bg, tok.popover_bg))
            .border(
                tok.border_width,
                tok.field_border_or(tok.ink_border, controls.font_search.focused),
            )
            .child(boxxy_gpa::icon_el(
                "boxxy-edit-find-symbolic",
                14.0,
                tok.card_fg.alpha(0.65),
            ))
            .child(
                TextInput::new(&controls.font_search)
                    .plain()
                    .width(None)
                    .height(24.0)
                    .placeholder("Search font name")
                    .label("Search font name")
                    .on_edit(move |s: &mut S| &mut edit(s).font_search)
                    .on_change(move |s: &mut S, _| {
                        let query = read(s).font_search.text.clone();
                        send(s, FontChooserAction::Search(query));
                    })
                    .build(kit)
                    .key("pref-font-search")
                    .grow(1.0)
                    .min_w(0.0),
            )
    };

    let send_mono = send.clone();
    let monospace = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            text("Monospaced Fonts Only")
                .font(type_scale::BODY)
                .color(tok.popover_fg),
        )
        .child(
            BoxxySwitch::new("pref-font-monospace", state.monospace_only)
                .a11y_label("Monospaced Fonts Only")
                .build_with_toggle(kit, move |s: &mut S| {
                    send_mono(s, FontChooserAction::ToggleMonospace);
                }),
        );

    let preview = el()
        .key("pref-font-preview")
        .w_full()
        .h(64.0)
        .px(10.0)
        .items_center()
        .clip_rounded(8.0)
        .radius(8.0)
        .fill(tok.panel(tok.window_bg, tok.popover_bg))
        .border(tok.border_width, tok.panel_border)
        .child(
            text(SAMPLE)
                .shrink()
                .truncate()
                .font(TextStyle {
                    size: type_scale::px_from_pt(f32::from(state.size)),
                    family: preview_family(&state.family),
                    ..type_scale::BODY
                })
                .color(tok.window_fg),
        );

    let send_size = send.clone();
    let slider = tactile_slider(
        "pref-font-size",
        "Font Size",
        f32::from(state.size),
        f32::from(*FONT_SIZES.start())..=f32::from(*FONT_SIZES.end()),
        1.0,
        format!("{} points", state.size),
        kit,
        move |s: &mut S, size, _| send_size(s, FontChooserAction::SetSize(size as u16)),
    );
    let step = |key: &str, icon: &str, label: &str, size: u16| {
        let send = send.clone();
        TactileButton::icon_only(key, icon, label)
            .build(kit)
            .on_press(move |s: &mut S| send(s, FontChooserAction::SetSize(size)))
    };
    let size = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text("Size")
                .font(type_scale::BODY)
                .color(tok.popover_fg)
                .grow(1.0),
        )
        .child(slider)
        .child(
            text(state.size.to_string())
                .font(type_scale::BODY)
                .color(tok.popover_fg)
                .min_w(24.0),
        )
        .child(step(
            "pref-font-size-dec",
            "boxxy-minus-symbolic",
            "Smaller",
            state.size - 1,
        ))
        .child(step(
            "pref-font-size-inc",
            "boxxy-plus-symbolic",
            "Larger",
            state.size + 1,
        ));

    // Enter in the search field or the list selects, and presses the button elsewhere.
    let keys = |enter_selects: bool| {
        let (send, state) = (send.clone(), state.clone());
        KeyHandler::new(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            let action = match ev.key {
                Key::Up => FontChooserAction::Step(-1),
                Key::Down => FontChooserAction::Step(1),
                Key::Enter if enter_selects => FontChooserAction::Select,
                Key::Escape => FontChooserAction::Cancel,
                _ => return false,
            };
            if let FontChooserAction::Step(_) = action {
                let mut next = state.clone();
                next.apply(action.clone());
                let (scope, key) = next.chosen_row();
                tx.scroll_into_view_in(scope, key);
            }
            send(s, action);
            true
        })
    };
    let card = col()
        .key("pref-font-chooser")
        .role("dialog")
        .label("Pick a Font")
        .w(460.0)
        .h(580.0)
        .max_h_full()
        .min_h(0.0)
        .px(14.0)
        .py(14.0)
        .gap(12.0)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        // Keeps clicks between the controls from reaching the backdrop.
        .on_press(|_: &mut S| {})
        .focusable(false)
        .preserve_focus_on_press(true)
        .on_key_handler(keys(false))
        .child(header)
        .child(search.on_key_preview_handler(keys(true)))
        .child(font_list(state, kit, on_action).on_key_handler(keys(true)))
        .child(monospace)
        .child(preview)
        .child(size);

    let backdrop = el()
        .key("pref-font-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(move |s: &mut S| send(s, FontChooserAction::Cancel));
    col()
        .key("pref-font-chooser-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .min_h(0.0)
        .py(24.0)
        .center()
        .dialog_layer(&tok)
        .child(backdrop)
        .child(card)
}
