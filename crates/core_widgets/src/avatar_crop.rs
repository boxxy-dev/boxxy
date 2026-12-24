//! [`AvatarCropDialog`]: shows a whole picture with a square on it to move and resize, and saves
//! that part as the user's avatar.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use boxxy_assets::AssetError;
use boxxy_assets::image::{
    AvatarOutput, AvatarSource, MIN_AVATAR_DIMENSION, RegionCrop, crop_avatar_source,
};
use boxxy_assets::user::{get_user_avatar_path, get_user_dir};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, Phase, Pixels, Tx, WheelEvent, col, el, row, text,
};
use rune_kit::Kit;

use crate::portrait::mipmapped_pixels;
use crate::slider::tactile_slider;
use crate::tactile::{PillCtaButton, TactileButton, TactileTone};

/// The area the picture is fitted into, in points.
const CANVAS: (f32, f32) = (448.0, 320.0);
/// Room around the picture, so that the handles at its corners stay inside the canvas.
const CANVAS_PADDING: f32 = 14.0;
const PREVIEW_SIZE: f32 = 56.0;
/// Longest side of the picture as drawn. The avatar itself is cut from the full-size source.
const MAX_SHOWN_SIDE: u32 = 1024;

/// The side or corner of the square that a drag holds, `-1` for left/top and `1` for right/bottom.
/// Both are `0` when the drag moves the whole square.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CropHandle {
    pub x: i8,
    pub y: i8,
}

impl CropHandle {
    pub const MOVE: Self = Self { x: 0, y: 0 };

    /// The sides, and then the corners, which lie on top.
    const ALL: [Self; 8] = [
        Self { x: 0, y: -1 },
        Self { x: 0, y: 1 },
        Self { x: -1, y: 0 },
        Self { x: 1, y: 0 },
        Self { x: -1, y: -1 },
        Self { x: 1, y: -1 },
        Self { x: -1, y: 1 },
        Self { x: 1, y: 1 },
    ];

    const fn is_corner(self) -> bool {
        self.x != 0 && self.y != 0
    }

    const fn cursor(self) -> Cursor {
        match (self.x, self.y) {
            (0, 0) => Cursor::Grab,
            (0, _) => Cursor::ResizeNs,
            (_, 0) => Cursor::ResizeEw,
            (x, y) if x == y => Cursor::ResizeNwse,
            _ => Cursor::ResizeNesw,
        }
    }
}

/// What the user does in the [`AvatarCropDialog`]. Distances are points on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropAction {
    /// A drag starts here; the distances of [`Self::Drag`] count from it.
    Grab,
    Drag {
        handle: CropHandle,
        dx: i32,
        dy: i32,
    },
    /// Centers the square on a point of the canvas and starts a drag there.
    GrabAt {
        x: i32,
        y: i32,
    },
    Nudge {
        dx: i32,
        dy: i32,
    },
    /// Size of the square in percent of the largest one that fits.
    SetSize(u32),
    /// Grows the square by this many thousandths of the largest one that fits.
    Grow(i32),
    Reset,
}

/// A square on the picture, in pixels of the source.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Square {
    x: f32,
    y: f32,
    side: f32,
}

/// The picture in the [`AvatarCropDialog`] and the square on it.
#[derive(Clone)]
pub struct AvatarCropState {
    source: AvatarSource,
    shown: Pixels,
    square: Square,
    /// The square when the drag started.
    grabbed: Square,
}

impl std::fmt::Debug for AvatarCropState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AvatarCropState")
            .field("source", &self.source)
            .field("square", &self.square)
            .finish_non_exhaustive()
    }
}

impl AvatarCropState {
    /// Prepares the picture for drawing, which takes a while: call it on a worker thread.
    #[must_use]
    pub fn from_source(source: AvatarSource) -> Self {
        let (width, height, rgba) = source.scaled_rgba(MAX_SHOWN_SIDE);
        let shown = mipmapped_pixels(width, height, rgba.clone())
            .unwrap_or_else(|| Pixels::from_rgba(width, height, rgba));
        let mut state = Self {
            source,
            shown,
            square: Square::default(),
            grabbed: Square::default(),
        };
        state.apply(CropAction::Reset);
        state
    }

    fn picture(&self) -> (f32, f32) {
        (
            self.source.width().max(1) as f32,
            self.source.height().max(1) as f32,
        )
    }

    fn largest(&self) -> f32 {
        let (w, h) = self.picture();
        w.min(h)
    }

    fn smallest(&self) -> f32 {
        (MIN_AVATAR_DIMENSION as f32).max(24.0).min(self.largest())
    }

    /// Points on the screen per pixel of the source.
    fn scale(&self) -> f32 {
        let (w, h) = self.picture();
        let room = |canvas: f32| canvas - 2.0 * CANVAS_PADDING;
        (room(CANVAS.0) / w).min(room(CANVAS.1) / h)
    }

    /// Where the picture lies on the canvas: left, top, width and height.
    fn picture_rect(&self) -> [f32; 4] {
        let ((w, h), scale) = (self.picture(), self.scale());
        let (w, h) = ((w * scale).round(), (h * scale).round());
        [
            ((CANVAS.0 - w) / 2.0).round(),
            ((CANVAS.1 - h) / 2.0).round(),
            w,
            h,
        ]
    }

    fn place(&mut self, x: f32, y: f32, side: f32) {
        let (w, h) = self.picture();
        self.square = Square {
            x: x.clamp(0.0, w - side),
            y: y.clamp(0.0, h - side),
            side,
        };
    }

    fn resize(&mut self, side: f32) {
        let Square { x, y, side: old } = self.square;
        let side = side.clamp(self.smallest(), self.largest());
        let shift = (old - side) / 2.0;
        self.place(x + shift, y + shift, side);
    }

    /// Moves the held side or corner. The opposite one stays where it is.
    fn drag(&mut self, handle: CropHandle, dx: f32, dy: f32) {
        let start = self.grabbed;
        if handle == CropHandle::MOVE {
            return self.place(start.x + dx, start.y + dy, start.side);
        }
        let (hx, hy) = (f32::from(handle.x), f32::from(handle.y));
        let grow = (dx * hx + dy * hy) / (hx.abs() + hy.abs());
        let (w, h) = self.picture();
        let room = |hold: i8, at: f32, whole: f32| match hold {
            1 => whole - at,
            -1 => at + start.side,
            _ => whole,
        };
        let most = room(handle.x, start.x, w).min(room(handle.y, start.y, h));
        let side = (start.side + grow).clamp(self.smallest().min(most), most);
        let shift = |hold: f32| (start.side - side) * (1.0 - hold) / 2.0;
        self.place(start.x + shift(hx), start.y + shift(hy), side);
    }

    pub fn apply(&mut self, action: CropAction) {
        let scale = self.scale();
        let Square { x, y, side } = self.square;
        match action {
            CropAction::Grab => self.grabbed = self.square,
            CropAction::Drag { handle, dx, dy } => {
                self.drag(handle, dx as f32 / scale, dy as f32 / scale);
            }
            CropAction::GrabAt { x, y } => {
                let [left, top, ..] = self.picture_rect();
                let half = side / 2.0;
                let x = (x as f32 - left) / scale - half;
                let y = (y as f32 - top) / scale - half;
                self.place(x, y, side);
                self.grabbed = self.square;
            }
            CropAction::Nudge { dx, dy } => {
                self.place(x + dx as f32 / scale, y + dy as f32 / scale, side);
            }
            CropAction::SetSize(percent) => self.resize(self.largest() * percent as f32 / 100.0),
            CropAction::Grow(thousandths) => {
                self.resize(side + self.largest() * thousandths as f32 / 1000.0);
            }
            CropAction::Reset => {
                let (w, h) = self.picture();
                let side = self.largest();
                self.place((w - side) / 2.0, (h - side) / 2.0, side);
            }
        }
    }

    /// Size of the square in percent of the largest one that fits.
    #[must_use]
    pub fn size_percent(&self) -> u32 {
        (self.square.side / self.largest() * 100.0).round() as u32
    }

    /// The part of the source that becomes the avatar.
    #[must_use]
    pub fn region(&self) -> RegionCrop {
        let side = self.square.side.round().max(1.0) as u32;
        RegionCrop::new(
            self.square.x.round() as u32,
            self.square.y.round() as u32,
            side,
            side,
        )
        .clamp_square_to_bounds(self.source.width(), self.source.height())
    }

    /// Cuts out the avatar and encodes it as a `256×256` PNG. Meant for worker threads.
    ///
    /// # Errors
    /// Returns [`AssetError`] if encoding fails.
    pub fn crop_to_png(&self) -> Result<AvatarOutput, AssetError> {
        crop_avatar_source(&self.source, self.region())
    }

    /// Writes the avatar to `<config_dir>/user/AVATAR.png` on a worker thread.
    pub fn save_to_user_avatar_async(
        self,
        on_done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) {
        boxxy_sys_utils::runtime().spawn_blocking(move || on_done(save_avatar_blocking(&self)));
    }
}

fn save_avatar_blocking(state: &AvatarCropState) -> Result<PathBuf, String> {
    let output = state.crop_to_png().map_err(|e| e.to_string())?;
    let user_dir = get_user_dir();
    std::fs::create_dir_all(&user_dir).map_err(|e| e.to_string())?;
    let dest = get_user_avatar_path();
    let tmp = dest.with_extension("png.tmp");
    std::fs::write(&tmp, &output.png_bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Card for picking the square part of a picture that becomes the avatar.
pub struct AvatarCropDialog<'a> {
    key: String,
    state: &'a AvatarCropState,
}

impl<'a> AvatarCropDialog<'a> {
    #[must_use]
    pub fn new(key: impl Into<String>, state: &'a AvatarCropState) -> Self {
        Self {
            key: key.into(),
            state,
        }
    }

    /// Key of the canvas. Focus it when the dialog opens, so that the keyboard works right away.
    #[must_use]
    pub fn canvas_key(key: &str) -> String {
        format!("{key}-canvas")
    }

    #[must_use]
    pub fn build<S: 'static>(
        self,
        kit: &Kit,
        on_action: impl Fn(&mut S, CropAction) + Clone + 'static,
        on_cancel: impl Fn(&mut S) + 'static,
        on_save: impl Fn(&mut S) + Clone + 'static,
    ) -> El {
        let tok = boxxy_tokens(kit);
        let canvas = self.canvas(kit, &tok, &on_action, on_save.clone());
        let controls = self.controls(kit, &tok, &on_action);
        let key = self.key;

        let footer = row()
            .w_full()
            .pt(6.0)
            .gap(10.0)
            .justify_end()
            .items_center()
            .child(
                PillCtaButton::new(format!("{key}-cancel"), "Cancel")
                    .tone(TactileTone::Default)
                    .build(kit)
                    .on_press(on_cancel),
            )
            .child(
                PillCtaButton::new(format!("{key}-save"), "Use Picture")
                    .build(kit)
                    .on_press(on_save),
            );

        col()
            .key(key)
            .w(CANVAS.0 + 40.0)
            .px(20.0)
            .py(18.0)
            .gap(12.0)
            .radius(kit.radius.xl)
            .fill(tok.popover_bg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_popover)
            .child(
                text("Crop Your Picture")
                    .font(type_scale::TITLE_2)
                    .color(tok.popover_fg),
            )
            .child(
                text("Drag the square to move it, or its edges to resize it.")
                    .shrink()
                    .wrap()
                    .font(type_scale::BODY)
                    .color(tok.popover_fg.alpha(0.82)),
            )
            .child(canvas)
            .child(controls)
            .child(footer)
    }

    fn canvas<S: 'static>(
        &self,
        kit: &Kit,
        tok: &BoxxyTokens,
        on_action: &(impl Fn(&mut S, CropAction) + Clone + 'static),
        on_save: impl Fn(&mut S) + 'static,
    ) -> El {
        let key = &self.key;
        let [left, top, width, height] = self.state.picture_rect();
        let scale = self.state.scale();
        let square = self.state.square;
        let (x, y) = (
            left + (square.x * scale).round(),
            top + (square.y * scale).round(),
        );
        let side = (square.side * scale)
            .round()
            .min(left + width - x)
            .min(top + height - y);

        let shade = |x: f32, y: f32, w: f32, h: f32| {
            el().absolute(x, y)
                .size(w.max(0.0), h.max(0.0))
                .fill(Color::BLACK.alpha(0.62))
        };
        let (right, bottom) = (x + side, y + side);

        let (on_drag, on_wheel, on_key) = (on_action.clone(), on_action.clone(), on_action.clone());
        let mut canvas = el()
            .key(Self::canvas_key(key))
            .role("group")
            .label("Picture with the part to use")
            .focusable(true)
            .focus_on_press()
            .size(CANVAS.0, CANVAS.1)
            .radius(kit.radius.md)
            .clip_rounded(kit.radius.md)
            .fill(tok.window_bg)
            .cursor(Cursor::Pointer)
            .on_drag(move |s: &mut S, d: &mut Drag, _: &mut Tx| {
                on_drag(
                    s,
                    if d.phase == Phase::Down {
                        CropAction::GrabAt {
                            x: d.x.round() as i32,
                            y: d.y.round() as i32,
                        }
                    } else {
                        dragged(CropHandle::MOVE, d)
                    },
                );
            })
            .on_wheel(move |s: &mut S, ev: WheelEvent, _: &mut Tx| {
                on_wheel(s, CropAction::Grow(ev.dy.round() as i32));
                true
            })
            .on_key(move |s: &mut S, ev: &KeyEvent, _: &mut Tx| {
                let step = if ev.mods.shift { 10 } else { 1 };
                let nudge = |dx: i32, dy: i32| CropAction::Nudge {
                    dx: dx * step,
                    dy: dy * step,
                };
                let action = match &ev.key {
                    Key::Left => nudge(-1, 0),
                    Key::Right => nudge(1, 0),
                    Key::Up => nudge(0, -1),
                    Key::Down => nudge(0, 1),
                    Key::Home => CropAction::Reset,
                    Key::Enter => {
                        on_save(s);
                        return true;
                    }
                    Key::Text(t) if t == "+" || t == "=" => CropAction::Grow(20),
                    Key::Text(t) if t == "-" => CropAction::Grow(-20),
                    _ => return false,
                };
                on_key(s, action);
                true
            })
            .child(
                el().absolute(left, top)
                    .size(width, height)
                    .pixels(&self.state.shown),
            )
            .child(shade(left, top, width, y - top))
            .child(shade(left, bottom, width, top + height - bottom))
            .child(shade(left, y, x - left, side))
            .child(shade(right, y, left + width - right, side))
            .child(
                el().key(format!("{key}-square"))
                    .absolute(x, y)
                    .size(side, side)
                    .border(2.0, Color::WHITE)
                    .cursor(CropHandle::MOVE.cursor())
                    .on_drag(drag_handler(CropHandle::MOVE, on_action))
                    .child(
                        el().absolute(1.0, 1.0)
                            .size(side - 2.0, side - 2.0)
                            .radius(side / 2.0)
                            .border(1.0, Color::WHITE.alpha(0.55)),
                    ),
            );

        for handle in CropHandle::ALL {
            // On a small square the corners need the room.
            if !handle.is_corner() && side < 72.0 {
                continue;
            }
            let hit = 22.0;
            let dot = if handle.is_corner() { 12.0 } else { 9.0 };
            let at = |hold: i8, start: f32| start + side * f32::from(hold + 1) / 2.0 - hit / 2.0;
            canvas = canvas.child(
                el().key(format!("{key}-handle-{}-{}", handle.x, handle.y))
                    .absolute(at(handle.x, x), at(handle.y, y))
                    .size(hit, hit)
                    .center()
                    .cursor(handle.cursor())
                    .on_drag(drag_handler(handle, on_action))
                    .child(
                        el().size(dot, dot)
                            .radius(dot / 2.0)
                            .fill(Color::WHITE)
                            .border(1.5, Color::BLACK),
                    ),
            );
        }
        canvas
    }

    /// The avatar as it will look, and the size of the square.
    fn controls<S: 'static>(
        &self,
        kit: &Kit,
        tok: &BoxxyTokens,
        on_action: &(impl Fn(&mut S, CropAction) + Clone + 'static),
    ) -> El {
        let key = &self.key;
        let send = |action: CropAction| {
            let on_action = on_action.clone();
            move |s: &mut S| on_action(s, action)
        };
        let ((w, h), square) = (self.state.picture(), self.state.square);
        let zoom = PREVIEW_SIZE / square.side;
        let preview = el()
            .key(format!("{key}-preview"))
            .size(PREVIEW_SIZE, PREVIEW_SIZE)
            .clip_rounded(PREVIEW_SIZE / 2.0)
            .child(
                el().absolute(-square.x * zoom, -square.y * zoom)
                    .size(w * zoom, h * zoom)
                    .pixels(&self.state.shown),
            )
            .child(
                el().absolute(0.0, 0.0)
                    .size(PREVIEW_SIZE, PREVIEW_SIZE)
                    .radius(PREVIEW_SIZE / 2.0)
                    .border(tok.border_width, tok.ink_border),
            );

        let percent = self.state.size_percent();
        let on_size = on_action.clone();
        let slider = tactile_slider(
            &format!("{key}-size"),
            "Size",
            percent as f32,
            1.0..=100.0,
            5.0,
            format!("{percent}%"),
            kit,
            move |s: &mut S, percent, _| on_size(s, CropAction::SetSize(percent.round() as u32)),
        );

        row()
            .w_full()
            .items_center()
            .justify_between()
            .child(preview)
            .child(
                row()
                    .items_center()
                    .gap(10.0)
                    .child(
                        TactileButton::icon_only(
                            format!("{key}-smaller"),
                            "boxxy-minus-symbolic",
                            "Smaller",
                        )
                        .build(kit)
                        .on_press(send(CropAction::Grow(-100))),
                    )
                    .child(slider)
                    .child(
                        TactileButton::icon_only(
                            format!("{key}-larger"),
                            "boxxy-plus-symbolic",
                            "Larger",
                        )
                        .build(kit)
                        .on_press(send(CropAction::Grow(100))),
                    ),
            )
            .child(
                TactileButton::new(format!("{key}-reset"), "Reset")
                    .build(kit)
                    .on_press(send(CropAction::Reset)),
            )
    }
}

fn dragged(handle: CropHandle, d: &Drag) -> CropAction {
    CropAction::Drag {
        handle,
        dx: d.dx.round() as i32,
        dy: d.dy.round() as i32,
    }
}

fn drag_handler<S: 'static>(
    handle: CropHandle,
    on_action: &(impl Fn(&mut S, CropAction) + Clone + 'static),
) -> impl Fn(&mut S, &mut Drag, &mut Tx) + 'static {
    let on_action = on_action.clone();
    move |s, d, _| {
        on_action(
            s,
            if d.phase == Phase::Down {
                CropAction::Grab
            } else {
                dragged(handle, d)
            },
        );
    }
}

#[cfg(test)]
#[path = "avatar_crop_tests.rs"]
mod tests;
