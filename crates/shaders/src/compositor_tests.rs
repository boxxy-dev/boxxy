use rune::render::Gpu;
use rune::tooling::{HeadlessPixelFormat, HeadlessStepper, HeadlessStepperConfig};
use rune::{App, AppSpec, Color, Cx, El, effect, el};

use super::*;

const COPY: &str = "void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = texture(iChannel0, fragCoord / iResolution.xy);
}";

/// A pane away from the window's corner: red with a blue lower right quarter, all drawn again
/// by the shader. The state is the pane's opacity.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn view(opacity: &f32, _: &mut Cx<f32>) -> El {
    let pane = el()
        .key("pane")
        .absolute(40.0, 20.0)
        .size(60.0, 60.0)
        .fill(Color::srgb(0xff0000))
        .child(
            el().absolute(30.0, 30.0)
                .size(30.0, 30.0)
                .fill(Color::srgb(0x0000ff)),
        )
        .child(
            effect(1)
                .absolute(0.0, 0.0)
                .size(60.0, 60.0)
                .effect_backdrop(true)
                .effect_backdrop_bounded(true),
        )
        .opacity(*opacity);
    el().size(120.0, 100.0).child(pane)
}

fn slot(shader: &Arc<CompiledShader>) -> PaneShaderSlot {
    let mut boxxy_ext = BoxxyExtUbo::default();
    boxxy_ext.i_opacity = 1.0;
    boxxy_ext.i_brightness = 1.0;
    PaneShaderSlot {
        shader: shader.clone(),
        mode: ShaderMode::FullContent,
        globals: GlobalsUbo::default(),
        boxxy_ext,
        user_controls: UserControlsUbo::default(),
        focused: true,
        visible: true,
        battery_paused: false,
        seconds_since_event: 0.0,
        capture_token: 1,
    }
}

/// While a pane fades, as on a tab switch, Rune draws it into a texture of its own, but the
/// backdrop keeps the place it has in the window.
#[test]
fn full_content_shader_keeps_the_picture_in_place_while_the_pane_fades() {
    if !Gpu::test_adapter_available() {
        return;
    }
    let shader = Arc::new(crate::compile_shader_source("copy", COPY, false).expect("compiles"));
    for state in [|| 1.0, || 0.9] as [fn() -> f32; 2] {
        let opacity = state();
        let shader = shader.clone();
        let app = App::new(AppSpec::new("shader-layer", (120.0, 100.0), state, view)).compositor(
            BoxxyShaderCompositor::new(move |_: &f32, _| Some(slot(&shader))),
        );
        let config = HeadlessStepperConfig::default()
            .size(120.0, 100.0)
            .scale(1.0)
            .pixel_format(HeadlessPixelFormat::SrgbRgba8);
        let mut stepper = HeadlessStepper::new(app, config).expect("stepper");
        drop(stepper.step_by(0.0).expect("frame"));
        let frame = stepper.read_rgba_buffer().expect("pixels");
        let pixel = |x: usize, y: usize| {
            let at = (y * frame.width as usize + x) * 4;
            [frame.bytes[at], frame.bytes[at + 2]]
        };
        for (x, y) in [(42, 22), (97, 22), (42, 77), (68, 48)] {
            let [red, blue] = pixel(x, y);
            assert!(red > 180 && blue < 80, "{x},{y} at {opacity}: {red} {blue}");
        }
        for (x, y) in [(72, 52), (97, 77)] {
            let [red, blue] = pixel(x, y);
            assert!(blue > 180 && red < 80, "{x},{y} at {opacity}: {red} {blue}");
        }
    }
}
