/*! boxxy-shader
name = "CRT"
author = "Boxxy Team"
description = "A curved glass tube with scanlines and glowing phosphor. Uses no power at rest."
version = "2.0.0"
category = "postprocess"
mode = "full_content"
animation = "static"
badges = ["battery_friendly"]

[defaults.uniforms]
uCurvature = 0.35
uScanlines = 0.35
uGlow = 0.5
*/

// control slider min=0.00 max=1.00 step=0.05 label="Curvature"
uniform float uCurvature;

// control slider min=0.00 max=1.00 step=0.05 label="Scanlines"
uniform float uScanlines;

// control slider min=0.00 max=1.00 step=0.05 label="Glow"
uniform float uGlow;

vec2 bend(vec2 uv) {
    vec2 c = uv * 2.0 - 1.0;
    c *= 1.0 + c.yx * c.yx * uCurvature * vec2(0.045, 0.060);
    return c * 0.5 + 0.5;
}

// The light of the text around a point, on a spiral that leaves no visible pattern.
vec3 bloom(vec2 uv, vec2 px) {
    vec3 sum = vec3(0.0);
    float total = 0.0;
    for (int i = 1; i <= 20; i++) {
        float f = float(i);
        float r = sqrt(f / 20.0);
        float a = f * 2.39996;
        float w = 1.0 - r * 0.8;
        vec3 s = texture(iChannel0, uv + vec2(cos(a), sin(a)) * r * 9.0 * px).rgb;
        sum += max(s - iBackgroundColor.rgb, vec3(0.0)) * w;
        total += w;
    }
    return sum / total;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 res = max(iResolution.xy, vec2(1.0));
    float dpi = max(iReadability.z, 1.0);
    vec2 px = dpi / res;
    vec2 uv = bend(fragCoord / res);

    // The colors drift apart slightly towards the edge of the glass.
    vec2 off = (uv - 0.5) * uCurvature * 1.6 * px;
    vec4 mid = texture(iChannel0, uv);
    vec3 col = vec3(
        texture(iChannel0, uv + off).r,
        mid.g,
        texture(iChannel0, uv - off).b
    );

    vec3 glow = bloom(uv, px);
    col += glow * uGlow * 0.8 * (1.0 - clamp(col, vec3(0.0), vec3(1.0)));

    // Three logical pixels per line. Bright spots fill the gaps, as phosphor does.
    float line = 0.5 + 0.5 * cos(uv.y * res.y / dpi * 6.2831853 / 3.0);
    float luma = dot(col, vec3(0.2126, 0.7152, 0.0722));
    float gap = uScanlines * mix(0.55, 0.22, clamp(luma, 0.0, 1.0));
    col *= 1.0 - gap * (1.0 - line) + gap * 0.35;

    // Faint red, green and blue stripes.
    float stripe = mod(floor(fragCoord.x / dpi), 3.0);
    vec3 mask = vec3(
        stripe < 0.5 ? 1.0 : 0.0,
        stripe > 0.5 && stripe < 1.5 ? 1.0 : 0.0,
        stripe > 1.5 ? 1.0 : 0.0
    );
    col *= mix(vec3(1.0), 0.90 + mask * 0.30, uScanlines * 0.5);

    // A darker rim, a soft reflection at the top, and rounded corners.
    vec2 c = uv * 2.0 - 1.0;
    col *= 1.0 - uCurvature * 0.45 * pow(clamp(dot(c, c) * 0.5, 0.0, 1.0), 2.0);
    col += vec3(0.022) * uCurvature * smoothstep(0.1, 1.0, uv.y);

    float corner = 26.0 * uCurvature * dpi;
    vec2 q = abs(c) * res * 0.5 - (res * 0.5 - corner);
    float outside = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - corner;
    float glass = uCurvature > 0.0 ? 1.0 - smoothstep(-dpi, dpi * 0.5, outside) : 1.0;

    fragColor = vec4(clamp(col, vec3(0.0), vec3(1.0)) * glass, mix(1.0, mid.a, glass));
}
