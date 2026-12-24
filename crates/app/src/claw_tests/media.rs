//! Pictures in the conversation, the lightbox and the media menu.

use boxxy_viewer::ViewerAction;
use boxxy_window::{BoxxyNewsAction, WindowAction};

use super::*;
use crate::media_scene::show_media;

impl Harness {
    fn key_of(&self, matches: impl Fn(&str) -> bool) -> String {
        let keys = self.rt.elements().into_iter().filter_map(|e| e.key);
        let found: Vec<String> = keys.filter(|k| matches(k)).collect();
        found.first().cloned().expect("element")
    }

    fn scroll_to(&mut self, key: &str) {
        let key = key.to_string();
        self.rt.update(move |_, tx| tx.scroll_into_view(key));
        self.wait(0.5);
    }

    fn shown(&self) -> Option<String> {
        self.rt.state.live_media.shown().map(|i| i.url.clone())
    }

    fn menu_open(&self) -> bool {
        self.rt.state.live_media.is_open() && self.shown().is_none()
    }

    fn with_media(instance: &str) -> Self {
        let mut h = Self::new(instance);
        h.rt.update(|s, _| show_media(s));
        h.wait(0.5);
        let mut buf = [0u8; 1024];
        let _ = h.pty.read(&mut buf);
        h
    }
}

#[test]
fn the_lightbox_takes_the_keys_and_closes_before_the_drawer() {
    let _serial = serial();
    let mut h = Harness::with_media("claw-lightbox");
    let first = h.key_of(|k| k.starts_with("claw-row-") && k.ends_with("-image-0"));
    h.scroll_to(&first);
    h.click(&first);
    h.wait(0.3);
    assert_eq!(h.shown().as_deref(), Some("/demo/sea.png"));
    assert!(h.rt.find("lightbox-image").is_some());

    h.key(Key::Left, PLAIN);
    assert_eq!(h.shown().as_deref(), Some("/demo/sea.png"));
    h.key(Key::Right, PLAIN);
    h.key(Key::Right, PLAIN);
    assert_eq!(h.shown().as_deref(), Some("/demo/dusk.png"));
    h.click("lightbox-previous");
    assert_eq!(h.shown().as_deref(), Some("/demo/sea.png"));
    h.key(Key::Right, PLAIN);
    assert_eq!(h.shown().as_deref(), Some("/demo/dusk.png"));
    h.type_str("x");
    h.key(Key::Text("t".into()), CTRL);

    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert_eq!(h.shown(), None);
    h.assert_drawer_open(true);
    assert_eq!(h.text(), "");
    h.assert_pty_silent();

    h.wait(0.5);
    h.type_str("y");
    assert_eq!(h.text(), "y", "the composer has the keys back");
}

#[test]
fn a_picture_has_a_menu_and_zoom_owns_the_first_escape() {
    let _serial = serial();
    let mut h = Harness::with_media("claw-media-menu");
    let card = h.key_of(|k| k.starts_with("gallery-card-") && k.ends_with("-preview"));
    h.scroll_to(&card);
    let (x, y) = h.rt.find(&card).expect("card");
    h.rt.pointer_move(x, y);
    h.rt.button_down(x, y, rune::PointerButton::Secondary);
    h.rt.button_up(x, y, rune::PointerButton::Secondary);
    h.wait(0.3);
    assert!(h.menu_open());
    for label in [
        "Open",
        "Open With…",
        "Show in Folder",
        "Copy Image",
        "Copy Path",
    ] {
        assert!(h.shows(label), "{label}");
    }
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.menu_open());
    h.assert_drawer_open(true);

    h.click(&card);
    h.wait(0.3);
    assert!(h.shown().is_some());
    h.key(Key::Command('+'), CTRL);
    h.wait(1.0);
    h.key(Key::Escape, PLAIN);
    h.wait(1.0);
    assert!(h.shown().is_some(), "zooms out first");
    h.key(Key::Escape, PLAIN);
    assert!(h.shown().is_none());
    h.wait(1.0);
    assert!(!h.rt.animating(), "at rest");
}

#[test]
fn the_window_dialogs_run_their_viewers_effects() {
    let _serial = serial();
    let mut h = Harness::new("claw-news-viewer");
    let act = |h: &mut Harness, action| {
        h.rt.state
            .live
            .handle_window_action(WindowAction::BoxxyNews(BoxxyNewsAction::Viewer(action)));
        h.frame();
        h.frame();
    };
    let id = boxxy_viewer::BlockId::root(0);
    act(&mut h, ViewerAction::Copy(id, "hello".into()));
    let copied = h.rt.take_copy_request().expect("copy");
    assert_eq!(copied.content().text(), "hello");
    // A picture on the disk is not for remote text to open.
    let item = boxxy_viewer::GalleryItem {
        url: "/etc/a.png".into(),
        title: String::new(),
        alt: String::new(),
        caption: None,
    };
    let items = vec![item];
    act(&mut h, ViewerAction::OpenImages { items, index: 0 });
    assert!(!h.rt.state.live_media.is_open());
    h.wait(2.0);
    let win = h.rt.state.live.window.borrow();
    assert_eq!(win.boxxy_news_dialog.viewer.copied, None, "the tick goes");
}
