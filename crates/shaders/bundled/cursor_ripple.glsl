/*! boxxy-shader
name = "Cursor Ripple"
author = "Boxxy Team"
description = "Expanding shockwave ring emitted from the cursor on keystrokes."
version = "1.0.0"
category = "cursor"
mode = "background"
animation = "on_event"
settle_seconds = 0.55
badges = ["battery_friendly", "text_safe"]

[defaults.uniforms]
uRingRadius = 68.0
uRingStrength = 0.42
*/

// control slider min=24.0 max=180.0 step=4.0 label="Ripple Radius"
uniform float uRingRadius;

// control slider min=0.10 max=0.90 step=0.05 label="Ripple Strength"
uniform float uRingStrength;

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    float dt = iTime - iTimeKeyPress;
    if (iCursorVisible == 0 || dt < 0.0 || dt > 0.50) {
        fragColor = vec4(0.0);
        return;
    }

    float progress = clamp(dt / 0.50, 0.0, 1.0);
    float eased = 1.0 - pow(1.0 - progress, 3.0);
    vec2 center = iCurrentCursor.xy + vec2(iCurrentCursor.z, -iCurrentCursor.w) * 0.5;

    float dist = distance(fragCoord, center);
    float r = eased * uRingRadius;
    float width = mix(4.5, 1.5, progress);
    float ring = 1.0 - smoothstep(0.0, width, abs(dist - r));
    float fade = (1.0 - progress) * (1.0 - progress);

    vec3 col = mix(iBoxxyAccentColor.rgb, iBoxxySecondaryColor.rgb, progress);
    fragColor = vec4(col, clamp(ring * fade * uRingStrength, 0.0, 1.0));
}
