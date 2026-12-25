//! Preferences Page 3: Shaders, the list of effects and the subpage with the settings of one. There
//! is one screen effect and one cursor effect at a time, and every choice applies at once.

use boxxy_core_widgets::{
    ColorSwatchPicker, TactileButton, TactileTone, labeled_row, tactile_slider,
};
use boxxy_shaders::{
    ControlKind, ShaderCategory, ShaderControlSpec, ShaderSummary, format_hex_rgba,
};
use boxxy_themes::{boxxy_tokens, parse_rune_color, type_scale};
use rune::{Anim, El, el, row, text};
use rune_kit::Kit;
use serde_json::Value;

use crate::ui::controls::{
    boxxy_switch, color_well, pref_action_row, pref_card, pref_group_with_desc,
    pref_group_with_header, pref_press_row, pref_row_container, pref_row_labels, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{
    PreferencesAction, PreferencesHostSignal, PreferencesLiveControls, PreferencesSubpage,
    PreferencesUiState,
};
use boxxy_settings::Settings;

/// The size of the picture that the host draws for the top of an effect's page.
pub const SHADER_PREVIEW_SIZE: [f32; 2] = [634.0, 190.0];

/// What a shader is used for. There is one of each at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderSlot {
    Screen,
    Cursor,
}

impl ShaderSlot {
    #[must_use]
    pub fn of(shader: &ShaderSummary) -> Self {
        if shader.category == ShaderCategory::Cursor {
            Self::Cursor
        } else {
            Self::Screen
        }
    }

    fn chosen(self, settings: &Settings) -> Option<&str> {
        match self {
            Self::Screen => settings.screen_shader.as_deref(),
            Self::Cursor => settings.cursor_shader.as_deref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderAction {
    Pick {
        slot: ShaderSlot,
        id: Option<String>,
    },
    SetControl {
        shader: String,
        control: String,
        value: Value,
        /// The drag is over, so the value is worth saving.
        done: bool,
    },
    Reset(String),
}

/// The color controls on show, with the key of their picker and their color.
pub(super) fn colors(state: &PreferencesUiState) -> Vec<(String, String)> {
    let Some(shader) = state.shown_shader() else {
        return Vec::new();
    };
    let colors = shader.controls.iter().filter_map(|spec| {
        let color = color_value(spec, value_of(&state.settings, &shader.id, spec))?;
        Some((control_key(&shader.id, spec), color))
    });
    colors.collect()
}

pub(super) fn apply(settings: &mut Settings, action: ShaderAction) {
    match action {
        ShaderAction::Pick { slot, id } => {
            settings.enable_shaders |= id.is_some();
            match slot {
                ShaderSlot::Screen => settings.screen_shader = id,
                ShaderSlot::Cursor => settings.cursor_shader = id,
            }
        }
        ShaderAction::SetControl {
            shader,
            control,
            value,
            ..
        } => {
            let config = settings.shader_configs.entry(shader).or_default();
            config.uniforms.insert(control, value);
        }
        ShaderAction::Reset(shader) => {
            settings.shader_configs.remove(&shader);
        }
    }
}

fn control_key(shader: &str, spec: &ShaderControlSpec) -> String {
    format!("pref-shader-{shader}-{}", spec.name)
}

fn value_of<'a>(
    settings: &'a Settings,
    shader: &str,
    spec: &ShaderControlSpec,
) -> Option<&'a Value> {
    settings
        .shader_configs
        .get(shader)?
        .uniforms
        .get(&spec.name)
}

fn color_value(spec: &ShaderControlSpec, value: Option<&Value>) -> Option<String> {
    let ControlKind::Color { default, .. } = &spec.kind else {
        return None;
    };
    let own = value.and_then(Value::as_str).map(str::to_string);
    Some(own.unwrap_or_else(|| format_hex_rgba(*default, false)))
}

/// A row of choices that wraps, with one of them chosen.
fn chips<S: 'static>(
    options: Vec<(String, String, bool)>,
    label: &str,
    kit: &Kit,
    on_pick: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let chips = options
        .into_iter()
        .enumerate()
        .map(|(index, (key, name, chosen))| {
            let on_pick = on_pick.clone();
            let (fill, hover, ink) = if chosen {
                (tok.accent, tok.accent, tok.accent_fg)
            } else {
                (tok.card_bg, tok.surface_hover, tok.card_fg)
            };
            el().key(key)
                .role("radio")
                .label(name.clone())
                .a11y_selected(chosen)
                .focusable(true)
                .max_w_full()
                .min_h(32.0)
                .px(14.0)
                .py(5.0)
                .center()
                .radius(kit.radius.md)
                .fill(fill)
                .hover_fill(hover)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .press_offset(tok.press_shift, tok.press_shift)
                .hover_motion(Anim::INSTANT, Anim::INSTANT)
                .press_motion(Anim::INSTANT, Anim::INSTANT)
                .on_press(move |s: &mut S| on_pick(s, index))
                .child(
                    text(name)
                        .font(type_scale::HEADING)
                        .color(ink)
                        .shrink()
                        .truncate(),
                )
        });
    row()
        .role("radiogroup")
        .label(label)
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .children(chips.collect::<Vec<_>>())
}

/// A slider over `min..=max` in steps of `step`. `on_change` gets the value and whether the drag is
/// done.
fn stepped_slider<S: 'static>(
    key: &str,
    label: &str,
    value: f64,
    [min, max, step]: [f64; 3],
    kit: &Kit,
    on_change: impl Fn(&mut S, f64, bool) + 'static,
) -> El {
    let step = if step > 0.0 {
        step
    } else {
        (max - min) / 100.0
    };
    let steps = ((max - min) / step).round().max(1.0);
    let decimals = if step >= 1.0 { 0 } else { 2 };
    let shown = format!("{value:.decimals$}");
    let tok = boxxy_tokens(kit);
    row()
        .items_center()
        .gap(10.0)
        .child(tactile_slider(
            key,
            label,
            ((value - min) / step).round() as f32,
            0.0..=steps as f32,
            1.0,
            shown.clone(),
            kit,
            move |s: &mut S, at, done| {
                let value = f64::from(at.round()).mul_add(step, min).min(max);
                // Keeps binary noise like 0.35000000000000003 out of the settings file.
                on_change(s, (value * 10_000.0).round() / 10_000.0, done);
            },
        ))
        .child(
            el().w(38.0)
                .justify_end()
                .child(text(shown).font(type_scale::BODY).color(tok.card_fg)),
        )
}

#[allow(clippy::too_many_arguments)]
fn control_row<S: 'static>(
    shader: &str,
    spec: &ShaderControlSpec,
    settings: &Settings,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    popovers: &mut Vec<El>,
    get_controls: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefRow {
    let key = control_key(shader, spec);
    let value = value_of(settings, shader, spec);
    let set = {
        let (shader, control) = (shader.to_string(), spec.name.clone());
        move |s: &mut S, value: Value, done| {
            on_action(
                s,
                PreferencesAction::Shaders(ShaderAction::SetControl {
                    shader: shader.clone(),
                    control: control.clone(),
                    value,
                    done,
                }),
            );
        }
    };
    let control = match &spec.kind {
        ControlKind::Slider {
            min,
            max,
            step,
            default,
            ..
        } => {
            let range = [*min, *max, *step].map(f64::from);
            let value = value
                .and_then(Value::as_f64)
                .unwrap_or_else(|| (*default).into());
            stepped_slider(&key, &spec.label, value, range, kit, move |s, v, done| {
                set(s, v.into(), done);
            })
        }
        ControlKind::Int {
            min,
            max,
            step,
            default,
        } => {
            let range = [*min, *max, (*step).max(1)].map(f64::from);
            let value = value
                .and_then(Value::as_f64)
                .unwrap_or_else(|| (*default).into());
            stepped_slider(&key, &spec.label, value, range, kit, move |s, v, done| {
                set(s, (v.round() as i64).into(), done);
            })
        }
        ControlKind::Checkbox { default } => {
            let on = value.and_then(Value::as_bool).unwrap_or(*default);
            boxxy_switch(&key, on, &spec.label, kit, move |s: &mut S| {
                set(s, (!on).into(), true);
            })
        }
        ControlKind::Select { options, default } => {
            let at = value
                .and_then(Value::as_i64)
                .unwrap_or_else(|| (*default).into());
            let options = options
                .iter()
                .enumerate()
                .map(|(i, name)| (format!("{key}-{i}"), name.clone(), i as i64 == at));
            chips(options.collect(), &spec.label, kit, move |s: &mut S, i| {
                set(s, i.into(), true);
            })
        }
        ControlKind::Color { .. } => {
            let color = color_value(spec, value).unwrap_or_default();
            if let Some(picker) = controls.shader_colors.get(&key) {
                let (slot, drag) = (key.clone(), set.clone());
                ColorSwatchPicker::new(key.as_str(), picker, move |s: &mut S| {
                    get_controls(s)
                        .shader_colors
                        .entry(slot.clone())
                        .or_default()
                })
                .label(spec.label.as_str())
                .on_change(move |s: &mut S, hex, _| drag(s, hex.into(), false))
                .on_commit(move |s: &mut S, hex, _| set(s, hex.into(), true))
                .build(kit, popovers)
            } else {
                color_well(parse_rune_color(&color, boxxy_tokens(kit).accent), kit)
            }
        }
    };
    let row = labeled_row(pref_row_labels(&spec.label, None, kit), control);
    PrefRow::new(pref_row_container(row), spec.label.as_str())
}

/// The page, or the settings of one effect. `preview` is the host's picture of that effect.
#[must_use]
pub fn shaders_page<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    preview: Option<El>,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    if let Some(shader) = state.shown_shader()
        && let Some(lens) = get_controls
    {
        let settings = &state.settings;
        return effect_page(
            shader, settings, controls, preview, kit, layer, lens, on_action,
        );
    }

    let s = &state.settings;
    let (on_master, on_battery) = (on_action.clone(), on_action.clone());
    let general = pref_card(
        "pref-boxed-shaders",
        vec![
            pref_switch_row(
                "pref-shaders-master",
                "Enable Shaders",
                Some(
                    "Visual effects behind and over the terminal. If something looks wrong, turn this off to check.",
                ),
                s.enable_shaders,
                kit,
                move |st: &mut S| on_master(st, PreferencesAction::ToggleShaders),
            ),
            pref_switch_row(
                "pref-shader-battery",
                "Pause on Battery",
                Some("Moving backgrounds stand still to save power."),
                s.pause_shaders_on_battery,
                kit,
                move |st: &mut S| on_battery(st, PreferencesAction::TogglePauseShadersOnBattery),
            )
            .keywords("energy"),
        ],
    );

    let mut page = PrefPage::new(22.0).child(general);
    for (slot, title, about) in [
        (
            ShaderSlot::Screen,
            "Screen Effects",
            "Behind the text or over the whole terminal, one at a time.",
        ),
        (
            ShaderSlot::Cursor,
            "Cursor Effects",
            "Play when the cursor moves, one at a time.",
        ),
    ] {
        let rows: Vec<PrefRow> = state
            .shaders
            .iter()
            .filter(|shader| ShaderSlot::of(shader) == slot)
            .map(|shader| effect_row(shader, s, kit, &on_action))
            .collect();
        if !rows.is_empty() {
            page = page.child(pref_group_with_desc(title, Some(about), rows));
        }
    }
    page.child(pref_card(
        "pref-boxed-own-shaders",
        vec![
            pref_action_row(
                "pref-shaders-folder",
                "Your Own Shaders",
                Some("Ghostty and Shadertoy .glsl files in this folder show up above."),
                "Open Folder",
                TactileTone::Default,
                kit,
                move |st: &mut S| {
                    on_action(
                        st,
                        PreferencesAction::HostSignal(PreferencesHostSignal::OpenShadersFolder),
                    );
                },
            )
            .keywords("custom"),
        ],
    ))
}

/// Whether the terminal shows this effect.
fn is_in_use(shader: &ShaderSummary, settings: &Settings) -> bool {
    settings.enable_shaders && ShaderSlot::of(shader).chosen(settings) == Some(shader.id.as_str())
}

fn use_effect(shader: &ShaderSummary, on: bool) -> PreferencesAction {
    PreferencesAction::Shaders(ShaderAction::Pick {
        slot: ShaderSlot::of(shader),
        id: on.then(|| shader.id.clone()),
    })
}

/// What the effect does, or why it does not work.
fn about(shader: &ShaderSummary) -> Option<String> {
    match shader.diagnostics.first().filter(|_| !shader.valid) {
        Some(problem) => Some(format!("This shader does not work: {problem}")),
        None => shader.description.clone(),
    }
}

/// Opens the effect's page, and has a switch to use it right away.
fn effect_row<S: 'static>(
    shader: &ShaderSummary,
    settings: &Settings,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow {
    let id = &shader.id;
    let in_use = is_in_use(shader, settings);
    let (on_toggle, toggle) = (on_action.clone(), use_effect(shader, !in_use));
    let trailing = row()
        .items_center()
        .gap(14.0)
        .child(boxxy_switch(
            &format!("pref-shader-use-{id}"),
            in_use,
            &shader.name,
            kit,
            move |st: &mut S| on_toggle(st, toggle.clone()),
        ))
        .child(boxxy_gpa::icon_el(
            "boxxy-right-symbolic",
            14.0,
            boxxy_tokens(kit).card_fg.alpha(0.80),
        ));
    let (on_open, open) = (on_action.clone(), id.clone());
    pref_press_row(
        &format!("pref-shader-open-{id}"),
        &shader.name,
        about(shader).as_deref(),
        trailing,
        kit,
        move |st: &mut S, _| {
            let id = open.clone();
            on_open(
                st,
                PreferencesAction::SetSubpage(PreferencesSubpage::Shader { id }),
            );
        },
    )
    .keywords("glsl")
}

#[allow(clippy::too_many_arguments)]
fn effect_page<S, L>(
    shader: &ShaderSummary,
    settings: &Settings,
    controls: &PreferencesLiveControls,
    preview: Option<El>,
    kit: &Kit,
    layer: &mut Vec<El>,
    lens: L,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let in_use = is_in_use(shader, settings);
    let (on_toggle, toggle) = (on_action.clone(), use_effect(shader, !in_use));
    let mut page = PrefPage::new(22.0)
        .key("pref-shader-subpage")
        .child(pref_card(
            "pref-boxed-shader-use",
            vec![pref_switch_row(
                "pref-shader-use",
                "Use This Effect",
                about(shader).as_deref(),
                in_use,
                kit,
                move |st: &mut S| on_toggle(st, toggle.clone()),
            )],
        ));
    if let Some(picture) = preview {
        page = page.top(PrefRow::new(preview_frame(picture, kit), ""));
    }
    if shader.controls.is_empty() {
        return page;
    }

    let rows = shader.controls.iter().map(|spec| {
        control_row(
            &shader.id,
            spec,
            settings,
            controls,
            kit,
            layer,
            lens.clone(),
            on_action.clone(),
        )
    });
    let rows = rows.collect();
    let is_changed = settings.shader_configs.contains_key(&shader.id);
    let (on_reset, id) = (on_action, shader.id.clone());
    let reset = TactileButton::new("pref-shader-reset", "Reset")
        .tone(TactileTone::Default)
        .a11y_label(format!("Reset {}", shader.name))
        .disabled(!is_changed)
        .build(kit)
        .on_press(move |st: &mut S| {
            on_reset(
                st,
                PreferencesAction::Shaders(ShaderAction::Reset(id.clone())),
            );
        });
    page.child(pref_group_with_header("Options", None, Some(reset), rows))
}

/// The square picture sits in a frame that is just wide enough for the round corners.
fn preview_frame(picture: El, kit: &Kit) -> El {
    let [width, height] = SHADER_PREVIEW_SIZE;
    el().key("pref-shader-preview")
        .size(width + 6.0, height + 6.0)
        .max_w_full()
        .center()
        .radius(9.0)
        .fill(boxxy_tokens(kit).ink_border)
        .child(
            el().size(width, height)
                .max_w_full()
                .clip_rounded(0.0)
                .child(picture),
        )
}
