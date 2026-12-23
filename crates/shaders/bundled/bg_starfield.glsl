/*! boxxy-shader
name = "Starfield"
author = "Boxxy Team"
description = "A slow drift through deep space, with a faint nebula and a rare shooting star."
version = "2.0.0"
category = "background"
mode = "background"
animation = "continuous"
badges = ["text_safe"]

[defaults]
channel0 = "builtin://noise/fbm-256"

[defaults.uniforms]
uBrightness = 0.8
uSpeed = 0.5
uNebula = 0.5
*/

// control slider min=0.10 max=1.00 step=0.05 label="Brightness"
uniform float uBrightness;

// control slider min=0.00 max=2.00 step=0.05 label="Speed"
uniform float uSpeed;

// control slider min=0.00 max=1.00 step=0.05 label="Nebula"
uniform float uNebula;

vec3 hash32(vec2 p) {
    vec3 q = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yxz + 33.33);
    return fract((q.xxy + q.yzz) * q.zyx);
}

// One star at most per cell, kept away from the edges so that none is cut off.
vec3 starLayer(vec2 p, float cell, float size, float t) {
    vec2 id = floor(p / cell);
    vec2 at = (fract(p / cell) - 0.5) * cell;
    vec3 rnd = hash32(id);
    if (rnd.z < 0.55) {
        return vec3(0.0);
    }
    float d = length(at - (rnd.xy - 0.5) * cell * 0.7);
    float power = pow(clamp((rnd.z - 0.55) / 0.45, 0.0, 1.0), 3.0);
    float twinkle = 0.78 + 0.22 * sin(t * (1.0 + rnd.x * 2.0) + rnd.y * 40.0);

    float radius = size * (0.7 + power * 0.9);
    float core = 1.0 - smoothstep(radius * 0.4, radius * 1.3, d);
    float halo = exp(-d * d / (radius * radius * 14.0)) * power * 0.35;
    vec3 tint = mix(vec3(0.70, 0.82, 1.0), vec3(1.0, 0.88, 0.74), rnd.x);
    return tint * (core * (0.30 + power * 0.70) + halo) * twinkle;
}

vec3 shootingStar(vec2 p, vec2 size, float t) {
    float slot = floor(t / 14.0);
    vec3 rnd = hash32(vec2(slot, 7.0));
    float life = (t - slot * 14.0 - rnd.z * 10.0) / 1.1;
    if (life < 0.0 || life > 1.0) {
        return vec3(0.0);
    }
    vec2 dir = normalize(vec2(rnd.x < 0.5 ? -1.0 : 1.0, -0.42));
    vec2 start = size * vec2(0.25 + rnd.x * 0.5, 0.75 + rnd.y * 0.2);
    vec2 rel = p - (start + dir * life * size.x * 0.35);
    float along = dot(rel, -dir);
    float across = abs(dot(rel, vec2(-dir.y, dir.x)));
    float len = size.x * 0.10;
    float tail = step(0.0, along) * (1.0 - smoothstep(0.0, len, along));
    return vec3(0.85, 0.93, 1.0) * tail * tail * exp(-across * across * 0.9) * sin(life * 3.14159);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    // In logical pixels, so stars look the same at any display scale.
    float dpi = max(iReadability.z, 1.0);
    vec2 p = fragCoord / dpi;
    vec2 size = max(iResolution.xy / dpi, vec2(1.0));
    float t = iTime * uSpeed;
    vec2 drift = vec2(1.0, 0.35) * t;

    vec3 light = starLayer(p + drift * 2.0, 34.0, 0.65, t) * 0.55;
    light += starLayer(p + drift * 4.5 + 311.0, 62.0, 0.95, t) * 0.85;
    light += starLayer(p + drift * 9.0 + 907.0, 128.0, 1.35, t);
    light += shootingStar(p, size, iTime);

    vec2 q = p / 900.0 + drift * 0.0012;
    float warp = texture(iChannel0, q * 0.6).g;
    float cloud = texture(iChannel0, q + warp * 0.35).r;
    float veil = texture(iChannel0, q * 1.9 - warp * 0.25).b;
    float dust = smoothstep(0.42, 0.85, cloud) * (0.45 + 0.75 * veil);
    vec3 violet = mix(iBoxxySecondaryColor.rgb, vec3(0.52, 0.30, 0.90), 0.65);
    vec3 nebula = mix(violet, iBoxxyAccentColor.rgb, smoothstep(0.45, 0.80, veil) * 0.5);
    light += nebula * dust * uNebula * 0.42;

    // Stars turn into ink on light themes.
    vec3 bg = iBackgroundColor.rgb;
    float isLight = step(0.5, dot(bg, vec3(0.2126, 0.7152, 0.0722)));
    float amount = clamp(max(light.r, max(light.g, light.b)) * uBrightness, 0.0, 1.0);
    vec3 col = mix(bg + light * uBrightness, bg * (1.0 - amount * 0.45), isLight);

    float grain = fract(52.9829189 * fract(dot(fragCoord, vec2(0.06711056, 0.00583715)))) - 0.5;
    fragColor = vec4(clamp(col + grain / 255.0, vec3(0.0), vec3(1.0)), iBackgroundColor.a);
}
