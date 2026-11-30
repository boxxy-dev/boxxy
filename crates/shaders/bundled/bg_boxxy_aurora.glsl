/*! boxxy-shader
name = "Boxxy Aurora"
author = "Boxxy Team"
description = "Subtle theme-reactive aurora backdrop harmonized with Boxxy's 3-color triad."
version = "1.0.0"
category = "background"
mode = "background"
animation = "continuous"
badges = ["text_safe"]

[defaults]
brightness = 0.35
animation_speed = 1.0
channel0 = "builtin://noise/fbm-256"

[defaults.uniforms]
uWaveSpeed = 0.55
uUseThemeColors = true
uCustomTint = "#7C5CFF"
*/

// control slider min=0.05 max=2.50 step=0.05 label="Wave Speed"
uniform float uWaveSpeed;

// control checkbox label="Match Boxxy Theme Triad"
uniform bool uUseThemeColors;

// control color label="Custom Tint"
uniform vec3 uCustomTint;

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / max(iResolution.xy, vec2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    vec2 p = vec2((uv.x - 0.5) * aspect, uv.y - 0.5);

    float t = iTime * uWaveSpeed * 0.25;
    float n1 = texture(iChannel0, uv * 0.65 + vec2(t * 0.35, -t * 0.18)).r;
    float n2 = texture(iChannel0, uv * 1.25 - vec2(t * 0.22, t * 0.31)).g;

    float ribbonA = exp(-abs(p.y + 0.18 * sin(p.x * 2.4 + t * 2.2 + n1 * 2.5)) * 4.2);
    float ribbonB = exp(-abs(p.y - 0.12 + 0.22 * cos(p.x * 1.8 - t * 1.7 + n2 * 2.1)) * 5.0);
    float glow = clamp(ribbonA * 0.65 + ribbonB * 0.55, 0.0, 1.0);

    vec3 c1 = uUseThemeColors ? iBoxxyAccentColor.rgb : uCustomTint;
    vec3 c2 = uUseThemeColors ? iBoxxySecondaryColor.rgb : uCustomTint * vec3(0.6, 1.1, 1.2);
    vec3 c3 = uUseThemeColors ? iBoxxyHighlightColor.rgb : uCustomTint * vec3(1.2, 0.8, 0.9);

    vec3 aurora = mix(c1, c2, clamp(uv.x + (n1 - 0.5) * 0.4, 0.0, 1.0));
    aurora = mix(aurora, c3, ribbonB * 0.45);

    vec3 base = iBackgroundColor.rgb;
    vec3 finalRgb = mix(base, base + aurora * 0.85, glow);
    fragColor = vec4(clamp(finalRgb, vec3(0.0), vec3(1.0)), iBackgroundColor.a);
}
