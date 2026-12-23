// Shared by the built-in reactive wallpapers; compiled in front of each one.
struct WallpaperUniforms {
    viewport: vec4f, // pixels, seconds, aspect
    tint: vec4f,
    audio: vec4f,
    geometry: vec4f,
    mouse: vec4f,
}

// Written by crates/shared/src/reactive.rs. Positions are 0..1 on the display.
struct Reactive {
    pointer: vec4f, // position, velocity per second
    state: vec4f, // presence, speed, seconds idle, press
    clicks: array<vec4f, 4>, // position, age, strength
    trail: array<vec4f, 8>, // position, age, speed
    beat: vec4f, // pulse, age, loudness, silent
    bands: array<vec4f, 4>, // 16 levels from low to high
    controls: vec4f, // effect strength, particles, mouse strength, detail
    levels: vec4f, // bass, mid, treble
    clock: vec4f, // time, music-driven time
}

@group(0) @binding(0) var<uniform> db: WallpaperUniforms;
@group(0) @binding(1) var<uniform> rx: Reactive;

const TAU: f32 = 6.2831853;

// Centred coordinates: y runs from -0.5 (top) to 0.5, x is in the same unit.
fn centred(uv: vec2f) -> vec2f {
    return (uv - 0.5) * vec2f(db.viewport.w, 1.0);
}

fn hash_bits(cell: vec2f) -> u32 {
    let q = vec2u(vec2i(floor(cell)));
    var h = q.x * 1597334677u ^ q.y * 3812015801u;
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return h ^ (h >> 16u);
}

fn hash(cell: vec2f) -> f32 {
    return f32(hash_bits(cell) >> 8u) / 16777216.0;
}

fn hash2(cell: vec2f) -> vec2f {
    let h = hash_bits(cell);
    return vec2f(f32(h & 65535u), f32(h >> 16u)) / 65536.0;
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = p - i;
    let s = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    return mix(
        mix(hash(i), hash(i + vec2f(1.0, 0.0)), s.x),
        mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), s.x),
        s.y,
    );
}

fn fbm(start: vec2f, octaves: i32) -> f32 {
    var p = start;
    var sum = 0.0;
    var weight = 0.5;
    var total = 0.0;
    for (var i = 0; i < octaves; i++) {
        sum += noise(p) * weight;
        total += weight;
        weight *= 0.5;
        p = vec2f(p.x * 1.6 - p.y * 1.2, p.x * 1.2 + p.y * 1.6) + 17.3;
    }
    return sum / total;
}

fn octaves(most: i32) -> i32 {
    return max(2, i32(round(f32(most) * rx.controls.w)));
}

// Pointer influence, 0 when mouse reactivity is off.
fn mouse_power() -> f32 {
    return rx.state.x * rx.controls.z;
}

// Expanding rings from recent clicks: height, then its slope along the radius.
fn click_rings(p: vec2f, speed: f32, width: f32) -> vec3f {
    var result = vec3f(0.0);
    for (var i = 0; i < 4; i++) {
        let click = rx.clicks[i];
        if click.z < 4.0 {
            let away = p - centred(click.xy);
            let distance = length(away) + 0.0001;
            let offset = (distance - click.z * speed) / width;
            let fade = click.w * exp(-click.z * 1.3) * exp(-offset * offset);
            result += vec3f(fade, away / distance * fade);
        }
    }
    return result * rx.controls.z;
}

// Direction the recent pointer movement drags the picture in.
fn stir(p: vec2f, radius: f32) -> vec2f {
    var push = vec2f(0.0);
    var previous = centred(rx.pointer.xy);
    for (var i = 0; i < 8; i++) {
        let point = rx.trail[i];
        if point.z < 2.5 {
            let at = centred(point.xy);
            let away = p - at;
            let along = previous - at;
            let fade = exp(-dot(away, away) / (radius * radius)) * exp(-point.z * 1.8);
            push += along * fade;
            previous = at;
        }
    }
    return push * rx.controls.z;
}

fn band(position: f32) -> f32 {
    let x = clamp(position, 0.0, 1.0) * 15.0;
    let low = u32(x);
    let high = min(low + 1u, 15u);
    let a = rx.bands[low / 4u][low % 4u];
    let b = rx.bands[high / 4u][high % 4u];
    return mix(a, b, smoothstep(0.0, 1.0, x - f32(low)));
}

// Tint, soft highlight limit and a little noise against banding.
fn finish(colour: vec3f, pixel: vec2f) -> vec4f {
    let lit = max(colour, vec3f(0.0)) * db.tint.rgb;
    let soft = 1.0 - exp(-lit * 1.25);
    return vec4f(soft + (hash(pixel) - 0.5) / 255.0, 1.0);
}
