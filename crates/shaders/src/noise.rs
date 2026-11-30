/// Deterministic, tileable RGBA8 procedural noise textures (`builtin://noise/<name>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedNoiseTexture {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

const SUPPORTED_NOISE_IDS: &[&str] = &[
    "value-128",
    "value-256",
    "fbm-256",
    "fbm-512",
    "cellular-256",
];

#[must_use]
pub fn is_supported_builtin_noise(id: &str) -> bool {
    SUPPORTED_NOISE_IDS.contains(&id)
}

/// Generates a deterministic, seamlessly tileable 4-channel RGBA8 texture for `uri`
/// (e.g. `"builtin://noise/fbm-256"`).
#[must_use]
pub fn generate_builtin_noise(uri: &str) -> Option<GeneratedNoiseTexture> {
    let id = uri.strip_prefix("builtin://noise/").unwrap_or(uri);
    match id {
        "value-128" => Some(gen_value_noise(128)),
        "value-256" => Some(gen_value_noise(256)),
        "fbm-256" => Some(gen_fbm_noise(256)),
        "fbm-512" => Some(gen_fbm_noise(512)),
        "cellular-256" => Some(gen_cellular_noise(256)),
        _ => None,
    }
}

#[inline]
fn hash_grid(x: u32, y: u32, period: u32, seed: u32) -> f32 {
    let wx = x % period;
    let wy = y % period;
    let mut h = wx
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(wy.wrapping_mul(0x85EB_CA6B))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE35));
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h as f32) * (1.0 / 4_294_967_295.0)
}

#[inline]
fn smoothstep01(t: f32) -> f32 {
    t * t * 2.0f32.mul_add(-t, 3.0)
}

fn sample_tileable_value(uv_x: f32, uv_y: f32, period: u32, seed: u32) -> f32 {
    let span = period as f32;
    let gx = uv_x * span;
    let gy = uv_y * span;
    let x0 = gx.floor() as u32;
    let y0 = gy.floor() as u32;
    let fx = smoothstep01(gx - gx.floor());
    let fy = smoothstep01(gy - gy.floor());

    let c00 = hash_grid(x0, y0, period, seed);
    let c10 = hash_grid(x0 + 1, y0, period, seed);
    let c01 = hash_grid(x0, y0 + 1, period, seed);
    let c11 = hash_grid(x0 + 1, y0 + 1, period, seed);

    let top = (c10 - c00).mul_add(fx, c00);
    let bot = (c11 - c01).mul_add(fx, c01);
    (bot - top).mul_add(fy, top)
}

fn gen_value_noise(size: u32) -> GeneratedNoiseTexture {
    let mut rgba8 = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            // Shadertoy RGBA noise convention: R and G hold independent white-noise channels,
            // and B/A hold offset copies `(x + 37, y + 17)` for cheap 3D/temporal sampling.
            let r = hash_grid(x, y, size, 11);
            let g = hash_grid(x, y, size, 97);
            let b = hash_grid(x + 37, y + 17, size, 11);
            let a = hash_grid(x + 37, y + 17, size, 97);
            rgba8[idx] = (r * 255.0).round() as u8;
            rgba8[idx + 1] = (g * 255.0).round() as u8;
            rgba8[idx + 2] = (b * 255.0).round() as u8;
            rgba8[idx + 3] = (a * 255.0).round() as u8;
        }
    }
    GeneratedNoiseTexture {
        width: size,
        height: size,
        rgba8,
    }
}

fn gen_fbm_noise(size: u32) -> GeneratedNoiseTexture {
    let mut rgba8 = vec![0u8; (size * size * 4) as usize];
    let inv = 1.0 / (size as f32);
    for y in 0..size {
        let v = (y as f32 + 0.5) * inv;
        for x in 0..size {
            let u = (x as f32 + 0.5) * inv;
            let idx = ((y * size + x) * 4) as usize;
            for ch in 0..4u32 {
                let mut sum = 0.0f32;
                let mut amp = 0.5f32;
                let mut period = 8u32;
                let seed = 31 + ch * 131;
                for _ in 0..4 {
                    sum = amp.mul_add(sample_tileable_value(u, v, period, seed), sum);
                    amp *= 0.5;
                    period *= 2;
                }
                rgba8[idx + ch as usize] = (sum.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    GeneratedNoiseTexture {
        width: size,
        height: size,
        rgba8,
    }
}

fn gen_cellular_noise(size: u32) -> GeneratedNoiseTexture {
    let mut rgba8 = vec![0u8; (size * size * 4) as usize];
    let cells = 16u32;
    let inv = 1.0 / (size as f32);
    for y in 0..size {
        let v = (y as f32 + 0.5) * inv * (cells as f32);
        let cy = v.floor() as i32;
        let fy = v - v.floor();
        for x in 0..size {
            let u = (x as f32 + 0.5) * inv * (cells as f32);
            let cx = u.floor() as i32;
            let fx = u - u.floor();

            let mut f1 = 8.0f32;
            let mut f2 = 8.0f32;
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let gx = (cx + ox).rem_euclid(cells as i32) as u32;
                    let gy = (cy + oy).rem_euclid(cells as i32) as u32;
                    let px = ox as f32 + hash_grid(gx, gy, cells, 53) - fx;
                    let py = oy as f32 + hash_grid(gx, gy, cells, 179) - fy;
                    let d = px.hypot(py);
                    if d < f1 {
                        f2 = f1;
                        f1 = d;
                    } else if d < f2 {
                        f2 = d;
                    }
                }
            }
            let edge = (f2 - f1).clamp(0.0, 1.0);
            let idx = ((y * size + x) * 4) as usize;
            rgba8[idx] = ((1.0 - f1.clamp(0.0, 1.0)) * 255.0).round() as u8;
            rgba8[idx + 1] = (edge * 255.0).round() as u8;
            rgba8[idx + 2] = (f1.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba8[idx + 3] = 255;
        }
    }
    GeneratedNoiseTexture {
        width: size,
        height: size,
        rgba8,
    }
}
