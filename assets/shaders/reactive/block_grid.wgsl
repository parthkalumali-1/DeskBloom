// Original DeskBloom scene: a field of bevelled columns seen from above.
// Columns sink, turn, and warm up around the pointer; clicks send a wave out.

const CELL: f32 = 0.5;
const TOP: f32 = 0.45; // no column is higher than this
const BEVEL: f32 = 0.05;
// Isometric camera.
const FORWARD: vec3f = vec3f(-0.57735, -0.57735, -0.57735);
const RIGHT: vec3f = vec3f(0.70711, 0.0, -0.70711);
const UP: vec3f = vec3f(-0.40825, 0.81650, -0.40825);

struct Column {
    height: f32,
    near: f32, // pointer influence, 0 to 1
}

// Where the ray through screen position `s` crosses height `y`.
fn on_plane(s: vec2f, y: f32) -> vec3f {
    let origin = RIGHT * s.x + UP * s.y;
    return origin + FORWARD * ((origin.y - y) / 0.57735);
}

fn ground(uv: vec2f) -> vec2f {
    let p = centred(uv) * 8.0;
    return on_plane(vec2f(p.x, -p.y), -0.6).xz; // aim at the lowered tops
}

fn column(c: vec2f, pointer: vec2f, tail: vec2f) -> Column {
    // Distance to the pointer's recent path, so the dip trails behind it.
    let path = tail - pointer;
    let along = clamp(dot(c - pointer, path) / max(dot(path, path), 0.0001), 0.0, 1.0);
    let d = clamp(1.0 - length(c - pointer - path * along) / (2.6 - 0.9 * along), 0.0, 1.0);
    let near = clamp(d * d * (3.0 - 2.0 * d) * mouse_power(), 0.0, 1.0);
    let t = rx.clock.x * 0.33;
    var height = 0.12 * sin(length(c) * 1.3 - t) + 0.07 * sin(c.x * 0.9 + c.y * 0.6 + t * 0.7);
    for (var i = 0; i < 4; i++) {
        let click = rx.clicks[i];
        if click.z < 3.0 {
            let ring = length(c - ground(click.xy)) - click.z * 4.5;
            height += 0.24 * exp(-ring * ring * 2.2 - click.z * 1.4) * click.w * min(rx.controls.z, 1.0);
        }
    }
    return Column(min(height, TOP) - 1.1 * near, near);
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let p = centred(uv) * 8.0;
    let start = on_plane(vec2f(p.x, -p.y), TOP);
    let pointer = ground(rx.pointer.xy);
    let tail = ground(rx.pointer.xy - clamp(rx.pointer.zw * 0.22, vec2f(-0.3), vec2f(0.3)));
    let t = rx.clock.x * 0.33;

    var cell = floor(start.xz / CELL);
    var next = (cell * CELL - start.xz) / FORWARD.xz;
    let delta = CELL / 0.57735;
    var hit = -1.0;
    var normal = vec3f(0.0, 1.0, 0.0);
    var found = Column(0.0, 0.0);
    var centre = vec2f(0.0);

    // Step from cell to cell along the ray until a column is in the way.
    for (var i = 0; i < 14; i++) {
        let c = (cell + 0.5) * CELL;
        let block = column(c, pointer, tail);
        let turn = block.near * 1.2;
        let ca = cos(turn);
        let sa = sin(turn);
        let half_size = CELL * 0.485 / (ca + sa); // stays inside its cell while turning
        let q = vec3f(start.x - c.x, start.y - (block.height - 2.0), start.z - c.y);
        let origin = vec3f(ca * q.x - sa * q.z, q.y, sa * q.x + ca * q.z);
        var ray = vec3f(ca * FORWARD.x - sa * FORWARD.z, FORWARD.y, sa * FORWARD.x + ca * FORWARD.z);
        ray = select(ray, vec3f(0.0001), abs(ray) < vec3f(0.0001));
        let size = vec3f(half_size, 2.0, half_size);
        let k = abs(1.0 / ray) * size;
        let m = -origin / ray;
        let enter = max(max(m.x - k.x, m.y - k.y), m.z - k.z);
        let leave = min(min(m.x + k.x, m.y + k.y), m.z + k.z);
        if enter < leave && leave > 0.0 {
            hit = max(enter, 0.0);
            let local = origin + ray * hit;
            let edge = max(abs(local) - (size - BEVEL), vec3f(0.0)) * sign(local);
            let n = edge / max(length(edge), 0.0001);
            normal = vec3f(ca * n.x + sa * n.z, n.y, -sa * n.x + ca * n.z);
            found = block;
            centre = c;
            break;
        }
        if next.x < next.y {
            next.x += delta;
            cell.x -= 1.0;
        } else {
            next.y += delta;
            cell.y -= 1.0;
        }
    }

    var colour = vec3f(0.004, 0.005, 0.012);
    if hit >= 0.0 {
        let at = start + FORWARD * hit;
        let light = normalize(vec3f(0.75, 1.0, 0.15));
        // Soft shadow: how far neighbouring columns rise above the ray to the light.
        var shade = 0.0;
        let steps = octaves(6);
        for (var j = 1; j <= steps; j++) {
            let distance = 0.96 * f32(j) / f32(steps);
            let s = at + light * distance;
            let c = (floor(s.xz / CELL) + 0.5) * CELL;
            if any(abs(c - centre) > vec2f(0.01)) {
                let over = column(c, pointer, tail).height - s.y;
                shade = max(shade, smoothstep(0.0, 0.10 + 0.31 * distance, over));
            }
        }
        let blend = 0.5 + 0.5 * sin(centre.x * 0.22 - centre.y * 0.17 + t * 0.15);
        var base = mix(vec3f(0.05, 0.16, 0.42), vec3f(0.30, 0.08, 0.40), blend);
        base = mix(base, vec3f(0.95, 0.32, 0.12), min(found.near * 0.85 * rx.controls.x, 1.0));
        let diffuse = clamp(dot(normal, light), 0.0, 1.0) * (1.0 - 0.8 * shade);
        let sky = 0.5 + 0.5 * normal.y;
        let depth = exp(-max(found.height - at.y, 0.0) * 2.2);
        let shine = pow(clamp(dot(normal, normalize(light - FORWARD)), 0.0, 1.0), 48.0) * (1.0 - shade);
        colour = base * (diffuse * 1.1 + sky * 0.28) * depth + shine * 0.22;
    }
    // Lit in linear light, shown on a surface that expects encoded colour.
    let shown = pow(clamp(colour, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / 2.2)) * db.tint.rgb;
    return vec4f(shown + (hash(pixel.xy) - 0.5) / 255.0, 1.0);
}
