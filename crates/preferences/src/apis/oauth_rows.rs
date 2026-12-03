use crate::config::Settings;
use crate::ui_utils::{open_uri, show_toast};
use adw::prelude::*;
use boxxy_ai_core::{
    ChatGptSignInMode, ChatGptSignInPrompt, CopilotSignInPrompt, chatgpt_auth_status,
    copilot_auth_status, sign_in_chatgpt_oauth, sign_in_copilot_oauth, sign_out_chatgpt_oauth,
    sign_out_copilot_oauth,
};
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OAuthProviderKind {
    ChatGpt,
    Copilot,
}

impl OAuthProviderKind {
    pub(super) const ALL: [Self; 2] = [Self::ChatGpt, Self::Copilot];

    pub(super) const fn provider_name(self) -> &'static str {
        match self {
            Self::ChatGpt => "ChatGPT",
            Self::Copilot => "GitHub Copilot",
        }
    }

    pub(super) fn is_signed_in(self) -> bool {
        match self {
            Self::ChatGpt => chatgpt_auth_status().signed_in,
            Self::Copilot => copilot_auth_status().signed_in,
        }
    }

    pub(super) fn is_from_env(self) -> bool {
        match self {
            Self::ChatGpt => chatgpt_auth_status().from_env_token,
            Self::Copilot => copilot_auth_status().from_env_token,
        }
    }

    pub(super) fn format_subtitle(self) -> String {
        match self {
            Self::ChatGpt => chatgpt_auth_status().format_subtitle(),
            Self::Copilot => copilot_auth_status().format_subtitle(),
        }
    }

    pub(super) const fn supports_browser_callback(self) -> bool {
        matches!(self, Self::ChatGpt)
    }

    pub(super) const fn search_haystack(self) -> &'static str {
        match self {
            Self::ChatGpt => {
                "subscription subscriptions oauth chatgpt codex openai sign out plus pro team enterprise"
            }
            Self::Copilot => {
                "subscription subscriptions oauth github copilot claude gpt gemini sign out pro enterprise"
            }
        }
    }
}

#[derive(Clone, Debug)]
enum CopyTarget {
    AuthorizeUrl(String),
    DeviceCode { code: String, uri: String },
}

enum UiSignInMsg {
    OpenBrowser(String),
    BrowserPrompt { authorize_url: String },
    BrowserUnavailable,
    DeviceCode {
        verification_uri: String,
        user_code: String,
    },
    Finished(Result<(), String>),
}

/// Builds a connected OAuth subscription row for `group_subscriptions` on the main APIs page.
pub(super) fn build_connected_oauth_row(
    kind: OAuthProviderKind,
    toast_anchor: &impl IsA<gtk::Widget>,
    update_model_status: &Rc<dyn Fn(&Settings)>,
    on_signed_out: &Rc<dyn Fn()>,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(kind.provider_name())
        .subtitle(kind.format_subtitle())
        .build();

    if !kind.is_from_env() {
        let signout_btn = gtk::Button::builder()
            .label("Sign Out")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "destructive-action"])
            .build();

        let anchor = toast_anchor.clone().upcast::<gtk::Widget>();
        let update_status = Rc::clone(update_model_status);
        let on_signed_out = Rc::clone(on_signed_out);
        signout_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let btn_clone = btn.clone();
            let anchor_async = anchor.clone();
            let update_async = Rc::clone(&update_status);
            let on_out_async = Rc::clone(&on_signed_out);
            let prov_name = kind.provider_name();

            glib::spawn_future_local(async move {
                let was_default_broken =
                    Settings::load().default_model_broken_reason().is_some();
                let res: Result<(), String> = boxxy_sys_utils::runtime()
                    .spawn(async move {
                        match kind {
                            OAuthProviderKind::ChatGpt => {
                                sign_out_chatgpt_oauth().await.map(|_| ())
                            }
                            OAuthProviderKind::Copilot => {
                                sign_out_copilot_oauth().await.map(|_| ())
                            }
                        }
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));

                match res {
                    Ok(()) => {
                        let mut reverted_count = 0usize;
                        let updated = Settings::update(|s| {
                            s.api_keys.remove(prov_name);
                            reverted_count = s.revert_non_default_invalid_models();
                        });
                        Settings::notify_changed();
                        update_async(&updated);

                        if !was_default_broken
                            && let Some(reason) = updated.default_model_broken_reason()
                        {
                            show_toast(
                                &anchor_async,
                                &format!("Default model is broken: {reason}"),
                            );
                        } else if reverted_count > 0 {
                            show_toast(
                                &anchor_async,
                                &format!(
                                    "Signed out of {prov_name} — {reverted_count} character override(s) reverted to default model."
                                ),
                            );
                        } else {
                            show_toast(&anchor_async, &format!("Signed out of {prov_name}."));
                        }

                        glib::idle_add_local_once(move || {
                            on_out_async();
                        });
                    }
                    Err(err) => {
                        btn_clone.set_sensitive(true);
                        show_toast(
                            &anchor_async,
                            &format!("Failed to sign out of {prov_name}: {err}"),
                        );
                    }
                }
            });
        });

        row.add_suffix(&signout_btn);
    }

    row
}

/// Builds an interactive OAuth sign-in row for the `Subscriptions` section inside `Add Provider…`.
///
/// Returns `(row, abort_fn)` so leaving the subpage cancels any active localhost listener or poll loop.
#[allow(clippy::too_many_lines)]
pub(super) fn build_oauth_signin_row(
    kind: OAuthProviderKind,
    toast_anchor: &impl IsA<gtk::Widget>,
    on_connected: impl Fn(&adw::ActionRow) + 'static,
) -> (adw::ActionRow, Rc<dyn Fn()>) {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(kind.provider_name())
        .subtitle(kind.format_subtitle())
        .build();

    let actions_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let spinner = adw::Spinner::builder()
        .visible(false)
        .valign(gtk::Align::Center)
        .build();
    let copy_btn = gtk::Button::builder()
        .visible(false)
        .label("Copy Link")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let device_btn = gtk::Button::builder()
        .visible(kind.supports_browser_callback())
        .label("Device Code")
        .tooltip_text("Sign in with a one-time device code instead of a local browser callback")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let signin_btn = gtk::Button::builder()
        .label("Sign In")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    let cancel_btn = gtk::Button::builder()
        .visible(false)
        .label("Cancel")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();

    actions_box.append(&spinner);
    actions_box.append(&copy_btn);
    actions_box.append(&device_btn);
    actions_box.append(&signin_btn);
    actions_box.append(&cancel_btn);
    row.add_suffix(&actions_box);

    let generation = Rc::new(Cell::new(0_u64));
    let active_abort: Rc<RefCell<Option<tokio::task::AbortHandle>>> = Rc::new(RefCell::new(None));
    let copy_target: Rc<RefCell<Option<CopyTarget>>> = Rc::new(RefCell::new(None));
    let on_connected_rc: Rc<dyn Fn(&adw::ActionRow)> = Rc::new(on_connected);
    let anchor = toast_anchor.clone().upcast::<gtk::Widget>();

    let reset_idle = {
        let row = row.clone();
        let spinner = spinner.clone();
        let copy_btn = copy_btn.clone();
        let device_btn = device_btn.clone();
        let signin_btn = signin_btn.clone();
        let cancel_btn = cancel_btn.clone();
        let copy_target = copy_target.clone();
        Rc::new(move || {
            *copy_target.borrow_mut() = None;
            spinner.set_visible(false);
            copy_btn.set_visible(false);
            cancel_btn.set_visible(false);
            signin_btn.set_visible(true);
            signin_btn.set_sensitive(true);
            device_btn.set_visible(kind.supports_browser_callback());
            device_btn.set_sensitive(true);
            row.set_subtitle_selectable(false);
            row.set_subtitle(&kind.format_subtitle());
        })
    };

    let abort_in_flight: Rc<dyn Fn()> = {
        let generation = generation.clone();
        let active_abort = active_abort.clone();
        let reset_idle = reset_idle.clone();
        Rc::new(move || {
            generation.set(generation.get().wrapping_add(1));
            if let Some(handle) = active_abort.borrow_mut().take() {
                handle.abort();
            }
            reset_idle();
        })
    };

    let start_sign_in = {
        let row = row.clone();
        let copy_btn = copy_btn.clone();
        let device_btn = device_btn.clone();
        let signin_btn = signin_btn.clone();
        let cancel_btn = cancel_btn.clone();
        let copy_target = copy_target.clone();
        let anchor = anchor.clone();

        Rc::new(move |force_device_code: bool| {
            if let Some(prev) = active_abort.borrow_mut().take() {
                prev.abort();
            }
            let next_gen = generation.get().wrapping_add(1);
            generation.set(next_gen);
            *copy_target.borrow_mut() = None;

            spinner.set_visible(true);
            signin_btn.set_visible(false);
            copy_btn.set_visible(false);
            cancel_btn.set_visible(true);
            row.set_subtitle_selectable(false);

            if kind.supports_browser_callback() && !force_device_code {
                device_btn.set_visible(true);
                device_btn.set_sensitive(true);
                row.set_subtitle(&format!(
                    "Opening browser for {} sign-in…",
                    kind.provider_name()
                ));
            } else {
                device_btn.set_visible(false);
                row.set_subtitle("Requesting one-time device code…");
            }

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<UiSignInMsg>();
            let tx_opener = tx.clone();
            let tx_prompt = tx.clone();

            let join_handle = boxxy_sys_utils::runtime().spawn(async move {
                let res: Result<(), String> = match kind {
                    OAuthProviderKind::ChatGpt => {
                        let mode = if force_device_code {
                            ChatGptSignInMode::DeviceCodeOnly
                        } else {
                            ChatGptSignInMode::BrowserWithDeviceFallback
                        };
                        sign_in_chatgpt_oauth(
                            mode,
                            move |url| {
                                tx_opener
                                    .send(UiSignInMsg::OpenBrowser(url.to_owned()))
                                    .is_ok()
                            },
                            move |prompt| {
                                let mapped = match prompt {
                                    ChatGptSignInPrompt::Browser { authorize_url, .. } => {
                                        UiSignInMsg::BrowserPrompt { authorize_url }
                                    }
                                    ChatGptSignInPrompt::BrowserUnavailable { .. } => {
                                        UiSignInMsg::BrowserUnavailable
                                    }
                                    ChatGptSignInPrompt::DeviceCode {
                                        verification_uri,
                                        user_code,
                                    } => UiSignInMsg::DeviceCode {
                                        verification_uri,
                                        user_code,
                                    },
                                };
                                let _ = tx_prompt.send(mapped);
                            },
                        )
                        .await
                        .map(|_| ())
                    }
                    OAuthProviderKind::Copilot => {
                        sign_in_copilot_oauth(move |prompt| match prompt {
                            CopilotSignInPrompt::DeviceCode {
                                verification_uri,
                                user_code,
                            } => {
                                let _ = tx_prompt.send(UiSignInMsg::DeviceCode {
                                    verification_uri,
                                    user_code,
                                });
                            }
                        })
                        .await
                        .map(|_| ())
                    }
                };
                if res.is_ok() {
                    Settings::notify_changed();
                }
                let _ = tx.send(UiSignInMsg::Finished(res));
            });

            *active_abort.borrow_mut() = Some(join_handle.abort_handle());

            let row_ui = row.clone();
            let copy_btn_ui = copy_btn.clone();
            let device_btn_ui = device_btn.clone();
            let copy_target_ui = copy_target.clone();
            let active_abort_ui = active_abort.clone();
            let generation_ui = generation.clone();
            let reset_idle_ui = reset_idle.clone();
            let on_connected_ui = Rc::clone(&on_connected_rc);
            let anchor_ui = anchor.clone();

            glib::spawn_future_local(async move {
                while let Some(msg) = rx.recv().await {
                    if generation_ui.get() != next_gen {
                        break;
                    }
                    match msg {
                        UiSignInMsg::OpenBrowser(url) => {
                            open_uri(&row_ui, &url);
                        }
                        UiSignInMsg::BrowserPrompt { authorize_url } => {
                            *copy_target_ui.borrow_mut() =
                                Some(CopyTarget::AuthorizeUrl(authorize_url));
                            copy_btn_ui.set_label("Copy Link");
                            copy_btn_ui
                                .set_tooltip_text(Some("Copy the sign-in URL to your clipboard"));
                            copy_btn_ui.set_visible(true);
                            row_ui.set_subtitle(
                                "Complete sign-in in your browser (listening on localhost)…",
                            );
                        }
                        UiSignInMsg::BrowserUnavailable => {
                            device_btn_ui.set_visible(false);
                            copy_btn_ui.set_visible(false);
                            row_ui.set_subtitle(
                                "Local callback port is busy — switching to device code…",
                            );
                        }
                        UiSignInMsg::DeviceCode {
                            verification_uri,
                            user_code,
                        } => {
                            *copy_target_ui.borrow_mut() = Some(CopyTarget::DeviceCode {
                                code: user_code.clone(),
                                uri: verification_uri.clone(),
                            });
                            device_btn_ui.set_visible(false);
                            copy_btn_ui.set_label("Copy Code and Open");
                            copy_btn_ui.set_tooltip_text(Some(
                                "Copy the device code and open the verification page",
                            ));
                            copy_btn_ui.set_visible(true);
                            row_ui.set_subtitle_selectable(true);
                            row_ui.set_subtitle(&format!(
                                "Enter code {user_code} at {verification_uri}"
                            ));
                            open_uri(&row_ui, &verification_uri);
                        }
                        UiSignInMsg::Finished(result) => {
                            let _ = active_abort_ui.borrow_mut().take();
                            let prov_name = kind.provider_name();
                            match result {
                                Ok(()) => {
                                    show_toast(
                                        &anchor_ui,
                                        &format!(
                                            "Connected to {prov_name}. Select a model in Models Selection."
                                        ),
                                    );
                                    on_connected_ui(&row_ui);
                                }
                                Err(err) => {
                                    reset_idle_ui();
                                    show_toast(
                                        &anchor_ui,
                                        &format!("{prov_name} sign-in failed: {err}"),
                                    );
                                }
                            }
                            break;
                        }
                    }
                }
            });
        })
    };

    {
        let start = Rc::clone(&start_sign_in);
        signin_btn.connect_clicked(move |_| {
            start(false);
        });
    }

    {
        let start = start_sign_in;
        device_btn.connect_clicked(move |_| {
            start(true);
        });
    }

    {
        let abort = Rc::clone(&abort_in_flight);
        cancel_btn.connect_clicked(move |_| {
            abort();
        });
    }

    {
        let row_clip = row.clone();
        let anchor_clip = anchor;
        copy_btn.connect_clicked(move |_| {
            let target = copy_target.borrow().clone();
            match target {
                Some(CopyTarget::AuthorizeUrl(url)) => {
                    row_clip.clipboard().set_text(&url);
                    show_toast(&anchor_clip, "Sign-in URL copied to clipboard.");
                }
                Some(CopyTarget::DeviceCode { code, uri }) => {
                    row_clip.clipboard().set_text(&code);
                    open_uri(&row_clip, &uri);
                    show_toast(
                        &anchor_clip,
                        &format!("Device code {code} copied to clipboard."),
                    );
                }
                None => {}
            }
        });
    }

    (row, abort_in_flight)
}
