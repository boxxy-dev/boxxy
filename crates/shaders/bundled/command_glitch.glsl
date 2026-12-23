/*! boxxy-shader
name = "Command Glitch"
author = "Boxxy Team"
description = "The screen tears for a moment when a command fails. Sleeps the rest of the time."
version = "2.0.0"
category = "postprocess"
mode = "full_content"
animation = "on_event"
settle_seconds = 1.05
badges = ["battery_friendly"]

[defaults.uniforms]
uStrength = 0.6
uDuration = 0.45
*/

// control slider min=0.10 max=1.00 step=0.05 label="Strength"
uniform float uStrength;

// control slider min=0.20 max=1.00 step=0.05 label="Duration"
uniform float uDuration;

float hash12(vec2 p) {
    vec3 q = fract(vec3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 uv = fragCoord / res;
    float t = (iTime - iCommand.z) / max(uDuration, 0.01);

    // Only for commands that failed, and not for those stopped with Ctrl+C.
    bool failed = iCommand.x > 2.5 && iCommand.x < 3.5 && abs(iCommand.y - 130.0) > 0.5;
    if (!failed || t < 0.0 || t >= 1.0) {
        fragColor = texture(iChannel0, uv);
        return;
    }

    // It jumps from one broken picture to the next instead of moving smoothly.
    float tick = floor((iTime - iCommand.z) * 22.0);
    float seed = tick + fract(iCommand.z) * 91.0;
    float power = uStrength * (1.0 - t) * mix(0.45, 1.0, hash12(vec2(seed, 3.0)));

    vec2 at = fragCoord / max(iReadability.z, 1.0);
    float slice = hash12(vec2(floor(at.y / 34.0 + hash12(vec2(seed, 5.0)) * 9.0), seed));
    float shift = slice > 0.55 ? (hash12(vec2(slice * 77.0, seed)) - 0.5) * 0.16 : 0.0;
    shift += (hash12(vec2(floor(at.y / 2.0), seed)) - 0.5) * 0.010;

    // A few blocks come from somewhere else altogether.
    vec2 cell = floor(at / vec2(92.0, 20.0));
    float block = step(0.955, hash12(cell + seed * 1.7));
    vec2 jump = (vec2(hash12(cell + 4.0), hash12(cell + 9.0)) - 0.5) * vec2(0.22, 0.10) * block;

    vec2 from = uv + vec2(shift, 0.0) * power + jump * power;
    float split = (0.0035 + abs(shift) * 0.10) * power;
    vec4 mid = texture(iChannel0, from);
    vec3 col = vec3(
        texture(iChannel0, from + vec2(split, 0.0)).r,
        mid.g,
        texture(iChannel0, from - vec2(split, 0.0)).b
    );

    // Torn slices and blocks catch the theme's red.
    vec3 red = iPalette[1].rgb;
    float torn = max(step(0.86, slice), block);
    col = mix(col, red, torn * power * 0.38);
    col = mix(col, red, power * 0.05);
    col *= 1.0 - 0.16 * power * step(0.5, fract(at.y / 3.0));

    fragColor = vec4(col, mid.a);
}
