//! GPU compositor. Runs on its own thread at the output frame rate (independent of the window, so
//! recording continues when the window is hidden), sharing the wgpu device with the egui window.
//!
//! Per tick: upload new source frames (I420) and convert them once (+ FX) into an RGBA texture per
//! source; draw the program (layers, transition, PiP); when recording, convert the program to packed
//! I420 on the GPU and read 1.5 bytes/pixel back for FFmpeg.

use crate::layout::{base_layers, pip_layers, scene_layers, Layer, SceneDraw};
use crate::lut::{self, Lut};
use crate::source::{Frame, PixelFormat, Source};
use crate::state::{Fx, Pip, TransitionState};
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const RGBA: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const RGBA_SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DRAW_SLOT: u64 = 256;
const MAX_DRAWS: u64 = 32;

/// seconds since the app started (shared clock for auto transitions)
pub fn now_secs() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

pub type FrameSlot = Arc<Mutex<Option<Arc<Vec<u8>>>>>;

/// What the window wants on the output. Cloned by the compositor every tick.
#[derive(Clone, Default)]
pub struct Plan {
    pub program: Option<u32>,
    pub transition: Option<TransitionState>,
    pub pips: Vec<Pip>,
    pub fx: HashMap<u32, Fx>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// program recording: the compositor puts each program frame (I420) here
    pub record: Option<FrameSlot>,
    /// NDI output: same program frames for the NDI sender
    pub ndi: Option<FrameSlot>,
    /// inputs showing only a part of their picture (x0, y0, x1, y1 in 0..1)
    pub crops: HashMap<u32, [f32; 4]>,
    /// inputs seen on an output or a monitor right now (uploaded every frame); the others
    /// only refresh their small picture in the source list
    pub active: std::collections::HashSet<u32>,
    /// refresh rate of the source-list pictures (0 = only when the picture changes size)
    pub thumb_fps: u32,
    /// livestream encoder: same program frames
    pub stream: Option<FrameSlot>,
    /// scene layout (split screen, guests…); None = program fills the output
    pub scene: Option<SceneDraw>,
    /// full-frame transparent pictures laid over everything (graphics, presenter ink)
    pub overlays: Vec<u32>,
    /// presenter zoom: the part of the program shown (x0, y0, x1, y1, 0..1)
    pub zoom: Option<[f32; 4]>,
    /// inputs that fill the space beside their picture with a blurred copy (Fit + Blur)
    pub blur_fill: std::collections::HashSet<u32>,
    /// more consumers of the program frames (return feed to guests, vertical output…)
    pub taps: Vec<FrameSlot>,
}

/// texture views for the window (sRGB views, egui samples them as linear)
#[derive(Default)]
pub struct Views {
    /// view, generation (changes when the texture was recreated)
    pub program: Option<(wgpu::TextureView, u64)>,
    pub sources: HashMap<u32, (wgpu::TextureView, u64, (u32, u32))>,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Stats {
    pub frame_ms: f32,
    pub uploads_per_sec: f32,
    pub ticks: u64,
}

#[derive(Default)]
pub struct Shared {
    pub plan: Mutex<Plan>,
    pub sources: Mutex<HashMap<u32, Arc<Source>>>,
    pub views: Mutex<Views>,
    pub stats: Mutex<Stats>,
    stop: AtomicBool,
    /// called after every composed frame (the window redraws in step with the program)
    pub on_frame: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// program pictures for the tablet drawing page (only while it is open)
    pub program_tap: Arc<ProgramTap>,
    /// redraw rate of the control window (0 = with every composed frame)
    pub ui_fps: std::sync::atomic::AtomicU32,
}

/// latest program picture: number, size, I420
type TapPicture = (u64, u32, u32, Arc<Vec<u8>>);

/// Program pictures for a page outside the app (the iPad drawing page). Costs nothing until a
/// page asks; then the compositor copies at most 4 pictures a second, turned into JPEG on demand.
#[derive(Default)]
pub struct ProgramTap {
    want_until: Mutex<f64>,
    last_copy: Mutex<f64>,
    frame: Mutex<Option<TapPicture>>,
    jpeg: Mutex<Option<(u64, Arc<Vec<u8>>)>>,
    counter: std::sync::atomic::AtomicU64,
}

impl ProgramTap {
    /// the compositor should copy this frame
    fn due(&self) -> bool {
        let now = now_secs();
        now < *self.want_until.lock().unwrap() && now - *self.last_copy.lock().unwrap() >= 0.25
    }

    fn put(&self, w: u32, h: u32, i420: Arc<Vec<u8>>) {
        *self.last_copy.lock().unwrap() = now_secs();
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        *self.frame.lock().unwrap() = Some((n, w, h, i420));
    }

    /// newest picture as JPEG (at most `max_w` wide), unless the page already has picture `have`
    pub fn jpeg(&self, have: u64, max_w: u32) -> Option<(u64, Arc<Vec<u8>>)> {
        *self.want_until.lock().unwrap() = now_secs() + 4.0;
        let (n, w, h, data) = self.frame.lock().unwrap().clone()?;
        if n == have {
            return None;
        }
        if let Some((jn, j)) = self.jpeg.lock().unwrap().as_ref() {
            if *jn == n {
                return Some((n, j.clone()));
            }
        }
        let rgb = i420_to_rgb_scaled(&data, w, h, max_w)?;
        let mut out = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 72);
        image::ImageEncoder::write_image(enc, &rgb.2, rgb.0, rgb.1, image::ExtendedColorType::Rgb8).ok()?;
        let j = Arc::new(out);
        *self.jpeg.lock().unwrap() = Some((n, j.clone()));
        Some((n, j))
    }
}

/// packed I420 -> RGB, shrunk (nearest) to at most `max_w` wide; BT.709 limited range
pub fn i420_to_rgb_scaled(data: &[u8], w: u32, h: u32, max_w: u32) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h) = (w as usize, h as usize);
    if data.len() < w * h * 3 / 2 || w < 2 || h < 2 {
        return None;
    }
    let step = w.div_ceil(max_w.max(16) as usize).max(1);
    let (ow, oh) = (w / step, h / step);
    let (y_plane, rest) = data.split_at(w * h);
    let (u_plane, v_plane) = rest.split_at((w / 2) * (h / 2));
    let mut out = Vec::with_capacity(ow * oh * 3);
    for oy in 0..oh {
        let y = oy * step;
        for ox in 0..ow {
            let x = ox * step;
            let yy = (y_plane[y * w + x] as f32 - 16.0) * 1.164;
            let c = (y / 2) * (w / 2) + x / 2;
            let (u, v) = (u_plane[c] as f32 - 128.0, v_plane[c] as f32 - 128.0);
            let px = [yy + 1.793 * v, yy - 0.213 * u - 0.533 * v, yy + 2.112 * u];
            out.extend(px.iter().map(|c| c.clamp(0.0, 255.0) as u8));
        }
    }
    Some((ow as u32, oh as u32, out))
}

struct GpuSource {
    width: u32,
    height: u32,
    format: PixelFormat,
    planes: Vec<wgpu::Texture>,
    target: wgpu::Texture,
    uniform: wgpu::Buffer,
    convert_group: wgpu::BindGroup,
    draw_group: wgpu::BindGroup,
    seq: u64,
    fx: Option<Fx>,
    lut_path: Option<String>,
    generation: u64,
    /// last picture upload
    uploaded: Instant,
}

/// copy submitted, map requested: the submission, the map result, and "also for the drawing page"
type PendingRead = (wgpu::SubmissionIndex, std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>, bool);

/// one read-back buffer of the ring
struct Readback {
    buffer: wgpu::Buffer,
    /// (w, h, padded row)
    size: (u32, u32, u32),
    pending: Option<PendingRead>,
}

pub struct Compositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shared: Arc<Shared>,
    sampler: wgpu::Sampler,
    convert_layout: wgpu::BindGroupLayout,
    convert_pipeline: wgpu::RenderPipeline,
    draw_uniform_layout: wgpu::BindGroupLayout,
    draw_texture_layout: wgpu::BindGroupLayout,
    draw_pipeline: wgpu::RenderPipeline,
    draw_uniforms: wgpu::Buffer,
    draw_uniform_group: wgpu::BindGroup,
    i420_layout: wgpu::BindGroupLayout,
    i420_pipeline: wgpu::RenderPipeline,
    dummy_r8: wgpu::TextureView,
    dummy_rgba: wgpu::TextureView,
    identity_lut: wgpu::TextureView,
    luts: HashMap<String, (wgpu::TextureView, u32)>,
    sources: HashMap<u32, GpuSource>,
    program: Option<(wgpu::Texture, u64)>,
    i420: Option<(wgpu::Texture, wgpu::Buffer, u32)>,
    /// pipelined read-back: frame N is copied while frame N-1 is read (no stall on the GPU)
    ring: Vec<Readback>,
    ring_next: usize,
    generation: u64,
    uploads: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FxUniform {
    mode: [u32; 4],
    key: [f32; 4],
    keyp: [f32; 4],
    c1: [f32; 4],
    c2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DrawUniform {
    rect: [f32; 4],
    uv: [f32; 4],
    style: [f32; 4],
    border_color: [f32; 4],
    target: [f32; 4],
    extra: [f32; 4],
}

fn texture(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages, view_formats: &[wgpu::TextureFormat]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats,
    })
}

fn srgb_view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor { format: Some(RGBA_SRGB), ..Default::default() })
}

fn write_plane(queue: &wgpu::Queue, t: &wgpu::Texture, data: &[u8], w: u32, h: u32, bytes_per_pixel: u32) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: t, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bytes_per_pixel), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

fn fx_uniform(format: PixelFormat, fx: &Fx, lut_size: Option<u32>) -> FxUniform {
    let c = &fx.chroma;
    FxUniform {
        mode: [match format { PixelFormat::I420 => 0, PixelFormat::Rgba => 1, PixelFormat::RgbaPremul => 2 }, c.enabled as u32, lut_size.is_some() as u32, 0],
        key: [c.color[0], c.color[1], c.color[2], 1.0],
        keyp: [c.similarity, c.smoothness, c.spill, fx.lut_intensity],
        c1: [fx.brightness, fx.contrast, fx.saturation, fx.gamma],
        c2: [fx.hue.to_radians(), fx.temperature, lut_size.unwrap_or(2) as f32, 0.0],
    }
}

impl Compositor {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, shared: Arc<Shared>) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let tex_entry = |binding, dim| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: dim, multisampled: false },
            count: None,
        };
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };

        // ----- convert (source) pass -----
        let convert_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("convert"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                tex_entry(1, wgpu::TextureViewDimension::D2),
                tex_entry(2, wgpu::TextureViewDimension::D2),
                tex_entry(3, wgpu::TextureViewDimension::D2),
                tex_entry(4, wgpu::TextureViewDimension::D2),
                tex_entry(5, wgpu::TextureViewDimension::D3),
                sampler_entry(6),
            ],
        });
        let convert_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("convert"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/convert.wgsl").into()) });
        let convert_pipeline = Self::pipeline(&device, "convert", &convert_module, &[&convert_layout], RGBA, None);

        // ----- composite pass -----
        let draw_uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("draw-uniform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: NonZeroU64::new(std::mem::size_of::<DrawUniform>() as u64) },
                count: None,
            }],
        });
        let draw_texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("draw-texture"), entries: &[tex_entry(0, wgpu::TextureViewDimension::D2), sampler_entry(1)] });
        let draw_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("composite"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/composite.wgsl").into()) });
        let draw_pipeline = Self::pipeline(&device, "composite", &draw_module, &[&draw_uniform_layout, &draw_texture_layout], RGBA, Some(wgpu::BlendState::ALPHA_BLENDING));
        let draw_uniforms = device.create_buffer(&wgpu::BufferDescriptor { label: Some("draws"), size: DRAW_SLOT * MAX_DRAWS, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let draw_uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("draws"),
            layout: &draw_uniform_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &draw_uniforms, offset: 0, size: NonZeroU64::new(std::mem::size_of::<DrawUniform>() as u64) }) }],
        });

        // ----- program -> I420 (recording) -----
        let i420_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("i420"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                count: None,
            }],
        });
        let i420_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("to_i420"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/to_i420.wgsl").into()) });
        let i420_pipeline = Self::pipeline(&device, "to_i420", &i420_module, &[&i420_layout], wgpu::TextureFormat::R8Unorm, None);

        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let r8 = texture(&device, "dummy-r8", 1, 1, wgpu::TextureFormat::R8Unorm, usage, &[]);
        write_plane(&queue, &r8, &[128], 1, 1, 1);
        let rgba = texture(&device, "dummy-rgba", 1, 1, RGBA, usage, &[]);
        write_plane(&queue, &rgba, &[0, 0, 0, 255], 1, 1, 4);

        let mut c = Self {
            dummy_r8: r8.create_view(&Default::default()),
            dummy_rgba: rgba.create_view(&Default::default()),
            identity_lut: Self::lut_texture(&device, &queue, &lut::identity(2)),
            device,
            queue,
            shared,
            sampler,
            convert_layout,
            convert_pipeline,
            draw_uniform_layout,
            draw_texture_layout,
            draw_pipeline,
            draw_uniforms,
            draw_uniform_group,
            i420_layout,
            i420_pipeline,
            luts: HashMap::new(),
            sources: HashMap::new(),
            program: None,
            i420: None,
            ring: Vec::new(),
            ring_next: 0,
            generation: 0,
            uploads: 0,
        };
        let _ = &c.draw_uniform_layout;
        c.generation = 1;
        c
    }

    fn pipeline(device: &wgpu::Device, label: &str, module: &wgpu::ShaderModule, layouts: &[&wgpu::BindGroupLayout], format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> wgpu::RenderPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: layouts, push_constant_ranges: &[] });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module, entry_point: Some("fs_main"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })] }),
            multiview: None,
            cache: None,
        })
    }

    fn lut_texture(device: &wgpu::Device, queue: &wgpu::Queue, lut: &Lut) -> wgpu::TextureView {
        let n = lut.size;
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lut"),
            size: wgpu::Extent3d { width: n, height: n, depth_or_array_layers: n },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: RGBA,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &lut.rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: Some(n) },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: n },
        );
        t.create_view(&Default::default())
    }

    /// LUT view + size for a .cube path (cached); None when it can't be loaded
    fn lut(&mut self, path: &str) -> Option<(wgpu::TextureView, u32)> {
        if !self.luts.contains_key(path) {
            match lut::load(path) {
                Ok(l) => {
                    let view = Self::lut_texture(&self.device, &self.queue, &l);
                    self.luts.insert(path.to_string(), (view, l.size));
                }
                Err(e) => {
                    log::warn!("LUT {path}: {e}");
                    return None;
                }
            }
        }
        self.luts.get(path).cloned()
    }

    fn create_source(&mut self, frame: &Frame, fx: &Fx) -> GpuSource {
        let (w, h) = (frame.width, frame.height);
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let planes = match frame.format {
            PixelFormat::I420 => vec![
                texture(&self.device, "y", w, h, wgpu::TextureFormat::R8Unorm, usage, &[]),
                texture(&self.device, "u", w / 2, h / 2, wgpu::TextureFormat::R8Unorm, usage, &[]),
                texture(&self.device, "v", w / 2, h / 2, wgpu::TextureFormat::R8Unorm, usage, &[]),
            ],
            PixelFormat::Rgba | PixelFormat::RgbaPremul => vec![texture(&self.device, "rgba", w, h, RGBA, usage, &[])],
        };
        let target = texture(&self.device, "source", w, h, RGBA, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, &[RGBA_SRGB]);
        let uniform = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("fx"), size: std::mem::size_of::<FxUniform>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let lut_path = fx.lut_path.clone();
        let convert_group = self.convert_group(&planes, frame.format, &uniform, lut_path.as_deref());
        let target_view = target.create_view(&Default::default());
        let draw_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source-draw"),
            layout: &self.draw_texture_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&target_view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) }],
        });
        self.generation += 1;
        GpuSource { width: w, height: h, format: frame.format, planes, target, uniform, convert_group, draw_group, seq: 0, fx: None, lut_path, generation: self.generation, uploaded: Instant::now() }
    }

    fn convert_group(&mut self, planes: &[wgpu::Texture], format: PixelFormat, uniform: &wgpu::Buffer, lut_path: Option<&str>) -> wgpu::BindGroup {
        let views: Vec<wgpu::TextureView> = planes.iter().map(|t| t.create_view(&Default::default())).collect();
        let lut = lut_path.and_then(|p| self.lut(p)).map(|(v, _)| v).unwrap_or_else(|| self.identity_lut.clone());
        let (y, u, v, rgba) = match format {
            PixelFormat::I420 => (&views[0], &views[1], &views[2], &self.dummy_rgba),
            PixelFormat::Rgba | PixelFormat::RgbaPremul => (&self.dummy_r8, &self.dummy_r8, &self.dummy_r8, &views[0]),
        };
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("convert"),
            layout: &self.convert_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(y) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(u) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(v) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(rgba) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&lut) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    /// upload new frames and run the source pass where needed
    fn update_sources(&mut self, encoder: &mut wgpu::CommandEncoder, plan: &Plan) {
        let sources: Vec<(u32, Arc<Source>)> = self.shared.sources.lock().unwrap().iter().map(|(k, v)| (*k, v.clone())).collect();
        self.sources.retain(|id, _| sources.iter().any(|(s, _)| s == id));
        let default_fx = Fx::default();

        for (id, source) in sources {
            let Some(frame) = source.latest() else { continue };
            let fx = plan.fx.get(&id).unwrap_or(&default_fx);
            let recreate = self.sources.get(&id).is_none_or(|g| g.width != frame.width || g.height != frame.height || g.format != frame.format);
            if recreate {
                let g = self.create_source(&frame, fx);
                self.sources.insert(id, g);
            }
            // LUT changed: new bind group
            if self.sources[&id].lut_path != fx.lut_path {
                let (planes, format, uniform) = {
                    let g = &self.sources[&id];
                    (g.planes.clone(), g.format, g.uniform.clone())
                };
                let group = self.convert_group(&planes, format, &uniform, fx.lut_path.as_deref());
                let g = self.sources.get_mut(&id).unwrap();
                g.convert_group = group;
                g.lut_path = fx.lut_path.clone();
                g.fx = None;
            }
            let lut_size = fx.lut_path.as_deref().and_then(|p| self.luts.get(p)).map(|(_, n)| *n);
            let g = self.sources.get_mut(&id).unwrap();
            // a source nobody watches (only its small picture in the list) is uploaded a few
            // times a second instead of every frame: less copying, less GPU bandwidth
            let idle = !plan.active.is_empty() && !plan.active.contains(&id) && !plan.overlays.contains(&id);
            let thumb_due = plan.thumb_fps > 0 && g.uploaded.elapsed().as_secs_f32() >= 1.0 / plan.thumb_fps as f32;
            let new_frame = g.seq != frame.seq && (!idle || g.seq == 0 || thumb_due);
            let fx_changed = g.fx.as_ref() != Some(fx);
            if !new_frame && !fx_changed {
                continue;
            }
            if new_frame {
                let (w, h) = (frame.width, frame.height);
                match frame.format {
                    PixelFormat::I420 => {
                        let ys = (w * h) as usize;
                        let cs = ((w / 2) * (h / 2)) as usize;
                        write_plane(&self.queue, &g.planes[0], &frame.data[..ys], w, h, 1);
                        write_plane(&self.queue, &g.planes[1], &frame.data[ys..ys + cs], w / 2, h / 2, 1);
                        write_plane(&self.queue, &g.planes[2], &frame.data[ys + cs..ys + 2 * cs], w / 2, h / 2, 1);
                    }
                    PixelFormat::Rgba | PixelFormat::RgbaPremul => write_plane(&self.queue, &g.planes[0], &frame.data, w, h, 4),
                }
                g.seq = frame.seq;
                g.uploaded = Instant::now();
                self.uploads += 1;
            }
            self.queue.write_buffer(&g.uniform, 0, bytemuck::bytes_of(&fx_uniform(g.format, fx, lut_size)));
            g.fx = Some(fx.clone());
            let view = g.target.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("convert"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.convert_pipeline);
            pass.set_bind_group(0, &g.convert_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn draw_program(&mut self, encoder: &mut wgpu::CommandEncoder, plan: &Plan) {
        let (w, h) = (plan.width.max(16), plan.height.max(16));
        if self.program.as_ref().is_none_or(|(t, _)| t.width() != w || t.height() != h) {
            let t = texture(&self.device, "program", w, h, RGBA, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, &[RGBA_SRGB]);
            self.generation += 1;
            self.program = Some((t, self.generation));
        }
        let mut transition = plan.transition;
        if let Some(t) = transition.as_mut() {
            if let Some((start, duration)) = t.auto {
                t.progress = (((now_secs() - start) as f32) / duration.max(0.001)).clamp(0.0, 1.0);
            }
        }
        let sizes: HashMap<u32, (u32, u32)> = self
            .sources
            .iter()
            .filter(|(_, g)| g.seq > 0)
            .map(|(id, g)| {
                // a cropped input lays out with the size of its part
                let size = match plan.crops.get(id) {
                    Some(c) => (((c[2] - c[0]) * g.width as f32).round().max(1.0) as u32, ((c[3] - c[1]) * g.height as f32).round().max(1.0) as u32),
                    None => (g.width, g.height),
                };
                (*id, size)
            })
            .collect();
        let size_of = |id: u32| sizes.get(&id).copied();
        let mut layers: Vec<Layer> = base_layers(plan.program, transition.as_ref(), &size_of, (w, h));
        let scene_on = plan.scene.as_ref().is_some_and(|sc| !sc.anim.at(now_secs()).is_full());
        if !scene_on {
            crate::layout::blur_fill(&mut layers, &plan.blur_fill, &size_of, (w, h));
        }
        // scene layout: program in its box, presenter / guests beside it, moving smoothly
        let mut clear = wgpu::Color::BLACK;
        if let Some(sc) = &plan.scene {
            let boxes = sc.anim.at(now_secs());
            if !boxes.is_full() {
                layers = scene_layers(layers, &boxes, sc, &size_of, (w, h));
                let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
                clear = wgpu::Color { r: lin(sc.background[0]) as f64, g: lin(sc.background[1]) as f64, b: lin(sc.background[2]) as f64, a: 1.0 };
            }
        }
        layers.extend(pip_layers(&plan.pips, &size_of, (w, h)));
        if !plan.crops.is_empty() {
            crate::layout::crop_layers(&mut layers, &plan.crops);
        }
        if let Some(z) = plan.zoom {
            crate::layout::zoom_layers(&mut layers, z);
        }
        for id in &plan.overlays {
            if sizes.contains_key(id) {
                layers.push(Layer::overlay(*id));
            }
        }
        let layers = &layers[..layers.len().min(MAX_DRAWS as usize)];

        for (i, l) in layers.iter().enumerate() {
            let u = DrawUniform {
                rect: l.rect,
                uv: l.uv,
                style: [l.opacity, l.border, l.radius, l.clip_left],
                border_color: [l.border_color[0], l.border_color[1], l.border_color[2], l.shape as f32],
                target: [w as f32, h as f32, l.clip_right, l.iris],
                extra: l.extra,
            };
            self.queue.write_buffer(&self.draw_uniforms, i as u64 * DRAW_SLOT, bytemuck::bytes_of(&u));
        }

        let view = self.program.as_ref().unwrap().0.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("program"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.draw_pipeline);
        for (i, l) in layers.iter().enumerate() {
            let Some(g) = self.sources.get(&l.input) else { continue };
            pass.set_bind_group(0, &self.draw_uniform_group, &[(i as u64 * DRAW_SLOT) as u32]);
            pass.set_bind_group(1, &g.draw_group, &[]);
            pass.draw(0..6, 0..1);
        }
    }

    /// program -> packed I420 bytes (blocking readback; tests check the picture with it)
    #[cfg(test)]
    fn read_program_i420(&mut self) -> Option<Vec<u8>> {
        let (program, _) = self.program.as_ref()?;
        let (w, h) = (program.width(), program.height());
        let rows = h + h / 2;
        let padded = w.div_ceil(256) * 256;
        if self.i420.as_ref().is_none_or(|(t, _, _)| t.width() != w || t.height() != rows) {
            let t = texture(&self.device, "i420", w, rows, wgpu::TextureFormat::R8Unorm, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, &[]);
            let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("i420-readback"), size: (padded * rows) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            self.i420 = Some((t, b, padded));
        }
        let (target, buffer, padded) = self.i420.as_ref().unwrap();
        let src_view = program.create_view(&Default::default());
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("i420"), layout: &self.i420_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src_view) }] });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("i420") });
        {
            let view = target.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("i420"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.i420_pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(*padded), rows_per_image: Some(rows) } },
            wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::Maintain::Wait);
        if !matches!(rx.recv(), Ok(Ok(()))) {
            return None;
        }
        let mut out = Vec::with_capacity((w * rows) as usize);
        {
            let data = slice.get_mapped_range();
            for row in data.chunks(*padded as usize).take(rows as usize) {
                out.extend_from_slice(&row[..w as usize]);
            }
        }
        buffer.unmap();
        Some(out)
    }

    /// program -> I420 into a ring buffer (encoded in the frame's own command buffer)
    fn encode_readback(&mut self, encoder: &mut wgpu::CommandEncoder) -> Option<usize> {
        let (program, _) = self.program.as_ref()?;
        let (w, h) = (program.width(), program.height());
        let rows = h + h / 2;
        let padded = w.div_ceil(256) * 256;
        if self.i420.as_ref().is_none_or(|(t, _, _)| t.width() != w || t.height() != rows) {
            let t = texture(&self.device, "i420", w, rows, wgpu::TextureFormat::R8Unorm, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, &[]);
            let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("i420-readback"), size: (padded * rows) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            self.i420 = Some((t, b, padded));
        }
        if self.ring.first().is_none_or(|r| r.size != (w, h, padded)) {
            self.ring = (0..2)
                .map(|_| Readback { buffer: self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("i420-ring"), size: (padded * rows) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false }), size: (w, h, padded), pending: None })
                .collect();
            self.ring_next = 0;
        }
        let i = self.ring_next;
        // this slot still holds an older frame nobody collected: drop it
        if let Some((sub, rx, _)) = self.ring[i].pending.take() {
            let _ = self.device.poll(wgpu::Maintain::WaitForSubmissionIndex(sub));
            if matches!(rx.recv(), Ok(Ok(()))) {
                self.ring[i].buffer.unmap();
            }
        }
        let (target, _, _) = self.i420.as_ref().unwrap();
        let src_view = program.create_view(&Default::default());
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("i420"), layout: &self.i420_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src_view) }] });
        {
            let view = target.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("i420"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.i420_pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &self.ring[i].buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(rows) } },
            wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
        );
        self.ring_next = (i + 1) % self.ring.len();
        Some(i)
    }

    /// packed I420 of a finished ring slot (waits only for that frame's own submission)
    fn collect_readback(&mut self, i: usize) -> Option<(Vec<u8>, bool)> {
        let (sub, rx, snapshot) = self.ring.get_mut(i)?.pending.take()?;
        let _ = self.device.poll(wgpu::Maintain::WaitForSubmissionIndex(sub));
        if !matches!(rx.recv(), Ok(Ok(()))) {
            return None;
        }
        let r = &self.ring[i];
        let (w, h, padded) = r.size;
        let rows = h + h / 2;
        let slice = r.buffer.slice(..);
        let mut out = Vec::with_capacity((w * rows) as usize);
        {
            let data = slice.get_mapped_range();
            if padded == w {
                out.extend_from_slice(&data[..(w * rows) as usize]);
            } else {
                for row in data.chunks(padded as usize).take(rows as usize) {
                    out.extend_from_slice(&row[..w as usize]);
                }
            }
        }
        r.buffer.unmap();
        Some((out, snapshot))
    }

    /// one frame: sources, program, recording, publish views
    pub fn tick(&mut self) {
        let started = Instant::now();
        let plan = self.shared.plan.lock().unwrap().clone();
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        self.update_sources(&mut encoder, &plan);
        self.draw_program(&mut encoder, &plan);

        let snapshot = self.shared.program_tap.due();
        let outputs = plan.record.is_some() || plan.ndi.is_some() || plan.stream.is_some() || !plan.taps.is_empty();
        // the slot copied last frame (finished on the GPU by now)
        let previous = (self.ring_next + self.ring.len().max(1) - 1) % self.ring.len().max(1);
        let slot = if outputs || snapshot { self.encode_readback(&mut encoder) } else { None };
        let sub = self.queue.submit([encoder.finish()]);
        if let Some(i) = slot {
            let (tx, rx) = std::sync::mpsc::channel();
            self.ring[i].buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            self.ring[i].pending = Some((sub, rx, snapshot));
        }
        let _ = self.device.poll(wgpu::Maintain::Poll);
        // one read-back shared by REC, NDI, the livestream and the drawing page (one frame late)
        if !self.ring.is_empty() && Some(previous) != slot {
            if let Some((frame, snap)) = self.collect_readback(previous) {
                let frame = Arc::new(frame);
                for s in plan.record.iter().chain(plan.ndi.iter()).chain(plan.stream.iter()).chain(plan.taps.iter()) {
                    *s.lock().unwrap() = Some(frame.clone());
                }
                if snap {
                    let (w, h, _) = self.ring[previous].size;
                    self.shared.program_tap.put(w, h, frame);
                }
            }
        }

        // publish texture views for the window
        {
            let mut views = self.shared.views.lock().unwrap();
            if let Some((t, gen)) = &self.program {
                if views.program.as_ref().is_none_or(|(_, g)| g != gen) {
                    views.program = Some((srgb_view(t), *gen));
                }
            }
            views.sources.retain(|id, _| self.sources.contains_key(id));
            for (id, g) in &self.sources {
                if g.seq == 0 {
                    continue;
                }
                if views.sources.get(id).is_none_or(|(_, gen, _)| *gen != g.generation) {
                    views.sources.insert(*id, (srgb_view(&g.target), g.generation, (g.width, g.height)));
                }
            }
        }

        let mut stats = self.shared.stats.lock().unwrap();
        stats.ticks += 1;
        stats.frame_ms = stats.frame_ms * 0.9 + started.elapsed().as_secs_f32() * 1000.0 * 0.1;
    }

    /// run on a thread at the plan's frame rate until `stop`
    pub fn spawn(device: wgpu::Device, queue: wgpu::Queue, shared: Arc<Shared>) -> std::thread::JoinHandle<()> {
        std::thread::Builder::new()
            .name("compositor".into())
            .spawn(move || {
                let mut c = Compositor::new(device, queue, shared.clone());
                let mut next = Instant::now();
                let mut second = Instant::now();
                while !shared.stop.load(Ordering::Relaxed) {
                    let fps = shared.plan.lock().unwrap().fps.clamp(10, 60);
                    c.tick();
                    if let Some(f) = shared.on_frame.lock().unwrap().as_ref() {
                        f();
                    }
                    if second.elapsed() >= Duration::from_secs(1) {
                        shared.stats.lock().unwrap().uploads_per_sec = c.uploads as f32 / second.elapsed().as_secs_f32();
                        c.uploads = 0;
                        second = Instant::now();
                    }
                    next += Duration::from_secs_f64(1.0 / fps as f64);
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else if now - next > Duration::from_millis(200) {
                        next = now; // fell far behind: don't burst
                    }
                }
            })
            .expect("compositor thread")
    }
}

impl Shared {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// a device without a window (tests, headless rendering)
pub fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: false, compatible_surface: None }))?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("haidangshow"), required_features: wgpu::Features::empty(), required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()), memory_hints: wgpu::MemoryHints::MemoryUsage }, None)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i420_snapshot_to_rgb() {
        // 64x4 white limited-range picture, shrunk to 32 px wide
        let (w, h) = (64u32, 4u32);
        let mut f = vec![235u8; 256];
        f.extend(vec![128u8; 128]);
        let (ow, oh, rgb) = i420_to_rgb_scaled(&f, w, h, 32).unwrap();
        assert_eq!((ow, oh, rgb.len()), (32, 2, 192));
        assert!(rgb.iter().all(|c| *c >= 254));
        assert!(i420_to_rgb_scaled(&f[..10], w, h, 2).is_none());
    }
    use crate::state::{Chroma, InputKind, TransitionKind};

    fn still(path: &std::path::Path, rgb: [u8; 3], w: u32, h: u32) -> Arc<Source> {
        image::RgbaImage::from_pixel(w, h, image::Rgba([rgb[0], rgb[1], rgb[2], 255])).save(path).unwrap();
        Arc::new(Source::image(path).unwrap())
    }

    fn setup(name: &str) -> Option<(Compositor, Arc<Shared>, std::path::PathBuf)> {
        let (device, queue) = headless_device()?;
        let shared = Arc::new(Shared::default());
        *shared.plan.lock().unwrap() = Plan { width: 64, height: 36, fps: 30, ..Default::default() };
        let dir = std::env::temp_dir().join(format!("hds-gpu-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Some((Compositor::new(device, queue, shared.clone()), shared, dir))
    }

    /// average Y, U, V of a region of the packed I420 frame (w x h)
    fn yuv_at(frame: &[u8], w: usize, h: usize, x: usize, y: usize) -> (u8, u8, u8) {
        let ys = w * h;
        let cw = w / 2;
        let cs = cw * (h / 2);
        (frame[y * w + x], frame[ys + (y / 2) * cw + x / 2], frame[ys + cs + (y / 2) * cw + x / 2])
    }

    #[test]
    fn program_shows_the_program_input_and_reads_back_as_i420() {
        let Some((mut c, shared, dir)) = setup("program") else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        shared.sources.lock().unwrap().insert(1, still(&dir.join("red.png"), [255, 0, 0], 64, 36));
        shared.sources.lock().unwrap().insert(2, still(&dir.join("blue.png"), [0, 0, 255], 64, 36));
        shared.plan.lock().unwrap().program = Some(1);
        c.tick();
        let f = c.read_program_i420().unwrap();
        assert_eq!(f.len(), 64 * 36 * 3 / 2);
        let (y, u, v) = yuv_at(&f, 64, 36, 32, 18);
        // BT.709 limited range red: Y 63, U 102, V 240
        assert!((y as i32 - 63).abs() <= 3 && (u as i32 - 102).abs() <= 3 && (v as i32 - 240).abs() <= 3, "red -> {y} {u} {v}");

        // half way through a wipe: left = red, right = blue
        shared.plan.lock().unwrap().transition = Some(TransitionState { from: 1, to: 2, kind: TransitionKind::Wipe, progress: 0.5, auto: None, opts: [0.0; 4] });
        c.tick();
        let f = c.read_program_i420().unwrap();
        let left = yuv_at(&f, 64, 36, 8, 18);
        let right = yuv_at(&f, 64, 36, 56, 18);
        assert!(left.2 > 200, "left should be red: {left:?}");
        assert!(right.1 > 200, "right should be blue: {right:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// round and diamond PiPs: the box corners show the program, the middle shows the PiP
    #[test]
    fn pip_shapes_cut_their_outline() {
        use crate::state::PipShape;
        let Some((mut c, shared, dir)) = setup("shapes") else {
            return;
        };
        shared.sources.lock().unwrap().insert(1, still(&dir.join("red.png"), [255, 0, 0], 64, 36));
        shared.sources.lock().unwrap().insert(2, still(&dir.join("blue.png"), [0, 0, 255], 64, 36));
        let (w, h) = (128usize, 72usize);
        for shape in [PipShape::Circle, PipShape::Diamond, PipShape::Square] {
            {
                let mut plan = shared.plan.lock().unwrap();
                plan.width = w as u32;
                plan.height = h as u32;
                plan.program = Some(1);
                let mut pip = Pip::preset(2, 0);
                (pip.x, pip.y, pip.w, pip.border, pip.radius, pip.shape) = (0.0, 0.0, 56.25, 0.0, 0.0, shape);
                plan.pips = vec![pip];
            }
            // the box is square: 40.5 px on this 128 x 72 output
            let (bw, bh) = crate::layout::pip_size(&shared.plan.lock().unwrap().pips[0], (w as u32, h as u32));
            assert!(((bw * w as f32) - (bh * h as f32)).abs() < 1.0, "{shape:?} box {bw} x {bh}");
            c.tick();
            let f = c.read_program_i420().unwrap();
            let blue = |p: (u8, u8, u8)| p.1 > 200;
            let red = |p: (u8, u8, u8)| p.2 > 200;
            assert!(blue(yuv_at(&f, w, h, 20, 20)), "{shape:?}: middle is the PiP");
            let corner = yuv_at(&f, w, h, 3, 3);
            match shape {
                PipShape::Square => assert!(blue(corner), "square fills its corner"),
                _ => assert!(red(corner), "{shape:?}: corner shows the program {corner:?}"),
            }
            // diamond: the middle of the top edge is inside, a point near the top-left corner is not
            if shape == PipShape::Diamond {
                assert!(blue(yuv_at(&f, w, h, 20, 4)));
                assert!(red(yuv_at(&f, w, h, 8, 8)));
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dip_iris_and_blur_fill() {
        let Some((mut c, shared, dir)) = setup("dip") else {
            return;
        };
        shared.sources.lock().unwrap().insert(1, still(&dir.join("red.png"), [255, 0, 0], 64, 36));
        shared.sources.lock().unwrap().insert(2, still(&dir.join("blue.png"), [0, 0, 255], 64, 36));
        shared.plan.lock().unwrap().program = Some(1);
        // half way through a dip to white: all white
        shared.plan.lock().unwrap().transition = Some(TransitionState { from: 1, to: 2, kind: TransitionKind::Dip, progress: 0.5, auto: None, opts: [1.0, 1.0, 1.0, 0.0] });
        c.tick();
        let f = c.read_program_i420().unwrap();
        let (y, _, _) = yuv_at(&f, 64, 36, 32, 18);
        assert!(y > 225, "dip to white: Y={y}");
        // iris: the new picture in the middle, the old one in the corners
        shared.plan.lock().unwrap().transition = Some(TransitionState { from: 1, to: 2, kind: TransitionKind::Iris, progress: 0.3, auto: None, opts: [0.0; 4] });
        c.tick();
        let f = c.read_program_i420().unwrap();
        assert!(yuv_at(&f, 64, 36, 32, 18).1 > 200, "iris middle is blue");
        assert!(yuv_at(&f, 64, 36, 2, 2).2 > 200, "iris corner is red");
        // 9:16 output: a 16:9 picture leaves bars; Fit + Blur fills them with the picture
        {
            let mut p = shared.plan.lock().unwrap();
            p.transition = None;
            p.width = 36;
            p.height = 64;
        }
        c.tick();
        let f = c.read_program_i420().unwrap();
        let top = yuv_at(&f, 36, 64, 18, 4);
        assert!(top.2 < 140, "bars are black without blur: {top:?}");
        // IRIS on the 9:16 output: the circle stays inside the picture, the bars stay black
        shared.plan.lock().unwrap().transition = Some(TransitionState { from: 1, to: 2, kind: TransitionKind::Iris, progress: 0.9, auto: None, opts: [0.0; 4] });
        c.tick();
        let f = c.read_program_i420().unwrap();
        assert!(yuv_at(&f, 36, 64, 18, 32).1 > 200, "iris middle is blue");
        let top = yuv_at(&f, 36, 64, 18, 4);
        assert!(top.1 < 140 && top.2 < 140, "bars stay black during IRIS: {top:?}");
        shared.plan.lock().unwrap().transition = None;
        shared.plan.lock().unwrap().blur_fill = [1].into_iter().collect();
        c.tick();
        let f = c.read_program_i420().unwrap();
        let top = yuv_at(&f, 36, 64, 18, 4);
        assert!(top.2 > 170, "blurred red fills the bars: {top:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chroma_key_shows_the_layer_below_through_a_pip() {
        let Some((mut c, shared, dir)) = setup("chroma") else {
            return;
        };
        shared.sources.lock().unwrap().insert(1, still(&dir.join("red.png"), [255, 0, 0], 64, 36));
        shared.sources.lock().unwrap().insert(2, still(&dir.join("green.png"), [0, 255, 0], 64, 36));
        {
            let mut plan = shared.plan.lock().unwrap();
            plan.program = Some(1);
            let mut pip = Pip::preset(2, 0);
            pip.x = 0.0;
            pip.y = 0.0;
            pip.w = 100.0;
            pip.border = 0.0;
            pip.radius = 0.0;
            plan.pips = vec![pip];
        }
        c.tick();
        let f = c.read_program_i420().unwrap();
        let (_, u, v) = yuv_at(&f, 64, 36, 32, 18);
        assert!(u < 80 && v < 80, "green PiP covers the program: {u} {v}");

        // key out the green: red program visible again
        shared.plan.lock().unwrap().fx.insert(2, Fx { chroma: Chroma { enabled: true, ..Default::default() }, ..Default::default() });
        c.tick();
        let f = c.read_program_i420().unwrap();
        let (_, _, v) = yuv_at(&f, 64, 36, 32, 18);
        assert!(v > 200, "keyed: red shows through, V={v}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pipelined_readback_feeds_the_recording_one_frame_later() {
        let Some((mut c, shared, dir)) = setup("ring") else {
            return;
        };
        shared.sources.lock().unwrap().insert(1, still(&dir.join("red.png"), [255, 0, 0], 64, 36));
        let slot: FrameSlot = Arc::default();
        {
            let mut p = shared.plan.lock().unwrap();
            p.program = Some(1);
            p.record = Some(slot.clone());
        }
        c.tick();
        c.tick();
        let f = slot.lock().unwrap().take().expect("a frame after the second tick");
        assert_eq!(f.len(), 64 * 36 * 3 / 2);
        let (y, u, v) = yuv_at(&f, 64, 36, 32, 18);
        assert!((y as i32 - 63).abs() <= 3 && (u as i32 - 102).abs() <= 3 && (v as i32 - 240).abs() <= 3, "red -> {y} {u} {v}");
        // recording stopped, then started again: no stale buffer state
        shared.plan.lock().unwrap().record = None;
        c.tick();
        shared.plan.lock().unwrap().record = Some(slot.clone());
        c.tick();
        c.tick();
        assert!(slot.lock().unwrap().take().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unwatched_sources_are_not_uploaded_every_frame() {
        let Some((mut c, shared, dir)) = setup("idle") else {
            return;
        };
        let (a, pa) = Source::pushed(16, 16);
        let (b, pb) = Source::pushed(16, 16);
        shared.sources.lock().unwrap().insert(1, Arc::new(a));
        shared.sources.lock().unwrap().insert(2, Arc::new(b));
        {
            let mut p = shared.plan.lock().unwrap();
            p.program = Some(1);
            p.active = [1].into_iter().collect();
            p.thumb_fps = 0;
        }
        for _ in 0..5 {
            pa.push(vec![100; 16 * 16 * 3 / 2]);
            pb.push(vec![100; 16 * 16 * 3 / 2]);
            c.tick();
        }
        // source 1: every frame; source 2: its first picture only
        assert_eq!(c.uploads, 6);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// cargo test --release --lib bench_tick -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_tick_1080p_six_sources_recording() {
        let Some((device, queue)) = headless_device() else { return };
        let shared = Arc::new(Shared::default());
        let slot: FrameSlot = Arc::default();
        *shared.plan.lock().unwrap() = Plan { width: 1920, height: 1080, fps: 30, program: Some(1), record: Some(slot.clone()), active: [1, 2].into_iter().collect(), ..Default::default() };
        let mut pushers = vec![];
        for id in 1..=6u32 {
            let (src, p) = Source::pushed(1920, 1080);
            shared.sources.lock().unwrap().insert(id, Arc::new(src));
            pushers.push(p);
        }
        let mut c = Compositor::new(device, queue, shared.clone());
        let frame: Vec<u8> = (0..1920 * 1080 * 3 / 2).map(|i| (i % 251) as u8).collect();
        let mut got = 0;
        let mut total = Duration::ZERO;
        for n in 0..90 {
            for p in &pushers {
                p.push(frame.clone());
            }
            let t = Instant::now();
            c.tick();
            if n >= 10 {
                total += t.elapsed();
            }
            if slot.lock().unwrap().take().is_some() {
                got += 1;
            }
        }
        println!("BENCH tick avg {:.2} ms over 80 frames, {} frames read back, {} uploads", total.as_secs_f64() * 1000.0 / 80.0, got, c.uploads);
    }

    #[test]
    fn live_test_pattern_end_to_end() {
        if crate::ffmpeg::ffmpeg_path().is_none() {
            return;
        }
        let Some((mut c, shared, dir)) = setup("live") else {
            return;
        };
        let src = Arc::new(Source::ffmpeg(InputKind::TestPattern, "smptebars", 64, 36, 25, None).unwrap());
        shared.sources.lock().unwrap().insert(1, src.clone());
        shared.plan.lock().unwrap().program = Some(1);
        let start = Instant::now();
        while src.frame_count() < 3 && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        c.tick();
        assert!(shared.views.lock().unwrap().sources.contains_key(&1));
        assert!(shared.views.lock().unwrap().program.is_some());
        let f = c.read_program_i420().unwrap();
        // colour bars: not a flat picture
        let a = yuv_at(&f, 64, 36, 4, 8);
        let b = yuv_at(&f, 64, 36, 60, 8);
        assert_ne!(a, b);
        let _ = std::fs::remove_dir_all(dir);
    }
}
