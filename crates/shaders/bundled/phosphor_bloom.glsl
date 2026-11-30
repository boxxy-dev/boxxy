/*! boxxy-shader
name = "Phosphor Bloom"
author = "Boxxy Team"
description = "Static zero-idle-GPU soft neon halation around bright terminal text glyphs."
version = "1.0.0"
category = "postprocess"
mode = "full_content"
animation = "static"
badges = ["battery_friendly", "text_safe"]

[defaults]
brightness = 1.0

[defaults.uniforms]
uBloomStrength = 0.35
uBloomSpread = 2.0
*/

// control slider min=0.05 max=1.00 step=0.05 label="Bloom Strength"
uniform float uBloomStrength;

// control slider min=0.5 max=5.0 step=0.25 label="Bloom Radius"
uniform float uBloomSpread;

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 res = max(iResolution.xy, vec2(1.0));
    vec2 uv = fragCoord / res;
    vec2 texel = uBloomSpread / res;

    vec4 base = texture(iChannel0, uv);
    vec3 acc = vec3(0.0);

    acc += texture(iChannel0, uv + vec2(-texel.x, 0.0)).rgb * 0.15;
    acc += texture(iChannel0, uv + vec2( texel.x, 0.0)).rgb * 0.15;
    acc += texture(iChannel0, uv + vec2(0.0, -texel.y)).rgb * 0.15;
    acc += texture(iChannel0, uv + vec2(0.0,  texel.y)).rgb * 0.15;
    acc += texture(iChannel0, uv + vec2(-texel.x, -texel.y)).rgb * 0.10;
    acc += texture(iChannel0, uv + vec2( texel.x, -texel.y)).rgb * 0.10;
    acc += texture(iChannel0, uv + vec2(-texel.x,  texel.y)).rgb * 0.10;
    acc += texture(iChannel0, uv + vec2( texel.x,  texel.y)).rgb * 0.10;

    float luma = dot(acc, vec3(0.2126, 0.7152, 0.0722));
    vec3 highlight = acc * smoothstep(0.18, 0.85, luma);
    vec3 rgb = clamp(base.rgb + highlight * uBloomStrength, vec3(0.0), vec3(1.0));
    fragColor = vec4(rgb, base.a);
}
