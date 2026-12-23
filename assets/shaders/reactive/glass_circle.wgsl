// Original DeskBloom scene: a disc of ring-cut glass over drifting light.
// A glowing light follows the pointer; the rings slice and bend what is behind.

const RADIUS: f32 = 0.33;
const RINGS: f32 = 8.0;

// What lies behind the glass: a dark room, one bright light, and a faint one.
fn lights(p: vec2f, lamp: vec2f) -> vec3f {
    let t = rx.clock.x;
    let height = 0.5 + 0.5 * sin(p.x * 1.7 - p.y * 2.3 + t * 0.11);
    var colour = mix(vec3f(0.008, 0.010, 0.030), vec3f(0.030, 0.018, 0.070), height);

    let near = p - lamp;
    let d = length(near);
    let hue = clamp(0.5 + near.y * 3.2 + near.x * 1.6, 0.0, 1.0);
    let glow = mix(vec3f(0.30, 0.34, 1.00), vec3f(1.00, 0.42, 0.26), hue);
    let size = 0.115 * (1.0 + 0.25 * rx.state.w);
    colour += glow * (smoothstep(size + 0.030, size - 0.030, d) * 0.80 + exp(-d * 7.5) * 0.42);

    let other = p - vec2f(0.46 * sin(t * 0.09 + 2.0), 0.26 * cos(t * 0.13));
    colour += vec3f(0.05, 0.42, 0.46) * exp(-dot(other, other) * 11.0) * 0.55;
    return colour;
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    let t = rx.clock.x;
    let resting = vec2f(0.22 * sin(t * 0.17), 0.12 * cos(t * 0.23));
    let lamp = mix(resting, centred(rx.pointer.xy), clamp(mouse_power(), 0.0, 1.0));

    let waves = click_rings(p, 0.50, 0.040);
    let base = p - waves.yz * 0.05;
    // The disc leans a little towards the light.
    let away = p - lamp * 0.16;
    let distance = length(away);
    let edge = 1.5 / (db.viewport.y * rx.controls.w);

    let below = length(away - vec2f(0.0, 0.022));
    let shadow = 1.0 - 0.45 * exp(-max(below - RADIUS, 0.0) * 22.0);
    var colour = lights(base, lamp) * 0.62 * shadow;
    if distance < RADIUS + edge {
        let x = distance / RADIUS;
        let outward = away / max(distance, 0.0001);
        // Each ring is its own small lens, steeper towards the rim.
        let ring = fract(x * RINGS) - 0.5;
        let slope = ring * (0.20 + 0.14 * x) * (0.7 + 0.3 * rx.controls.x);
        let split = ring * 0.022;
        var glass = vec3f(
            lights(base - outward * (slope - split), lamp).r,
            lights(base - outward * slope, lamp).g,
            lights(base - outward * (slope + split), lamp).b,
        );
        // Grooves catch light on the side that faces the lamp.
        let to_lamp = lamp - base;
        let facing = dot(outward, to_lamp / max(length(to_lamp), 0.0001));
        let reach = exp(-dot(to_lamp, to_lamp) * 9.0);
        let groove = smoothstep(0.34, 0.50, abs(ring));
        glass *= 1.10 - 0.42 * groove;
        glass += vec3f(0.72, 0.76, 1.0) * smoothstep(0.36, 0.47, ring) * max(facing, 0.0) * reach * 0.34;
        let rim = smoothstep(0.955, 0.985, x);
        let lit_rim = 0.10 + 0.55 * pow(0.5 + 0.5 * facing, 3.0) * (0.35 + reach);
        glass = mix(glass, glass * 0.5 + vec3f(0.80, 0.86, 1.0) * lit_rim, rim);
        glass += vec3f(0.016, 0.018, 0.034);
        colour = mix(glass, colour, smoothstep(RADIUS - edge, RADIUS + edge, distance));
    }
    colour += vec3f(0.55, 0.62, 1.0) * waves.x * 0.14;
    let lit = 1.0 - exp(-max(colour, vec3f(0.0)) * 1.6);
    let shown = pow(lit, vec3f(1.0 / 1.6)) * db.tint.rgb;
    return vec4f(shown + (hash(pixel.xy) - 0.5) / 255.0, 1.0);
}
