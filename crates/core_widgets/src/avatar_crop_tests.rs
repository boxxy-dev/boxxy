use super::*;

/// A picture of 400×200 pixels, which is drawn at 1.05 points per pixel.
fn wide() -> AvatarCropState {
    let rgba = [90, 140, 200, 255].repeat(400 * 200);
    let png = boxxy_assets::image::encode_rgba_to_png(&rgba, 400, 200).unwrap();
    AvatarCropState::from_source(boxxy_assets::image::load_avatar_source(&png).unwrap())
}

fn rect(state: &AvatarCropState) -> [u32; 3] {
    let region = state.region();
    assert_eq!(region.width, region.height);
    [region.x, region.y, region.width]
}

fn drag(state: &mut AvatarCropState, (x, y): (i8, i8), dx: i32, dy: i32) {
    state.apply(CropAction::Grab);
    let handle = CropHandle { x, y };
    // The distances count from the start of the drag, so steps do not add up.
    state.apply(CropAction::Drag {
        handle,
        dx: dx / 2,
        dy: dy / 2,
    });
    state.apply(CropAction::Drag { handle, dx, dy });
}

#[test]
fn the_square_starts_as_large_as_possible_and_stays_on_the_picture() {
    let mut state = wide();
    assert_eq!(rect(&state), [100, 0, 200]);
    drag(&mut state, (0, 0), -900, 50);
    assert_eq!(rect(&state), [0, 0, 200]);
    state.apply(CropAction::GrabAt { x: 440, y: 160 });
    assert_eq!(rect(&state), [200, 0, 200]);
    state.apply(CropAction::Reset);
    assert_eq!(rect(&state), [100, 0, 200]);
}

#[test]
fn dragging_a_corner_or_side_keeps_the_opposite_one_in_place() {
    let mut state = wide();
    drag(&mut state, (-1, -1), 105, 105);
    assert_eq!(rect(&state), [200, 100, 100]);
    drag(&mut state, (1, 1), 500, 500);
    assert_eq!(rect(&state), [200, 100, 100], "no room below");
    drag(&mut state, (1, 0), -53, 0);
    let [x, y, side] = rect(&state);
    assert_eq!((x, side), (200, 50));
    assert_eq!(y, 125, "the other direction shrinks around the middle");
    drag(&mut state, (0, -1), 0, 900);
    assert_eq!(rect(&state)[2], 24, "never too small to use");
}

#[test]
fn the_size_controls_resize_around_the_middle() {
    let mut state = wide();
    state.apply(CropAction::SetSize(50));
    assert_eq!(rect(&state), [150, 50, 100]);
    assert_eq!(state.size_percent(), 50);
    state.apply(CropAction::Grow(100));
    assert_eq!(rect(&state), [140, 40, 120]);
    state.apply(CropAction::Grow(5000));
    assert_eq!(rect(&state), [100, 0, 200]);

    let png = state.crop_to_png().unwrap().png_bytes;
    let avatar = boxxy_assets::image::load_avatar_source(&png).unwrap();
    assert_eq!((avatar.width(), avatar.height()), (256, 256));
}
