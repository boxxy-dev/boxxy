//! Zero-GStreamer audio cues and first-boot **Welcome Dialog** powered by `rune-media-av`:
//! - Lazy-initialized low-latency WAV playback for `resources/sounds/timer.wav` and `task.wav`
//! - First-boot 4:3 full-bleed chromeless `WelcomeDialog` (`840×630`, `win.welcome`) playing
//!   `resources/videos/welcome.mp4` via `rune_media_av::Player` + zero-copy `NativeSurface`,
//!   with floating **Play again** and **Let's Go** controls, `Escape` dismissal, and instant
//!   decoder teardown on close.

#![forbid(unsafe_code)]

use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{El, SurfaceFit, col, el, row, text};
use rune_kit::Kit;
use rune_media_av::{MediaStream, Player};
use std::sync::Arc;

/// Canonical 4:3 full-bleed Welcome Dialog width (`840 pt`).
pub const WELCOME_DIALOG_WIDTH: f32 = 840.0;
/// Canonical 4:3 full-bleed Welcome Dialog height (`630 pt`).
pub const WELCOME_DIALOG_HEIGHT: f32 = 630.0;

static TIMER_WAV_BYTES: &[u8] = include_bytes!("../../../resources/sounds/timer.wav");
static TASK_WAV_BYTES: &[u8] = include_bytes!("../../../resources/sounds/task.wav");
static WELCOME_MP4_BYTES: &[u8] = include_bytes!("../../../resources/videos/welcome.mp4");

/// Bundled Boxxy audio cue identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundCue {
    Timer,
    Task,
}

impl SoundCue {
    #[must_use]
    pub fn wav_bytes(self) -> &'static [u8] {
        match self {
            Self::Timer => TIMER_WAV_BYTES,
            Self::Task => TASK_WAV_BYTES,
        }
    }
}

/// Lazy-initialized WAV cue player backed by `rune_media_av::Player::audio_stream`.
/// Allocates zero audio players until the first sound is triggered.
#[derive(Default)]
pub struct SoundCuePlayer {
    timer: Option<Player>,
    task: Option<Player>,
}

impl SoundCuePlayer {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            timer: None,
            task: None,
        }
    }

    /// Plays `cue` from the start (re-seeking to `0.0` if already initialized).
    pub fn play(&mut self, cue: SoundCue) {
        let slot = match cue {
            SoundCue::Timer => &mut self.timer,
            SoundCue::Task => &mut self.task,
        };
        let player = slot.get_or_insert_with(|| {
            let bytes: Arc<[u8]> = Arc::from(cue.wav_bytes());
            Player::audio_stream(MediaStream::from_bytes(bytes, "audio/wav", "wav"))
        });
        player.seek(0.0);
        player.play();
    }

    /// Returns whether the player for `cue` has been lazily initialized.
    #[must_use]
    pub const fn is_initialized(&self, cue: SoundCue) -> bool {
        match cue {
            SoundCue::Timer => self.timer.is_some(),
            SoundCue::Task => self.task.is_some(),
        }
    }
}

/// Actions dispatched from [`welcome_dialog_view`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WelcomeAction {
    PlayAgain,
    Dismiss,
}

/// First-boot 4:3 chromeless **Welcome Dialog** (`840×630`) with instant decoder teardown on close.
#[derive(Default)]
pub struct WelcomeDialogState {
    pub open: bool,
    pub play_count: u32,
    player: Option<Player>,
}

impl WelcomeDialogState {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            open: false,
            play_count: 0,
            player: None,
        }
    }

    /// Opens the Welcome dialog and starts `resources/videos/welcome.mp4` via `rune-media-av`.
    pub fn open(&mut self) {
        self.open = true;
        self.play_count += 1;
        let bytes: Arc<[u8]> = Arc::from(WELCOME_MP4_BYTES);
        let player = Player::stream(MediaStream::from_bytes(bytes, "video/mp4", "mp4"));
        player.set_muted(true);
        player.set_looping(false);
        player.play();
        self.player = Some(player);
    }

    /// Seeks back to `0.0` and replays the welcome animation.
    pub fn play_again(&mut self) {
        self.play_count += 1;
        if let Some(ref p) = self.player {
            p.seek(0.0);
            p.play();
        }
    }

    /// Closes the dialog and drops the `rune_media_av::Player` immediately for instant teardown.
    pub fn close(&mut self) {
        self.open = false;
        if let Some(p) = self.player.take() {
            p.pause();
            drop(p);
        }
    }

    #[must_use]
    pub const fn has_active_player(&self) -> bool {
        self.player.is_some()
    }

    pub fn apply(&mut self, action: WelcomeAction) {
        match action {
            WelcomeAction::PlayAgain => self.play_again(),
            WelcomeAction::Dismiss => self.close(),
        }
    }
}

/// Renders the first-boot 4:3 full-bleed chromeless **Welcome Dialog** (`840×630`) with
/// floating **Play again** and **Let's Go** controls.
#[must_use]
pub fn welcome_dialog_view<S: 'static>(
    state: &WelcomeDialogState,
    window_w: f32,
    window_h: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, WelcomeAction) + Clone + 'static,
) -> Option<El> {
    if !state.open {
        return None;
    }
    let tok = boxxy_tokens(kit);
    let dlg_w = WELCOME_DIALOG_WIDTH.min((window_w - 32.0).max(400.0));
    let dlg_h = (dlg_w * 0.75).min((window_h - 32.0).max(300.0));

    let cb_replay = on_action.clone();
    let cb_go = on_action.clone();
    let cb_scrim = on_action;

    let video_stage = if let Some(ref player) = state.player {
        el().key("welcome-video-surface")
            .w_full()
            .h_full()
            .fill(tok.window_bg)
            .video(player, SurfaceFit::Fill)
    } else {
        col()
            .key("welcome-video-fallback")
            .w_full()
            .h_full()
            .center()
            .gap(10.0)
            .fill(tok.window_bg)
            .child(boxxy_gpa::icon_el("boxxy-boxxyclaw", 64.0, tok.accent))
            .child(
                text("Welcome to Boxxy Terminal")
                    .font(type_scale::TITLE_1)
                    .color(tok.window_fg),
            )
    };

    let floating_controls = row()
        .key("welcome-floating-controls")
        .absolute(20.0, (dlg_h - 62.0).max(12.0))
        .w((dlg_w - 40.0).max(200.0))
        .items_center()
        .justify_between()
        .child(
            TactileButton::new("welcome-play-again-btn", "Play again")
                .build(kit)
                .on_press(move |s: &mut S| cb_replay(s, WelcomeAction::PlayAgain)),
        )
        .child(
            PillCtaButton::new("welcome-lets-go-btn", "Let's Go")
                .tone(TactileTone::Suggested)
                .build(kit)
                .on_press(move |s: &mut S| cb_go(s, WelcomeAction::Dismiss)),
        );

    let card = el()
        .key("welcome-dialog-card")
        .size(dlg_w, dlg_h)
        .fill(tok.window_bg)
        .border(tok.border_width, tok.ink_border)
        .radius(14.0)
        .clip_rounded(14.0)
        .box_shadow(tok.shadow_popover)
        // Keeps clicks between the controls from reaching the backdrop.
        .on_press(|_: &mut S| {})
        .focusable(false)
        .child(video_stage)
        .child(floating_controls);

    Some(
        el().key("welcome-dialog-backdrop")
            .absolute(0.0, 0.0)
            .size(window_w, window_h)
            .dialog_layer(&tok)
            .center()
            .on_press(move |s: &mut S| cb_scrim(s, WelcomeAction::Dismiss))
            .child(card),
    )
}
