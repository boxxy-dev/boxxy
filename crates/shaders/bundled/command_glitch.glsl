/*! boxxy-shader
name = "Command Glitch"
author = "Boxxy Team"
description = "OSC 133 shell-reactive chromatic glitch burst only when a command exits with an error."
version = "1.0.0"
category = "postprocess"
mode = "full_content"
animation = "on_event"
settle_seconds = 0.45
badges = ["battery_friendly"]

[defaults]
brightness = 1.0

[defaults.uniforms]
uGlitchAmount = 0.55
*/

// control slider min=0.10 max=1.00 step=0.05 label="Glitch Intensity"
uniform float uGlitchAmount;

float hash11(float p) {
    p = fract(p * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 uv = fragCoord / res;

    // iCommand.x == 3.0 indicates OSC 133;D non-zero command failure; iCommand.z is change time.
    float dt = iTime - iCommand.z;
    if (iCommand.x < 2.5 || dt < 0.0 || dt > 0.40) {
        fragColor = texture(iChannel0, uv);
        return;
    }

    float decay = (1.0 - clamp(dt / 0.40, 0.0, 1.0));
    float band = floor(uv.y * 28.0 + floor(dt * 45.0));
    float rnd = hash11(band);
    float jitter = (rnd > 0.72 ? (rnd - 0.85) * 0.06 : 0.0) * decay * uGlitchAmount;

    float split = 0.008 * decay * uGlitchAmount;
    vec2 sampleUv = vec2(clamp(uv.x + jitter, 0.0, 1.0), uv.y);
    float r = texture(iChannel0, vec2(clamp(sampleUv.x + split, 0.0, 1.0), sampleUv.y)).r;
    vec4 gSample = texture(iChannel0, sampleUv);
    float b = texture(iChannel0, vec2(clamp(sampleUv.x - split, 0.0, 1.0), sampleUv.y)).b;

    fragColor = vec4(r, gSample.g, b, gSample.a);
}
