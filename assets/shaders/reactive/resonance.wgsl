// Original DeskBloom scene: a horizon of light columns above a still floor.
// Each column follows part of the music; the pointer lights and leans them.

const FLOOR: f32 = 0.14;

fn column_level(x: f32) -> f32 {
    let position = abs(x);
    let idle = 0.16 + 0.07 * sin(position * 9.0 - rx.clock.x * 0.9) + 0.05 * sin(x * 21.0 + rx.clock.x * 0.6);
    let pointer = centred(rx.pointer.xy);
    let half_width = db.viewport.w * 0.5;
    let near = (x * half_width - pointer.x) * 5.5;
    let lift = exp(-near * near) * mouse_power() * (0.24 + 0.16 * rx.state.w);
    let music = band(pow(position, 0.85)) * (0.72 + 0.35 * position) * rx.controls.x;
    return clamp(idle * (1.0 - 0.6 * min(rx.beat.z * 3.0, 1.0)) + music + lift, 0.02, 1.15);
}

fn ramp(position: f32) -> vec3f {
    let low = vec3f(1.00, 0.27, 0.44);
    let middle = vec3f(0.52, 0.34, 1.00);
    let high = vec3f(0.10, 0.84, 0.95);
    return mix(mix(low, middle, smoothstep(0.0, 0.45, position)), high, smoothstep(0.4, 1.0, position));
}

fn columns(p: vec2f, soften: f32) -> vec3f {
    let half_width = db.viewport.w * 0.5;
    let count = 30.0;
    let pointer = centred(rx.pointer.xy);
    let height = FLOOR - p.y;
    let away = p.x - pointer.x;
    let lean = -away * exp(-away * away * 16.0) * mouse_power() * height * 1.1;
    let x = (p.x + lean) / half_width;
    var colour = vec3f(0.0);
    for (var i = -1; i <= 1; i++) {
        let index = floor(x * count) + f32(i);
        let middle = (index + 0.5) / count;
        if abs(middle) > 1.0 {
            continue;
        }
        let level = column_level(middle);
        let top = level * 0.50;
        let side = abs(x - middle) * count;
        let body = smoothstep(0.34 + soften, 0.30 - soften * 0.5, side) * smoothstep(0.004 + soften * 0.1, -0.004 - soften * 0.1, height - top);
        let rise = clamp(height / max(top, 0.001), 0.0, 1.0);
        let tint = ramp(abs(middle));
        colour += tint * body * (0.16 + 0.95 * rise * rise);
        let cap = (height - top) * 130.0;
        colour += mix(tint, vec3f(1.0), 0.55) * exp(-cap * cap) * smoothstep(0.42 + soften, 0.26, side) * (0.45 + level);
        let glow = vec2f(side / count * half_width * 2.0, max(height - top, 0.0));
        colour += tint * exp(-length(glow) * 17.0) * level * 0.20;
    }
    return colour * smoothstep(-0.002, 0.002, height);
}

fn backdrop(p: vec2f) -> vec3f {
    let height = clamp((FLOOR - p.y) / 0.64, 0.0, 1.0);
    var colour = mix(vec3f(0.075, 0.035, 0.135), vec3f(0.008, 0.012, 0.040), sqrt(height));
    let haze = fbm(vec2f(p.x * 1.8 + rx.clock.y * 0.03, p.y * 2.6 - rx.clock.x * 0.012), octaves(5));
    let warm = vec3f(0.62, 0.16, 0.42) * rx.levels.x + vec3f(0.13, 0.28, 0.75) * (0.28 + rx.levels.y);
    colour += warm * smoothstep(0.40, 0.95, haze) * (1.0 - 0.7 * height) * 0.60;
    let cell = p * 60.0;
    let star = hash(cell);
    let offset = fract(cell) - 0.5;
    colour += step(0.965, star) * exp(-dot(offset, offset) * 90.0) * height
        * (0.35 + 1.6 * rx.levels.z * fract(star * 311.0)) * vec3f(0.7, 0.85, 1.0);
    // Beats open an arc of light over the horizon.
    let arc = length(vec2f(p.x * 0.8, p.y - FLOOR)) - 0.12 - min(rx.beat.y, 3.0) * 0.62;
    colour += vec3f(0.75, 0.42, 1.0) * exp(-arc * arc * 900.0) * rx.beat.x * 0.55 * rx.controls.x;
    return colour;
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    var colour: vec3f;
    if p.y < FLOOR {
        colour = backdrop(p) + columns(p, 0.0);
    } else {
        let depth = p.y - FLOOR;
        // Floor coordinates in perspective, for the ripples and the grid.
        let away = 0.09 / (depth + 0.05);
        let ground = vec2f(p.x * away * 1.6, away);
        var bend = vec2f(noise(vec2f(ground.x * 9.0, ground.y * 16.0 + rx.clock.y * 0.55)) - 0.5, 0.0);
        let pulse = length(ground - vec2f(0.0, 1.8)) - min(rx.beat.y, 3.0) * 1.9;
        let ring = exp(-pulse * pulse * 26.0) * rx.beat.x * rx.controls.x;
        let clicks = click_rings(p, 0.42, 0.035);
        bend += vec2f(ring * 0.6, 0.0) + clicks.yz * 1.4;
        let mirror = vec2f(p.x + bend.x * depth * 0.22, FLOOR - depth * (1.25 + bend.y));
        let fade = exp(-depth * 4.6);
        colour = (columns(mirror, 0.10 + depth * 0.7) * 0.62 + backdrop(mirror) * 0.75) * fade;
        colour += vec3f(0.010, 0.010, 0.030);
        colour += (vec3f(0.55, 0.32, 1.0) * ring * 0.34 + vec3f(0.35, 0.85, 1.0) * clicks.x * 0.55) * (1.0 - fade * 0.4);
    }
    let line = abs(p.y - FLOOR);
    colour += mix(vec3f(0.35, 0.30, 0.95), vec3f(1.0, 0.45, 0.65), rx.levels.x) * exp(-line * 95.0) * (0.24 + 0.55 * rx.beat.z);
    if p.y < FLOOR {
        colour += vec3f(0.35, 0.85, 1.0) * click_rings(p, 0.42, 0.012).x * 0.45;
    }
    colour *= 1.0 - 0.55 * dot(p, p);
    return finish(colour, pixel.xy);
}
