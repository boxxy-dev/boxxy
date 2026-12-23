/*! boxxy-shader
name = "Cursor Sparks"
author = "Boxxy Team"
description = "Sparks fly off the cursor as it moves, more of them the farther it jumps."
version = "1.0.0"
category = "cursor"
mode = "background"
animation = "on_event"
settle_seconds = 1.15
badges = ["battery_friendly", "text_safe"]

[defaults.uniforms]
uAmount = 0.6
uDuration = 0.7
*/

// control slider min=0.10 max=1.00 step=0.05 label="Amount"
uniform float uAmount;

// control slider min=0.30 max=1.10 step=0.05 label="Duration"
uniform float uDuration;

const int MAX_SPARKS = 44;

vec3 hash31(float p) {
    vec3 q = fract(vec3(p) * vec3(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + 33.33);
    return fract((q.xxy + q.yzz) * q.zyx);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = vec4(0.0);
    float age = iTime - iTimeCursorChange;
    if (iCursorVisible == 0 || age < 0.0 || age >= uDuration) {
        return;
    }

    float cell = max(iCurrentCursor.w, 1.0);
    vec2 to = iCurrentCursor.xy + vec2(iCurrentCursor.z, -iCurrentCursor.w) * 0.5;
    vec2 from = iPreviousCursor.xy + vec2(iPreviousCursor.z, -iPreviousCursor.w) * 0.5;
    float jump = distance(from, to);
    if (jump < 1.0) {
        return;
    }
    vec2 dir = (to - from) / jump;

    // Nothing flies farther than this from the way the cursor took.
    float along = clamp(dot(fragCoord - from, dir), 0.0, jump);
    if (distance(fragCoord, from + dir * along) > cell * 6.5) {
        return;
    }

    // Plain typing strikes a few short sparks, a long jump a whole shower.
    float effort = smoothstep(1.0, 14.0, jump / max(iCurrentCursor.z, 1.0));
    int count = int(mix(9.0, float(MAX_SPARKS), effort) * mix(0.35, 1.0, uAmount));
    float seed = fract(iTimeCursorChange * 7.31) * 517.0;

    vec3 ember = mix(iPalette[1].rgb, iPalette[3].rgb, 0.45);
    float isLight = step(0.5, dot(iBackgroundColor.rgb, vec3(0.2126, 0.7152, 0.0722)));
    vec3 hot = mix(iPalette[3].rgb, vec3(1.0), 0.70 * (1.0 - isLight));

    vec3 light = vec3(0.0);
    float cover = 0.0;
    for (int i = 0; i < MAX_SPARKS; i++) {
        if (i >= count) {
            break;
        }
        vec3 a = hash31(float(i) * 3.17 + seed);
        vec3 b = hash31(float(i) * 5.71 + seed + 63.0);

        // Those along the way start as the cursor passes, most of them where it lands.
        float place = 1.0 - a.x * a.x * effort;
        float t = age - place * 0.09 * effort;
        float life = uDuration * mix(0.35, 0.85, b.x) * mix(0.6, 1.0, effort);
        if (t <= 0.0 || t >= life) {
            continue;
        }

        float angle = a.y * 6.2831853;
        vec2 velocity = vec2(cos(angle), sin(angle)) * mix(6.0, 26.0, b.y);
        velocity += dir * mix(0.0, 7.0, b.z) * effort + vec2(0.0, 5.0);
        velocity *= cell * mix(0.7, 1.0, effort);
        // Air slows them down, and gravity wins in the end.
        float glide = (1.0 - exp(-6.0 * t)) / 6.0;
        vec2 birth = mix(from, to, place) + (a.yz - 0.5) * vec2(iCurrentCursor.z, cell) * 0.7;
        vec2 now = birth + velocity * glide - vec2(0.0, 5.5 * cell) * t * t;
        vec2 speed = velocity * exp(-6.0 * t) - vec2(0.0, 11.0 * cell) * t;

        // A short streak along the way it flies.
        vec2 streak = speed * 0.028;
        vec2 rel = fragCoord - now;
        float h = clamp(-dot(rel, streak) / max(dot(streak, streak), 1e-3), 0.0, 1.0);
        float d = length(rel + streak * h);

        float left = 1.0 - t / life;
        float size = cell * mix(0.040, 0.085, a.z) * mix(0.55, 1.0, left);
        float core = 1.0 - smoothstep(size * 0.6, size * 0.6 + 1.2, d);
        float glow = exp(-d * d / (size * size * 8.0)) * 0.26;
        float strength = max(core * (1.0 - h * 0.7), glow) * min(left * 2.2, 1.0);
        vec3 tint = mix(ember, hot, smoothstep(0.45, 0.95, left));
        light += tint * strength;
        cover += strength;
    }
    if (cover <= 0.002) {
        return;
    }
    fragColor = vec4(clamp(light / cover, vec3(0.0), vec3(1.0)), clamp(cover, 0.0, 1.0));
}
