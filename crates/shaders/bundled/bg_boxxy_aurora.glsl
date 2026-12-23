/*! boxxy-shader
name = "Aurora"
author = "Boxxy Team"
description = "Northern lights in your theme's colors, drifting behind the text."
version = "2.0.0"
category = "background"
mode = "background"
animation = "continuous"
badges = ["text_safe"]

[defaults]
channel0 = "builtin://noise/fbm-256"

[defaults.uniforms]
uIntensity = 0.6
uSpeed = 0.5
*/

// control slider min=0.10 max=1.00 step=0.05 label="Intensity"
uniform float uIntensity;

// control slider min=0.10 max=2.00 step=0.05 label="Speed"
uniform float uSpeed;

float noiseAt(vec2 p) {
    return texture(iChannel0, p).r;
}

vec3 vivid(vec3 color) {
    float grey = dot(color, vec3(0.3333));
    return clamp(mix(vec3(grey), color, 2.4), vec3(0.0), vec3(1.0));
}

// One curtain: a wavy lower edge that light rises from in soft rays. Gives its strength and how far
// up the light is, from 0 at the edge to 1 where it ends.
vec2 curtain(vec2 p, float base, float seed, float t) {
    float sway = noiseAt(vec2(p.x * 0.10 + seed, t * 0.012 + seed)) - 0.5;
    float fold = noiseAt(vec2(p.x * 0.27 - t * 0.010, seed * 1.7 + t * 0.012)) - 0.5;
    float edge = base + sway * 1.10 + fold * 0.45;
    float height = p.y - edge;

    // The rays lean with the folds and spread out towards the top.
    float along = p.x + height * (fold * 0.9 + 0.12) + fold * 0.35;
    float broad = noiseAt(vec2(along * 0.38 + t * 0.008, seed + t * 0.020));
    float fine = noiseAt(vec2(along * 1.30 - t * 0.006, seed * 2.3 + t * 0.030));
    float rays = smoothstep(0.22, 0.78, broad * 0.65 + fine * 0.35);

    float reach = mix(0.22, 0.62, rays);
    float up = max(height, 0.0) / reach;
    float glow = smoothstep(-0.07, 0.03, height) * exp(-up * 1.9);
    float patches = smoothstep(0.30, 0.66, noiseAt(vec2(p.x * 0.09 - t * 0.005, seed * 3.1)));
    return vec2(glow * mix(0.35, 1.0, rays) * mix(0.15, 1.0, patches), clamp(up, 0.0, 1.0));
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 uv = fragCoord / res;
    vec2 p = vec2(uv.x * res.x / res.y, uv.y);
    float t = iTime * uSpeed;

    vec3 low = vivid(iBoxxyAccentColor.rgb);
    vec3 mid = vivid(iBoxxySecondaryColor.rgb);
    vec3 high = mix(mid, vec3(0.58, 0.22, 0.95), 0.7);

    vec3 light = vec3(0.0);
    for (int i = 0; i < 3; i++) {
        float layer = float(i);
        vec2 c = curtain(p, 0.24 + layer * 0.17, 0.13 + layer * 0.37, t + layer * 40.0);
        vec3 tint = mix(low, mid, smoothstep(0.05, 0.55, c.y + layer * 0.12));
        tint = mix(tint, high, smoothstep(0.40, 1.0, c.y));
        light += tint * c.x * (1.0 - layer * 0.22);
    }
    light = 1.0 - exp(-light * 1.3);

    // Dark themes get light added, light themes get a tint, so text keeps its contrast.
    vec3 bg = iBackgroundColor.rgb;
    float isLight = step(0.5, dot(bg, vec3(0.2126, 0.7152, 0.0722)));
    vec3 onDark = bg + light * uIntensity * 0.70;
    float amount = clamp(max(light.r, max(light.g, light.b)), 0.0, 1.0);
    vec3 onLight = mix(bg, light / max(amount, 1e-3), amount * uIntensity * 0.45);
    vec3 col = mix(onDark, onLight, isLight);

    // Hides banding in the soft gradients.
    float grain = fract(52.9829189 * fract(dot(fragCoord, vec2(0.06711056, 0.00583715)))) - 0.5;
    fragColor = vec4(clamp(col + grain / 255.0, vec3(0.0), vec3(1.0)), iBackgroundColor.a);
}
