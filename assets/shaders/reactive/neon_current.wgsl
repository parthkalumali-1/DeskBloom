// Original DeskBloom scene: folded ribbons of liquid light. Pointer movement
// drags the current, clicks send ripples, and music drives its speed and colour.

fn spectrum(position: f32) -> vec3f {
    let turn = fract(position) * 3.0;
    let magenta = vec3f(1.00, 0.10, 0.55);
    let violet = vec3f(0.36, 0.16, 1.00);
    let cyan = vec3f(0.02, 0.80, 0.98);
    let first = mix(magenta, violet, smoothstep(0.0, 1.0, turn));
    let second = mix(first, cyan, smoothstep(1.0, 2.0, turn));
    return mix(second, magenta, smoothstep(2.0, 3.0, turn));
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    let time = rx.clock.y * 0.16;
    let pointer = centred(rx.pointer.xy);
    let away = p - pointer;
    let reach = exp(-dot(away, away) * 11.0) * mouse_power();
    let rings = click_rings(p, 0.48, 0.060);
    let effect = rx.controls.x;

    var q = p * 1.75;
    q -= stir(p, 0.20) * 4.2;
    q += rings.yz * 0.34;
    let turn = reach * (0.75 + 0.9 * rx.state.w);
    let local = (q - pointer * 1.75);
    q = pointer * 1.75 + vec2f(local.x * cos(turn) - local.y * sin(turn), local.x * sin(turn) + local.y * cos(turn));

    // Fold the plane over itself; each fold follows a different part of the music.
    let folds = octaves(5);
    var amount = 0.62 + 0.20 * rx.levels.x * effect;
    var frequency = 1.25;
    var crease = 0.0;
    for (var i = 0; i < folds; i++) {
        let step_index = f32(i);
        let phase = time * (1.0 + 0.23 * step_index) + step_index * 1.9;
        q += amount * vec2f(sin(q.y * frequency + phase), cos(q.x * frequency * 1.1 - phase * 0.8));
        crease += sin(q.x * frequency * 0.7 + q.y * 0.6 + phase) * amount;
        amount *= 0.66;
        frequency *= 1.52;
    }

    let sheet = q.x * 0.62 + q.y * 0.38 + crease * 0.35;
    let hue = 0.11 * sheet + 0.05 * p.x + time * 0.10 + 0.16 * rx.beat.x * effect + 0.10 * reach;
    let base = spectrum(hue);

    // Dark liquid with a soft sheen where the folds face the light.
    let slope = 0.5 + 0.5 * sin(sheet * 2.1);
    var colour = vec3f(0.010, 0.006, 0.030) + base * pow(slope, 3.0) * (0.17 + 0.30 * rx.beat.z * effect);

    // Thin bright filaments along the folds; width stays even across the picture.
    for (var i = 0; i < 3; i++) {
        let line_index = f32(i);
        let wave = sheet * (1.25 + 0.55 * line_index) + line_index * 1.7 + time * 0.5;
        let distance = abs(fract(wave) - 0.5) * 2.0;
        let edge = 1.0 - distance;
        let level = rx.levels[i];
        let width = 0.020 + 0.022 * level * effect + 0.02 * reach;
        let glow = width / (edge + width * 0.55);
        colour += spectrum(hue + 0.17 * line_index) * pow(glow, 1.55) * (0.34 + 0.85 * level * effect + 0.45 * reach);
    }
    colour += vec3f(0.75, 0.90, 1.0) * rings.x * 0.32;
    colour += base * reach * 0.16;
    colour *= 1.0 - 0.75 * dot(p, p);
    return finish(colour, pixel.xy);
}
