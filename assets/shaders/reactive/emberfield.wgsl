// Original DeskBloom scene: a deep field of glowing embers. They gather around
// the pointer, scatter from clicks, swell with the bass and sparkle with treble.

fn field(p: vec2f) -> vec3f {
    let drift = vec2f(rx.clock.y * 0.010, -rx.clock.x * 0.006);
    let warp = vec2f(fbm(p * 1.3 + drift, octaves(4)), fbm(p * 1.3 - drift + 9.0, octaves(4)));
    let cloud = fbm(p * 1.9 + warp * 1.7 + drift * 2.0, octaves(5));
    var colour = vec3f(0.010, 0.010, 0.026);
    colour += vec3f(0.42, 0.10, 0.10) * smoothstep(0.42, 0.95, cloud) * (0.55 + 1.3 * rx.levels.x);
    colour += vec3f(0.04, 0.16, 0.32) * smoothstep(0.40, 0.90, warp.x) * (0.55 + 0.9 * rx.levels.y);
    return colour;
}

fn embers(p: vec2f, layer: f32, count: f32) -> vec3f {
    let depth = layer / count; // 0 is far, 1 is near
    let pointer = centred(rx.pointer.xy);
    let power = mouse_power();
    var q = p;

    // Moving the sample point outwards draws the particles inwards.
    let away = q - pointer;
    let reach = exp(-dot(away, away) * (15.0 - 6.0 * depth));
    let hold = 0.75 - 2.1 * rx.state.w;
    q += away * reach * hold * power * (0.35 + 0.65 * depth);
    let turn = reach * power * (0.5 + depth) * (0.55 + 0.35 * sin(rx.clock.x * 0.4));
    let spun = q - pointer;
    q = pointer + vec2f(spun.x * cos(turn) - spun.y * sin(turn), spun.x * sin(turn) + spun.y * cos(turn));

    let rings = click_rings(p, 0.55, 0.075);
    q -= rings.yz * 0.10 * (0.4 + depth);
    q -= stir(p, 0.16) * 0.9 * (0.3 + depth);
    q *= 1.0 - (0.10 * rx.levels.x + 0.05 * rx.beat.x) * (0.3 + depth) * rx.controls.x;

    let scale = mix(17.0, 4.6, depth);
    let flow = vec2f(
        sin(rx.clock.y * 0.05 + layer * 2.1) * 0.35 + rx.clock.y * 0.012,
        rx.clock.y * (0.022 + 0.030 * depth),
    );
    let swirl = vec2f(noise(q * 1.7 + layer * 5.0 + rx.clock.x * 0.05), noise(q * 1.7 - layer * 3.0 - rx.clock.x * 0.04)) - 0.5;
    let cell = (q + swirl * 0.16 + flow) * scale + layer * 37.0;
    let id = floor(cell);
    let seed = hash2(id + layer * 113.0);
    let mood = hash(id + layer * 57.0 + 400.0);
    let orbit = vec2f(sin(rx.clock.x * (0.3 + seed.x) + seed.y * TAU), cos(rx.clock.x * (0.25 + seed.y) + seed.x * TAU));
    let offset = fract(cell) - 0.5 - orbit * 0.20;
    let distance = length(offset);

    let chance = clamp((0.34 + 0.16 * (1.0 - depth)) * rx.controls.y + 0.25 * reach * power, 0.0, 0.95);
    let present = smoothstep(chance, chance - 0.08, mood);
    let sparkle = pow(0.5 + 0.5 * sin(rx.clock.x * (1.5 + 4.0 * seed.x) + seed.y * 60.0), 6.0);
    let treble = sparkle * rx.levels.z * 3.2 * rx.controls.x;
    let size = (0.030 + 0.055 * seed.y * seed.y) * (1.0 + (0.9 * rx.levels.x + 0.5 * rx.beat.x) * rx.controls.x);
    let core = exp(-distance * distance / (size * size));
    // Nearer particles are slightly out of focus.
    let halo = exp(-distance * mix(15.0, 9.0, depth)) * 0.20;
    let window = smoothstep(0.50, 0.24, distance);
    let warm = mix(vec3f(1.0, 0.36, 0.12), vec3f(1.0, 0.76, 0.36), seed.x);
    let cool = mix(vec3f(0.22, 0.62, 1.0), vec3f(0.36, 0.96, 0.84), seed.x);
    let colour = mix(warm, cool, step(0.70, fract(mood * 17.0)));
    let bright = 0.38 + 0.62 * depth + 0.35 * sparkle + treble + 1.1 * reach * power + 2.0 * rings.x;
    return colour * (core * 1.25 + halo) * window * present * bright;
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    var colour = field(p);
    let count = octaves(7);
    for (var i = 0; i < count; i++) {
        colour += embers(p, f32(i) + 0.5, f32(count));
    }
    let away = p - centred(rx.pointer.xy);
    colour += vec3f(1.0, 0.48, 0.20) * exp(-dot(away, away) * 34.0) * mouse_power() * (0.10 + 0.22 * rx.state.w);
    colour += vec3f(1.0, 0.55, 0.28) * click_rings(p, 0.55, 0.022).x * 0.26;
    colour *= 1.0 - 0.60 * dot(p, p);
    return finish(colour, pixel.xy);
}
