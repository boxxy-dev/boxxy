/*! boxxy-shader
name = "Cursor Blaze"
author = "Boxxy Team"
description = "Smooth Ghostty-style directional comet trail when jumping across lines or words."
version = "1.0.0"
category = "cursor"
mode = "background"
animation = "on_event"
settle_seconds = 0.55
badges = ["battery_friendly", "text_safe"]

[defaults.uniforms]
uTrailDuration = 0.28
uTrailOpacity = 0.55
uUseCharacterColor = true
*/

// control slider min=0.08 max=0.80 step=0.02 label="Trail Duration"
uniform float uTrailDuration;

// control slider min=0.10 max=1.00 step=0.05 label="Trail Opacity"
uniform float uTrailOpacity;

// control checkbox label="Match Active Character / Accent Color"
uniform bool uUseCharacterColor;

float segDist(vec2 p, vec2 a, vec2 b) {
    vec2 pa = p - a;
    vec2 ba = b - a;
    float denom = max(dot(ba, ba), 1e-4);
    float h = clamp(dot(pa, ba) / denom, 0.0, 1.0);
    return length(pa - ba * h);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    if (iCursorVisible == 0) {
        fragColor = vec4(0.0);
        return;
    }

    float dt = iTime - iTimeCursorChange;
    if (dt < 0.0 || dt >= uTrailDuration) {
        fragColor = vec4(0.0);
        return;
    }

    vec2 curCenter = iCurrentCursor.xy + vec2(iCurrentCursor.z, -iCurrentCursor.w) * 0.5;
    vec2 prevCenter = iPreviousCursor.xy + vec2(iPreviousCursor.z, -iPreviousCursor.w) * 0.5;
    float jump = distance(curCenter, prevCenter);
    if (jump < 2.0) {
        fragColor = vec4(0.0);
        return;
    }

    float t = clamp(dt / uTrailDuration, 0.0, 1.0);
    float easeHead = 1.0 - pow(1.0 - t, 4.0);
    float easeTail = t * t;

    vec2 tailPos = mix(prevCenter, curCenter, easeTail);
    vec2 headPos = mix(prevCenter, curCenter, easeHead);

    float thickness = max(min(iCurrentCursor.z, iCurrentCursor.w), 4.0) * 0.55 * (1.0 - t * 0.65);
    float d = segDist(fragCoord, tailPos, headPos);
    float alpha = (1.0 - smoothstep(thickness * 0.35, thickness + 2.5, d)) * (1.0 - t) * uTrailOpacity;

    vec3 baseCol = uUseCharacterColor ? iBoxxyCharacterColor.rgb : iCurrentCursorColor.rgb;
    vec3 glowCol = mix(baseCol, iBoxxyHighlightColor.rgb, 0.25 * (1.0 - t));
    fragColor = vec4(glowCol, clamp(alpha, 0.0, 1.0));
}
