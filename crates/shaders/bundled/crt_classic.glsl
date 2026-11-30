/*! boxxy-shader
name = "CRT Classic"
author = "Boxxy Team"
description = "Curved glass CRT post-processor with scanlines, subtle RGB mask, and phosphor persistence."
version = "1.0.0"
category = "postprocess"
mode = "full_content"
animation = "continuous"

[defaults]
brightness = 1.0

[defaults.uniforms]
uCurvature = 0.08
uScanlineStrength = 0.18
uPersistence = 0.22
*/

// control slider min=0.0 max=0.30 step=0.01 label="Screen Curvature"
uniform float uCurvature;

// control slider min=0.0 max=0.55 step=0.02 label="Scanline Depth"
uniform float uScanlineStrength;

// control slider min=0.0 max=0.65 step=0.02 label="Phosphor Persistence"
uniform float uPersistence;

vec2 warpCrt(vec2 uv, float bend) {
    vec2 cc = uv * 2.0 - 1.0;
    vec2 offset = abs(cc.yx) * bend;
    cc = cc + cc * offset * offset;
    return cc * 0.5 + 0.5;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 rawUv = fragCoord / res;
    vec2 uv = warpCrt(rawUv, uCurvature * 1.6);

    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        fragColor = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }

    float chroma = 0.75 / res.x;
    float r = texture(iChannel0, vec2(clamp(uv.x + chroma, 0.0, 1.0), uv.y)).r;
    vec4 centerSample = texture(iChannel0, uv);
    float b = texture(iChannel0, vec2(clamp(uv.x - chroma, 0.0, 1.0), uv.y)).b;
    vec3 col = vec3(r, centerSample.g, b);

    // Anti-moire scanlines scaled cleanly in physical pixel coordinates.
    float scan = 0.5 + 0.5 * sin(uv.y * res.y * 3.14159265);
    col *= 1.0 - uScanlineStrength * (1.0 - scan);

    // Subtle phosphor persistence blended from previous frame.
    vec3 prev = texture(iPreviousFrame, rawUv).rgb;
    col = max(col, prev * uPersistence);

    // Corner vignette inside curved bezel.
    vec2 edge = uv * (1.0 - uv);
    float bezel = clamp(pow(edge.x * edge.y * 16.0, 0.16), 0.0, 1.0);
    col *= bezel;

    fragColor = vec4(clamp(col, vec3(0.0), vec3(1.0)), centerSample.a);
}
