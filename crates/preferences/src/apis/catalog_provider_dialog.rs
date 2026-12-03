use super::oauth_rows::{OAuthProviderKind, build_oauth_signin_row};
use crate::ui_utils::SubpageHeader;
use adw::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;

type AddProviderCallback = Rc<dyn Fn(String, String)>;
type OAuthConnectedCallback = Rc<dyn Fn()>;
type OAuthAbortList = Rc<RefCell<Vec<Rc<dyn Fn()>>>>;

pub(super) fn subscription_key_entry_title(prov_name: &str) -> String {
    if prov_name.ends_with("Plan") {
        format!("{prov_name} Key")
    } else {
        format!("{prov_name} Subscription Key")
    }
}

#[derive(Clone)]
pub(super) struct CatalogProviderEditorPage {
    apis_stack: gtk::Stack,
    header: SubpageHeader,
    api_keys_group: adw::PreferencesGroup,
    subscriptions_group: adw::PreferencesGroup,
    api_rows: Rc<RefCell<Vec<gtk::Widget>>>,
    subscription_rows: Rc<RefCell<Vec<gtk::Widget>>>,
    oauth_aborts: OAuthAbortList,
}

impl CatalogProviderEditorPage {
    pub(super) fn new(
        page: &adw::PreferencesPage,
        apis_stack: &gtk::Stack,
        header: &SubpageHeader,
    ) -> Self {
        let api_keys_group = adw::PreferencesGroup::builder()
            .title("API Keys")
            .description("Enter an API key and click Add to enable a pay-as-you-go provider.")
            .build();

        let subscriptions_group = adw::PreferencesGroup::builder()
            .title("Subscriptions")
            .description(
                "Sign in via OAuth or enter a subscription key to connect a flat-rate plan.",
            )
            .build();

        page.add(&api_keys_group);
        page.add(&subscriptions_group);

        let oauth_aborts: OAuthAbortList = Rc::new(RefCell::new(Vec::new()));
        {
            let aborts_unmap = oauth_aborts.clone();
            page.connect_unmap(move |_| {
                for abort_fn in aborts_unmap.borrow().iter() {
                    abort_fn();
                }
            });
        }

        Self {
            apis_stack: apis_stack.clone(),
            header: header.clone(),
            api_keys_group,
            subscriptions_group,
            api_rows: Rc::new(RefCell::new(Vec::new())),
            subscription_rows: Rc::new(RefCell::new(Vec::new())),
            oauth_aborts,
        }
    }

    fn clear_existing_rows(&self) {
        for abort_fn in self.oauth_aborts.borrow_mut().drain(..) {
            abort_fn();
        }
        for widget in self.api_rows.borrow_mut().drain(..) {
            self.api_keys_group.remove(&widget);
        }
        for widget in self.subscription_rows.borrow_mut().drain(..) {
            self.subscriptions_group.remove(&widget);
        }
    }

    fn build_password_add_row(
        title: &str,
        prov_name: String,
        target_group: &adw::PreferencesGroup,
        target_list: &Rc<RefCell<Vec<gtk::Widget>>>,
        on_add: &AddProviderCallback,
        check_empty_and_leave: &Rc<dyn Fn()>,
    ) -> adw::PasswordEntryRow {
        let row = adw::PasswordEntryRow::builder()
            .use_markup(false)
            .title(title)
            .build();

        let add_btn = gtk::Button::builder()
            .label("Add")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "suggested-action"])
            .sensitive(false)
            .build();

        row.connect_changed({
            let add_btn = add_btn.clone();
            move |entry| {
                add_btn.set_sensitive(!entry.text().trim().is_empty());
            }
        });

        let commit_row = {
            let row_weak = row.downgrade();
            let group = target_group.clone();
            let list_rc = target_list.clone();
            let on_add = Rc::clone(on_add);
            let check_leave = Rc::clone(check_empty_and_leave);
            Rc::new(move || {
                let Some(row) = row_weak.upgrade() else {
                    return;
                };
                let key = row.text().trim().to_string();
                if key.is_empty() {
                    return;
                }

                on_add(prov_name.clone(), key);

                let widget: gtk::Widget = row.upcast();
                list_rc.borrow_mut().retain(|w| w != &widget);
                group.remove(&widget);
                check_leave();
            })
        };

        add_btn.connect_clicked({
            let commit_row = Rc::clone(&commit_row);
            move |_| {
                commit_row();
            }
        });

        row.connect_entry_activated(move |_| {
            commit_row();
        });

        row.add_suffix(&add_btn);
        row
    }

    pub(super) fn open_editor(
        &self,
        unconfigured_api_providers: Vec<String>,
        unconfigured_oauth_subscriptions: Vec<OAuthProviderKind>,
        unconfigured_key_subscriptions: Vec<String>,
        on_add: impl Fn(String, String) + 'static,
        on_oauth_connected: impl Fn() + 'static,
    ) {
        if unconfigured_api_providers.is_empty()
            && unconfigured_oauth_subscriptions.is_empty()
            && unconfigured_key_subscriptions.is_empty()
        {
            return;
        }

        self.clear_existing_rows();

        let on_add_rc: AddProviderCallback = Rc::new(on_add);
        let on_oauth_rc: OAuthConnectedCallback = Rc::new(on_oauth_connected);

        let check_empty_and_leave: Rc<dyn Fn()> = {
            let api_group = self.api_keys_group.clone();
            let sub_group = self.subscriptions_group.clone();
            let api_rows = self.api_rows.clone();
            let sub_rows = self.subscription_rows.clone();
            let stack = self.apis_stack.clone();
            let header = self.header.clone();
            Rc::new(move || {
                let api_empty = api_rows.borrow().is_empty();
                let sub_empty = sub_rows.borrow().is_empty();
                api_group.set_visible(!api_empty);
                sub_group.set_visible(!sub_empty);
                if api_empty && sub_empty {
                    stack.set_visible_child_name("list");
                    header.leave("APIs & Subscriptions");
                }
            })
        };

        // --- Section 1: API Keys ---
        let mut new_api_widgets = Vec::with_capacity(unconfigured_api_providers.len());
        for prov_name in unconfigured_api_providers {
            let title = format!("{prov_name} API Key");
            let row = Self::build_password_add_row(
                &title,
                prov_name,
                &self.api_keys_group,
                &self.api_rows,
                &on_add_rc,
                &check_empty_and_leave,
            );
            self.api_keys_group.add(&row);
            new_api_widgets.push(row.upcast::<gtk::Widget>());
        }
        *self.api_rows.borrow_mut() = new_api_widgets;

        // --- Section 2: Subscriptions (OAuth first, then subscription keys) ---
        let mut new_sub_widgets = Vec::with_capacity(
            unconfigured_oauth_subscriptions.len() + unconfigured_key_subscriptions.len(),
        );
        let mut aborts = Vec::with_capacity(unconfigured_oauth_subscriptions.len());

        for kind in unconfigured_oauth_subscriptions {
            let sub_group = self.subscriptions_group.clone();
            let sub_rows = self.subscription_rows.clone();
            let on_oauth = Rc::clone(&on_oauth_rc);
            let check_leave = Rc::clone(&check_empty_and_leave);

            let (oauth_row, abort_fn) =
                build_oauth_signin_row(kind, &self.subscriptions_group, move |connected_row| {
                    on_oauth();
                    let widget: gtk::Widget = connected_row.clone().upcast();
                    sub_rows.borrow_mut().retain(|w| w != &widget);
                    sub_group.remove(&widget);
                    check_leave();
                });

            self.subscriptions_group.add(&oauth_row);
            new_sub_widgets.push(oauth_row.upcast::<gtk::Widget>());
            aborts.push(abort_fn);
        }

        for prov_name in unconfigured_key_subscriptions {
            let title = subscription_key_entry_title(&prov_name);
            let row = Self::build_password_add_row(
                &title,
                prov_name,
                &self.subscriptions_group,
                &self.subscription_rows,
                &on_add_rc,
                &check_empty_and_leave,
            );
            self.subscriptions_group.add(&row);
            new_sub_widgets.push(row.upcast::<gtk::Widget>());
        }

        *self.subscription_rows.borrow_mut() = new_sub_widgets;
        *self.oauth_aborts.borrow_mut() = aborts;

        self.api_keys_group
            .set_visible(!self.api_rows.borrow().is_empty());
        self.subscriptions_group
            .set_visible(!self.subscription_rows.borrow().is_empty());

        self.header.enter(
            "APIs & Subscriptions",
            "Back to APIs & Subscriptions",
            "Add AI Provider",
        );
        self.apis_stack.set_visible_child_name("catalog_editor");
    }
}
