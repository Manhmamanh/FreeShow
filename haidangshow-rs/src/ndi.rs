//! NDI input/output. The NDI library is not shipped with the app (licence): it is loaded at run time
//! from the "NDI Tools" / "NDI Runtime" install, and everything NDI shows a clear message when it
//! is missing. Only `std` + `libc` + `libloading` here (type-checked on its own for the mac target).

#![allow(non_snake_case)]

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const MISSING: &str = "Chưa có NDI: cài \"NDI Tools\" (miễn phí, ndi.video/tools) rồi mở lại app";

const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    a as u32 | (b as u32) << 8 | (c as u32) << 16 | (d as u32) << 24
}
pub const FOURCC_RGBA: u32 = fourcc(b'R', b'G', b'B', b'A');
pub const FOURCC_RGBX: u32 = fourcc(b'R', b'G', b'B', b'X');
pub const FOURCC_BGRA: u32 = fourcc(b'B', b'G', b'R', b'A');
pub const FOURCC_BGRX: u32 = fourcc(b'B', b'G', b'R', b'X');
pub const FOURCC_UYVY: u32 = fourcc(b'U', b'Y', b'V', b'Y');
pub const FOURCC_I420: u32 = fourcc(b'I', b'4', b'2', b'0');
pub const FOURCC_FLTP: u32 = fourcc(b'F', b'L', b'T', b'p');

const FRAME_TYPE_VIDEO: i32 = 1;
const FRAME_TYPE_AUDIO: i32 = 2;
const FRAME_TYPE_ERROR: i32 = 4;
const RECV_COLOR_RGBX_RGBA: i32 = 2;
const RECV_BANDWIDTH_HIGHEST: i32 = 100;
const FRAME_FORMAT_PROGRESSIVE: i32 = 1;
const TIMECODE_SYNTHESIZE: i64 = i64::MAX;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NdiSource {
    pub p_ndi_name: *const c_char,
    pub p_url_address: *const c_char,
}

#[repr(C)]
struct FindCreate {
    show_local_sources: bool,
    p_groups: *const c_char,
    p_extra_ips: *const c_char,
}

#[repr(C)]
struct RecvCreateV3 {
    source_to_connect_to: NdiSource,
    color_format: i32,
    bandwidth: i32,
    allow_video_fields: bool,
    p_ndi_recv_name: *const c_char,
}

#[repr(C)]
struct SendCreate {
    p_ndi_name: *const c_char,
    p_groups: *const c_char,
    clock_video: bool,
    clock_audio: bool,
}

#[repr(C)]
pub struct VideoFrameV2 {
    pub xres: i32,
    pub yres: i32,
    pub fourcc: u32,
    pub frame_rate_n: i32,
    pub frame_rate_d: i32,
    pub picture_aspect_ratio: f32,
    pub frame_format_type: i32,
    pub timecode: i64,
    pub p_data: *mut u8,
    pub line_stride_in_bytes: i32,
    pub p_metadata: *const c_char,
    pub timestamp: i64,
}

#[repr(C)]
pub struct AudioFrameV3 {
    pub sample_rate: i32,
    pub no_channels: i32,
    pub no_samples: i32,
    pub timecode: i64,
    pub fourcc: u32,
    pub p_data: *mut u8,
    pub channel_stride_in_bytes: i32,
    pub p_metadata: *const c_char,
    pub timestamp: i64,
}

impl Default for VideoFrameV2 {
    fn default() -> Self {
        // SAFETY: plain C struct, all-zero is a valid empty frame
        unsafe { std::mem::zeroed() }
    }
}
impl Default for AudioFrameV3 {
    fn default() -> Self {
        // SAFETY: plain C struct, all-zero is a valid empty frame
        unsafe { std::mem::zeroed() }
    }
}

type Inst = *mut c_void;

/// the loaded NDI library
pub struct Lib {
    _lib: libloading::Library,
    pub path: PathBuf,
    find_create_v2: unsafe extern "C" fn(*const FindCreate) -> Inst,
    find_destroy: unsafe extern "C" fn(Inst),
    find_wait_for_sources: unsafe extern "C" fn(Inst, u32) -> bool,
    find_get_current_sources: unsafe extern "C" fn(Inst, *mut u32) -> *const NdiSource,
    recv_create_v3: unsafe extern "C" fn(*const RecvCreateV3) -> Inst,
    recv_destroy: unsafe extern "C" fn(Inst),
    recv_capture_v3: unsafe extern "C" fn(Inst, *mut VideoFrameV2, *mut AudioFrameV3, *mut c_void, u32) -> i32,
    recv_free_video_v2: unsafe extern "C" fn(Inst, *const VideoFrameV2),
    recv_free_audio_v3: unsafe extern "C" fn(Inst, *const AudioFrameV3),
    send_create: unsafe extern "C" fn(*const SendCreate) -> Inst,
    send_destroy: unsafe extern "C" fn(Inst),
    send_send_video_v2: unsafe extern "C" fn(Inst, *const VideoFrameV2),
    send_send_audio_v3: unsafe extern "C" fn(Inst, *const AudioFrameV3),
}

// SAFETY: the NDI functions are thread-safe; the struct only holds function pointers
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

fn candidates() -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(p) = std::env::var("HAIDANGSHOW_NDI") {
        out.push(PathBuf::from(p));
    }
    let name = if cfg!(target_os = "macos") { "libndi.dylib" } else { "libndi.so" };
    for var in ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5"] {
        if let Ok(dir) = std::env::var(var) {
            out.push(PathBuf::from(dir).join(name));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join(name));
            out.push(dir.join("../Frameworks").join(name));
        }
    }
    if cfg!(target_os = "macos") {
        for p in ["/usr/local/lib/libndi.dylib", "/Library/NDI SDK for Apple/lib/macOS/libndi.dylib", "/Library/NDI 6 SDK/lib/macOS/libndi.dylib", "/opt/homebrew/lib/libndi.dylib"] {
            out.push(PathBuf::from(p));
        }
    } else {
        for p in ["libndi.so.6", "libndi.so.5", "libndi.so", "/usr/lib/libndi.so", "/usr/local/lib/libndi.so"] {
            out.push(PathBuf::from(p));
        }
    }
    out
}

fn load() -> Result<Lib, String> {
    for path in candidates() {
        // a bare name ("libndi.so.6") is searched by the system loader
        if path.is_absolute() && !path.exists() {
            continue;
        }
        // SAFETY: loading the NDI runtime runs its initialisers, nothing else
        let Ok(lib) = (unsafe { libloading::Library::new(&path) }) else { continue };
        macro_rules! sym {
            ($name:literal) => {
                // SAFETY: symbol with the documented NDI signature
                match unsafe { lib.get($name) } {
                    Ok(f) => *f,
                    Err(e) => return Err(format!("NDI {}: {e}", path.display())),
                }
            };
        }
        // SAFETY: documented signature
        let initialize: unsafe extern "C" fn() -> bool = sym!(b"NDIlib_initialize\0");
        // SAFETY: NDIlib_initialize may be called more than once
        if !unsafe { initialize() } {
            return Err("NDI không chạy được trên máy này (CPU không hỗ trợ)".into());
        }
        return Ok(Lib {
            find_create_v2: sym!(b"NDIlib_find_create_v2\0"),
            find_destroy: sym!(b"NDIlib_find_destroy\0"),
            find_wait_for_sources: sym!(b"NDIlib_find_wait_for_sources\0"),
            find_get_current_sources: sym!(b"NDIlib_find_get_current_sources\0"),
            recv_create_v3: sym!(b"NDIlib_recv_create_v3\0"),
            recv_destroy: sym!(b"NDIlib_recv_destroy\0"),
            recv_capture_v3: sym!(b"NDIlib_recv_capture_v3\0"),
            recv_free_video_v2: sym!(b"NDIlib_recv_free_video_v2\0"),
            recv_free_audio_v3: sym!(b"NDIlib_recv_free_audio_v3\0"),
            send_create: sym!(b"NDIlib_send_create\0"),
            send_destroy: sym!(b"NDIlib_send_destroy\0"),
            send_send_video_v2: sym!(b"NDIlib_send_send_video_v2\0"),
            send_send_audio_v3: sym!(b"NDIlib_send_send_audio_v3\0"),
            path,
            _lib: lib,
        });
    }
    Err(MISSING.into())
}

/// the NDI library, loaded once
pub fn lib() -> Result<&'static Lib, String> {
    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(load).as_ref().map_err(|e| e.clone())
}

pub fn available() -> bool {
    lib().is_ok()
}

/// NDI sources on the network (waits up to `wait`)
pub fn find_sources(wait: Duration) -> Result<Vec<String>, String> {
    let l = lib()?;
    let create = FindCreate { show_local_sources: true, p_groups: std::ptr::null(), p_extra_ips: std::ptr::null() };
    // SAFETY: valid create struct
    let finder = unsafe { (l.find_create_v2)(&create) };
    if finder.is_null() {
        return Err("Không tạo được bộ tìm NDI".into());
    }
    let deadline = std::time::Instant::now() + wait;
    let mut names = vec![];
    while std::time::Instant::now() < deadline {
        // SAFETY: finder is valid until destroyed below
        unsafe { (l.find_wait_for_sources)(finder, 300) };
        let mut n = 0u32;
        // SAFETY: returns an array of n sources owned by the finder
        let list = unsafe { (l.find_get_current_sources)(finder, &mut n) };
        names = (0..n as usize)
            .filter_map(|i| {
                // SAFETY: i < n
                let s = unsafe { *list.add(i) };
                // SAFETY: NUL-terminated name owned by the finder
                (!s.p_ndi_name.is_null()).then(|| unsafe { CStr::from_ptr(s.p_ndi_name) }.to_string_lossy().into_owned())
            })
            .collect();
    }
    // SAFETY: created above
    unsafe { (l.find_destroy)(finder) };
    names.sort();
    Ok(names)
}

/// a picture from NDI: RGBA, or None for formats we don't read
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// interleaved stereo f32 at the source's rate
pub struct Sound {
    pub sample_rate: u32,
    pub stereo: Vec<f32>,
}

pub enum Received {
    Picture(Picture),
    Sound(Sound),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RecvStatus {
    Connecting,
    Live,
    Error(String),
}

impl RecvStatus {
    pub fn label(&self) -> String {
        match self {
            RecvStatus::Connecting => "Đang kết nối NDI…".into(),
            RecvStatus::Live => "● NDI".into(),
            RecvStatus::Error(e) => e.clone(),
        }
    }
}

/// receives one NDI source on a thread and hands pictures/sound to `on_frame`
pub struct Receiver {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<RecvStatus>>,
}

impl Receiver {
    pub fn start(name: &str, mut on_frame: impl FnMut(Received) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(RecvStatus::Connecting));
        let (s, st, name) = (stop.clone(), status.clone(), name.to_string());
        std::thread::Builder::new()
            .name("ndi-recv".into())
            .spawn(move || {
                if let Err(e) = recv_loop(&name, &s, &st, &mut on_frame) {
                    *st.lock().unwrap() = RecvStatus::Error(e);
                }
            })
            .ok();
        Self { stop, status }
    }

    pub fn status(&self) -> RecvStatus {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn recv_loop(name: &str, stop: &AtomicBool, status: &Mutex<RecvStatus>, on_frame: &mut dyn FnMut(Received)) -> Result<(), String> {
    let l = lib()?;
    let cname = CString::new(name).map_err(|e| e.to_string())?;
    let me = CString::new("Haidangshow").unwrap();
    let create = RecvCreateV3 {
        source_to_connect_to: NdiSource { p_ndi_name: cname.as_ptr(), p_url_address: std::ptr::null() },
        color_format: RECV_COLOR_RGBX_RGBA,
        bandwidth: RECV_BANDWIDTH_HIGHEST,
        allow_video_fields: false,
        p_ndi_recv_name: me.as_ptr(),
    };
    // SAFETY: valid create struct; strings live until the end of this function
    let recv = unsafe { (l.recv_create_v3)(&create) };
    if recv.is_null() {
        return Err("Không mở được nguồn NDI".into());
    }
    while !stop.load(Ordering::Relaxed) {
        let mut video = VideoFrameV2::default();
        let mut audio = AudioFrameV3::default();
        // SAFETY: recv valid; frames are freed with the matching free call
        let kind = unsafe { (l.recv_capture_v3)(recv, &mut video, &mut audio, std::ptr::null_mut(), 200) };
        match kind {
            FRAME_TYPE_VIDEO => {
                if let Some(p) = read_video(&video) {
                    *status.lock().unwrap() = RecvStatus::Live;
                    on_frame(Received::Picture(p));
                }
                // SAFETY: frame returned by capture
                unsafe { (l.recv_free_video_v2)(recv, &video) };
            }
            FRAME_TYPE_AUDIO => {
                if let Some(s) = read_audio(&audio) {
                    on_frame(Received::Sound(s));
                }
                // SAFETY: frame returned by capture
                unsafe { (l.recv_free_audio_v3)(recv, &audio) };
            }
            FRAME_TYPE_ERROR => {
                *status.lock().unwrap() = RecvStatus::Connecting;
                std::thread::sleep(Duration::from_millis(200));
            }
            _ => {}
        }
    }
    // SAFETY: created above
    unsafe { (l.recv_destroy)(recv) };
    Ok(())
}

fn read_video(v: &VideoFrameV2) -> Option<Picture> {
    if v.p_data.is_null() || v.xres <= 0 || v.yres <= 0 {
        return None;
    }
    let (w, h) = (v.xres as usize, v.yres as usize);
    let stride = if v.line_stride_in_bytes > 0 { v.line_stride_in_bytes as usize } else { w * if v.fourcc == FOURCC_UYVY { 2 } else { 4 } };
    // SAFETY: NDI gives stride*h bytes for packed formats
    let data = unsafe { std::slice::from_raw_parts(v.p_data, stride * h) };
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src = &data[y * stride..];
        let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
        match v.fourcc {
            FOURCC_RGBA | FOURCC_RGBX => {
                dst.copy_from_slice(&src[..w * 4]);
                dst.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            }
            FOURCC_BGRA | FOURCC_BGRX => {
                for (s, d) in src[..w * 4].chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                    d.copy_from_slice(&[s[2], s[1], s[0], 255]);
                }
            }
            FOURCC_UYVY => {
                for x in (0..w & !1).step_by(2) {
                    let (u, y0, v_, y1) = (src[x * 2] as f32 - 128.0, src[x * 2 + 1] as f32, src[x * 2 + 2] as f32 - 128.0, src[x * 2 + 3] as f32);
                    for (i, yy) in [(x, y0), (x + 1, y1)] {
                        let c = (yy - 16.0) * 1.164;
                        let px = [c + 1.793 * v_, c - 0.213 * u - 0.533 * v_, c + 2.112 * u];
                        dst[i * 4..i * 4 + 4].copy_from_slice(&[px[0].clamp(0.0, 255.0) as u8, px[1].clamp(0.0, 255.0) as u8, px[2].clamp(0.0, 255.0) as u8, 255]);
                    }
                }
            }
            _ => return None,
        }
    }
    Some(Picture { width: w as u32, height: h as u32, rgba })
}

fn read_audio(a: &AudioFrameV3) -> Option<Sound> {
    if a.p_data.is_null() || a.no_samples <= 0 || a.no_channels <= 0 || a.fourcc != FOURCC_FLTP {
        return None;
    }
    let n = a.no_samples as usize;
    let stride = a.channel_stride_in_bytes as usize / 4;
    let channels = a.no_channels as usize;
    // SAFETY: planar float, `channels` planes of `stride` samples
    let data = unsafe { std::slice::from_raw_parts(a.p_data as *const f32, stride * (channels - 1) + n) };
    let right = if channels > 1 { stride } else { 0 };
    let mut stereo = Vec::with_capacity(n * 2);
    for i in 0..n {
        stereo.push(data[i]);
        stereo.push(data[right + i]);
    }
    Some(Sound { sample_rate: a.sample_rate as u32, stereo })
}

/// linear resampling of interleaved stereo to `to` Hz
pub fn resample_stereo(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 {
        return input.to_vec();
    }
    let frames = input.len() / 2;
    let out_frames = (frames as u64 * to as u64 / from as u64) as usize;
    let mut out = Vec::with_capacity(out_frames * 2);
    for i in 0..out_frames {
        let pos = i as f64 * from as f64 / to as f64;
        let j = (pos as usize).min(frames.saturating_sub(1));
        let k = (j + 1).min(frames.saturating_sub(1));
        let t = (pos - j as f64) as f32;
        for c in 0..2 {
            out.push(input[j * 2 + c] * (1.0 - t) + input[k * 2 + c] * t);
        }
    }
    out
}

/// sends the program as an NDI source
pub struct Sender {
    l: &'static Lib,
    inst: Inst,
    _name: CString,
    planar: Vec<f32>,
}

// SAFETY: one sender is used from one thread at a time (moved into the output thread)
unsafe impl Send for Sender {}

impl Sender {
    pub fn new(name: &str) -> Result<Self, String> {
        let l = lib()?;
        let cname = CString::new(name).map_err(|e| e.to_string())?;
        let create = SendCreate { p_ndi_name: cname.as_ptr(), p_groups: std::ptr::null(), clock_video: true, clock_audio: false };
        // SAFETY: valid create struct
        let inst = unsafe { (l.send_create)(&create) };
        if inst.is_null() {
            return Err("Không tạo được nguồn NDI (tên trùng?)".into());
        }
        Ok(Self { l, inst, _name: cname, planar: vec![] })
    }

    /// one I420 picture (blocks to keep the frame rate when clock_video)
    pub fn send_i420(&self, data: &[u8], w: u32, h: u32, fps: u32) {
        let frame = VideoFrameV2 {
            xres: w as i32,
            yres: h as i32,
            fourcc: FOURCC_I420,
            frame_rate_n: fps as i32 * 1000,
            frame_rate_d: 1000,
            picture_aspect_ratio: w as f32 / h as f32,
            frame_format_type: FRAME_FORMAT_PROGRESSIVE,
            timecode: TIMECODE_SYNTHESIZE,
            p_data: data.as_ptr() as *mut u8,
            line_stride_in_bytes: w as i32,
            p_metadata: std::ptr::null(),
            timestamp: 0,
        };
        // SAFETY: data holds a full I420 picture for the duration of the call (synchronous send)
        unsafe { (self.l.send_send_video_v2)(self.inst, &frame) };
    }

    /// interleaved stereo f32 at 48 kHz
    pub fn send_audio(&mut self, stereo: &[f32], sample_rate: u32) {
        let n = stereo.len() / 2;
        if n == 0 {
            return;
        }
        self.planar.clear();
        self.planar.extend(stereo.iter().step_by(2));
        self.planar.extend(stereo.iter().skip(1).step_by(2));
        let frame = AudioFrameV3 {
            sample_rate: sample_rate as i32,
            no_channels: 2,
            no_samples: n as i32,
            timecode: TIMECODE_SYNTHESIZE,
            fourcc: FOURCC_FLTP,
            p_data: self.planar.as_ptr() as *mut u8,
            channel_stride_in_bytes: (n * 4) as i32,
            p_metadata: std::ptr::null(),
            timestamp: 0,
        };
        // SAFETY: planar buffer lives for the call
        unsafe { (self.l.send_send_audio_v3)(self.inst, &frame) };
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        // SAFETY: created in new
        unsafe { (self.l.send_destroy)(self.inst) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_values() {
        assert_eq!(FOURCC_UYVY, 0x5956_5955);
        assert_eq!(FOURCC_I420, 0x3032_3449);
    }

    #[test]
    fn struct_layouts_match_the_sdk() {
        // 64-bit layouts of the NDI SDK headers
        assert_eq!(std::mem::size_of::<VideoFrameV2>(), 72);
        assert_eq!(std::mem::size_of::<AudioFrameV3>(), 64);
        assert_eq!(std::mem::size_of::<RecvCreateV3>(), 40);
    }

    #[test]
    fn resample_keeps_length_ratio() {
        let input: Vec<f32> = (0..4410 * 2).map(|i| i as f32).collect();
        assert_eq!(resample_stereo(&input, 44_100, 48_000).len(), 4800 * 2);
        assert_eq!(resample_stereo(&input, 48_000, 48_000).len(), input.len());
    }

    #[test]
    fn missing_library_message() {
        // in CI/containers there is no NDI: the error must be the friendly one
        if let Err(e) = lib() {
            assert!(e.contains("NDI"));
        }
    }
}
