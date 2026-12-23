/*! boxxy-shader
name = "Cursor Blaze"
author = "Boxxy Team"
description = "The cursor sweeps to its new place and leaves a glowing trail. Sleeps in between."
version = "2.0.0"
category = "cursor"
mode = "background"
animation = "on_event"
settle_seconds = 0.95
badges = ["battery_friendly", "text_safe"]

[defaults.uniforms]
uDuration = 0.32
uStrength = 0.8
*/

// control slider min=0.10 max=0.80 step=0.02 label="Duration"
uniform float uDuration;

// control slider min=0.10 max=1.00 step=0.05 label="Strength"
uniform float uStrength;

float cross2(vec2 a, vec2 b) {
    return a.x * b.y - a.y * b.x;
}

float easeOut(float t) {
    float k = 1.0 - clamp(t, 0.0, 1.0);
    return 1.0 - k * k * k * k;
}

float boxDistance(vec2 p, vec2 center, vec2 halfSize) {
    vec2 d = abs(p - center) - halfSize;
    return length(max(d, vec2(0.0))) + min(max(d.x, d.y), 0.0);
}

// Distance to a cursor-sized box swept from `a` to `b`: the band between both, inside their bounds.
float sweptBox(vec2 p, vec2 a, vec2 b, vec2 halfSize) {
    vec2 along = b - a;
    float bounds = boxDistance(p, (a + b) * 0.5, halfSize + abs(along) * 0.5);
    float len = length(along);
    if (len < 0.5) {
        return bounds;
    }
    vec2 dir = along / len;
    float reach = abs(dir.y) * halfSize.x + abs(dir.x) * halfSize.y;
    return max(bounds, abs(cross2(dir, p - a)) - reach);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = vec4(0.0);
    float t = (iTime - iTimeCursorChange) / max(uDuration, 0.01);
    if (iCursorVisible == 0 || t < 0.0 || t >= 1.0) {
        return;
    }

    vec2 halfSize = max(iCurrentCursor.zw * 0.5, vec2(1.0));
    vec2 to = iCurrentCursor.xy + vec2(halfSize.x, -halfSize.y);
    vec2 from = iPreviousCursor.xy + vec2(iPreviousCursor.z, -iPreviousCursor.w) * 0.5;
    float jump = distance(from, to);
    if (jump < 1.0) {
        return;
    }

    // Plain typing gets a hint of it, a long jump all of it.
    float cells = jump / max(iCurrentCursor.z, 1.0);
    float effort = mix(0.45, 1.0, smoothstep(1.0, 8.0, cells));

    vec2 head = mix(from, to, easeOut(t * 1.6));
    vec2 tail = mix(from, to, easeOut(t * 0.85));
    float d = sweptBox(fragCoord, tail, head, halfSize);

    // Brightest where the cursor is now.
    float path = clamp(dot(fragCoord - from, to - from) / (jump * jump), 0.0, 1.0);
    float fade = (1.0 - t * t) * mix(0.25, 1.0, path * path);
    float body = 1.0 - smoothstep(-1.0, 1.0, d);
    float glowSize = halfSize.y * 1.1;
    float glow = exp(-max(d, 0.0) / glowSize * 2.6) * 0.45;

    vec3 hot = mix(iCurrentCursorColor.rgb, vec3(1.0), 0.35 * path);
    vec3 col = mix(iCurrentCursorColor.rgb, hot, body);
    float alpha = max(body * 0.75, glow) * fade * effort * uStrength;
    fragColor = vec4(col, clamp(alpha, 0.0, 1.0));
}
