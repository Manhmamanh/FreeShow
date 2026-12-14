// Program RGBA -> packed I420 (Y plane, then U, then V) in one R8 target of w x h*3/2,
// so recording reads back 1.5 bytes per pixel and FFmpeg does no colour conversion.

@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

fn rgb_at(x: i32, y: i32) -> vec3<f32> {
    return textureLoad(src, vec2<i32>(x, y), 0).rgb;
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(src));
    let w = dims.x;
    let h = dims.y;
    let x = i32(pos.x);
    let y = i32(pos.y);
    if (y < h) {
        let c = rgb_at(x, y);
        let luma = 16.0 / 255.0 + (219.0 / 255.0) * dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        return vec4<f32>(luma, 0.0, 0.0, 1.0);
    }
    let hw = w / 2;
    let plane = hw * (h / 2);
    var idx = (y - h) * w + x;
    var is_v = false;
    if (idx >= plane) {
        idx = idx - plane;
        is_v = true;
    }
    if (idx >= plane) {
        return vec4<f32>(0.5, 0.0, 0.0, 1.0);
    }
    let ux = (idx % hw) * 2;
    let uy = (idx / hw) * 2;
    let c = (rgb_at(ux, uy) + rgb_at(ux + 1, uy) + rgb_at(ux, uy + 1) + rgb_at(ux + 1, uy + 1)) * 0.25;
    var chroma: f32;
    if (is_v) {
        chroma = 0.5 * c.r - 0.4542 * c.g - 0.0458 * c.b;
    } else {
        chroma = -0.1146 * c.r - 0.3854 * c.g + 0.5 * c.b;
    }
    return vec4<f32>(128.0 / 255.0 + (224.0 / 255.0) * chroma, 0.0, 0.0, 1.0);
}
