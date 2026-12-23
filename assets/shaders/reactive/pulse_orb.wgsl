// Original DeskBloom scene: a glowing orb in slow, dark water.
// Music swells the orb and lights sparkles; the pointer glows and ripples.

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv);
    let t = rx.clock.x;
    let power = mouse_power();
    let strength = rx.controls.x;

    // The scene bends away from the pointer and from click waves.
    let away = p - centred(rx.pointer.xy);
    let d = length(away);
    let clicks = click_rings(p, 0.45, 0.04);
    let q = p + away / max(d, 0.001) * 0.10 * exp(-d * 5.0) * power + clicks.yz * 0.03;

    let wave = sin(q.x * 5.0 + t * 0.20 + sin(q.y * 6.0 - t * 0.15) * 1.5);
    var colour = mix(vec3f(0.015, 0.020, 0.060), vec3f(0.070, 0.040, 0.170), 0.5 + 0.5 * wave);

    let ripple = pow(0.5 + 0.5 * sin(d * 60.0 - t * 2.0), 4.0) * exp(-d * 7.0);
    colour += vec3f(0.15, 0.75, 1.0) * (exp(-d * 14.0) * 0.8 + ripple * 0.45) * power;
    colour += vec3f(1.0, 0.55, 0.2) * (exp(-abs(d - 0.16) * 45.0) * rx.state.w * power + clicks.x * 0.5);

    // Bass sets the size, mids make the edge wavy, loudness and beats the light.
    let bass = rx.levels.x * strength;
    let breath = 0.008 * sin(t * 0.7);
    let edge = rx.levels.y * strength * 0.05 * sin(atan2(q.y, q.x) * 8.0 + t * 0.6);
    let radius = 0.13 + breath + 0.17 * min(bass, 1.3) + edge;
    let r = length(q);
    colour += vec3f(0.95, 0.25, 0.65) * exp(-abs(r - radius) * 32.0)
        * (0.45 + (0.8 * rx.beat.z + 0.35 * rx.beat.x) * strength);
    colour += vec3f(0.35, 0.10, 0.45) * (1.0 - smoothstep(0.0, radius, r)) * (0.3 + 0.7 * bass);

    let cell = q * 26.0;
    let star = hash(cell);
    let spark = step(0.86, star) * exp(-length(fract(cell) - 0.5) * 9.0);
    let twinkle = 0.7 + 0.3 * sin(t * 0.8 + star * 311.0);
    colour += vec3f(0.75, 0.9, 1.0) * spark * (0.12 * twinkle + 1.6 * rx.levels.z * strength);

    // Soft highlight limit, then a curve that keeps the background dark.
    let lit = 1.0 - exp(-max(colour, vec3f(0.0)) * 1.1);
    let shown = pow(lit, vec3f(1.0 / 1.6)) * db.tint.rgb;
    return vec4f(shown + (hash(pixel.xy) - 0.5) / 255.0, 1.0);
}
