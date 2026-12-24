//! Preferences Page 5: Characters. The user's own name, picture and color, then a row per
//! installed character to recolor, reorder or remove it.

use std::collections::BTreeSet;
use std::sync::Arc;

use boxxy_claw_protocol::character_loader::{bundled_default_avatar, is_valid_hex_color};
use boxxy_claw_protocol::characters::{CharacterClaim, CharacterInfo};
use boxxy_claw_ui::character_style::{
    DEFAULT_USER_COLOR, cached_avatar, cached_user_avatar, full_character_title, initials,
    round_avatar,
};
use boxxy_core_widgets::{
    AvatarCropDialog, AvatarCropState, BoxedEntryRow, ColorSwatchPicker, ColorSwatchPickerState,
    CropAction, EditableAvatar, TactileButton, TactileTone, labeled_row,
};
use boxxy_themes::app_theme::ACCENT_PRESETS;
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color};
use rune::{Cursor, El, PayloadHover, PayloadHoverPhase, Tx, el, row};
use rune_kit::Kit;

use crate::ui::controls::{
    color_well, confirm_modal, pref_action_row, pref_card, pref_group, pref_group_with_header,
    pref_info_row, pref_nav_row, pref_row_container, pref_row_labels,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::pages_themes::build_badge_pill;
use crate::ui::{
    PreferencesAction, PreferencesCategory, PreferencesHostSignal, PreferencesLiveControls,
    PreferencesUiState,
};

const ROW_AVATAR_SIZE: f32 = 44.0;
const NAME_TITLE: &str = "What the model calls you";
const USER_WORDS: &str = "you user profile display name avatar picture photo colour";
/// Key of the picture cropper.
const CROP_KEY: &str = "pref-crop-avatar";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharacterAction {
    SetUserName(String),
    /// `None` goes back to the default color.
    SetUserColor(Option<String>),
    CropAvatar(CropAction),
    CancelAvatar,
    SetColor {
        slug: String,
        color: String,
    },
    AskRemove(String),
    CancelRemove,
    ConfirmRemove,
    /// A dragged character came over this one, or left it.
    DragOver {
        slug: String,
        over: bool,
    },
    /// Gives a character the place of another one.
    Move {
        slug: String,
        to: String,
    },
    AskReset,
    CancelReset,
    ConfirmReset,
    Run(CharacterJob),
}

impl CharacterAction {
    /// Whether this changes no setting, so that there is nothing to save.
    pub(super) const fn is_preview(&self) -> bool {
        matches!(self, Self::CropAvatar(_) | Self::DragOver { .. })
    }
}

/// Work on files, which the host does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharacterJob {
    PickAvatar,
    /// Saves [`PreferencesUiState::avatar_crop`].
    SaveAvatar,
    RemoveAvatar,
    SetColor {
        slug: String,
        color: String,
    },
    ResetColor {
        slug: String,
    },
    SaveOrder(Vec<String>),
    Remove {
        id: String,
        slug: String,
        name: String,
    },
}

/// The installed characters as the page shows them. The host fills it.
#[derive(Clone, Debug, Default)]
pub struct CharacterList {
    /// What the list was made from. The list itself may be ahead of it.
    source: Option<Arc<Vec<CharacterInfo>>>,
    claims: Arc<Vec<CharacterClaim>>,
    catalog: Arc<Vec<CharacterInfo>>,
    custom_colors: BTreeSet<String>,
    drop_target: Option<String>,
}

impl CharacterList {
    /// Shows the registry again next time, after a change could not be saved.
    pub fn invalidate(&mut self) {
        self.source = None;
    }

    #[must_use]
    pub fn catalog(&self) -> &[CharacterInfo] {
        &self.catalog
    }

    #[must_use]
    pub fn is_from(&self, catalog: &Arc<Vec<CharacterInfo>>) -> bool {
        self.source
            .as_ref()
            .is_some_and(|source| Arc::ptr_eq(source, catalog))
    }

    /// Which characters have a color of their own that can be reset.
    pub fn set_custom_colors(&mut self, slugs: BTreeSet<String>) {
        self.custom_colors = slugs;
    }

    fn find(&self, slug: &str) -> Option<&CharacterInfo> {
        self.catalog.iter().find(|c| c.config.name == slug)
    }

    fn position(&self, slug: &str) -> Option<usize> {
        self.catalog.iter().position(|c| c.config.name == slug)
    }

    fn is_active(&self, id: &str) -> bool {
        self.claims.iter().any(|claim| claim.character_id == id)
    }

    fn set_color(&mut self, slug: &str, color: &str) {
        let catalog = Arc::make_mut(&mut self.catalog);
        if let Some(info) = catalog.iter_mut().find(|c| c.config.name == slug) {
            info.config.color = color.to_string();
        }
    }

    /// Returns the new order, or `None` when nothing moved.
    fn move_to(&mut self, slug: &str, to: &str) -> Option<Vec<String>> {
        let (from, to) = (self.position(slug)?, self.position(to)?);
        if from == to {
            return None;
        }
        let catalog = Arc::make_mut(&mut self.catalog);
        let moved = catalog.remove(from);
        catalog.insert(to, moved);
        Some(catalog.iter().map(|c| c.config.name.clone()).collect())
    }
}

impl PreferencesUiState {
    /// Shows these characters. Returns `false` when they are already on show.
    pub fn show_characters(
        &mut self,
        catalog: &Arc<Vec<CharacterInfo>>,
        claims: &Arc<Vec<CharacterClaim>>,
    ) -> bool {
        let list = &mut self.characters;
        let same_catalog = list.is_from(catalog);
        if same_catalog && Arc::ptr_eq(&list.claims, claims) {
            return false;
        }
        list.claims = claims.clone();
        if !same_catalog {
            list.source = Some(catalog.clone());
            list.catalog = catalog.clone();
            list.drop_target = None;
            if let Some(slug) = &self.removing_character
                && list.find(slug).is_none()
            {
                self.removing_character = None;
            }
            self.search();
        }
        true
    }

    pub(super) fn apply_character_action(
        &mut self,
        action: CharacterAction,
    ) -> Option<PreferencesHostSignal> {
        let job = match action {
            CharacterAction::SetUserName(name) => {
                self.settings.user_profile.display_name = name;
                return None;
            }
            CharacterAction::SetUserColor(color) => {
                self.settings.user_profile.color = color;
                return None;
            }
            CharacterAction::CropAvatar(action) => {
                if let Some(crop) = &mut self.avatar_crop {
                    crop.apply(action);
                }
                return None;
            }
            CharacterAction::CancelAvatar => {
                self.avatar_crop = None;
                return None;
            }
            CharacterAction::AskRemove(slug) => {
                self.removing_character = Some(slug);
                return None;
            }
            CharacterAction::CancelRemove => {
                self.removing_character = None;
                return None;
            }
            CharacterAction::DragOver { slug, over } => {
                let target = &mut self.characters.drop_target;
                if over {
                    *target = Some(slug);
                } else if target.as_ref() == Some(&slug) {
                    *target = None;
                }
                return None;
            }
            CharacterAction::AskReset => {
                self.confirm_reset_characters = true;
                return None;
            }
            CharacterAction::CancelReset => {
                self.confirm_reset_characters = false;
                return None;
            }
            CharacterAction::ConfirmReset => {
                if !std::mem::take(&mut self.confirm_reset_characters) {
                    return None;
                }
                self.last_host_signal = Some(PreferencesHostSignal::ResetCharactersToDefaults);
                return self.last_host_signal.clone();
            }
            CharacterAction::SetColor { slug, color } => {
                self.characters.set_color(&slug, &color);
                CharacterJob::SetColor { slug, color }
            }
            CharacterAction::Move { slug, to } => {
                self.characters.drop_target = None;
                CharacterJob::SaveOrder(self.characters.move_to(&slug, &to)?)
            }
            CharacterAction::ConfirmRemove => {
                let slug = self.removing_character.take()?;
                let info = self.characters.find(&slug)?;
                CharacterJob::Remove {
                    id: info.config.id.clone(),
                    name: full_character_title(info),
                    slug,
                }
            }
            CharacterAction::Run(job) => job,
        };
        self.last_host_signal = Some(PreferencesHostSignal::Characters(job));
        self.last_host_signal.clone()
    }
}

/// What a dragged row carries: the slug of its character.
struct DraggedCharacter(String);

const fn act(action: CharacterAction) -> PreferencesAction {
    PreferencesAction::Characters(action)
}

#[must_use]
pub fn characters_page<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let send = |action: PreferencesAction| {
        let on_action = on_action.clone();
        move |st: &mut S| on_action(st, action.clone())
    };

    let you = user_row(
        state,
        controls,
        kit,
        layer,
        get_controls.clone(),
        &on_action,
    );
    let mut rows: Vec<PrefRow> = state
        .characters
        .catalog
        .iter()
        .map(|info| {
            character_row(
                state,
                info,
                controls,
                kit,
                layer,
                get_controls.clone(),
                &on_action,
            )
        })
        .collect();
    if rows.is_empty() {
        rows.push(pref_info_row(
            "No characters found",
            Some("Open the characters folder to add one."),
            "0 characters",
            kit,
        ));
    }

    let header = row()
        .items_center()
        .gap(6.0)
        .child(
            TactileButton::new("pref-chars-open-folder", "")
                .icon("boxxy-folder-open-symbolic")
                .a11y_label("Open Characters Folder")
                .build(kit)
                .on_press(send(PreferencesAction::HostSignal(
                    PreferencesHostSignal::OpenCharactersFolder,
                ))),
        )
        .child(
            TactileButton::new("pref-chars-browse-store", "Browse Store…")
                .icon("boxxy-up-arrow-in-a-star-symbolic")
                .tone(TactileTone::Highlight)
                .build(kit)
                .on_press(send(PreferencesAction::HostSignal(
                    PreferencesHostSignal::OpenStore,
                ))),
        );

    PrefPage::new(22.0)
        .child(pref_group("You", vec![you]))
        .child(pref_group_with_header(
            "Available Characters",
            Some(
                "Drag to reorder. Changes in the characters folder apply automatically, and you \
                 can also ask Boxxy to create a new character.",
            ),
            Some(header),
            rows,
        ))
        .child(pref_card(
            "pref-boxed-characters-turns",
            vec![
                pref_nav_row(
                    "pref-chars-turn-limit",
                    "Character Chat Turn Limit",
                    Some(
                        "Set how long characters may talk to each other in Toolbox & Permissions.",
                    ),
                    kit,
                    send(PreferencesAction::SelectCategory(
                        PreferencesCategory::Toolbox,
                    )),
                )
                .keywords("autonomous turns"),
            ],
        ))
        .child(pref_group(
            "Manage",
            vec![
                pref_action_row(
                    "pref-chars-reset-defaults",
                    "Reset to Defaults",
                    Some("Restores the three bundled characters and removes all others."),
                    "Reset…",
                    TactileTone::Destructive,
                    kit,
                    send(act(CharacterAction::AskReset)),
                )
                .keywords("personas restore"),
            ],
        ))
}

/// A color picker for `color`. It follows the color while it is closed.
fn color_picker<S, L>(
    key: String,
    label: String,
    color: String,
    controls: &PreferencesLiveControls,
    lens: L,
    on_commit: impl Fn(&mut S, String) + 'static,
) -> ColorSwatchPicker<S>
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + 'static,
{
    let mut shown = controls
        .character_colors
        .get(&key)
        .cloned()
        .unwrap_or_default();
    follow_color(&mut shown, &color);
    let id = key.clone();
    ColorSwatchPicker::new(key, &shown, move |st: &mut S| {
        let picker = lens(st).character_colors.entry(id.clone()).or_default();
        follow_color(picker, &color);
        picker
    })
    .label(label)
    .filled()
    .preset_pairs(ACCENT_PRESETS)
    .on_commit(move |st: &mut S, hex, _| on_commit(st, hex))
}

fn follow_color(picker: &mut ColorSwatchPickerState, color: &str) {
    if !picker.open {
        picker.sync_hex_str(color);
    }
}

fn user_row<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls: Option<L>,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let profile = &state.settings.user_profile;
    let name = profile.display_name.trim();
    let shown_name = if name.is_empty() {
        boxxy_sys_utils::account_name()
    } else {
        name
    };
    let Some(lens) = get_controls else {
        return pref_info_row(NAME_TITLE, None, shown_name, kit).keywords(USER_WORDS);
    };
    let send = |job: CharacterJob| {
        let on_action = on_action.clone();
        move |st: &mut S| on_action(st, act(CharacterAction::Run(job.clone())))
    };
    let tok = boxxy_tokens(kit);
    let custom_color = profile.color.as_deref().filter(|c| is_valid_hex_color(c));
    let color = custom_color.unwrap_or(DEFAULT_USER_COLOR);

    let (on_color, on_reset) = (on_action.clone(), on_action.clone());
    let picker = color_picker(
        "pref-user-color".to_string(),
        "Your color".to_string(),
        color.to_string(),
        controls,
        lens.clone(),
        move |st: &mut S, hex| on_color(st, act(CharacterAction::SetUserColor(Some(hex)))),
    )
    .on_reset(custom_color.is_some(), move |st: &mut S| {
        on_reset(st, act(CharacterAction::SetUserColor(None)));
    })
    .build(kit, layer);

    let on_name = on_action.clone();
    let read = lens.clone();
    let entry = BoxedEntryRow::new(
        "pref-user-name",
        NAME_TITLE,
        &controls.user_name_edit,
        move |st: &mut S| &mut lens(st).user_name_edit,
    )
    .placeholder(boxxy_sys_utils::account_name())
    .show_edit_button(false)
    .on_change(move |st: &mut S, _| {
        let name = read(st).user_name_edit.text.clone();
        on_name(st, act(CharacterAction::SetUserName(name)));
    })
    .on_commit(|_: &mut S, tx| tx.blur())
    .trailing(picker)
    .build(kit);

    PrefRow::labeled(
        row()
            .w_full()
            .items_center()
            .pl(14.0)
            .pr(4.0)
            .py(4.0)
            .child(
                EditableAvatar::new("pref-user-avatar", initials(shown_name))
                    .pixels(cached_user_avatar())
                    .loading(state.avatar_loading)
                    .accent(parse_rune_color(color, tok.accent))
                    .build(
                        kit,
                        send(CharacterJob::PickAvatar),
                        send(CharacterJob::RemoveAvatar),
                    ),
            )
            .child(el().grow(1.0).min_w(0.0).child(entry)),
        NAME_TITLE,
        None,
    )
    .keywords(USER_WORDS)
}

/// Who made a character, unless it came with Boxxy.
fn subtitle(info: &CharacterInfo) -> String {
    let duties = info.config.duties.trim();
    if bundled_default_avatar(&info.config.name).is_some() {
        return duties.to_string();
    }
    match info.package_attribution() {
        Some(made_by) if duties.is_empty() => made_by,
        Some(made_by) => format!("{duties} · {made_by}"),
        None => duties.to_string(),
    }
}

fn search_words(info: &CharacterInfo) -> String {
    let mut words = format!(
        "personas agents {} {}",
        info.config.display_name, info.config.name
    );
    if let Some(manifest) = &info.manifest {
        let package = &manifest.package;
        let more = package.authors.iter().chain(&package.tags);
        for word in std::iter::once(&package.description).chain(more) {
            words.push(' ');
            words.push_str(word);
        }
    }
    words
}

#[allow(clippy::too_many_lines)]
fn character_row<S, L>(
    state: &PreferencesUiState,
    info: &CharacterInfo,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls: Option<L>,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let list = &state.characters;
    let slug = &info.config.name;
    let title = full_character_title(info);
    let subtitle = subtitle(info);
    let color = parse_rune_color(&info.config.color, tok.accent);
    let several = list.catalog.len() > 1;

    let mut trailing = row().items_center().gap(8.0);
    if list.is_active(&info.config.id) {
        trailing = trailing.child(build_badge_pill("Active", true, &tok));
    }
    trailing = trailing.child(if let Some(lens) = get_controls {
        let (on_color, on_reset) = (on_action.clone(), on_action.clone());
        let can_reset = list.custom_colors.contains(slug);
        let reset = CharacterJob::ResetColor { slug: slug.clone() };
        let slug = slug.clone();
        color_picker(
            format!("pref-char-color-{slug}"),
            format!("{title}'s color"),
            info.config.color.clone(),
            controls,
            lens,
            move |st: &mut S, color| {
                let slug = slug.clone();
                on_color(st, act(CharacterAction::SetColor { slug, color }));
            },
        )
        .on_reset(can_reset, move |st: &mut S| {
            on_reset(st, act(CharacterAction::Run(reset.clone())));
        })
        .build(kit, layer)
    } else {
        color_well(color, kit)
    });
    let remove = TactileButton::icon_only(
        format!("pref-char-remove-{slug}"),
        "boxxy-user-trash-symbolic",
        if several {
            format!("Remove {title}")
        } else {
            "At least one character must remain".to_string()
        },
    )
    .icon_color(tok.destructive_text)
    .disabled(!several)
    .build(kit);
    trailing = trailing.child(if several {
        let on_remove = on_action.clone();
        let slug = slug.clone();
        remove.on_press(move |st: &mut S| {
            on_remove(st, act(CharacterAction::AskRemove(slug.clone())));
        })
    } else {
        remove
    });

    let mut labels = row().items_center().gap(10.0);
    if several {
        labels = labels.child(
            el().key(format!("pref-char-drag-{slug}"))
                .size(20.0, 36.0)
                .center()
                .a11y_hidden()
                .cursor(Cursor::Grab)
                .drag_payload(DraggedCharacter(slug.clone()))
                .drag_preview_label(title.clone())
                .child(boxxy_gpa::icon_el(
                    "boxxy-drag-handle-symbolic",
                    16.0,
                    tok.card_fg.alpha(0.7),
                )),
        );
    }
    let labels = labels
        .child(round_avatar(
            cached_avatar(info).as_ref(),
            &title,
            color,
            ROW_AVATAR_SIZE,
        ))
        .child(pref_row_labels(
            &title,
            (!subtitle.is_empty()).then_some(subtitle.as_str()),
            kit,
        ));

    let row_el = drop_place(
        pref_row_container(labeled_row(labels, trailing)).key(format!("pref-char-{slug}")),
        list.drop_target.as_ref() == Some(slug),
        slug,
        &tok,
        on_action,
    );
    PrefRow::labeled(row_el, &title, Some(&subtitle)).keywords(&search_words(info))
}

/// Lets other characters be dropped on this row to take its place.
fn drop_place<S: 'static>(
    row_el: El,
    is_target: bool,
    slug: &str,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> El {
    let (on_hover, on_drop) = (on_action.clone(), on_action.clone());
    let (own, over, to) = (slug.to_string(), slug.to_string(), slug.to_string());
    let row_el = row_el
        .accepts_payload(move |_: &S, payload| {
            payload
                .downcast_ref::<DraggedCharacter>()
                .is_some_and(|dragged| dragged.0 != own)
        })
        .on_payload_hover(move |st: &mut S, hover: &PayloadHover, _: &mut Tx| {
            let is_over = match hover.phase() {
                PayloadHoverPhase::Enter => true,
                PayloadHoverPhase::Leave => false,
                PayloadHoverPhase::Over => return,
            };
            on_hover(
                st,
                act(CharacterAction::DragOver {
                    slug: over.clone(),
                    over: is_over,
                }),
            );
        })
        .on_payload_drop_as(move |st: &mut S, dragged: &DraggedCharacter, _, _| {
            on_drop(
                st,
                act(CharacterAction::Move {
                    slug: dragged.0.clone(),
                    to: to.clone(),
                }),
            );
        });
    if is_target {
        row_el.fill(tok.accent.alpha(0.22))
    } else {
        row_el
    }
}

/// What to focus once [`PreferencesUiState::avatar_crop`] is set.
#[must_use]
pub fn avatar_crop_focus() -> String {
    AvatarCropDialog::canvas_key(CROP_KEY)
}

/// The questions and the picture cropper that this page can open over the dialog.
pub(super) fn character_modals<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> Vec<El> {
    let mut modals = Vec::new();
    if let Some(crop) = &state.avatar_crop {
        modals.push(crop_modal(crop, kit, on_action));
    }
    if let Some(info) = state
        .removing_character
        .as_deref()
        .and_then(|slug| state.characters.find(slug))
    {
        let name = full_character_title(info);
        let body = if state.characters.is_active(&info.config.id) {
            format!(
                "{name} is in use in an open session. Removing this character deletes its \
                 folder, and its conversations go to another available character."
            )
        } else {
            format!(
                "This deletes {name}'s folder. Past conversations with this character go to your \
                 first available character."
            )
        };
        modals.push(confirm_modal(
            "pref-confirm-remove-character",
            &format!("Remove {name}?"),
            &body,
            "Remove",
            act(CharacterAction::CancelRemove),
            act(CharacterAction::ConfirmRemove),
            kit,
            on_action.clone(),
        ));
    }
    if state.confirm_reset_characters {
        modals.push(confirm_modal(
            "pref-confirm-reset-characters",
            "Reset to Default Characters?",
            "This permanently deletes every character folder, including your own characters and \
             changes, and restores Niko, Levi and Kuro. This cannot be undone.",
            "Remove and Reset",
            act(CharacterAction::CancelReset),
            act(CharacterAction::ConfirmReset),
            kit,
            on_action.clone(),
        ));
    }
    modals
}

fn crop_modal<S: 'static>(
    crop: &AvatarCropState,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> El {
    let send = |action: CharacterAction| {
        let on_action = on_action.clone();
        move |st: &mut S| on_action(st, act(action.clone()))
    };
    let on_crop = on_action.clone();
    let card = AvatarCropDialog::new(CROP_KEY, crop)
        .build(
            kit,
            move |st: &mut S, action| on_crop(st, act(CharacterAction::CropAvatar(action))),
            send(CharacterAction::CancelAvatar),
            send(CharacterAction::Run(CharacterJob::SaveAvatar)),
        )
        .role("dialog")
        .label("Crop Your Picture")
        // Keeps clicks between the controls from reaching the backdrop.
        .on_press(|_: &mut S| {})
        .focusable(false);
    el().key("pref-crop-avatar-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .dialog_layer(&boxxy_tokens(kit))
        .child(
            el().key("pref-crop-avatar-backdrop")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .on_press(send(CharacterAction::CancelAvatar)),
        )
        .child(card)
}
