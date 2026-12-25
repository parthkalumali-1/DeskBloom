// Original DeskBloom scene: a field of bevelled columns seen from above.
// Columns sink, turn, and warm up around the pointer; clicks send a wave out.

const CELL: f32 = 0.5;
const WAVES: f32 = 0.19; // highest the idle waves lift a column
const TOP: f32 = 0.45; // no column is higher than this
const BEVEL: f32 = 0.05;
// Isometric camera.
const FORWARD: vec3f = vec3f(-0.57735, -0.57735, -0.57735);
const RIGHT: vec3f = vec3f(0.70711, 0.0, -0.70711);
const UP: vec3f = vec3f(-0.40825, 0.81650, -0.40825);

// Worked out once per pixel.
struct Field {
    pointer: vec2f,
    tail: vec2f,
    power: f32,
    top: f32, // no column is higher than this right now
    // One recent click in each component.
    click_x: vec4f,
    click_z: vec4f,
    radius: vec4f,
    strength: vec4f,
}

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

fn field() -> Field {
    var f: Field;
    f.pointer = ground(rx.pointer.xy);
    f.tail = ground(rx.pointer.xy - clamp(rx.pointer.zw * 0.22, vec2f(-0.3), vec2f(0.3)));
    f.power = mouse_power();
    f.top = WAVES;
    let age = vec4f(rx.clicks[0].z, rx.clicks[1].z, rx.clicks[2].z, rx.clicks[3].z);
    if any(age < vec4f(3.0)) {
        let a = ground(rx.clicks[0].xy);
        let b = ground(rx.clicks[1].xy);
        let c = ground(rx.clicks[2].xy);
        let d = ground(rx.clicks[3].xy);
        f.click_x = vec4f(a.x, b.x, c.x, d.x);
        f.click_z = vec4f(a.y, b.y, c.y, d.y);
        f.radius = age * 4.5;
        let power = vec4f(rx.clicks[0].w, rx.clicks[1].w, rx.clicks[2].w, rx.clicks[3].w);
        f.strength = select(vec4f(0.0), 0.24 * exp(-age * 1.4) * power, age < vec4f(3.0))
            * min(rx.controls.z, 1.0);
        f.top = min(WAVES + dot(f.strength, vec4f(1.0)), TOP);
    }
    return f;
}

fn column(c: vec2f, f: Field) -> Column {
    var near = 0.0;
    if f.power > 0.0 {
        // Distance to the pointer's recent path, so the dip trails behind it.
        let path = f.tail - f.pointer;
        let along = clamp(dot(c - f.pointer, path) / max(dot(path, path), 0.0001), 0.0, 1.0);
        let d = clamp(1.0 - length(c - f.pointer - path * along) / (2.6 - 0.9 * along), 0.0, 1.0);
        near = clamp(d * d * (3.0 - 2.0 * d) * f.power, 0.0, 1.0);
    }
    let t = rx.clock.x * 0.33;
    var height = 0.12 * sin(length(c) * 1.3 - t) + 0.07 * sin(c.x * 0.9 + c.y * 0.6 + t * 0.7);
    if f.top > WAVES {
        let x = c.x - f.click_x;
        let z = c.y - f.click_z;
        let ring = sqrt(x * x + z * z) - f.radius;
        height += dot(f.strength, exp(-ring * ring * 2.2));
    }
    return Column(min(height, TOP) - 1.1 * near, near);
}

// Linear colour at screen position `p`, and the distance to the nearest edge.
fn scene(p: vec2f, f: Field, steps: i32) -> vec4f {
    let start = on_plane(vec2f(p.x, -p.y), f.top);
    let t = rx.clock.x * 0.33;

    var cell = floor(start.xz / CELL);
    var next = (cell * CELL - start.xz) / FORWARD.xz;
    let delta = CELL / 0.57735;
    var hit = -1.0;
    var normal = vec3f(0.0, 1.0, 0.0);
    var found = Column(0.0, 0.0);
    var centre = vec2f(0.0);
    var rim = 0.0;

    // Step from cell to cell along the ray until a column is in the way.
    for (var i = 0; i < 14; i++) {
        let c = (cell + 0.5) * CELL;
        let block = column(c, f);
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
            // The face that was hit has distance 0, so take the middle value.
            let gap = max(size - abs(local), vec3f(0.0));
            rim = max(min(gap.x, gap.y), min(max(gap.x, gap.y), gap.z));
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
        for (var j = 1; j <= steps; j++) {
            let distance = 0.96 * f32(j) / f32(steps);
            let s = at + light * distance;
            if s.y > f.top {
                break; // nothing up here can cast a shadow
            }
            let c = (floor(s.xz / CELL) + 0.5) * CELL;
            if any(abs(c - centre) > vec2f(0.01)) {
                let over = column(c, f).height - s.y;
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
    return vec4f(clamp(colour, vec3f(0.0), vec3f(1.0)), rim);
}

@fragment
fn fs_main(@builtin(position) pixel: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {
    let f = field();
    let p = centred(uv) * 8.0;
    let step = 8.0 / db.viewport.y; // one pixel
    let first = scene(p, f, octaves(6));
    var colour = first.rgb;
    // Smooth the edges, which look dotted when drawn below the display's size.
    if first.w < step * 1.3 {
        colour += scene(p + step * vec2f(0.33, -0.2), f, 2).rgb;
        colour += scene(p + step * vec2f(-0.33, 0.33), f, 2).rgb;
        colour /= 3.0;
    }
    // Lit in linear light, shown on a surface that expects encoded colour.
    let shown = pow(colour, vec3f(1.0 / 2.2)) * db.tint.rgb;
    return vec4f(shown + (hash(pixel.xy) - 0.5) / 255.0, 1.0);
}
