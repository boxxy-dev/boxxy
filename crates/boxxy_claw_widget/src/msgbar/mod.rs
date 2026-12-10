pub mod attachment;
pub mod autocomplete;
pub mod file_index;
pub mod history;

use boxxy_claw_protocol::AgentStatus;
use gtk4 as gtk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub use attachment::{Attachment, AttachmentManager, AttachmentPayload};

type SubmitHook = Rc<RefCell<Option<Box<dyn Fn(&str)>>>>;
type ClearHook = Rc<RefCell<Option<Box<dyn Fn()>>>>;
type BtwHook = Rc<RefCell<Option<Box<dyn Fn(&str)>>>>;

const MAX_STASHED_QUEUED_DRAFTS: usize = 24;

#[derive(Debug, Clone)]
struct QueuedDraftEntry {
    id: uuid::Uuid,
    text: String,
    attachments: Vec<Attachment>,
}

pub struct MsgBarComponent {
    pub widget: gtk::Box,
    pub entry: gtk::TextView,
    placeholder_label: gtk::Label,
    default_placeholder: Rc<RefCell<String>>,
    thinking_hint_active: Rc<Cell<bool>>,
    pub is_active: Rc<Cell<bool>>,
    pub attachment_mgr: AttachmentManager,
    queued_drafts: Rc<RefCell<std::collections::VecDeque<QueuedDraftEntry>>>,
    refresh_highlights: Rc<dyn Fn(&gtk::TextBuffer)>,
    pub history: Rc<RefCell<history::MsgHistory>>,
    pub claw_toggle: gtk::Button,
    pub add_files_btn: gtk::Button,
    pub sleep_toggle: gtk::Button,
    pub pin_toggle: gtk::Button,
    pub web_search_toggle: gtk::Button,
    pub vibe_toggle: gtk::Button,
    sleep_switch: gtk::Switch,
    pin_switch: gtk::Switch,
    web_switch: gtk::Switch,
    vibe_switch: gtk::Switch,
    right_badges: gtk::Box,
    sleep_indicator: gtk::Image,
    vibe_indicator: gtk::Image,
    pub claw_state: Rc<Cell<bool>>,
    pub sleep_state: Rc<Cell<bool>>,
    pub pin_state: Rc<Cell<bool>>,
    pub web_search_state: Rc<Cell<bool>>,
    pub vibe_state: Rc<Cell<bool>>,
    /// True while an ephemeral `/btw` side question is actively running in the background.
    pub btw_busy: Rc<Cell<bool>>,
    /// Current character UUID for placeholder and mention context
    pub character_id: Rc<RefCell<Option<String>>>,
    /// Live working directory of the host terminal pane for `@` file autocomplete
    pub working_dir: Rc<RefCell<Option<String>>>,
    /// When true, the msgbar does not hide itself on Enter/Escape — its
    /// enclosing container (e.g. the claw overlay drawer) owns visibility.
    embedded: Rc<Cell<bool>>,
    on_submit_hook: SubmitHook,
    on_clear_hook: ClearHook,
    on_btw_hook: BtwHook,
    status_popover: gtk::Popover,
    autocomplete: Rc<boxxy_core_widgets::autocomplete::AutocompleteController>,
}

impl MsgBarComponent {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn new<
        F: Fn(AttachmentPayload) + 'static,
        C: Fn() + 'static,
        T1: Fn(bool) + 'static,
        T2: Fn(bool) + 'static,
        T3: Fn(bool) + 'static,
        T4: Fn(bool) + 'static,
        T5: Fn(bool) + 'static,
    >(
        on_submit: F,
        on_cancel: C,
        on_claw_toggle: T1,
        on_sleep_toggle: T2,
        on_pin_toggle: T3,
        on_web_search_toggle: T4,
        on_vibe_toggle: T5,
    ) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.set_halign(gtk::Align::Fill);
        widget.set_valign(gtk::Align::Start);
        // We style it to look native
        widget.add_css_class("boxxy-msgbar");
        widget.add_css_class("background");
        // Remove app-notification as it adds margins and rounded corners
        widget.set_visible(false);

        let attachment_mgr = AttachmentManager::new();

        // Group the left status/avatar badges in a box with `valign(Start)` so they stay
        // anchored to the first line when the text input wraps across multiple lines.
        let left_badges = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        left_badges.set_valign(gtk::Align::Start);
        widget.append(&left_badges);

        let entry = gtk::TextView::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .build();
        attachment_mgr.bind_entry(&entry);

        let default_placeholder_str =
            "Type your message... (@file: attach, :character: mention, /: commands)";
        let default_placeholder = Rc::new(RefCell::new(default_placeholder_str.to_string()));
        let placeholder_label = gtk::Label::builder()
            .label(default_placeholder_str)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Center)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .can_target(false)
            .can_focus(false)
            .css_classes(["msgbar-placeholder"])
            .build();

        let entry_overlay = gtk::Overlay::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .child(&entry)
            .build();
        entry_overlay.add_overlay(&placeholder_label);

        let file_tag = gtk::TextTag::builder()
            .name("mention-file")
            .foreground("#62a0ea")
            .weight(600)
            .build();
        let char_tag = gtk::TextTag::builder()
            .name("mention-char")
            .foreground("#c061cb")
            .weight(600)
            .build();
        let attachment_tag = gtk::TextTag::builder()
            .name("mention-attachment")
            .foreground("#62a0ea")
            .weight(700)
            .build();
        entry.buffer().tag_table().add(&file_tag);
        entry.buffer().tag_table().add(&char_tag);
        entry.buffer().tag_table().add(&attachment_tag);

        let refresh_highlights: Rc<dyn Fn(&gtk::TextBuffer)> = {
            let att_mgr_for_buf = attachment_mgr.clone();
            let last_mention_colors: Rc<RefCell<(String, String)>> =
                Rc::new(RefCell::new((String::new(), String::new())));
            Rc::new(move |buf: &gtk::TextBuffer| {
                highlight_input_mentions(
                    buf,
                    &att_mgr_for_buf,
                    &file_tag,
                    &char_tag,
                    &attachment_tag,
                    &last_mention_colors,
                );
            })
        };

        let placeholder_for_buf = placeholder_label.clone();
        let refresh_for_changed = refresh_highlights.clone();
        entry.buffer().connect_changed(move |buf| {
            placeholder_for_buf.set_visible(buf.char_count() == 0);
            refresh_for_changed(buf);
        });

        // Default app font, not terminal monospace. The msgbar is
        // chat-chrome inside the drawer; monospace made it feel like a
        // shell prompt.

        let plus_icon = gtk::Image::builder()
            .icon_name("boxxy-plus-symbolic")
            .pixel_size(16)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();

        let claw_toggle = gtk::Button::builder()
            .child(&plus_icon)
            .css_classes(["flat", "circular", "image-button", "msgbar-plus-btn"])
            .tooltip_text("Add photos & files or session options (/vibe, /sleep, /pin, /web)")
            .margin_start(2)
            .margin_end(6)
            .margin_top(1)
            .margin_bottom(1)
            .valign(gtk::Align::Center)
            .can_focus(false)
            .build();

        let claw_state = Rc::new(Cell::new(false));
        let btw_busy = Rc::new(Cell::new(false));
        let character_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let working_dir: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

        left_badges.append(&claw_toggle);

        let status_popover = gtk::Popover::builder()
            .position(gtk::PositionType::Top)
            .halign(gtk::Align::Start)
            .has_arrow(false)
            .autohide(true)
            .css_classes(["msgbar-options-popover"])
            .build();
        status_popover.set_parent(&claw_toggle);
        let popover_for_destroy = status_popover.clone();
        claw_toggle.connect_destroy(move |_| {
            popover_for_destroy.unparent();
        });

        let popover_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        popover_box.set_margin_top(4);
        popover_box.set_margin_bottom(4);
        popover_box.set_margin_start(4);
        popover_box.set_margin_end(4);
        status_popover.set_child(Some(&popover_box));

        let popover_for_click = status_popover.clone();
        claw_toggle.connect_clicked(move |_| {
            if popover_for_click.is_visible() {
                popover_for_click.popdown();
            } else {
                popover_for_click.popup();
            }
        });

        let on_sleep_toggle_rc = Rc::new(on_sleep_toggle);
        let on_pin_toggle_rc = Rc::new(on_pin_toggle);
        let on_web_search_toggle_rc = Rc::new(on_web_search_toggle);
        let on_vibe_toggle_rc = Rc::new(on_vibe_toggle);

        let make_popover_row = |icon_name: &str, title: &str| -> (gtk::Button, gtk::Switch) {
            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let img = gtk::Image::from_icon_name(icon_name);
            img.add_css_class("dim-label");
            let title_lbl = gtk::Label::builder()
                .label(title)
                .xalign(0.0)
                .hexpand(true)
                .build();
            let sw = gtk::Switch::builder()
                .valign(gtk::Align::Center)
                .can_focus(false)
                .can_target(false)
                .build();
            row_box.append(&img);
            row_box.append(&title_lbl);
            row_box.append(&sw);

            let btn = gtk::Button::builder()
                .child(&row_box)
                .css_classes(["flat", "msgbar-popover-row"])
                .can_focus(false)
                .build();
            (btn, sw)
        };

        let (sleep_toggle, sleep_switch) = make_popover_row("boxxy-bedtime-symbolic", "Sleep Mode");
        sleep_toggle.set_tooltip_text(Some("Sleep Mode (Passive Observer)"));

        let sleep_state = Rc::new(Cell::new(false));
        let sleep_state_clone = sleep_state.clone();
        let on_sleep_cb = on_sleep_toggle_rc.clone();
        sleep_toggle.connect_clicked(move |_| {
            let next = !sleep_state_clone.get();
            on_sleep_cb(next);
        });

        popover_box.append(&sleep_toggle);

        let (pin_toggle, pin_switch) = make_popover_row("boxxy-view-pin-symbolic", "Pin Session");
        pin_toggle.set_tooltip_text(Some("Pin this session"));

        let pin_state = Rc::new(Cell::new(false));
        let pin_state_clone = pin_state.clone();
        let on_pin_cb = on_pin_toggle_rc.clone();
        pin_toggle.connect_clicked(move |_| {
            let next = !pin_state_clone.get();
            on_pin_cb(next);
        });

        popover_box.append(&pin_toggle);

        let (web_search_toggle, web_switch) =
            make_popover_row("boxxy-globe-symbolic", "Web Search");
        web_search_toggle.set_tooltip_text(Some("Enable Web Search"));

        let web_search_state = Rc::new(Cell::new(false));
        let web_search_state_clone = web_search_state.clone();
        let on_web_cb = on_web_search_toggle_rc.clone();
        web_search_toggle.connect_clicked(move |_| {
            let next = !web_search_state_clone.get();
            on_web_cb(next);
        });

        popover_box.append(&web_search_toggle);

        let (vibe_toggle, vibe_switch) = make_popover_row("boxxy-vibe-symbolic", "Vibe Mode");
        vibe_toggle.set_tooltip_text(Some(
            "Vibe Mode (Auto-run safe commands and workspace edits)",
        ));

        let vibe_state = Rc::new(Cell::new(false));
        let vibe_state_clone = vibe_state.clone();
        let on_vibe_cb = on_vibe_toggle_rc.clone();
        vibe_toggle.connect_clicked(move |_| {
            let next = !vibe_state_clone.get();
            on_vibe_cb(next);
        });

        popover_box.append(&vibe_toggle);

        let menu_sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        menu_sep.set_margin_top(4);
        menu_sep.set_margin_bottom(4);
        menu_sep.set_margin_start(4);
        menu_sep.set_margin_end(4);
        popover_box.append(&menu_sep);

        let add_files_row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let add_files_icon = gtk::Image::builder()
            .icon_name("boxxy-folder-open-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["dim-label"])
            .build();
        let add_files_text_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
        add_files_text_box.set_hexpand(true);
        add_files_text_box.set_valign(gtk::Align::Center);

        let add_files_title = gtk::Label::builder()
            .label("Add photos & files")
            .xalign(0.0)
            .build();
        let add_files_subtitle = gtk::Label::builder()
            .label("Images, text & code · Max 10 MB")
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        add_files_text_box.append(&add_files_title);
        add_files_text_box.append(&add_files_subtitle);
        add_files_row_box.append(&add_files_icon);
        add_files_row_box.append(&add_files_text_box);

        let add_files_btn = gtk::Button::builder()
            .child(&add_files_row_box)
            .css_classes(["flat", "msgbar-popover-row"])
            .tooltip_text("Attach PNG, JPEG, WebP, or GIF images and UTF-8 text or code files")
            .can_focus(false)
            .build();
        {
            let popover_for_add = status_popover.clone();
            let att_mgr_for_add = attachment_mgr.clone();
            let entry_for_add = entry.clone();
            let cwd_for_add = working_dir.clone();
            add_files_btn.connect_clicked(move |btn| {
                popover_for_add.popdown();
                let cwd = cwd_for_add.borrow().clone();
                att_mgr_for_add.prompt_and_attach_files(btn, &entry_for_add, cwd.as_deref());
            });
        }
        popover_box.append(&add_files_btn);

        widget.append(&entry_overlay);

        // Trailing status indicators inside the right end of the input bar (Discord-style)
        let right_badges = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        right_badges.set_valign(gtk::Align::Center);
        right_badges.set_margin_start(6);
        right_badges.set_margin_end(8);
        right_badges.set_visible(false);

        let sleep_indicator = gtk::Image::builder()
            .icon_name("boxxy-bedtime-symbolic")
            .pixel_size(16)
            .valign(gtk::Align::Center)
            .tooltip_text("Sleep Mode Active")
            .css_classes(["warning", "msgbar-status-icon"])
            .visible(false)
            .build();
        right_badges.append(&sleep_indicator);

        let vibe_indicator = gtk::Image::builder()
            .icon_name("boxxy-vibe-symbolic")
            .pixel_size(16)
            .valign(gtk::Align::Center)
            .tooltip_text("Vibe Mode Active")
            .css_classes(["warning", "msgbar-status-icon"])
            .visible(false)
            .build();
        right_badges.append(&vibe_indicator);

        widget.append(&right_badges);

        let is_active = Rc::new(Cell::new(false));
        let thinking_hint_active = Rc::new(Cell::new(false));
        let queued_drafts: Rc<RefCell<std::collections::VecDeque<QueuedDraftEntry>>> =
            Rc::new(RefCell::new(std::collections::VecDeque::new()));
        let history = Rc::new(RefCell::new(history::MsgHistory::new()));
        let embedded = Rc::new(Cell::new(false));
        let on_submit_hook: SubmitHook = Rc::new(RefCell::new(None));
        let on_clear_hook: ClearHook = Rc::new(RefCell::new(None));
        let on_btw_hook: BtwHook = Rc::new(RefCell::new(None));

        let on_submit_rc = Rc::new(on_submit);
        let on_cancel_rc = Rc::new(on_cancel);
        let on_claw_toggle_rc = Rc::new(on_claw_toggle);

        let submit_action: Rc<dyn Fn()> = {
            let entry = entry.clone();
            let attachment_mgr = attachment_mgr.clone();
            let queued_drafts = queued_drafts.clone();
            let history = history.clone();
            let on_submit = on_submit_rc;
            let on_claw_toggle = on_claw_toggle_rc;
            let on_sleep_toggle = on_sleep_toggle_rc;
            let on_pin_toggle = on_pin_toggle_rc;
            let on_web_search_toggle = on_web_search_toggle_rc;
            let on_vibe_toggle = on_vibe_toggle_rc;
            let claw_state = claw_state.clone();
            let character_id = character_id.clone();
            let sleep_state = sleep_state.clone();
            let pin_state = pin_state.clone();
            let web_search_state = web_search_state.clone();
            let vibe_state = vibe_state.clone();
            let on_submit_hook = on_submit_hook.clone();
            let on_clear_hook = on_clear_hook.clone();
            let on_btw_hook = on_btw_hook.clone();
            let btw_busy = btw_busy.clone();
            let embedded = embedded.clone();
            let is_active = is_active.clone();
            let widget = widget.clone();

            Rc::new(move || {
                let buf = entry.buffer();
                let original_text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();

                let is_incognito_active = claw_state.get()
                    && character_id
                        .borrow()
                        .as_deref()
                        .is_some_and(boxxy_claw_protocol::characters::is_incognito_character);

                let trimmed_input = original_text.trim();
                if let Some((boxxy_claw_protocol::SlashCommand::Btw, args)) =
                    boxxy_claw_protocol::SlashCommand::parse(trimmed_input)
                {
                    if btw_busy.get() {
                        // A `/btw` query is already running: never clobber it or erase a newly typed question;
                        // open the live Peek dialog so the user can view progress or cancel it explicitly.
                        if args.is_empty() {
                            buf.set_text("");
                        }
                        if let Some(hook) = on_btw_hook.borrow().as_ref() {
                            hook("");
                        }
                        return;
                    }
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text.clone(), Vec::new());
                    }
                    let owned_args = args.to_string();
                    buf.set_text("");
                    if let Some(hook) = on_btw_hook.borrow().as_ref() {
                        hook(&owned_args);
                    }
                    return;
                }

                let is_incognito_cmd = trimmed_input.eq_ignore_ascii_case("/incognito")
                    || trimmed_input
                        .get(..11)
                        .is_some_and(|p| p.eq_ignore_ascii_case("/incognito "));
                if is_incognito_cmd {
                    if claw_state.get() {
                        // /incognito is only allowed when starting a new session
                        attachment_mgr.with_sync_suppressed(|| {
                            buf.set_text("");
                        });
                        attachment_mgr.clear();
                        return;
                    }
                    let inline_msg = trimmed_input.get(10..).map_or_default(str::trim);
                    let payload_prefix = if inline_msg.is_empty() {
                        "/incognito".to_string()
                    } else {
                        format!("/incognito {inline_msg}")
                    };
                    let payload = if inline_msg.is_empty() {
                        AttachmentPayload {
                            prompt_id: None,
                            text: payload_prefix,
                            images: Vec::new(),
                            image_meta: Vec::new(),
                        }
                    } else {
                        let mut built = attachment_mgr.build_payload(&payload_prefix);
                        built.prompt_id = Some(uuid::Uuid::new_v4());
                        built
                    };
                    attachment_mgr.with_sync_suppressed(|| {
                        buf.set_text("");
                    });
                    attachment_mgr.clear();
                    if let Some(hook) = on_submit_hook.borrow().as_ref() {
                        hook(&payload.text);
                    }
                    on_submit(payload);
                    return;
                }

                let no_attachments = attachment_mgr.get_attachments().is_empty();

                if trimmed_input.eq_ignore_ascii_case("/models") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                    }
                    buf.set_text("");
                    if let Some(root) = entry.root() {
                        let _ = gtk::prelude::WidgetExt::activate_action(
                            &root,
                            "win.model-selection",
                            None,
                        );
                    }
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/store") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                    }
                    buf.set_text("");
                    if let Some(root) = entry.root() {
                        let _ =
                            gtk::prelude::WidgetExt::activate_action(&root, "win.boxxy-store", None);
                    }
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/resume") && no_attachments {
                    if is_incognito_active {
                        buf.set_text("");
                        return;
                    }
                    buf.set_text("/resume ");
                    let end = buf.end_iter();
                    buf.place_cursor(&end);
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/vibe") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                        let next = !vibe_state.get();
                        on_vibe_toggle(next);
                    }
                    buf.set_text("");
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/sleep") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                        if claw_state.get() {
                            let next = !sleep_state.get();
                            on_sleep_toggle(next);
                        }
                    }
                    buf.set_text("");
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/pin") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                        if claw_state.get() {
                            let next = !pin_state.get();
                            on_pin_toggle(next);
                        }
                    }
                    buf.set_text("");
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/web") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                        if boxxy_preferences::Settings::load().enable_web_search {
                            let next = !web_search_state.get();
                            on_web_search_toggle(next);
                        }
                    }
                    buf.set_text("");
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/code") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                    }
                    buf.set_text("");
                    let settings = boxxy_preferences::Settings::update(|s| {
                        s.always_show_code_blocks = !s.always_show_code_blocks;
                    });
                    boxxy_viewer::set_always_expand_code_blocks(settings.always_show_code_blocks);
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/clear") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                    }
                    buf.set_text("");
                    if claw_state.get()
                        && let Some(hook) = on_clear_hook.borrow().as_ref()
                    {
                        hook();
                    }
                    return;
                }

                if trimmed_input.eq_ignore_ascii_case("/exit") && no_attachments {
                    if !is_incognito_active {
                        history.borrow_mut().push(original_text, Vec::new());
                    }
                    buf.set_text("");
                    if claw_state.get() {
                        on_claw_toggle(false);
                    }
                    return;
                }

                if (trimmed_input.eq_ignore_ascii_case("/stop")
                    || trimmed_input.eq_ignore_ascii_case("/undo"))
                    && no_attachments
                    && !claw_state.get()
                {
                    history.borrow_mut().push(original_text, Vec::new());
                    buf.set_text("");
                    return;
                }

                let mut payload = attachment_mgr.build_payload(&original_text);

                if !payload.text.trim().is_empty() || !payload.images.is_empty() {
                    let minted_id = uuid::Uuid::new_v4();
                    payload.prompt_id = Some(minted_id);
                    let submitted_attachments = attachment_mgr.get_attachments();
                    {
                        let mut drafts = queued_drafts.borrow_mut();
                        if drafts.len() >= MAX_STASHED_QUEUED_DRAFTS {
                            drafts.pop_front();
                        }
                        drafts.push_back(QueuedDraftEntry {
                            id: minted_id,
                            text: original_text.clone(),
                            attachments: submitted_attachments.clone(),
                        });
                    }
                    if let Some(hook) = on_submit_hook.borrow().as_ref() {
                        hook(&payload.text);
                    }
                    if !is_incognito_active {
                        history
                            .borrow_mut()
                            .push(original_text, submitted_attachments);
                    }
                    on_submit(payload);
                    attachment_mgr.with_sync_suppressed(|| {
                        buf.set_text("");
                    });
                }

                attachment_mgr.clear();

                // When embedded in a drawer, visibility is owned by the
                // container; self-hiding would leave an empty strip in the UI.
                if !embedded.get() {
                    is_active.set(false);
                    widget.set_visible(false);
                }
            })
        };

        let mut providers: Vec<Box<dyn boxxy_core_widgets::autocomplete::CompletionProvider>> = vec![
            Box::new(autocomplete::FileCompletionProvider::new(
                working_dir.clone(),
                Some(entry.downgrade()),
            )),
            Box::new(autocomplete::AgentCompletionProvider::new(
                character_id.clone(),
            )),
            Box::new(autocomplete::DebateCompletionProvider::new(
                character_id.clone(),
            )),
            Box::new(autocomplete::DramaCompletionProvider::new(
                character_id.clone(),
            )),
            Box::new(autocomplete::CommandCompletionProvider::new(
                claw_state.clone(),
                character_id.clone(),
                sleep_state.clone(),
                pin_state.clone(),
                web_search_state.clone(),
                vibe_state.clone(),
                btw_busy.clone(),
            )),
            Box::new(autocomplete::ResumeCompletionProvider::new(Some(
                entry.downgrade(),
            ))),
        ];
        // Sort by trigger length descending to ensure "/resume ", "/debate ", and "/drama " match before "/"
        providers.sort_by_key(|a| std::cmp::Reverse(a.trigger().len()));

        let autocomplete_submit = submit_action.clone();
        let working_dir_for_frecency = working_dir.clone();
        let autocomplete_ctrl = boxxy_core_widgets::autocomplete::AutocompleteController::new(
            &entry,
            providers,
            Some(Box::new(move |replacement| {
                if replacement.starts_with('@') && !replacement.ends_with('/') {
                    let cwd = working_dir_for_frecency
                        .borrow()
                        .clone()
                        .unwrap_or_default();
                    file_index::record_file_frecency(&cwd, &replacement);
                    return;
                }
                if boxxy_claw_protocol::SlashCommand::auto_submits_on_complete(&replacement) {
                    autocomplete_submit();
                }
            })),
        );

        // Key controller for Enter submit (Shift+Enter inserts newline),
        // Up/Down history navigation, Ctrl+V paste, and Escape cancel.
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let k_active = is_active.clone();
        let k_widget = widget.clone();
        let k_embedded = embedded.clone();
        let k_entry = entry.clone();
        let k_cancel = on_cancel_rc;
        let k_attachment_mgr = attachment_mgr.clone();
        let k_history = history.clone();
        let k_submit = submit_action;

        let k_autocomplete = autocomplete_ctrl.clone();
        let k_refresh_highlights = refresh_highlights.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            let is_ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let is_shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let is_alt = state.contains(gtk::gdk::ModifierType::ALT_MASK);

            if k_autocomplete.handle_key_pressed_with_state(key, state) == glib::Propagation::Stop {
                return glib::Propagation::Stop;
            }

            if !is_ctrl && !is_shift && !is_alt {
                let atomic_op = match key {
                    gtk::gdk::Key::BackSpace => Some(attachment::AtomicKeyOp::Backspace),
                    gtk::gdk::Key::Delete | gtk::gdk::Key::KP_Delete => {
                        Some(attachment::AtomicKeyOp::Delete)
                    }
                    gtk::gdk::Key::Left | gtk::gdk::Key::KP_Left => {
                        Some(attachment::AtomicKeyOp::Left)
                    }
                    gtk::gdk::Key::Right | gtk::gdk::Key::KP_Right => {
                        Some(attachment::AtomicKeyOp::Right)
                    }
                    _ => None,
                };
                if let Some(op) = atomic_op
                    && k_attachment_mgr.handle_atomic_key(&k_entry, op)
                {
                    return glib::Propagation::Stop;
                }
            }

            if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
                if !is_shift {
                    k_submit();
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            if key == gtk::gdk::Key::Up {
                let buf = k_entry.buffer();
                let mut iter = buf.iter_at_offset(buf.cursor_position());
                if k_entry.backward_display_line(&mut iter) {
                    return glib::Propagation::Proceed;
                }
                let current_text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();
                let current_atts = k_attachment_mgr.get_attachments();
                if let Some(item) = k_history
                    .borrow_mut()
                    .navigate_up(current_text, current_atts)
                {
                    k_autocomplete.with_suppressed(|| {
                        k_attachment_mgr.with_sync_suppressed(|| {
                            buf.set_text(&item.text);
                            let end = buf.end_iter();
                            buf.place_cursor(&end);
                        });
                    });
                    k_attachment_mgr.load_attachments_for_text(item.attachments, &item.text);
                    k_refresh_highlights(&buf);
                }
                return glib::Propagation::Stop;
            }

            if key == gtk::gdk::Key::Down {
                let buf = k_entry.buffer();
                let mut iter = buf.iter_at_offset(buf.cursor_position());
                if k_entry.forward_display_line(&mut iter) {
                    return glib::Propagation::Proceed;
                }
                if let Some(item) = k_history.borrow_mut().navigate_down() {
                    k_autocomplete.with_suppressed(|| {
                        k_attachment_mgr.with_sync_suppressed(|| {
                            buf.set_text(&item.text);
                            let end = buf.end_iter();
                            buf.place_cursor(&end);
                        });
                    });
                    k_attachment_mgr.load_attachments_for_text(item.attachments, &item.text);
                    k_refresh_highlights(&buf);
                }
                return glib::Propagation::Stop;
            }

            if is_ctrl && (key == gtk::gdk::Key::v || key == gtk::gdk::Key::V) {
                k_attachment_mgr.handle_paste(&k_entry);
                return glib::Propagation::Stop;
            }

            if key == gtk::gdk::Key::Escape {
                // In embedded mode the drawer owns visibility and focus; never invoke `k_cancel()`
                // (which focuses the underlying terminal behind an open drawer).
                k_autocomplete.with_suppressed(|| {
                    k_attachment_mgr.with_sync_suppressed(|| {
                        k_entry.buffer().set_text("");
                    });
                });
                k_history.borrow_mut().reset();
                k_attachment_mgr.clear();
                if !k_embedded.get() {
                    k_active.set(false);
                    k_widget.set_visible(false);
                    k_cancel();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        entry.add_controller(key_ctrl);

        // Snap non-selection single clicks that land mid-token (`[Image 1]`) to the nearer edge.
        let click_snap = gtk::GestureClick::builder()
            .button(gtk::gdk::BUTTON_PRIMARY)
            .build();
        {
            let snap_att_mgr = attachment_mgr.clone();
            let snap_entry = entry.clone();
            click_snap.connect_released(move |_, n_press, _, _| {
                if n_press == 1 {
                    snap_att_mgr.snap_click_cursor(&snap_entry);
                }
            });
        }
        entry.add_controller(click_snap);

        // Intercept file drops in Capture phase before `GtkTextView`'s built-in
        // text drop handler can insert raw `file:///...` URIs.
        let file_drop = gtk::DropTarget::new(glib::Type::INVALID, gtk::gdk::DragAction::COPY);
        file_drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        file_drop.set_types(&[
            gtk::gdk::FileList::static_type(),
            gtk::gio::File::static_type(),
        ]);
        {
            let drop_att_mgr = attachment_mgr.clone();
            let drop_entry = entry.clone();
            let drop_cwd = working_dir.clone();
            let drop_claw_state = claw_state.clone();
            let drop_char_id = character_id.clone();
            file_drop.connect_drop(move |_, value, _, _| {
                let files = if let Ok(list) = value.get::<gtk::gdk::FileList>() {
                    list.files()
                } else if let Ok(file) = value.get::<gtk::gio::File>() {
                    vec![file]
                } else {
                    return false;
                };
                let cwd = drop_cwd.borrow().clone();
                let is_incognito = drop_claw_state.get()
                    && drop_char_id
                        .borrow()
                        .as_deref()
                        .is_some_and(boxxy_claw_protocol::characters::is_incognito_character);
                drop_att_mgr.handle_dropped_files(files, &drop_entry, cwd.as_deref(), is_incognito)
            });
        }
        widget.add_controller(file_drop);

        Self {
            widget,
            entry,
            placeholder_label,
            default_placeholder,
            thinking_hint_active,
            is_active,
            attachment_mgr,
            queued_drafts,
            refresh_highlights,
            history,
            claw_toggle,
            add_files_btn,
            sleep_toggle,
            pin_toggle,
            web_search_toggle,
            vibe_toggle,
            sleep_switch,
            pin_switch,
            web_switch,
            vibe_switch,
            right_badges,
            sleep_indicator,
            vibe_indicator,
            claw_state,
            sleep_state,
            pin_state,
            web_search_state,
            vibe_state,
            btw_busy,
            character_id,
            working_dir,
            embedded,
            on_submit_hook,
            on_clear_hook,
            on_btw_hook,
            status_popover,
            autocomplete: autocomplete_ctrl,
        }
    }

    #[must_use]
    pub fn is_status_popover_open(&self) -> bool {
        self.status_popover.is_visible()
    }

    /// Dismisses any open popup (autocomplete or session options popover) owned
    /// by the input bar. Returns `true` if a popup was open and was dismissed.
    #[must_use]
    pub fn dismiss_popups(&self) -> bool {
        if self.autocomplete.dismiss() {
            return true;
        }
        if self.status_popover.is_visible() {
            self.status_popover.popdown();
            return true;
        }
        false
    }

    pub fn set_on_submit_hook<F: Fn(&str) + 'static>(&self, hook: F) {
        *self.on_submit_hook.borrow_mut() = Some(Box::new(hook));
    }

    pub fn set_on_clear_hook<F: Fn() + 'static>(&self, hook: F) {
        *self.on_clear_hook.borrow_mut() = Some(Box::new(hook));
    }

    pub fn set_on_btw_hook<F: Fn(&str) + 'static>(&self, hook: F) {
        *self.on_btw_hook.borrow_mut() = Some(Box::new(hook));
    }

    pub fn set_text(&self, text: &str) {
        self.autocomplete.with_suppressed(|| {
            self.entry.buffer().set_text(text);
        });
    }

    /// Inserts terminal text at the cursor using `MsgBar`'s native paste behavior
    /// (`[Pasted ~N lines]` inline badge for multi-line/long blocks, plain text for short lines).
    pub fn insert_pasted_text(&self, text: &str) {
        self.autocomplete.with_suppressed(|| {
            attachment::insert_pasted_text(&self.attachment_mgr, &self.entry, text);
        });
    }

    /// Clears the active character binding and restores the default input placeholder.
    pub fn clear_character(&self) {
        *self.character_id.borrow_mut() = None;
        self.queued_drafts.borrow_mut().clear();
        let text =
            "Type your message... (@file: attach, :character: mention, /: commands)".to_string();
        *self.default_placeholder.borrow_mut() = text;
        self.sync_placeholder_label();
    }

    /// Prunes stashed submitted drafts to only those IDs still present in the active queue.
    pub fn retain_queued_drafts(&self, active_ids: &[uuid::Uuid]) {
        self.queued_drafts
            .borrow_mut()
            .retain(|entry| active_ids.contains(&entry.id));
    }

    /// Clears all stashed queued drafts (e.g. on session exit or resume).
    pub fn clear_queued_drafts(&self) {
        self.queued_drafts.borrow_mut().clear();
    }

    /// Restores a recalled queued prompt (and its inline attachments) back into the composer,
    /// merging cleanly below any draft the user may already be typing.
    pub fn restore_recalled_draft(&self, id: uuid::Uuid, fallback_text: &str) {
        let recalled = {
            let mut drafts = self.queued_drafts.borrow_mut();
            drafts
                .iter()
                .position(|d| d.id == id)
                .and_then(|idx| drafts.remove(idx))
        };

        let (recalled_text, recalled_atts) = match recalled {
            Some(entry) => (entry.text, entry.attachments),
            None => (fallback_text.to_string(), Vec::new()),
        };

        let buf = self.entry.buffer();
        let current_text = buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string();

        let merged = self.attachment_mgr.merge_recalled_for_text(
            &current_text,
            &recalled_text,
            recalled_atts,
        );

        self.autocomplete.with_suppressed(|| {
            self.attachment_mgr.with_sync_suppressed(|| {
                buf.set_text(&merged);
                let end = buf.end_iter();
                buf.place_cursor(&end);
            });
        });
        (self.refresh_highlights)(&buf);
        let _ = self.entry.grab_focus();
    }

    fn sync_placeholder_label(&self) {
        if !self.entry.is_sensitive() {
            self.placeholder_label.set_label("Esc to interrupt");
            return;
        }
        let base = self.default_placeholder.borrow().clone();
        if self.thinking_hint_active.get() {
            let stem = base.trim_end_matches('.');
            self.placeholder_label.set_label(&format!(
                "{stem}… (Enter to queue · Esc Esc to interrupt)"
            ));
        } else {
            self.placeholder_label.set_label(&base);
        }
    }

    /// Toggles the "Enter to queue · Esc Esc to interrupt" placeholder hint while a turn runs.
    pub fn set_thinking_hint(&self, thinking: bool) {
        if self.thinking_hint_active.replace(thinking) != thinking {
            self.sync_placeholder_label();
        }
    }

    /// Updates the host pane's live working directory and pre-warms the background `@` file index.
    pub fn set_working_dir(&self, cwd: Option<String>) {
        if let Some(ref dir) = cwd
            && !dir.trim().is_empty()
        {
            file_index::refresh_workspace_index_async(dir.clone(), None);
        }
        *self.working_dir.borrow_mut() = cwd;
    }

    /// Updates the placeholder text based on the active character UUID.
    pub fn set_character(&self, character_id: &str) {
        *self.character_id.borrow_mut() = Some(character_id.to_string());

        if boxxy_claw_protocol::characters::is_incognito_character(character_id) {
            let text = format!(
                "Message {} (Incognito — no context sent, nothing saved)...",
                boxxy_claw_protocol::characters::INCOGNITO_DISPLAY_NAME
            );
            *self.default_placeholder.borrow_mut() = text;
            self.sync_placeholder_label();
            return;
        }

        let registry = boxxy_claw_protocol::characters::CHARACTER_CACHE.load();
        if let Some(info) = registry.iter().find(|c| c.config.id == character_id) {
            let formatted_name = boxxy_claw_ui::resolve_character_display_name(info);
            let text = format!("Message {formatted_name}...");
            *self.default_placeholder.borrow_mut() = text;
            self.sync_placeholder_label();
        }
    }

    /// Mark the msgbar as embedded inside another container (the claw
    /// overlay drawer). Embedded mode suppresses self-hide on Enter and
    /// Escape — the container owns visibility so the agent stays reachable
    /// after each reply.
    pub fn set_embedded(&self, embedded: bool) {
        self.embedded.set(embedded);
        if embedded {
            // The drawer manages visibility directly.
            self.widget.set_visible(true);
            self.is_active.set(true);
        }
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn set_status(&self, status: AgentStatus) {
        // Reset everything
        for cls in [
            "status-active",
            "status-sleep",
            "status-error",
            "accent",
            "warning",
            "grayscale",
        ] {
            self.claw_toggle.remove_css_class(cls);
            self.sleep_toggle.remove_css_class(cls);
        }

        match status {
            AgentStatus::Waiting | AgentStatus::Working | AgentStatus::Locking { .. } => {
                self.claw_toggle.add_css_class("status-active");
                self.sleep_toggle
                    .set_tooltip_text(Some("Sleep Mode (Passive Observer)"));
                self.sleep_switch.set_active(false);
                self.sleep_state.set(false);
            }
            AgentStatus::Sleep => {
                self.claw_toggle.add_css_class("status-sleep");
                self.sleep_toggle
                    .set_tooltip_text(Some("Wake up (Resume from Sleep)"));
                self.sleep_switch.set_active(true);
                self.sleep_state.set(true);
            }
            AgentStatus::Faulted { .. } => {
                self.claw_toggle.add_css_class("status-error");
                self.sleep_switch.set_active(false);
                self.sleep_state.set(false);
            }
            AgentStatus::Off => {
                self.sleep_state.set(false);
                self.sleep_switch.set_active(false);
            }
        }
        self.sync_right_badges();
    }

    fn sync_right_badges(&self) {
        let sleeping = self.sleep_state.get();
        let vibe = self.vibe_state.get();
        self.sleep_indicator.set_visible(sleeping);
        self.vibe_indicator.set_visible(vibe);
        self.right_badges.set_visible(sleeping || vibe);
    }

    pub fn set_input_sensitive(&self, sensitive: bool) {
        if !sensitive && (self.entry.has_focus() || self.entry.focus_child().is_some()) {
            // Move focus out of GtkEntry/GtkText before disabling sensitivity so
            // GtkText receives a proper focus-out event and doesn't emit a GTK warning.
            if let Some(root) = self.entry.root() {
                gtk::prelude::RootExt::set_focus(&root, None::<&gtk::Widget>);
            }
        }
        self.entry.set_sensitive(sensitive);
        self.sync_placeholder_label();
    }

    pub fn update_ui(&self, status: AgentStatus, pinned: bool, web_search: bool, vibe: bool) {
        let active = status != AgentStatus::Off;
        let is_incognito = active
            && self
                .character_id
                .borrow()
                .as_deref()
                .is_some_and(boxxy_claw_protocol::characters::is_incognito_character);
        self.claw_state.set(active);
        self.sleep_toggle.set_sensitive(active && !is_incognito);
        self.pin_toggle.set_sensitive(active && !is_incognito);
        self.vibe_toggle.set_sensitive(!is_incognito);
        self.web_search_toggle.set_sensitive(!is_incognito);
        self.vibe_state.set(vibe && !is_incognito);
        self.set_status(status);

        self.pin_state.set(pinned);
        self.web_search_state.set(web_search);
        self.pin_switch.set_active(pinned);
        self.web_switch.set_active(web_search);
        self.vibe_switch.set_active(vibe);
        self.sync_right_badges();

        if pinned {
            self.pin_toggle.set_tooltip_text(Some("Unpin this session"));
        } else {
            self.pin_toggle.set_tooltip_text(Some("Pin this session"));
        }

        if web_search {
            self.web_search_toggle
                .set_tooltip_text(Some("Disable Web Search"));
        } else {
            self.web_search_toggle
                .set_tooltip_text(Some("Enable Web Search"));
        }

        if vibe {
            self.vibe_toggle.set_tooltip_text(Some("Disable Vibe Mode"));
        } else {
            self.vibe_toggle.set_tooltip_text(Some(
                "Vibe Mode (Auto-run safe commands and workspace edits)",
            ));
        }
    }

    pub fn set_web_search_visible(&self, visible: bool) {
        self.web_search_toggle.set_visible(visible);
    }

    /// Deliberate no-op since the merge-into-drawer refactor. The
    /// msgbar used to track the terminal font for visual continuity
    /// with the shell; now it's chat chrome and inherits the default
    /// app font. Kept to preserve the public API.
    pub const fn apply_font(&self, _font_desc: &gtk::pango::FontDescription) {}
}

/// Applies OpenCode-style live syntax highlighting (`gtk::TextTag`) to `@file`, `:character`,
/// and active inline attachment (`[Image N]`, `[File N]`, `[Snippet N]`) tokens inside the input
/// buffer while reconciling stashed/restored attachments.
fn highlight_input_mentions(
    buf: &gtk::TextBuffer,
    attachment_mgr: &AttachmentManager,
    file_tag: &gtk::TextTag,
    char_tag: &gtk::TextTag,
    attachment_tag: &gtk::TextTag,
    last_colors: &RefCell<(String, String)>,
) {
    let start = buf.start_iter();
    let end = buf.end_iter();
    buf.remove_tag(file_tag, &start, &end);
    buf.remove_tag(char_tag, &start, &end);
    buf.remove_tag(attachment_tag, &start, &end);

    let text = buf.text(&start, &end, false);
    let attachment_spans = attachment_mgr.sync_with_buffer_text(&text);

    if attachment_spans.is_empty() && !text.contains('@') && !text.contains(':') {
        return;
    }

    let (file_hex, char_hex) = boxxy_themes::app_theme::active_mention_colors();
    {
        let mut cached = last_colors.borrow_mut();
        if cached.0 != file_hex || cached.1 != char_hex {
            file_tag.set_foreground(Some(&file_hex));
            char_tag.set_foreground(Some(&char_hex));
            attachment_tag.set_foreground(Some(&file_hex));
            if let Ok(mut bg) = gtk::gdk::RGBA::parse(&file_hex) {
                bg.set_alpha(0.15);
                attachment_tag.set_background_rgba(Some(&bg));
            }
            *cached = (file_hex, char_hex);
        }
    }

    for span in &attachment_spans {
        if let (Ok(s_off), Ok(e_off)) = (i32::try_from(span.start), i32::try_from(span.end)) {
            let start_iter = buf.iter_at_offset(s_off);
            let end_iter = buf.iter_at_offset(e_off);
            buf.apply_tag(attachment_tag, &start_iter, &end_iter);
        }
    }

    if !text.contains('@') && !text.contains(':') {
        return;
    }

    let mut chars = text.chars().enumerate().peekable();
    let mut prev_ws = true;

    while let Some((token_start, ch)) = chars.next() {
        if prev_ws && (ch == '@' || ch == ':') {
            let mut token_end = token_start + 1;
            while let Some(&(next_idx, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    break;
                }
                token_end = next_idx + 1;
                chars.next();
            }
            if token_end > token_start + 1
                && let (Ok(s_off), Ok(e_off)) =
                    (i32::try_from(token_start), i32::try_from(token_end))
            {
                let start_iter = buf.iter_at_offset(s_off);
                let end_iter = buf.iter_at_offset(e_off);
                let tag = if ch == '@' { file_tag } else { char_tag };
                buf.apply_tag(tag, &start_iter, &end_iter);
            }
            prev_ws = false;
        } else {
            prev_ws = ch.is_whitespace();
        }
    }
}
