//! The drawer's text size.

use boxxy_settings::Settings;
use rune::MagnifyEvent;

use super::*;

impl Harness {
    /// Height of the message in the conversation, and height of the composer.
    fn text_sizes(&self) -> (f32, f32) {
        let elements = self.rt.elements();
        let message = elements
            .iter()
            .find(|e| e.text.as_deref() == Some("a message to measure"))
            .expect("message");
        let composer = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("msgbar-input-box"))
            .expect("composer");
        (message.rect[3], composer.rect[3])
    }

    fn terminal_zoom(&self) -> f32 {
        let win = self.rt.state.live.window.borrow();
        win.pane(&self.pane_id())
            .expect("pane")
            .view
            .config
            .font
            .zoom
    }

    fn ctrl_wheel(&mut self, ticks: f32) {
        self.rt.magnify_event(
            MagnifyEvent::new(1.2_f32.powf(ticks) - 1.0)
                .wheel(true)
                .ticks(Some(ticks))
                .at(400.0, 200.0),
        );
        self.frame();
        self.frame();
    }
}

fn scale() -> u32 {
    Settings::load().overlay_font_scale
}

#[test]
fn drawer_text_follows_keys_wheel_and_preferences() {
    let _serial = serial();
    let _ = Settings::update(|s| s.overlay_font_scale = 100);
    let mut h = Harness::new("claw-zoom");
    h.open_drawer();
    h.type_str("hello");
    h.key(Key::Enter, PLAIN);
    let _sent = h.connect();
    h.event(ClawEngineEvent::UserMessage {
        content: "a message to measure".into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    });
    h.wait(0.5);
    let base = h.text_sizes();

    for _ in 0..5 {
        h.key(Key::Text("+".into()), CTRL);
    }
    h.wait(0.5);
    assert_eq!((scale(), h.terminal_zoom()), (150, 1.0));
    let large = h.text_sizes();
    assert!(
        large.0 > base.0 * 1.3 && large.1 > base.1,
        "{base:?} {large:?}"
    );

    h.ctrl_wheel(-1.0);
    assert_eq!((scale(), h.terminal_zoom()), (140, 1.0));
    h.ctrl_wheel(2.0);
    assert_eq!(scale(), 160);
    h.key(Key::Text("0".into()), CTRL);
    h.wait(0.5);
    assert_eq!(scale(), 100);
    assert_eq!(h.text_sizes(), base);

    // The setting in Preferences.
    h.rt.update(|s, _| {
        let live = s.live.clone();
        live.open_preferences_category(Some("claw_ui"), &mut s.live_prefs_controls, true);
    });
    h.wait(0.5);
    for _ in 0..5 {
        h.click("pref-overlay-scale-inc");
    }
    assert!(h.shows("150%"));
    h.wait(0.5);
    assert_eq!(h.text_sizes(), large, "behind the open dialog");
    h.key(Key::Escape, PLAIN);
    h.wait(0.5);
    assert_eq!(scale(), 150);
    assert_eq!(h.text_sizes(), large);
    let _ = Settings::update(|s| s.overlay_font_scale = 100);
}
