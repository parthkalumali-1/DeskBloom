// Original DeskBloom scene: layered hills around a lake at first light. The
// view shifts with the pointer, the light follows it, and it stirs the water.

const SHORE: f32 = 0.235;

fn sun_position(look: vec2f) -> vec2f {
    let drift = 0.05 * sin(rx.clock.x * 0.02);
    return vec2f(0.22 + drift, -0.205) + look * vec2f(0.12, 0.07);
}

fn sky(p: vec2f, sun: vec2f) -> vec3f {
    let height = clamp((p.y + 0.5) / 0.62, 0.0, 1.0);
    var colour = mix(vec3f(0.050, 0.075, 0.190), vec3f(0.330, 0.240, 0.420), smoothstep(0.0, 0.62, height));
    colour = mix(colour, vec3f(1.00, 0.560, 0.360), smoothstep(0.45, 1.05, height));
    let distance = length((p - sun) * vec2f(1.0, 1.15));
    colour += vec3f(1.0, 0.62, 0.34) * exp(-distance * 4.6) * 0.75;
    colour += vec3f(1.0, 0.88, 0.70) * smoothstep(0.046, 0.041, distance) * 1.5;

    let cell = p * 46.0;
    let star = hash(floor(cell));
    let offset = fract(cell) - 0.25 - 0.5 * hash2(floor(cell) + 7.0);
    let twinkle = 0.6 + 0.4 * sin(rx.clock.x * (0.6 + star) + star * 90.0);
    colour += step(0.90, star) * exp(-dot(offset, offset) * 420.0) * twinkle
        * smoothstep(0.42, 0.0, height) * vec3f(0.85, 0.92, 1.0);

    let drift = vec2f(p.x * 1.5 + rx.clock.x * 0.006, p.y * 6.5);
    let cloud = smoothstep(0.50, 0.82, fbm(drift, octaves(5)));
    let glow = exp(-distance * 2.4);
    return mix(colour, mix(vec3f(0.42, 0.30, 0.46), vec3f(1.0, 0.70, 0.52), glow), cloud * 0.55);
}

fn ridge(x: f32, layer: f32) -> f32 {
    let scale = 1.3 + layer * 0.75;
    let shape = noise(vec2f(x * scale + layer * 31.7, layer * 9.1)) - 0.5;
    let detail = noise(vec2f(x * scale * 3.7 + layer * 11.3, layer)) - 0.5;
    return shape * (0.25 - layer * 0.024) + detail * (0.075 - layer * 0.008);
}

// Height of a row of conifers standing on the ridge.
fn trees(x: f32, density: f32, seed: f32) -> f32 {
    let at = x * density;
    let cell = floor(at);
    let size = 0.35 + 0.65 * hash(vec2f(cell, seed));
    let side = abs(fract(at) - 0.5) * 2.0;
    let notch = 0.12 * abs(fract(side * 3.0) - 0.5);
    return max(0.0, 1.0 - side - notch) * size;
}

fn land(p: vec2f, look: vec2f, sun: vec2f) -> vec3f {
    var colour = sky(p + look * 0.012, sun);
    let haze = vec3f(0.93, 0.58, 0.50);
    for (var i = 0; i < 5; i++) {
        let layer = f32(i);
        let near = layer / 4.0;
        let shift = look * (0.02 + 0.13 * near * near);
        let x = p.x + shift.x;
        var top = -0.050 + layer * 0.056 + ridge(x, layer) + shift.y * 0.35;
        if i >= 3 {
            top -= trees(x, 34.0 - 9.0 * (layer - 3.0), layer) * (0.018 + 0.020 * (layer - 3.0));
        }
        let edge = smoothstep(-0.0012, 0.0012, p.y - top);
        let light = exp(-length(p - sun) * 2.6);
        var hill = mix(vec3f(0.44, 0.31, 0.47), vec3f(0.022, 0.040, 0.075), sqrt(near));
        hill += vec3f(1.0, 0.50, 0.30) * light * (0.34 - 0.27 * near);
        hill += vec3f(1.0, 0.70, 0.45) * light * exp(-max(p.y - top, 0.0) * 120.0) * 0.30 * (1.0 - 0.5 * near);
        let drift = noise(vec2f(x * 2.4 - rx.clock.x * (0.010 + 0.006 * layer), layer * 5.0 + p.y * 5.0));
        let mist = smoothstep(0.0, 0.15, p.y - top) * (0.62 - 0.42 * near) * (0.45 + 0.75 * drift);
        hill = mix(hill, haze * (0.55 + 0.65 * light), clamp(mist, 0.0, 0.85));
        colour = mix(colour, hill, edge);
    }
    return colour;
}

fn fireflies(p: vec2f, look: vec2f) -> vec3f {
    let pointer = centred(rx.pointer.xy);
    let power = mouse_power();
    var glow = vec3f(0.0);
    for (var i = 0; i < 2; i++) {
        let layer = f32(i);
        var q = p + look * (0.10 + 0.09 * layer);
        let away = q - pointer;
        q += away * 0.55 * power * exp(-dot(away, away) * 26.0);
        let cell = q * (9.0 + 5.0 * layer) + vec2f(rx.clock.x * 0.03, layer * 13.0);
        let id = floor(cell);
        let seed = hash2(id + layer * 71.0);
        let wander = vec2f(sin(rx.clock.x * (0.4 + seed.x) + seed.y * TAU), cos(rx.clock.x * (0.3 + seed.y) + seed.x * TAU));
        let offset = fract(cell) - 0.5 - wander * 0.26;
        let near = exp(-dot(away, away) * 14.0) * power;
        let blink = smoothstep(0.1, 1.0, sin(rx.clock.x * (0.7 + seed.y) + seed.x * 40.0));
        let on = step(1.0 - 0.34 * rx.controls.y - 0.4 * near, seed.x) * (blink + near);
        let fade = smoothstep(0.5, 0.15, length(offset));
        glow += vec3f(1.0, 0.80, 0.36) * on * fade * exp(-dot(offset, offset) * 260.0);
    }
    return glow * smoothstep(-0.02, 0.18, p.y) * 1.3;
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    let power = mouse_power() * rx.controls.x;
    let look = centred(rx.pointer.xy) * power;
    let sun = sun_position(look);
    let shore = SHORE + look.y * 0.045;

    var colour: vec3f;
    if p.y < shore {
        colour = land(p, look, sun);
    } else {
        let depth = p.y - shore;
        let ripple = water_rings(p, shore);
        let scale = 1.0 + depth * 7.0;
        let waves = vec2f(
            noise(vec2f(p.x * 16.0 / scale, depth * 130.0 / scale - rx.clock.x * 0.55)) - 0.5,
            noise(vec2f(p.x * 11.0 / scale + 40.0, depth * 90.0 / scale + rx.clock.x * 0.40)) - 0.5,
        );
        var mirror = vec2f(p.x, shore - depth * 0.92);
        mirror += waves * vec2f(0.016, 0.045) * (0.35 + depth * 3.5) + ripple.yz * vec2f(0.05, 0.09);
        mirror.y = min(mirror.y, shore - 0.001);
        colour = land(mirror, look, sun) * mix(vec3f(0.80, 0.80, 0.90), vec3f(0.34, 0.40, 0.58), clamp(depth * 3.2, 0.0, 1.0));
        colour += vec3f(1.0, 0.82, 0.62) * ripple.x * 0.16;
        let path = exp(-abs(p.x - sun.x) * 9.0) * smoothstep(0.24, 0.46, waves.x + 0.5 * waves.y + 0.12);
        colour += vec3f(1.0, 0.66, 0.40) * path * 0.42;
        colour += vec3f(0.95, 0.66, 0.60) * exp(-depth * 60.0) * 0.20;
    }
    colour += fireflies(p, look);
    colour *= 1.0 - 0.35 * dot(p, p);
    return finish(colour, pixel.xy);
}

// Rings on the lake from the pointer trail and from clicks, seen at a low angle.
fn water_rings(p: vec2f, shore: f32) -> vec3f {
    var result = vec3f(0.0);
    let flat_view = vec2f(1.0, 2.6);
    for (var i = 0; i < 12; i++) {
        var source: vec4f;
        if i < 8 {
            source = rx.trail[i];
            source.w = 0.40 * smoothstep(0.02, 0.5, source.w);
        } else {
            source = rx.clicks[i - 8];
            source.w *= 1.3;
        }
        let at = centred(source.xy);
        if source.z < 4.0 && at.y > shore - 0.03 {
            let away = (p - at) * flat_view;
            let distance = length(away) + 0.0001;
            let front = distance - source.z * 0.17;
            let wave = sin(front * 95.0) * exp(-front * front * 260.0) * exp(-source.z * 1.1) * source.w;
            result += vec3f(max(wave, 0.0), away / distance * wave);
        }
    }
    return result * rx.controls.z;
}
