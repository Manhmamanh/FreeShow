// Composite pass: one textured rectangle per draw (program layers, transition, PiP with border/radius).

struct Draw {
    // target rectangle, 0..1 (y down)
    rect: vec4<f32>,
    // texture coordinates of the rectangle
    uv: vec4<f32>,
    // opacity, border px, radius px, wipe: only draw where x >= this (0..1 of the target)
    style: vec4<f32>,
    border_color: vec4<f32>,
    // target width, height (px), clip right (0..1, only draw where x <= this)
    out_size: vec4<f32>,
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

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // sample first: texture sampling must happen in uniform control flow
    let uv = mix(d.uv.xy, d.uv.zw, in.local);
    var c = textureSample(tex, samp, uv);
    let fx = in.pos.x / d.out_size.x;
    if (fx < d.style.w || fx > d.out_size.z) {
        discard;
    }
    let size = (d.rect.zw - d.rect.xy) * d.out_size.xy;
    let px = in.local * size;
    // rounded rectangle distance (negative inside)
    let r = min(d.style.z, min(size.x, size.y) * 0.5);
    let q = abs(px - size * 0.5) - (size * 0.5 - vec2<f32>(r));
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let edge = clamp(0.5 - dist, 0.0, 1.0);
    if (edge <= 0.0) {
        discard;
    }
    let b = d.style.y;
    if (b > 0.0 && dist > -b) {
        c = vec4<f32>(d.border_color.rgb, 1.0);
    }
    return vec4<f32>(c.rgb, c.a * edge * d.style.x);
}
