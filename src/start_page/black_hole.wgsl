// Analytic projection of a thin disk. The far side wraps over and under
// the shadow, and a foreshortened near side crosses in front of it.
struct View {
    size: vec2f,
    radius: f32,
    time: f32,
    stacked: f32,
    srgb: f32,
    scale: f32,
    padding: f32,
}
@group(0) @binding(0) var<uniform> view: View;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(uv * vec2f(2., -2.) + vec2f(-1., 1.), 0., 1.), uv);
}

fn hash(p: vec2f) -> f32 {
    var q = fract(vec3f(p.xyx) * vec3f(.1031, .1030, .0973));
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2f) -> f32 {
    let c = floor(p);
    let f = fract(p);
    let w = f*f*(3. - 2.*f);
    return mix(mix(hash(c), hash(c + vec2f(1., 0.)), w.x),
               mix(hash(c + vec2f(0., 1.)), hash(c + 1.), w.x), w.y);
}

fn stars(p: vec2f, spacing: f32) -> f32 {
    let cell = floor(p / spacing);
    let seed = hash(cell);
    let d = p - (cell + .08 + .84 * vec2f(hash(cell + 7.), hash(cell - 13.))) * spacing;
    let intensity = seed * seed;
    return intensity * (.09 + .72 * intensity) * exp2(-dot(d,d) * (4. - 3.*seed));
}

// Differential rotation with much higher radial than tangential frequency.
// Warp each band slightly before adding strands at finer scales.
fn plasma(radius: f32, arc: f32) -> f32 {
    let u = arc * 3. - view.time * .64 / (1. + abs(radius));
    let v = radius * 65. + 1.8 * noise(vec2f(u, radius * 9.));
    let body = noise(vec2f(u, v * .18));
    let fine = noise(vec2f(u * 2., v)) + .6 * noise(vec2f(u * 6., v * 3.1));
    let heat = .62 * body + .58 * fine;
    return .08 + heat * heat * heat * 1.85;
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let uv = in.uv;
    let point = (uv - vec2f(.53 - .03 * view.stacked, .50)) * view.size;
    let q = point / view.radius;
    let x = dot(q, vec2f(.97437, .22495));
    let y = dot(q, vec2f(-.22495, .97437));
    let r = length(q);
    let pixel = 1. / (view.radius * view.scale);
    let sky = point * (1. - .36 / max(1., r*r));
    let drift = view.time * vec2f(.95, -.38);
    let starlight = stars(sky + drift, 32.) + .54 * stars(sky * .8 + drift * .45, 17.);
    var light = starlight;
    let edge = r - 1.;
    let beam = 1. + .48 * x / max(r, .1);
    light += .13 * exp2(-abs(edge) * 2.8) * beam;
    light *= smoothstep(-pixel, pixel, edge);
    // Narrow photon ring, resolved even at phone sizes.
    light += .95 * exp2(-abs(edge) / max(.006, pixel)) + .25 * exp2(-abs(edge) * 38.);

    // Above the disk the rear image is broad. The lower image is compressed.
    let h = mix(.47, 1., smoothstep(-.22, .16, -y));
    let ring = (r - 1.03) / h;
    if ring > 0. && ring < 1.05 {
        let arc = x / r + .18 * y;
        let bands = plasma(ring, arc);
        let envelope = smoothstep(.015, .19, ring) * exp2(-max(0., ring - .20) * 10.);
        light += beam * envelope * (.29 + bands * .84) * (.70 + .30 * h);
    }

    // Gravitational bending joins the two bright shoulders to the inner rim.
    let shoulder = max(0., abs(x) - 1.);
    let mid = .165 + .25 * x*x / (2. + x*x);
    let d = y - mid;
    let width = .072 + .35 * x*x / (3. + x*x);
    let depth = d / width;
    let spread = exp2(-shoulder * 1.75);
    if abs(depth) < 4. {
        let band = plasma(depth * .108 + .084 * shoulder, x);
        let core = exp2(-abs(depth) * 2.6);
        light += spread * beam * (core * (.85 + band) + .58 * band * exp2(-abs(depth) * 1.4));
    }
    light += .10 * spread * exp2(-abs(d) * 10.);
    light += .65 * beam * exp2(-4. * length(vec2f(abs(x)-1.18, y))) * smoothstep(.75, 1.2, r);

    // Feather into the black canvas behind the controls.
    let side = smoothstep(0., .27, uv.x);
    let ends = smoothstep(0., .16, min(uv.y, 1. - uv.y));
    let fade = mix(side * smoothstep(0., .13, uv.y), ends, view.stacked);
    // Art-directed thermal palette instead of a monochrome brightness pass.
    // Hot amber on the left, blue-white on the opposite edge, violet in
    // the distant accretion strands. Keep stars independent and neutral.
    // Reuse the existing light field: no extra textures, loops, passes or
    // high-frequency noise on a mobile GPU.
    let warm = 1. - smoothstep(-.75, .35, x);
    let thermal = mix(vec3f(.30, .59, 1.0), vec3f(1.0, .48, .13), warm);
    let violet = .60 * smoothstep(.08, .56, edge);
    let outer = mix(thermal, vec3f(.65, .36, 1.0), violet);
    let photon = .72 * exp2(-abs(edge) * 47.);
    let tint = mix(outer, vec3f(.96, .98, 1.0), photon);
    let visible_stars = starlight * smoothstep(-pixel, pixel, edge);
    let emission = max(0., light - visible_stars);
    let value = min(vec3f(1.), (visible_stars * vec3f(.87, .92, 1.) + emission * tint) * fade);
    let color = select(value, pow(value, vec3f(2.2)), view.srgb > .5);
    return vec4f(color, 1.);
}
