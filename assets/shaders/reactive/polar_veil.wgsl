// Original DeskBloom scene: tall aurora curtains over a frozen ridge. Bass sways
// them, mids brighten them, treble adds rays, and they part around the pointer.

fn curtain(p: vec2f, layer: f32) -> vec3f {
    let pointer = centred(rx.pointer.xy);
    let away = p - pointer;
    let reach = exp(-dot(away, away) * 9.0) * mouse_power();
    var x = p.x + away.x * reach * 0.55 + stir(p, 0.22).x * 0.8;
    x += click_rings(p, 0.50, 0.07).y * 0.05;

    let time = rx.clock.y * (0.045 + 0.012 * layer);
    let sway = (0.055 + 0.085 * rx.levels.x * rx.controls.x) * sin(x * 2.3 + time * 7.0 + layer * 2.4);
    let fold = noise(vec2f(x * 1.25 + layer * 19.0 + time, time * 0.9)) - 0.5;
    let crease = noise(vec2f(x * 4.6 - time * 2.2 + layer * 7.0, time * 1.6)) - 0.5;
    let base = 0.115 - layer * 0.095 + fold * 0.34 + crease * 0.075 + sway;
    let height = base - p.y;

    // Fine vertical rays, sheared a little by the folds.
    let along = x * 1.0 + fold * 0.35 + crease * 0.12;
    let wide = noise(vec2f(along * 13.0 + layer * 5.0, time * 3.0));
    let fine = noise(vec2f(along * 58.0 - layer * 3.0, time * 9.0 + height * 0.8));
    let rays = 0.30 + 0.75 * wide * wide + (0.36 + 1.5 * rx.levels.z * rx.controls.x) * fine * fine * wide;

    let tall = 0.20 + 0.20 * wide + 0.10 * rx.levels.y + 0.12 * reach;
    let body = smoothstep(-0.012, 0.030, height) * exp(-max(height, 0.0) / tall);
    let foot = exp(-abs(height - 0.012) * 48.0);
    let patches = smoothstep(0.22, 0.68, noise(vec2f(x * 0.85 - time * 1.3 + layer * 41.0, layer * 3.0 + time * 0.4)));

    let climb = clamp(height / 0.42, 0.0, 1.0);
    let green = vec3f(0.10, 0.95, 0.52);
    let teal = vec3f(0.08, 0.62, 0.86);
    let violet = vec3f(0.60, 0.22, 0.88);
    var colour = mix(mix(green, teal, smoothstep(0.05, 0.50, climb)), violet, smoothstep(0.35, 1.0, climb));
    colour = mix(colour, vec3f(1.0, 0.32, 0.55), foot * (0.18 + 0.45 * rx.beat.x * rx.controls.x));
    let power = 0.55 + 0.85 * rx.levels.y * rx.controls.x + 0.30 * rx.beat.x * rx.controls.x + 0.55 * reach;
    return colour * (body * rays + foot * 0.30 * rays) * patches * power;
}

fn heavens(p: vec2f) -> vec3f {
    var colour = mix(vec3f(0.006, 0.014, 0.042), vec3f(0.018, 0.058, 0.095), smoothstep(-0.5, 0.3, p.y));
    for (var i = 0; i < 2; i++) {
        let cell = p * (38.0 + 34.0 * f32(i)) + f32(i) * 21.0;
        let star = hash(cell);
        let offset = fract(cell) - 0.3 - 0.4 * hash2(floor(cell) + 3.0);
        let twinkle = 0.65 + 0.35 * sin(rx.clock.x * (0.5 + 1.5 * fract(star * 47.0)) + star * 200.0);
        colour += step(0.86, star) * exp(-dot(offset, offset) * 380.0) * twinkle * (0.9 - 0.4 * f32(i)) * vec3f(0.80, 0.90, 1.0);
    }
    return colour;
}

fn aurora(p: vec2f) -> vec3f {
    var colour = vec3f(0.0);
    let count = octaves(3);
    for (var i = 0; i < count; i++) {
        colour += curtain(p, f32(i)) * (1.0 - 0.20 * f32(i));
    }
    return colour;
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    let look = centred(rx.pointer.xy).x * mouse_power() * 0.018;
    let lake = 0.335;
    var colour: vec3f;
    if p.y < lake {
        colour = heavens(p) + aurora(p);
        for (var i = 0; i < 2; i++) {
            let layer = f32(i);
            let x = p.x + look * (1.0 + 1.6 * layer);
            let top = 0.262 + 0.040 * layer - (fbm(vec2f(x * (2.1 + layer) + layer * 9.0 + 3.0, layer), 5) - 0.35) * (0.26 - 0.10 * layer);
            let slope = fbm(vec2f(x * 14.0 + p.y * 9.0, p.y * 26.0 + layer), 3);
            let snow = smoothstep(0.46, 0.66, slope) * smoothstep(0.13, 0.0, p.y - top) * (1.0 - 0.55 * layer);
            let glow = vec3f(0.05, 0.34, 0.27) * (0.35 + 0.7 * rx.levels.y + 0.4 * rx.beat.x);
            let rock = vec3f(0.010, 0.020, 0.036) * (1.6 - layer) + snow * (vec3f(0.040, 0.075, 0.105) + glow * 0.32);
            colour = mix(colour, rock, smoothstep(-0.0012, 0.0012, p.y - top));
        }
    } else {
        let depth = p.y - lake;
        let wave = noise(vec2f(p.x * 20.0 / (1.0 + depth * 8.0), depth * 150.0 / (1.0 + depth * 9.0) + rx.clock.x * 0.35)) - 0.5;
        let rings = click_rings(p, 0.50, 0.03);
        let mirror = vec2f(p.x + (wave * 0.06 + rings.y * 0.05) * (0.3 + depth * 5.0), lake - 0.13 - depth * 2.3 + rings.z * 0.05);
        colour = (heavens(mirror) + aurora(mirror)) * (0.52 - depth * 1.2) * vec3f(0.75, 0.95, 1.0);
        colour += vec3f(0.10, 0.45, 0.40) * rings.x * 0.25;
        colour *= smoothstep(0.0, 0.012, depth) * 0.85 + 0.15;
    }
    colour *= 1.0 - 0.40 * dot(p, p);
    return finish(colour * 1.15, pixel.xy);
}
