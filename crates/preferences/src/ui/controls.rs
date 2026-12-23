//! Reusable neo-brutalist Preferences UI controls matching `../boxxy-terminal`
//! (`boxxy/lists-cards.css`, `boxxy/inputs.css`, `boxxy/buttons.css`).

use crate::ui::PreferencesAction;
use crate::ui::page::{PrefGroup, PrefRow};
pub use boxxy_core_widgets::row_labels as pref_row_labels;
use boxxy_core_widgets::{
    BoxedList, BoxxySwitch, PillCtaButton, TactileButton, TactileTone, labeled_row,
};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, hard_shadow, type_scale};
use rune::{Anim, Color, El, Tx, TxHandler, col, el, row, text};
use rune_kit::Kit;
use rune_kit::headless::Slider;

/// A boxed list without a header (e.g. the `Add AI Provider` card).
#[must_use]
pub fn pref_card(key: &str, rows: Vec<PrefRow>) -> PrefGroup {
    PrefGroup {
        key: key.to_string(),
        title: String::new(),
        description: None,
        trailing: None,
        rows,
    }
}

/// A neo-brutalist boxed Preferences section card (`AdwPreferencesGroup` + `.boxed-list`).
#[must_use]
pub fn pref_group(title: &str, rows: Vec<PrefRow>) -> PrefGroup {
    pref_group_with_desc(title, None, rows)
}

/// A neo-brutalist boxed Preferences section card with an optional group description.
#[must_use]
pub fn pref_group_with_desc(
    title: &str,
    description: Option<&str>,
    rows: Vec<PrefRow>,
) -> PrefGroup {
    pref_group_with_header(title, description, None, rows)
}

/// A neo-brutalist boxed Preferences section card with an optional description and trailing
/// header action slot (e.g. `[📁] [Browse Store…]` on Community Themes).
#[must_use]
pub fn pref_group_with_header(
    title: &str,
    description: Option<&str>,
    trailing: Option<El>,
    rows: Vec<PrefRow>,
) -> PrefGroup {
    let slug: String = title
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    PrefGroup {
        key: format!("pref-boxed-{slug}"),
        title: title.to_string(),
        description: description.map(str::to_string),
        trailing,
        rows,
    }
}

pub(super) fn group_view(mut group: PrefGroup, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let rows = group.take_rows();
    let card = BoxedList::new(group.key).rows(rows).build(kit);
    if group.title.is_empty() {
        return card;
    }

    let mut header_text = col().grow(1.0).min_w(0.0).gap(3.0).child(
        text(group.title)
            .font(type_scale::HEADING)
            .color(tok.window_fg)
            .shrink()
            .wrap(),
    );
    if let Some(desc) = group.description {
        header_text = header_text.child(
            text(desc)
                .font(type_scale::BODY)
                .color(tok.window_fg.alpha(0.66))
                .shrink()
                .wrap(),
        );
    }

    let header = if let Some(trailing) = group.trailing {
        labeled_row(header_text, trailing)
    } else {
        header_text.w_full()
    };

    col().w_full().gap(10.0).child(header).child(card)
}

/// Wraps custom row content with canonical `AdwActionRow` padding and height.
#[must_use]
pub fn pref_row_container(content: El) -> El {
    el().w_full()
        .min_h(52.0)
        .px(14.0)
        .py(10.0)
        .items_center()
        .child(content)
}

/// Neo-brutalist pill toggle switch delegating to [`boxxy_core_widgets::BoxxySwitch`].
#[must_use]
pub fn boxxy_switch<S: 'static>(
    key: &str,
    value: bool,
    a11y_label: &str,
    kit: &Kit,
    on_toggle: impl Fn(&mut S) + 'static,
) -> El {
    BoxxySwitch::new(key, value)
        .a11y_label(a11y_label)
        .build_with_toggle(kit, on_toggle)
}

/// Toggle switch preference row (`AdwSwitchRow`).
#[must_use]
pub fn pref_switch_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    value: bool,
    kit: &Kit,
    on_toggle: impl Fn(&mut S) + 'static,
) -> PrefRow {
    PrefRow::labeled(
        pref_row_container(labeled_row(
            pref_row_labels(title, subtitle, kit),
            boxxy_switch(key, value, title, kit, on_toggle),
        )),
        title,
        subtitle,
    )
}

/// Color swatch prefix + title + trailing toggle switch row (e.g. `Custom Color`).
#[must_use]
pub fn pref_color_switch_row<S: 'static>(
    key: &str,
    title: &str,
    swatch: El,
    value: bool,
    kit: &Kit,
    on_toggle: impl Fn(&mut S) + 'static,
) -> PrefRow {
    PrefRow::labeled(
        pref_row_container(labeled_row(
            row()
                .items_center()
                .gap(12.0)
                .child(swatch)
                .child(pref_row_labels(title, None, kit)),
            boxxy_switch(key, value, title, kit, on_toggle),
        )),
        title,
        None,
    )
}

/// A plain color well for views that cannot open a picker.
#[must_use]
pub fn color_well(color: Color, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    el().size(28.0, 28.0)
        .radius(6.0)
        .items_center()
        .justify_center()
        .fill(tok.window_bg)
        .border(1.5, tok.ink_border)
        .child(
            el().size(14.0, 14.0)
                .radius(9999.0)
                .fill(color)
                .border(1.0, tok.ink_border),
        )
}

/// Neo-brutalist slider matching `boxxy/inputs.css` (`scale > trough`). `on_change` gets the value
/// and whether the drag is done.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn tactile_slider<S: 'static>(
    key: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    keyboard_step: f32,
    value_text: String,
    kit: &Kit,
    on_change: impl Fn(&mut S, f32, bool) + 'static,
) -> El {
    const TRACK_W: f32 = 200.0;
    const THUMB: (f32, f32) = (22.0, 20.0);

    let tok = boxxy_tokens(kit);
    let part = (value - range.start()) / (range.end() - range.start());
    let left_w = (TRACK_W - THUMB.0) * part.clamp(0.0, 1.0);
    let right_w = TRACK_W - THUMB.0 - left_w;
    let bar = |side: &str, width: f32, fill: Color| {
        el().key(format!("{key}-{side}"))
            .w(width)
            .h(8.0)
            .radius(4.0)
            .fill(fill)
            .border(1.5, tok.ink_border.alpha(0.75))
    };

    let mut visual = row().w(TRACK_W).h(THUMB.1).items_center();
    if left_w >= 2.0 {
        visual = visual.child(bar("left", left_w, tok.accent));
    }
    visual = visual.child(
        el().key(format!("{key}-thumb"))
            .size(THUMB.0, THUMB.1)
            .radius(6.0)
            .fill(tok.card_fg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(hard_shadow(1.5, 2.0, tok.shadow)),
    );
    if right_w >= 2.0 {
        visual = visual.child(bar("right", right_w, tok.window_bg));
    }

    Slider::new(key, value)
        .range(range)
        .step(1.0)
        .keyboard_step(keyboard_step)
        .knob_size(THUMB.0)
        .label(label)
        .value_text(value_text)
        .on_change(on_change)
        .content(visual)
        .build()
}

/// Slider row from 10 % to 100 %. `on_change` gets the percentage and whether the drag is done.
#[must_use]
pub fn pref_slider_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    value_01: f64,
    kit: &Kit,
    on_change: impl Fn(&mut S, u32, bool) + 'static,
) -> PrefRow {
    let pct = (value_01.clamp(0.1, 1.0) * 100.0).round() as f32;
    let slider = tactile_slider(
        key,
        title,
        pct,
        10.0..=100.0,
        5.0,
        format!("{pct}%"),
        kit,
        move |s: &mut S, value, done| on_change(s, value.round() as u32, done),
    );
    pref_control_row(title, subtitle, slider, kit)
}

/// Title and subtitle with any control at the end of the row.
#[must_use]
pub fn pref_control_row(title: &str, subtitle: Option<&str>, control: El, kit: &Kit) -> PrefRow {
    PrefRow::labeled(
        pref_row_container(labeled_row(pref_row_labels(title, subtitle, kit), control)),
        title,
        subtitle,
    )
}

/// Compact square neo-brutalist icon button for inside preference groups (`-`, `+`, clear).
pub(super) fn group_icon_btn(
    key: &str,
    icon_name: &str,
    a11y: &str,
    tok: &BoxxyTokens,
    kit: &Kit,
) -> El {
    el().key(key)
        .role("button")
        .label(a11y)
        .focusable(true)
        .size(28.0, 28.0)
        .items_center()
        .justify_center()
        .radius(kit.radius.md)
        .fill(tok.card_bg)
        .hover_fill(tok.surface_hover)
        .press_fill(tok.accent)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_control)
        .press_offset(1.0, 1.0)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .press_motion(Anim::INSTANT, Anim::INSTANT)
        .child(boxxy_gpa::icon_el(icon_name, 14.0, tok.card_fg))
}

/// Numeric spin row matching `AdwSpinRow` (`value   [-] [+]`).
#[must_use]
pub fn pref_stepper_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    display_value: String,
    kit: &Kit,
    on_dec: impl Fn(&mut S) + 'static,
    on_inc: impl Fn(&mut S) + 'static,
) -> PrefRow {
    let tok = boxxy_tokens(kit);
    PrefRow::labeled(
        pref_row_container(labeled_row(
            pref_row_labels(title, subtitle, kit),
            row()
                .items_center()
                .gap(6.0)
                .child(
                    el().min_w(38.0).pr(6.0).items_center().justify_end().child(
                        text(display_value)
                            .font(type_scale::BODY)
                            .color(tok.card_fg),
                    ),
                )
                .child(
                    group_icon_btn(
                        &format!("{key}-dec"),
                        "boxxy-minus-symbolic",
                        &format!("Decrease {title}"),
                        &tok,
                        kit,
                    )
                    .on_press(on_dec),
                )
                .child(
                    group_icon_btn(
                        &format!("{key}-inc"),
                        "boxxy-plus-symbolic",
                        &format!("Increase {title}"),
                        &tok,
                        kit,
                    )
                    .on_press(on_inc),
                ),
        )),
        title,
        subtitle,
    )
}

/// Activatable navigation / drill-down row (`AdwActionRow` + trailing `>` chevron).
#[must_use]
pub fn pref_nav_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    kit: &Kit,
    on_press: impl Fn(&mut S) + 'static,
) -> PrefRow {
    pref_nav_row_with(key, title, subtitle, None, kit, on_press)
}

/// [`pref_nav_row`] with an optional preview before the chevron.
#[must_use]
pub fn pref_nav_row_with<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    preview: Option<El>,
    kit: &Kit,
    on_press: impl Fn(&mut S) + 'static,
) -> PrefRow {
    let chevron = boxxy_gpa::icon_el(
        "boxxy-right-symbolic",
        14.0,
        boxxy_tokens(kit).card_fg.alpha(0.80),
    );
    let trailing = match preview {
        Some(preview) => row().items_center().gap(12.0).child(preview).child(chevron),
        None => chevron,
    };
    pref_press_row(key, title, subtitle, trailing, kit, move |s: &mut S, _| {
        on_press(s);
    })
}

/// A row that is one big button, with anything at its end.
#[must_use]
pub fn pref_press_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    trailing: El,
    kit: &Kit,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> PrefRow {
    PrefRow::labeled(
        el().key(key)
            .role("button")
            .label(title)
            .focusable(true)
            .w_full()
            .min_h(52.0)
            .px(14.0)
            .py(10.0)
            .items_center()
            .fill(Color::TRANSPARENT)
            .hover_fill(boxxy_tokens(kit).window_bg)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(TxHandler::new(on_press))
            .child(labeled_row(pref_row_labels(title, subtitle, kit), trailing)),
        title,
        subtitle,
    )
}

/// A title and a value below it, without a control.
#[must_use]
pub fn pref_plain_row(title: &str, value: &str, kit: &Kit) -> PrefRow {
    PrefRow::labeled(
        pref_row_container(
            row()
                .w_full()
                .child(pref_row_labels(title, Some(value), kit)),
        ),
        title,
        Some(value),
    )
}

/// Frameless icon button at the end of a row (edit, remove).
#[must_use]
pub fn pref_icon_button(
    key: &str,
    icon_name: &str,
    a11y: &str,
    destructive: bool,
    kit: &Kit,
) -> El {
    let tok = boxxy_tokens(kit);
    let (color, hover, press) = if destructive {
        (
            tok.destructive_text,
            tok.destructive_bg.alpha(0.18),
            tok.destructive_bg.alpha(0.30),
        )
    } else {
        (tok.card_fg.alpha(0.82), tok.surface_hover, tok.accent)
    };
    el().key(key)
        .role("button")
        .label(a11y)
        .focusable(true)
        .size(28.0, 28.0)
        .center()
        .radius(6.0)
        .hover_fill(hover)
        .press_fill(press)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .press_motion(Anim::INSTANT, Anim::INSTANT)
        .child(boxxy_gpa::icon_el(icon_name, 14.5, color))
}

/// Activatable combo / dropdown row matching `AdwComboRow` (`Value v`).
#[must_use]
pub fn pref_combo_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    current_label: &str,
    kit: &Kit,
    on_cycle: impl Fn(&mut S) + 'static,
) -> PrefRow {
    let tok = boxxy_tokens(kit);
    PrefRow::labeled(
        el().key(key)
            .role("button")
            .label(format!("{title}: {current_label}"))
            .focusable(true)
            .w_full()
            .min_h(52.0)
            .px(14.0)
            .py(10.0)
            .items_center()
            .fill(Color::TRANSPARENT)
            .hover_fill(tok.window_bg)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(on_cycle)
            .child(labeled_row(
                pref_row_labels(title, subtitle, kit),
                row()
                    .items_center()
                    .gap(6.0)
                    .child(
                        text(current_label)
                            .font(type_scale::BODY)
                            .color(tok.card_fg)
                            .shrink()
                            .truncate(),
                    )
                    .child(boxxy_gpa::icon_el(
                        "boxxy-down-symbolic",
                        12.0,
                        tok.card_fg.alpha(0.80),
                    )),
            )),
        title,
        subtitle,
    )
}

/// Multi-option segmented toggle group row matching `toggle-group:not(.flat)` in `boxxy/inputs.css`.
#[must_use]
pub fn pref_segmented_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    options: &[(&str, bool)],
    kit: &Kit,
    on_pick: impl Fn(&mut S, usize) + Clone + 'static,
) -> PrefRow {
    let tok = boxxy_tokens(kit);
    let mut group = row()
        .key(key)
        .flex_wrap()
        .items_center()
        .gap(2.0)
        .px(3.0)
        .py(3.0)
        .radius(9.0)
        .fill(tok.window_bg)
        .border(tok.border_width, tok.ink_border);

    for (idx, (label, active)) in options.iter().enumerate() {
        let cb = on_pick.clone();
        let mut seg = el()
            .key(format!("{key}-opt-{idx}"))
            .role("button")
            .label(*label)
            .focusable(true)
            .min_h(24.0)
            .px(10.0)
            .py(3.0)
            .radius(6.0)
            .items_center()
            .justify_center()
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(move |s: &mut S| cb(s, idx));

        if *active {
            seg = seg
                .fill(tok.accent)
                .border(1.5, tok.ink_border)
                .box_shadow(hard_shadow(1.0, 1.5, tok.shadow))
                .child(
                    text(*label)
                        .font(type_scale::HEADING)
                        .color(tok.accent_fg)
                        .shrink(),
                );
        } else {
            seg = seg
                .fill(Color::TRANSPARENT)
                .hover_fill(tok.window_bg.mix(tok.accent, 0.16))
                .child(
                    text(*label)
                        .font(type_scale::em(1.0, 600.0))
                        .color(tok.card_fg)
                        .shrink(),
                );
        }

        group = group.child(seg);
    }

    options.iter().fold(
        PrefRow::labeled(
            pref_row_container(labeled_row(pref_row_labels(title, subtitle, kit), group)),
            title,
            subtitle,
        ),
        |row, (label, _)| row.keywords(label),
    )
}

/// Action button row (`AdwActionRow` + trailing `TactileButton`).
#[must_use]
pub fn pref_action_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: Option<&str>,
    button_label: &str,
    tone: TactileTone,
    kit: &Kit,
    on_press: impl Fn(&mut S) + 'static,
) -> PrefRow {
    PrefRow::labeled(
        pref_row_container(labeled_row(
            pref_row_labels(title, subtitle, kit),
            TactileButton::new(key, button_label)
                .tone(tone)
                .build(kit)
                .on_press(on_press),
        )),
        title,
        subtitle,
    )
}

/// Read-only info row with trailing badge text.
#[must_use]
pub fn pref_info_row(title: &str, subtitle: Option<&str>, trailing: &str, kit: &Kit) -> PrefRow {
    let tok = boxxy_tokens(kit);
    PrefRow::labeled(
        pref_row_container(labeled_row(
            pref_row_labels(title, subtitle, kit),
            el().px(9.0)
                .py(3.0)
                .radius(6.0)
                .fill(tok.window_bg)
                .border(1.5, tok.ink_border)
                .child(
                    text(trailing)
                        .font(type_scale::em(1.0 / 1.2, 600.0))
                        .color(tok.card_fg)
                        .shrink()
                        .wrap_anywhere(),
                ),
        )),
        title,
        subtitle,
    )
}

/// Asks before something that cannot be undone.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn confirm_modal<S: 'static>(
    key: &str,
    heading: &str,
    body: &str,
    confirm_label: &str,
    cancel: PreferencesAction,
    confirm: PreferencesAction,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let on_cancel_scrim = on_action.clone();
    let cancel_scrim = cancel.clone();
    let on_cancel_btn = on_action.clone();
    let on_confirm_btn = on_action;

    let card = col()
        .key(format!("{key}-modal"))
        .role("alertdialog")
        .label(heading)
        .w(420.0)
        .px(20.0)
        .py(18.0)
        .gap(12.0)
        .radius(kit.radius.xl)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        // Keeps clicks between the controls from reaching the backdrop.
        .on_press(|_: &mut S| {})
        .focusable(false)
        .child(
            text(heading)
                .shrink()
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            text(body)
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.82)),
        )
        .child(
            row()
                .w_full()
                .pt(6.0)
                .gap(10.0)
                .justify_end()
                .items_center()
                .child(
                    PillCtaButton::new(format!("{key}-cancel"), "Cancel")
                        .tone(TactileTone::Default)
                        .build(kit)
                        .on_press(move |st: &mut S| {
                            on_cancel_btn(st, cancel.clone());
                        }),
                )
                .child(
                    PillCtaButton::new(format!("{key}-confirm"), confirm_label)
                        .tone(TactileTone::Destructive)
                        .build(kit)
                        .on_press(move |st: &mut S| {
                            on_confirm_btn(st, confirm.clone());
                        }),
                ),
        );

    let backdrop = el()
        .key(format!("{key}-backdrop"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(move |st: &mut S| {
            on_cancel_scrim(st, cancel_scrim.clone());
        });

    el().key(format!("{key}-layer"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .dialog_layer(&tok)
        .child(backdrop)
        .child(card)
}
