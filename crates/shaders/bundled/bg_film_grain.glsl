/*! boxxy-shader
name = "Analog Film Grain"
author = "Boxxy Team"
description = "Zero-tick static warm vignette and subtle paper/film texture backdrop."
version = "1.0.0"
category = "background"
mode = "background"
animation = "static"
badges = ["battery_friendly", "text_safe"]

[defaults]
brightness = 0.90
channel0 = "builtin://noise/value-256"

[defaults.uniforms]
uGrainStrength = 0.035
uVignette = 0.25
*/

// control slider min=0.0 max=0.15 step=0.005 label="Grain Strength"
uniform float uGrainStrength;

// control slider min=0.0 max=0.75 step=0.05 label="Edge Vignette"
uniform float uVignette;

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / max(iResolution.xy, vec2(1.0));
    vec2 noiseUv = fragCoord / 256.0;
    float grain = texture(iChannel0, noiseUv).r - 0.5;

    vec2 centered = uv - 0.5;
    float vig = 1.0 - clamp(dot(centered, centered) * 1.8 * uVignette, 0.0, 0.75);

    vec3 rgb = iBackgroundColor.rgb * vig + vec3(grain * uGrainStrength);
    fragColor = vec4(clamp(rgb, vec3(0.0), vec3(1.0)), iBackgroundColor.a);
}
