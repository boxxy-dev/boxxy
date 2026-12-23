//! The messages about a new version of Boxxy, up to the restart.

use boxxy_window::{UpdateInfo, UpdateOffer};

use super::*;
use crate::live_self_update::{UpdateJob, UpdateNews};

struct Update {
    h: Harness,
    jobs: Rc<RefCell<Vec<UpdateJob>>>,
}

impl Update {
    fn new(name: &str) -> Self {
        let h = Harness::with_size(name, (1000.0, 720.0));
        let jobs = Rc::new(RefCell::new(Vec::new()));
        let record = jobs.clone();
        *h.rt.state.live.update_runner.borrow_mut() =
            Rc::new(move |_, job| record.borrow_mut().push(job));
        Self { h, jobs }
    }

    fn news(&mut self, news: UpdateNews) {
        self.h.rt.state.live.updates().send(LiveEvent::Update(news));
        self.h.wait(0.5);
    }

    fn offer(&mut self, ready: bool) {
        let info = UpdateInfo::demo();
        self.news(UpdateNews::Offer(UpdateOffer { info, ready }));
    }

    fn click_toast(&mut self) {
        let id = {
            let win = self.h.rt.state.live.window.borrow();
            win.toast_region.shown().expect("toast").id.clone()
        };
        self.h.click(&format!("toast-action-{id}"));
        self.h.wait(0.5);
    }
}

#[test]
fn an_update_is_downloaded_and_installed_when_the_user_says_so() {
    let _guard = serial();
    let mut u = Update::new("update-flow");
    u.offer(false);
    assert!(u.h.shows("A new version of Boxxy is available"));
    // The next check an hour later finds it again.
    u.offer(false);
    assert_eq!(
        u.h.rt.state.live.window.borrow().toast_region.queue.len(),
        1
    );
    u.click_toast();
    assert!(u.h.shows("e4f5a6b") && u.jobs.borrow().is_empty());
    u.h.click("update-go");
    assert_eq!(u.jobs.take(), [UpdateJob::Download(UpdateInfo::demo())]);
    u.h.wait(0.5);
    assert!(u.h.shows("Downloading the update") && !u.h.shows("e4f5a6b"));

    u.news(UpdateNews::Failed {
        offer: UpdateOffer {
            info: UpdateInfo::demo(),
            ready: false,
        },
        title: "The update could not be downloaded",
        error: "no route".to_string(),
    });
    u.h.wait(10.0);
    assert!(
        u.h.shows("A new version of Boxxy is available"),
        "try again"
    );

    u.offer(true);
    assert!(u.h.shows("The update is ready"));
    u.click_toast();
    assert!(u.h.shows("All open shells will end") && u.jobs.borrow().is_empty());
    u.h.click("update-go");
    assert_eq!(u.jobs.take(), [UpdateJob::Install(UpdateInfo::demo())]);
}

#[test]
fn an_update_can_wait() {
    let _guard = serial();
    let mut u = Update::new("update-later");
    u.offer(true);
    u.click_toast();
    u.h.click("update-later");
    u.h.wait(0.5);
    let win = u.h.rt.state.live.window.borrow();
    assert!(win.update_dialog.is_none() && win.toast_region.queue.is_empty());
    assert!(u.jobs.borrow().is_empty());
}
