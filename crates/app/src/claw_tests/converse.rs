//! Conversations that something outside the window asks for.

use boxxy_terminal::{Companion, OpenGoal};

use super::*;
use crate::live::LiveEvent;
use crate::live_close::ShellUpdate;
use crate::live_converse::Converse;

impl Harness {
    fn converse(&mut self, with: Converse, at_start: bool) {
        let update = ShellUpdate::Converse {
            with,
            cwd: String::new(),
            at_start,
        };
        let _ = self.rt.state.live.tx.try_send(LiveEvent::Shell(update));
        self.wait(0.4);
    }

    fn drawer_is_open(&self) -> bool {
        let win = self.rt.state.live.window.borrow();
        let tab = win.active_tab().expect("tab");
        tab.terminal
            .active_pane()
            .expect("pane")
            .is_claw_drawer_visible()
    }
}

#[test]
fn a_conversation_from_spotlight_goes_on_in_a_new_tab() {
    let mut h = Harness::new("converse-continue");
    let companion = Companion {
        holder_id: "spotlight-1".into(),
        session_id: "s1".into(),
        character_id: "levi".into(),
    };
    h.converse(Converse::Companion(companion.clone()), false);
    assert_eq!(h.tab_count(), 2);
    assert!(h.drawer_is_open());
    let opened = h.opened.borrow();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].goal, OpenGoal::TakeOver(companion));
}

#[test]
fn a_character_uses_the_empty_tab_of_an_app_started_for_it() {
    let mut h = Harness::new("converse-start");
    h.converse(Converse::Character("levi".into()), true);
    assert_eq!(h.tab_count(), 1);
    assert!(h.drawer_is_open());
    assert_eq!(
        h.opened.borrow()[0].goal,
        OpenGoal::Start {
            character_id: "levi".into()
        }
    );
    // A second one does not take the pane of the first.
    h.converse(Converse::Character("anna".into()), true);
    assert_eq!(h.tab_count(), 2);
}
