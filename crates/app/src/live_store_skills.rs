//! Runs what the Store's **Skills** tab asks for: its catalog, installs, updates and removals.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use boxxy_claw_protocol::skill_loader::get_skills_dir;
use boxxy_settings::Settings;
use boxxy_store::installer::{
    InstallKind, classify_skill_catalog_items, install_skill_tarball, remove_installed_skill,
};
use boxxy_store::schema::{LocalInstallState, SkillCatalogItem, SkillsCatalog};
use boxxy_store::{FetchedCatalog, StoreSkillHost, StoreSkillsProvider};
use boxxy_window::WindowStoreSkillHost;

use crate::live::{LiveEvent, LiveSession};
use crate::live_store::{InstallStates, StoreUpdate, installed_state, next};

/// Held while a skill changes on the disk.
static CHANGING_SKILLS: Mutex<()> = Mutex::new(());

pub(crate) enum SkillUpdate {
    Catalog {
        fetch: u64,
        look: u64,
        result: Result<Box<(FetchedCatalog<SkillsCatalog>, InstallStates)>, String>,
    },
    States {
        look: u64,
        states: InstallStates,
    },
    /// The job of a skill ended. `state` is what is installed now, or `None` after a failure.
    Done {
        slug: String,
        state: Option<LocalInstallState>,
        message: String,
    },
}

fn event(update: SkillUpdate) -> LiveEvent {
    LiveEvent::Store(StoreUpdate::Skill(update))
}

impl LiveSession {
    pub(crate) fn handle_skill_update(&self, update: SkillUpdate) {
        match update {
            SkillUpdate::Catalog { fetch, .. } if fetch != self.store.skill_fetch.get() => {}
            SkillUpdate::Catalog { look, result, .. } => {
                self.with_store(|store| match result {
                    Ok(found) => {
                        let (fetched, states) = *found;
                        store.show_skills(fetched.catalog, &fetched.source, states);
                    }
                    Err(reason) => store.skills_failed(&reason),
                });
                if look != self.store.skill_look.get() {
                    self.recheck_store_skills();
                }
            }
            SkillUpdate::States { look, states } => {
                if look == self.store.skill_look.get() {
                    self.with_store(|store| store.set_skill_states(states));
                }
            }
            SkillUpdate::Done {
                slug,
                state,
                message,
            } => {
                next(&self.store.skill_look);
                if state.is_some() {
                    self.asset_changed(&StoreSkillsProvider::asset_key(&slug));
                }
                let unseen = self
                    .window
                    .borrow_mut()
                    .store_dialog
                    .skill_done(&slug, state, message);
                if let Some(message) = unseen {
                    self.notify(message, None);
                }
            }
        }
    }

    fn store_skill(&self, slug: &str) -> Option<SkillCatalogItem> {
        let win = self.window.borrow();
        win.store_dialog.state()?.skills.item(slug).cloned()
    }

    /// Looks again at which skills are installed while the Store shows them.
    pub(crate) fn recheck_store_skills(&self) {
        let items = match self.window.borrow().store_dialog.state() {
            Some(store) if !store.skills.items.is_empty() => store.skills.items.clone(),
            _ => return,
        };
        let look = next(&self.store.skill_look);
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let states = classify_skill_catalog_items(&items);
            updates.send(event(SkillUpdate::States { look, states }));
        });
    }

    pub(crate) fn fetch_store_skills(&self, force: bool) {
        let fetch = next(&self.store.skill_fetch);
        let look = self.store.skill_look.get();
        let client = self.store_client();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let result = match client.fetch_skills_catalog(force).await {
                Ok(fetched) => tokio::task::spawn_blocking(move || {
                    let states = classify_skill_catalog_items(&fetched.catalog.items);
                    Box::new((fetched, states))
                })
                .await
                .map_err(|e| e.to_string()),
                Err(err) => {
                    log::warn!("Failed to load the Store's skills: {err}");
                    Err(err.to_string())
                }
            };
            updates.send(event(SkillUpdate::Catalog {
                fetch,
                look,
                result,
            }));
        });
    }

    pub(crate) fn install_store_skill(&self, slug: &str) {
        let Some(item) = self.store_skill(slug) else {
            return;
        };
        let client = self.store_client();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let (slug, name) = (item.slug.clone(), item.effective_name().to_string());
            let download = &item.download;
            let installed = match client
                .download_skill_tarball_verified(
                    &download.tar_gz_url,
                    &download.tar_gz_sha256,
                    download.tar_gz_size,
                )
                .await
            {
                Ok(package) => {
                    change_skills(move || {
                        let outcome = install_skill_tarball(&item, &package)?;
                        if outcome.kind == InstallKind::FreshInstall {
                            // One of this name may have been off when it was removed.
                            let name = item.effective_name();
                            WindowStoreSkillHost.set_skill_enabled(&outcome.slug, name, true);
                        }
                        Ok(outcome)
                    })
                    .await
                }
                Err(err) => Err(err.to_string()),
            };
            let (state, message) = match installed {
                Ok(outcome) => {
                    let verb = match outcome.kind {
                        InstallKind::FreshInstall => "Installed",
                        InstallKind::Updated => "Updated",
                    };
                    (Some(installed_state(outcome)), format!("{verb} {name}"))
                }
                Err(err) => {
                    log::error!("Failed to install the Store skill '{slug}': {err}");
                    (None, format!("Failed to install {name}: {err}"))
                }
            };
            updates.send(event(SkillUpdate::Done {
                slug,
                state,
                message,
            }));
        });
    }

    pub(crate) fn remove_store_skill(&self, slug: &str, local_slug: String) {
        let Some(item) = self.store_skill(slug) else {
            return;
        };
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let name = item.effective_name().to_string();
            let listed = name.clone();
            let removed = change_skills(move || {
                remove_installed_skill(&local_slug)?;
                WindowStoreSkillHost.set_skill_enabled(&local_slug, &listed, true);
                Ok(())
            })
            .await;
            let (state, message) = match removed {
                Ok(()) => (
                    Some(LocalInstallState::NotInstalled),
                    format!("Removed {name}"),
                ),
                Err(err) => {
                    log::error!("Failed to remove the skill '{}': {err}", item.slug);
                    (None, format!("Failed to remove {name}: {err}"))
                }
            };
            updates.send(event(SkillUpdate::Done {
                slug: item.slug,
                state,
                message,
            }));
        });
    }

    pub(crate) fn open_skill_folder(&self, local_slug: &str) {
        let dir: PathBuf = get_skills_dir().join(local_slug);
        self.open_folder(move || dir);
    }
}

/// Changes the skills folder away from the UI thread, then tells everyone who shows skills.
async fn change_skills<T: Send + 'static>(
    change: impl FnOnce() -> Result<T, boxxy_store::StoreError> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        let _changing = CHANGING_SKILLS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let done = change().map_err(|e| e.to_string())?;
        Settings::notify_changed();
        Ok(done)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}
