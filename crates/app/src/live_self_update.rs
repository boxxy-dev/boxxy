//! Looks for new versions of Boxxy, and carries out what the user decides about them.

#![forbid(unsafe_code)]

use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use boxxy_viewer::ViewerEffect;
use boxxy_window::{UpdateAction, UpdateInfo, UpdateOffer, Updater, relaunch_args};
use rune::Tx;

use crate::live::{LiveEvent, LiveSession};
use crate::windows;

const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

static UPDATER: OnceLock<Updater> = OnceLock::new();
/// A download or an installation is under way.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The date of the release that the user does not want to hear about until the next start.
static PUT_OFF: Mutex<Option<String>> = Mutex::new(None);

/// Work that takes a while.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateJob {
    Download(UpdateInfo),
    /// Put the downloaded version in place, and start it.
    Install(UpdateInfo),
}

/// Runs an [`UpdateJob`]. Replaced in tests.
pub(crate) type UpdateRunner = Rc<dyn Fn(&LiveSession, UpdateJob)>;

pub(crate) enum UpdateNews {
    /// There is a new version, perhaps downloaded already.
    Offer(UpdateOffer),
    /// The offer stands, but this went wrong.
    Failed {
        offer: UpdateOffer,
        title: &'static str,
        error: String,
    },
    /// The new version is in place, but did not start.
    NotStarted(String),
    /// The new version waits for this one to go.
    Started,
}

/// Asks GitHub now and then every hour, if this copy of Boxxy updates itself.
pub(crate) fn watch() {
    boxxy_sys_utils::runtime().spawn(async {
        let running = boxxy_cli::actions::version::git_hash();
        let Some(updater) = Updater::for_this_copy(running) else {
            return;
        };
        let updater = UPDATER.get_or_init(|| updater);
        loop {
            if !BUSY.load(Ordering::Acquire) {
                check(updater).await;
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

async fn check(updater: &Updater) {
    let info = match updater.check().await {
        Ok(Some(info)) => info,
        Ok(None) => return,
        Err(err) => {
            log::warn!("Could not look for a new version of Boxxy: {err}");
            return;
        }
    };
    let put_off = PUT_OFF.lock().unwrap_or_else(PoisonError::into_inner);
    if put_off.as_ref() != Some(&info.date) && !BUSY.load(Ordering::Acquire) {
        let ready = info.staged;
        let offer = UpdateNews::Offer(UpdateOffer { info, ready });
        windows::send_to_first(LiveEvent::Update(offer));
    }
}

/// Installs the downloaded version and starts it.
fn install(updater: &Updater, info: UpdateInfo) -> UpdateNews {
    let app = match updater.install() {
        Ok(app) => app,
        Err(err) => {
            return UpdateNews::Failed {
                offer: UpdateOffer { info, ready: false },
                title: "The update could not be installed",
                error: err.to_string(),
            };
        }
    };
    // It stops the agent of this version itself.
    let started = Command::new(app)
        .args(relaunch_args())
        .env_remove("XDG_ACTIVATION_TOKEN")
        .stdin(Stdio::null())
        .spawn();
    match started {
        Ok(_) => UpdateNews::Started,
        Err(err) => UpdateNews::NotStarted(err.to_string()),
    }
}

async fn run(updater: &'static Updater, job: UpdateJob) -> UpdateNews {
    match job {
        UpdateJob::Download(info) => match updater.download(&info).await {
            Ok(()) => UpdateNews::Offer(UpdateOffer { info, ready: true }),
            Err(err) => UpdateNews::Failed {
                offer: UpdateOffer { info, ready: false },
                title: "The update could not be downloaded",
                error: err.to_string(),
            },
        },
        UpdateJob::Install(info) => {
            let installed = tokio::task::spawn_blocking(move || install(updater, info));
            installed
                .await
                .unwrap_or_else(|err| UpdateNews::NotStarted(err.to_string()))
        }
    }
}

impl LiveSession {
    /// Runs an [`UpdateJob`] in the background, unless one runs already.
    pub(crate) fn run_update(&self, job: UpdateJob) {
        let Some(updater) = UPDATER.get() else {
            return;
        };
        if BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let news = run(updater, job).await;
            BUSY.store(false, Ordering::Release);
            if let UpdateNews::Failed { title, error, .. } = &news {
                log::error!("{title}: {error}");
            }
            if updates.is_closed() {
                windows::send_to_first(LiveEvent::Update(news));
            } else {
                updates.send(LiveEvent::Update(news));
            }
        });
    }

    fn run_update_job(&self, job: UpdateJob) {
        let run = self.update_runner.borrow().clone();
        run(self, job);
    }

    pub(crate) fn handle_update_news(&self, news: UpdateNews, tx: &mut Tx) {
        match news {
            UpdateNews::Offer(offer) => self.window.borrow_mut().offer_update(offer),
            UpdateNews::Failed {
                offer,
                title,
                error,
            } => {
                self.window.borrow_mut().offer_update(offer);
                self.notify(title.to_string(), Some(error));
            }
            UpdateNews::NotStarted(error) => {
                log::error!("The new version did not start: {error}");
                let body = "Quit Boxxy and open it again to use the new version.";
                self.notify("Boxxy is updated".to_string(), Some(body.to_string()));
            }
            UpdateNews::Started => tx.quit(),
        }
    }

    /// The user does not want this version now.
    pub(crate) fn put_off_update(info: &UpdateInfo) {
        let mut put_off = PUT_OFF.lock().unwrap_or_else(PoisonError::into_inner);
        *put_off = Some(info.date.clone());
    }

    pub(crate) fn handle_update_action(&self, action: UpdateAction) {
        let offer = self.window.borrow_mut().apply_update_action(&action);
        let Some(UpdateOffer { info, .. }) = offer else {
            return;
        };
        match action {
            UpdateAction::Open(_) => {}
            UpdateAction::Later => Self::put_off_update(&info),
            UpdateAction::SeeChanges => {
                if let Some(url) = info.compare_url() {
                    self.run_dialog_effect(ViewerEffect::OpenLink(url));
                }
            }
            UpdateAction::Download => {
                self.notify("Downloading the update…".to_string(), None);
                self.run_update_job(UpdateJob::Download(info));
            }
            UpdateAction::Restart => self.run_update_job(UpdateJob::Install(info)),
        }
    }
}
