/*! boxxy-shader
name = "Deep Starfield"
author = "Boxxy Team"
description = "Calm multi-layer parallax starfield behind crisp native terminal glyphs."
version = "1.0.0"
category = "background"
mode = "background"
animation = "continuous"
badges = ["text_safe"]

[defaults]
brightness = 0.40
animation_speed = 1.0

[defaults.uniforms]
uDriftSpeed = 0.30
uStarDensity = 18.0
*/

// control slider min=0.02 max=1.50 step=0.02 label="Drift Speed"
uniform float uDriftSpeed;

// control slider min=8.0 max=36.0 step=1.0 label="Star Density"
uniform float uStarDensity;

float hash21(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

float starLayer(vec2 uv, float scale, float t) {
    vec2 gv = fract(uv * scale) - 0.5;
    vec2 id = floor(uv * scale);
    float rnd = hash21(id);
    if (rnd < 0.72) {
        return 0.0;
    }
    vec2 offset = vec2(rnd - 0.5, fract(rnd * 34.17) - 0.5) * 0.65;
    float d = length(gv - offset);
    float twinkle = 0.65 + 0.35 * sin(t * 2.5 + rnd * 62.8);
    float spark = smoothstep(0.075, 0.005, d) * twinkle;
    return spark * smoothstep(0.72, 1.0, rnd);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = (fragCoord - 0.5 * iResolution.xy) / max(iResolution.y, 1.0);
    float t = iTime * uDriftSpeed;

    float stars = 0.0;
    stars += starLayer(uv + vec2(t * 0.04, t * 0.02), uStarDensity, t) * 0.55;
    stars += starLayer(uv + vec2(t * 0.09, t * 0.04), uStarDensity * 1.65, t * 1.3) * 0.85;
    stars += starLayer(uv + vec2(t * 0.15, t * 0.06), uStarDensity * 2.4, t * 1.7) * 0.45;

    vec3 starCol = mix(vec3(0.85, 0.90, 1.0), iBoxxyAccentColor.rgb, 0.35);
    vec3 rgb = iBackgroundColor.rgb + starCol * stars;
    fragColor = vec4(clamp(rgb, vec3(0.0), vec3(1.0)), iBackgroundColor.a);
}
