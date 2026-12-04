/*! boxxy-shader
name = "Cursor Glow"
author = "Boxxy Team"
description = "Soft ambient halo around the active cursor that pulses gently on keystrokes."
version = "1.0.0"
category = "cursor"
mode = "background"
animation = "on_event"
settle_seconds = 0.65
badges = ["battery_friendly", "text_safe"]

[defaults.uniforms]
uRadius = 56.0
uIntensity = 0.38
uKeyPulse = 0.35
*/

// control slider min=16.0 max=160.0 step=2.0 label="Glow Radius"
uniform float uRadius;

// control slider min=0.05 max=0.90 step=0.02 label="Glow Intensity"
uniform float uIntensity;

// control slider min=0.0 max=1.0 step=0.05 label="Keypress Pulse"
uniform float uKeyPulse;

float boxSdf(vec2 p, vec2 halfSize) {
    vec2 d = abs(p) - halfSize;
    return length(max(d, vec2(0.0))) + min(max(d.x, d.y), 0.0);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    if (iCursorVisible == 0 || iFocus == 0) {
        fragColor = vec4(0.0);
        return;
    }

    float eventTime = max(iTimeKeyPress, iTimeCursorChange);
    float eventDt = iTime - eventTime;
    if (eventDt < 0.0 || eventDt > 0.62) {
        fragColor = vec4(0.0);
        return;
    }

    vec2 center = iCurrentCursor.xy + vec2(iCurrentCursor.z, -iCurrentCursor.w) * 0.5;
    vec2 halfSize = max(iCurrentCursor.zw * 0.5, vec2(1.0));
    float d = max(boxSdf(fragCoord - center, halfSize), 0.0);

    float keyDt = max(iTime - iTimeKeyPress, 0.0);
    float pulse = 1.0 + uKeyPulse * exp(-keyDt * 7.0);
    float radius = max(uRadius * pulse, 4.0);

    float falloff = exp(-(d * d) / (radius * radius * 0.45));
    float settleFade = 1.0 - smoothstep(0.28, 0.62, eventDt);
    float alpha = falloff * uIntensity * settleFade;

    vec3 col = mix(iCurrentCursorColor.rgb, iBoxxyAccentColor.rgb, 0.45);
    fragColor = vec4(col, clamp(alpha, 0.0, 1.0));
}
