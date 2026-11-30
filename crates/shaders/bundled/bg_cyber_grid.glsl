/*! boxxy-shader
name = "Cyber Grid"
author = "Boxxy Team"
description = "Low-contrast synthwave perspective horizon grid tinted with theme colors."
version = "1.0.0"
category = "background"
mode = "background"
animation = "continuous"
badges = ["text_safe"]

[defaults]
brightness = 0.32
animation_speed = 1.0

[defaults.uniforms]
uScrollSpeed = 0.45
uGridGlow = 0.50
*/

// control slider min=0.0 max=2.0 step=0.05 label="Grid Speed"
uniform float uScrollSpeed;

// control slider min=0.10 max=1.00 step=0.05 label="Line Glow"
uniform float uGridGlow;

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / max(iResolution.xy, vec2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);

    vec3 col = iBackgroundColor.rgb;
    float horizon = 0.38;

    if (uv.y < horizon) {
        float depth = (horizon - uv.y) / horizon;
        float z = 1.0 / max(depth, 0.025);
        float x = (uv.x - 0.5) * aspect * z * 1.4;
        float y = z * 1.2 + iTime * uScrollSpeed * 2.0;

        vec2 grid = abs(fract(vec2(x, y) - 0.5) - 0.5) / max(fwidth(vec2(x, y)), vec2(1e-3));
        float line = 1.0 - min(min(grid.x, grid.y), 1.0);
        float fade = smoothstep(0.0, 0.28, depth) * exp(-depth * 0.55);
        vec3 lineCol = mix(iBoxxyAccentColor.rgb, iBoxxySecondaryColor.rgb, clamp(depth, 0.0, 1.0));
        col += lineCol * line * fade * uGridGlow;
    } else {
        float hGlow = exp(-(uv.y - horizon) * 14.0) * 0.25 * uGridGlow;
        col += iBoxxyHighlightColor.rgb * hGlow;
    }

    fragColor = vec4(clamp(col, vec3(0.0), vec3(1.0)), iBackgroundColor.a);
}
