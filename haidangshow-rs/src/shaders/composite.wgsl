// Composite pass: one textured rectangle per draw (program layers, transition, PiP with border/radius).

struct Draw {
    // target rectangle, 0..1 (y down)
    rect: vec4<f32>,
    // texture coordinates of the rectangle
    uv: vec4<f32>,
    // opacity, border px, radius px, wipe: only draw where x >= this (0..1 of the target)
    style: vec4<f32>,
    // border colour; w = outline: 0 rounded rectangle (circle when the radius is big), 1 diamond
    border_color: vec4<f32>,
    // target width, height (px), clip right (0..1, only draw where x <= this),
    // w > 0: IRIS, only draw inside a circle in the middle of the rectangle, radius w x half its diagonal
    out_size: vec4<f32>,
    // w = 1: solid colour rgb; w = 2: blurred picture, x = radius (texture coordinates)
    extra: vec4<f32>,
};

@group(0) @binding(0) var<uniform> d: Draw;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VOut {
    var corners = array<vec2<f32>, 6>(vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0));
    let k = corners[i];
    let p = mix(d.rect.xy, d.rect.zw, k);
    var o: VOut;
    o.pos = vec4<f32>(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
    o.local = k;
    return o;
}

fn ndot(a: vec2<f32>, b: vec2<f32>) -> f32 {
    return a.x * b.x - a.y * b.y;
}

// signed distance to a rhombus with half-diagonals b (negative inside)
fn sd_rhombus(p: vec2<f32>, b: vec2<f32>) -> f32 {
    let q = abs(p);
    let h = clamp((-2.0 * ndot(q, b) + ndot(b, b)) / dot(b, b), -1.0, 1.0);
    let dd = length(q - 0.5 * b * vec2<f32>(1.0 - h, 1.0 + h));
    return dd * sign(q.x * b.y + q.y * b.x - b.x * b.y);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // sample first: texture sampling must happen in uniform control flow
    let uv = mix(d.uv.xy, d.uv.zw, in.local);
    var c = textureSample(tex, samp, uv);
    if (d.extra.w > 1.5) {
        // frosted blur: taps on a golden-angle spiral, turned per pixel (noise instead of ghosts)
        let turn = fract(sin(dot(in.pos.xy, vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831;
        var acc = vec4<f32>(0.0);
        for (var i = 0; i < 40; i = i + 1) {
            let fi = f32(i) + 0.5;
            let r = d.extra.x * sqrt(fi / 40.0);
            let a = fi * 2.39996 + turn;
            acc = acc + textureSampleLevel(tex, samp, uv + vec2<f32>(cos(a), sin(a) * d.out_size.x / d.out_size.y) * r, 0.0);
        }
        c = vec4<f32>(acc.rgb / 40.0 * 0.72, 1.0);
    } else if (d.extra.w > 0.5) {
        c = vec4<f32>(d.extra.rgb, 1.0);
    }
    let fx = in.pos.x / d.out_size.x;
    if (fx < d.style.w || fx > d.out_size.z) {
        discard;
    }
    let size = (d.rect.zw - d.rect.xy) * d.out_size.xy;
    let px = in.local * size;
    // rounded rectangle distance (negative inside)
    let r = min(d.style.z, min(size.x, size.y) * 0.5);
    let q = abs(px - size * 0.5) - (size * 0.5 - vec2<f32>(r));
    var dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    if (d.border_color.w > 0.5) {
        dist = sd_rhombus(px - size * 0.5, size * 0.5);
    }
    // the outline's own distance: the border follows the box, not the IRIS circle
    let outline = dist;
    if (d.out_size.w > 0.0) {
        dist = max(dist, length(px - size * 0.5) - d.out_size.w * 0.5 * length(size));
    }
    let edge = clamp(0.5 - dist, 0.0, 1.0);
    if (edge <= 0.0) {
        discard;
    }
    let b = d.style.y;
    if (b > 0.0 && outline > -b) {
        c = vec4<f32>(d.border_color.rgb, 1.0);
    }
    return vec4<f32>(c.rgb, c.a * edge * d.style.x);
}
