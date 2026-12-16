// Source pass: YUV 4:2:0 (BT.709) or RGBA -> RGBA, with colour correction, 3D LUT and chroma key.
// Runs only when a source has a new frame or its FX changed.

struct Fx {
    // x: 0 = I420, 1 = RGBA; y: chroma key on; z: LUT on
    mode: vec4<u32>,
    key: vec4<f32>,
    // similarity, smoothness, spill, lut intensity
    keyp: vec4<f32>,
    // brightness, contrast, saturation, gamma
    c1: vec4<f32>,
    // hue (radians), temperature, lut size
    c2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> fx: Fx;
@group(0) @binding(1) var t_y: texture_2d<f32>;
@group(0) @binding(2) var t_u: texture_2d<f32>;
@group(0) @binding(3) var t_v: texture_2d<f32>;
@group(0) @binding(4) var t_rgba: texture_2d<f32>;
@group(0) @binding(5) var t_lut: texture_3d<f32>;
@group(0) @binding(6) var samp: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VOut {
    // one triangle covering the target
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VOut;
    o.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    return o;
}

fn cbcr(c: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(-0.1146 * c.r - 0.3854 * c.g + 0.5 * c.b, 0.5 * c.r - 0.4542 * c.g - 0.0458 * c.b);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    var c: vec3<f32>;
    var a = 1.0;
    if (fx.mode.x == 0u) {
        let y = (textureSample(t_y, samp, in.uv).r - 16.0 / 255.0) * (255.0 / 219.0);
        let u = (textureSample(t_u, samp, in.uv).r - 128.0 / 255.0) * (255.0 / 224.0);
        let v = (textureSample(t_v, samp, in.uv).r - 128.0 / 255.0) * (255.0 / 224.0);
        c = vec3<f32>(y + 1.5748 * v, y - 0.1873 * u - 0.4681 * v, y + 1.8556 * u);
    } else {
        let s = textureSample(t_rgba, samp, in.uv);
        c = s.rgb;
        a = s.a;
        if (fx.mode.x == 2u) {
            // premultiplied (overlay graphics)
            c = s.rgb / max(s.a, 0.0001);
        }
    }
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));

    // chroma key on the original colours (distance in the CbCr plane)
    if (fx.mode.y == 1u) {
        let d = distance(cbcr(c), cbcr(fx.key.rgb));
        let k = smoothstep(fx.keyp.x * 0.5, fx.keyp.x * 0.5 + max(fx.keyp.y * 0.5, 0.001), d);
        // spill: pull the key colour out of edges
        let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        let spill = clamp(fx.keyp.z * (1.0 - k) * 2.0, 0.0, 1.0);
        c = mix(c, vec3<f32>(luma), spill);
        a = a * k;
    }

    // colour correction
    c = c + vec3<f32>(fx.c1.x);
    c = (c - 0.5) * fx.c1.y + 0.5;
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = mix(vec3<f32>(l), c, fx.c1.z);
    if (fx.c2.x != 0.0) {
        // hue rotation in YIQ
        let yiq = mat3x3<f32>(vec3<f32>(0.299, 0.596, 0.211), vec3<f32>(0.587, -0.274, -0.523), vec3<f32>(0.114, -0.322, 0.312)) * c;
        let h = fx.c2.x;
        let i2 = yiq.y * cos(h) - yiq.z * sin(h);
        let q2 = yiq.y * sin(h) + yiq.z * cos(h);
        c = mat3x3<f32>(vec3<f32>(1.0, 1.0, 1.0), vec3<f32>(0.956, -0.272, -1.106), vec3<f32>(0.621, -0.647, 1.703)) * vec3<f32>(yiq.x, i2, q2);
    }
    c = c + vec3<f32>(fx.c2.y * 0.08, 0.0, -fx.c2.y * 0.08);
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    c = pow(c, vec3<f32>(1.0 / max(fx.c1.w, 0.05)));

    if (fx.mode.z == 1u) {
        let n = fx.c2.z;
        let coord = c * ((n - 1.0) / n) + vec3<f32>(0.5 / n);
        let graded = textureSampleLevel(t_lut, samp, coord, 0.0).rgb;
        c = mix(c, graded, fx.keyp.w);
    }
    return vec4<f32>(c, a);
}
