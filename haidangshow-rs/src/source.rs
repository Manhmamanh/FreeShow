//! Picture and sound sources. Every picture source delivers I420 (YUV 4:2:0) frames of a fixed size:
//! 1.5 bytes per pixel instead of 4 for RGBA, converted to RGB on the GPU.

use crate::audio::{Channel, CHANNELS, SAMPLE_RATE};
use crate::ffmpeg;
use crate::state::InputKind;
use crossbeam_channel::{Receiver, Sender};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    I420,
    Rgba,
    /// RGBA with premultiplied alpha (overlay graphics); un-premultiplied on the GPU
    RgbaPremul,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub data: Arc<Vec<u8>>,
    /// increases with every new frame of this source
    pub seq: u64,
}

/// scale an RGBA picture to fit into `cw`x`ch`, centred on black
pub fn fit_rgba(w: u32, h: u32, rgba: Vec<u8>, cw: u32, ch: u32) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let k = (cw as f32 / w as f32).min(ch as f32 / h as f32);
    let (nw, nh) = (((w as f32 * k).round() as u32).clamp(1, cw), ((h as f32 * k).round() as u32).clamp(1, ch));
    let scaled = if k < 1.0 { image::imageops::thumbnail(&img, nw, nh) } else { image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle) };
    let mut canvas = vec![0u8; (cw * ch * 4) as usize];
    canvas.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    let (ox, oy) = ((cw - nw) / 2, (ch - nh) / 2);
    for y in 0..nh {
        let src = &scaled.as_raw()[(y * nw * 4) as usize..][..(nw * 4) as usize];
        let start = (((oy + y) * cw + ox) * 4) as usize;
        canvas[start..start + (nw * 4) as usize].copy_from_slice(src);
    }
    Some(canvas)
}

pub fn i420_size(w: u32, h: u32) -> usize {
    (w * h + 2 * (w / 2) * (h / 2)) as usize
}

#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Frame>>,
    taps: Mutex<Vec<Sender<Frame>>>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
    frames: AtomicU64,
    /// FFmpeg process of a self-restarting source (camera) or one started in the background (video)
    process: Mutex<Option<Child>>,
    /// named pipe of that process (video sound)
    fifo: Mutex<Option<PathBuf>>,
}

/// A running source. Dropping it stops FFmpeg.
pub struct Source {
    shared: Arc<Shared>,
    child: Option<Child>,
    fifo: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
}

impl Source {
    /// latest decoded frame (cheap: the pixels are shared)
    pub fn latest(&self) -> Option<Frame> {
        self.shared.latest.lock().unwrap().clone()
    }

    /// every new frame (for ISO recording). Frames are dropped when the receiver is slow.
    pub fn tap(&self) -> Receiver<Frame> {
        let (tx, rx) = crossbeam_channel::bounded(8);
        self.shared.taps.lock().unwrap().push(tx);
        rx
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }

    pub fn frame_count(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    /// still image (decoded once)
    pub fn image(path: &Path) -> Result<Self, String> {
        let img = image::open(path).map_err(|e| format!("Không mở được ảnh: {e}"))?.to_rgba8();
        let (w, h) = img.dimensions();
        let shared = Arc::new(Shared::default());
        *shared.latest.lock().unwrap() = Some(Frame { width: w, height: h, format: PixelFormat::Rgba, data: Arc::new(img.into_raw()), seq: 1 });
        shared.frames.store(1, Ordering::Relaxed);
        Ok(Self { shared, child: None, fifo: None, width: w, height: h })
    }

    /// still image decoded on a background thread (a big screenshot, or one iCloud still has to
    /// download, must not freeze the window); larger than `max_w`x`max_h` is scaled down
    pub fn image_async(path: &Path, max_w: u32, max_h: u32) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let path = path.to_path_buf();
        let spawned = std::thread::Builder::new().name("image-load".into()).spawn(move || {
            let result = crate::files::load_picture(&path, max_w, max_h, &mut |msg| {
                if !s.stop.load(Ordering::Relaxed) {
                    *s.error.lock().unwrap() = Some(msg);
                }
            });
            match result {
                Ok(img) => {
                    let (w, h) = img.dimensions();
                    *s.latest.lock().unwrap() = Some(Frame { width: w, height: h, format: PixelFormat::Rgba, data: Arc::new(img.into_raw()), seq: 1 });
                    s.frames.store(1, Ordering::Relaxed);
                    *s.error.lock().unwrap() = None;
                }
                Err(e) => *s.error.lock().unwrap() = Some(e),
            }
        });
        if let Err(e) = spawned {
            *shared.error.lock().unwrap() = Some(e.to_string());
        }
        Self { shared, child: None, fifo: None, width: max_w, height: max_h }
    }

    /// camera, screen, video file or test pattern through FFmpeg, scaled/padded to `w`x`h`.
    /// For video files with sound, the sound goes to `audio`.
    pub fn ffmpeg(kind: InputKind, source: &str, w: u32, h: u32, fps: u32, audio: Option<Arc<Channel>>) -> Result<Self, String> {
        if kind == InputKind::Camera {
            return Self::camera(source, w, h, fps);
        }
        if kind == InputKind::Video {
            return Self::video(source, w, h, fps, audio);
        }
        let shared = Arc::new(Shared::default());
        let (child, fifo) = spawn_ffmpeg(kind, source, w, h, fps, audio, &shared)?;
        Ok(Self { shared, child: Some(child), fifo, width: w, height: h })
    }

    /// video file: opened on a background thread (checking the file's sound and waiting for iCloud
    /// must not freeze the window)
    fn video(source: &str, w: u32, h: u32, fps: u32, audio: Option<Arc<Channel>>) -> Result<Self, String> {
        ffmpeg::ffmpeg_path().ok_or("Chưa có FFmpeg")?;
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let source = source.to_string();
        std::thread::Builder::new()
            .name("video-open".into())
            .spawn(move || {
                let path = Path::new(&source);
                if path.is_file() {
                    let ready = crate::files::ensure_local(path, &mut |msg| *s.error.lock().unwrap() = Some(msg));
                    if let Err(e) = ready {
                        *s.error.lock().unwrap() = Some(e);
                        return;
                    }
                    *s.error.lock().unwrap() = None;
                }
                if s.stop.load(Ordering::Relaxed) {
                    return;
                }
                match spawn_ffmpeg(InputKind::Video, &source, w, h, fps, audio, &s) {
                    Ok((child, fifo)) => {
                        *s.process.lock().unwrap() = Some(child);
                        *s.fifo.lock().unwrap() = fifo;
                        // closed meanwhile: stop what was just started
                        if s.stop.load(Ordering::Relaxed) {
                            s.release();
                        }
                    }
                    Err(e) => *s.error.lock().unwrap() = Some(e),
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { shared, child: None, fifo: None, width: w, height: h })
    }

    /// camera through FFmpeg, kept alive by a thread: asks for the camera permission, picks a mode the
    /// camera supports when the default one is refused, reconnects when the camera comes back
    fn camera(source: &str, w: u32, h: u32, fps: u32) -> Result<Self, String> {
        ffmpeg::ffmpeg_path().ok_or("Chưa có FFmpeg")?;
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let source = source.to_string();
        std::thread::Builder::new().name("camera".into()).spawn(move || camera_loop(&source, w, h, fps, &s)).map_err(|e| e.to_string())?;
        Ok(Self { shared, child: None, fifo: None, width: w, height: h })
    }

    /// network stream (SRT, RTSP, RTMP, HLS…), reconnecting by itself; its sound goes to `audio`
    pub fn stream(url: &str, w: u32, h: u32, fps: u32, audio: Arc<Channel>) -> Result<Self, String> {
        ffmpeg::ffmpeg_path().ok_or("Chưa có FFmpeg")?;
        let shared = Arc::new(Shared::default());
        *shared.error.lock().unwrap() = Some(crate::netstream::waiting_text(url));
        let s = shared.clone();
        let url = url.to_string();
        std::thread::Builder::new().name("net-stream".into()).spawn(move || stream_loop(&url, w, h, fps, &s, audio)).map_err(|e| e.to_string())?;
        Ok(Self { shared, child: None, fifo: None, width: w, height: h })
    }

    /// picture fed from elsewhere (remote guests): frames of exactly `w`x`h` I420 go in through the pusher
    pub fn pushed(w: u32, h: u32) -> (Self, FramePusher) {
        let shared = Arc::new(Shared::default());
        (Self { shared: shared.clone(), child: None, fifo: None, width: w, height: h }, FramePusher { shared, width: w, height: h })
    }

    /// music/sound file (no picture): decoded in real time into `audio`
    pub fn audio_file(path: &str, looping: bool, audio: Arc<Channel>) -> Result<Self, String> {
        let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;
        cmd.arg("-re");
        if looping {
            cmd.args(["-stream_loop", "-1"]);
        }
        cmd.args(["-i", path, "-vn", "-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", &CHANNELS.to_string(), "pipe:1"]);
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;
        let shared = Arc::new(Shared::default());
        let stdout = child.stdout.take().unwrap();
        let s = shared.clone();
        std::thread::spawn(move || read_pcm(Ok(stdout), audio, s));
        Ok(Self { shared, child: Some(child), fifo: None, width: 0, height: 0 })
    }

    /// still running (false when a file ended or FFmpeg failed)
    pub fn is_running(&mut self) -> bool {
        match &mut self.child {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => true,
        }
    }
}

/// feeds frames into a [`Source::pushed`] source
#[derive(Clone)]
pub struct FramePusher {
    shared: Arc<Shared>,
    pub width: u32,
    pub height: u32,
}

impl FramePusher {
    pub fn push(&self, data: Vec<u8>) {
        debug_assert_eq!(data.len(), i420_size(self.width, self.height));
        let seq = self.shared.frames.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = Frame { width: self.width, height: self.height, format: PixelFormat::I420, data: Arc::new(data), seq };
        self.shared.taps.lock().unwrap().retain(|tx| !matches!(tx.try_send(frame.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
        *self.shared.latest.lock().unwrap() = Some(frame);
    }

    /// premultiplied RGBA of exactly `width`x`height` (overlay graphics)
    pub fn push_rgba_premul(&self, data: Vec<u8>) {
        debug_assert_eq!(data.len(), (self.width * self.height * 4) as usize);
        let seq = self.shared.frames.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = Frame { width: self.width, height: self.height, format: PixelFormat::RgbaPremul, data: Arc::new(data), seq };
        *self.shared.latest.lock().unwrap() = Some(frame);
    }

    /// RGBA picture of exactly `width`x`height` (document pages, web pages)
    pub fn push_rgba(&self, data: Vec<u8>) {
        debug_assert_eq!(data.len(), (self.width * self.height * 4) as usize);
        let seq = self.shared.frames.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = Frame { width: self.width, height: self.height, format: PixelFormat::Rgba, data: Arc::new(data), seq };
        self.shared.taps.lock().unwrap().retain(|tx| !matches!(tx.try_send(frame.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
        *self.shared.latest.lock().unwrap() = Some(frame);
    }

    /// RGBA picture of any size, scaled to fit (black bars) into this source's size
    pub fn push_rgba_fit(&self, w: u32, h: u32, rgba: Vec<u8>) {
        if (w, h) == (self.width, self.height) {
            return self.push_rgba(rgba);
        }
        if let Some(out) = fit_rgba(w, h, rgba, self.width, self.height) {
            self.push_rgba(out);
        }
    }

    /// black picture (guest left)
    pub fn push_black(&self) {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut data = vec![16u8; i420_size(self.width, self.height)];
        data[w * h..].fill(128);
        self.push(data);
    }

    pub fn frame_count(&self) -> u64 {
        self.shared.frames.load(Ordering::Relaxed)
    }

    /// the source was dropped
    pub fn is_stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Relaxed)
    }
}

/// raw f32le stereo 48 kHz from `reader` into `channel` until it ends (or `stop` is set)
pub fn pump_pcm<R: Read>(reader: R, channel: Arc<Channel>, stop: Arc<AtomicBool>) {
    let mut reader = reader;
    let mut bytes = vec![0u8; 4 * CHANNELS * 480];
    let mut samples = Vec::with_capacity(CHANNELS * 480);
    while !stop.load(Ordering::Relaxed) {
        if reader.read_exact(&mut bytes).is_err() {
            break;
        }
        samples.clear();
        samples.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        channel.push(&samples);
    }
}

fn read_pcm<R: Read>(reader: std::io::Result<R>, channel: Arc<Channel>, shared: Arc<Shared>) {
    let Ok(mut reader) = reader else { return };
    let mut bytes = vec![0u8; 4 * CHANNELS * 480];
    let mut samples = Vec::with_capacity(CHANNELS * 480);
    while !shared.stop.load(Ordering::Relaxed) {
        if reader.read_exact(&mut bytes).is_err() {
            break;
        }
        samples.clear();
        samples.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        channel.push(&samples);
    }
}

fn camera_loop(source: &str, w: u32, h: u32, fps: u32, s: &Arc<Shared>) {
    use crate::macos::CameraAccess;
    let set_error = |e: Option<String>| *s.error.lock().unwrap() = e;
    let mut mode: Option<Vec<String>> = None;
    let mut failures = 0u32;
    let mut asked = false;
    while !s.stop.load(Ordering::Relaxed) {
        if cfg!(target_os = "macos") {
            match crate::macos::camera_access() {
                CameraAccess::Allowed => {}
                CameraAccess::NotAsked => {
                    if !asked {
                        asked = true;
                        crate::macos::ask_camera_access();
                    }
                    set_error(Some("Đang chờ cho phép dùng Camera — bấm \"OK\" ở hộp thoại của macOS.".into()));
                    std::thread::sleep(std::time::Duration::from_millis(700));
                    continue;
                }
                CameraAccess::Denied | CameraAccess::Restricted => {
                    set_error(Some("Chưa được phép dùng Camera: Cài đặt hệ thống → Quyền riêng tư & Bảo mật → Camera → bật Haidangshow Mixer.".into()));
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    continue;
                }
            }
        }
        let Some(mut cmd) = ffmpeg::command() else { return set_error(Some("Chưa có FFmpeg".into())) };
        let input = if cfg!(target_os = "macos") { ffmpeg::camera_input_args(source, mode.as_deref(), fps) } else { ffmpeg::capture_input_args(InputKind::Camera, source, w, h, fps) };
        let filter = format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p");
        cmd.arg("-y").args(&input).args(["-map", "0:v:0", "-vf", &filter, "-f", "rawvideo", "pipe:1"]);
        let mut child = match cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
            Ok(c) => c,
            Err(e) => return set_error(Some(format!("Không chạy được FFmpeg: {e}"))),
        };
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let stderr = child.stderr.take().unwrap();
        let l = lines.clone();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                log::warn!("ffmpeg camera: {line}");
                let mut l = l.lock().unwrap();
                l.push(line);
                if l.len() > 60 {
                    l.remove(0);
                }
            }
        });
        let mut stdout = child.stdout.take().unwrap();
        *s.process.lock().unwrap() = Some(child);
        let size = i420_size(w, h);
        let mut got = 0u64;
        loop {
            let mut buf = vec![0u8; size];
            if stdout.read_exact(&mut buf).is_err() || s.stop.load(Ordering::Relaxed) {
                break;
            }
            if got == 0 {
                set_error(None);
                failures = 0;
            }
            got += 1;
            let seq = s.frames.fetch_add(1, Ordering::Relaxed) + 1;
            let frame = Frame { width: w, height: h, format: PixelFormat::I420, data: Arc::new(buf), seq };
            s.taps.lock().unwrap().retain(|tx| !matches!(tx.try_send(frame.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
            *s.latest.lock().unwrap() = Some(frame);
        }
        if let Some(mut c) = s.process.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = reader.join();
        if s.stop.load(Ordering::Relaxed) {
            break;
        }
        let lines = lines.lock().unwrap().clone();
        // the default mode was refused: use one from the camera's own list right away
        if got == 0 && mode.is_none() {
            if let Some(m) = ffmpeg::pick_camera_mode(&ffmpeg::parse_camera_modes(&lines), w, h, fps) {
                log::info!("camera {source}: using {m:?}");
                mode = Some(m);
                continue;
            }
        }
        failures += 1;
        set_error(Some(ffmpeg::camera_error(&lines)));
        // keep trying (camera busy in another app, unplugged): slower and slower, at most every 5 s
        std::thread::sleep(std::time::Duration::from_millis((500 * failures as u64).min(5000)));
    }
}

/// a network stream, opened again after every drop until the source is closed
fn stream_loop(url: &str, w: u32, h: u32, fps: u32, s: &Arc<Shared>, audio: Arc<Channel>) {
    use std::io::Write;
    let srt = crate::netstream::SrtUrl::parse(url);
    let mut seq = s.frames.load(Ordering::Relaxed);
    let mut failures = 0u64;
    // FFmpeg refuses an empty sound output: streams without sound are opened again without it
    let mut with_sound = true;
    while !s.stop.load(Ordering::Relaxed) {
        let Some(mut cmd) = ffmpeg::command() else { return };
        cmd.arg("-y");
        match &srt {
            Some(_) => {
                cmd.args(["-probesize", "1000000", "-analyzeduration", "1000000", "-f", "mpegts", "-i", "pipe:0"]);
            }
            None => {
                cmd.args(crate::netstream::ffmpeg_input_args(url));
            }
        }
        let filter = format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p");
        cmd.args(["-map", "0:v:0", "-vf", &filter, "-f", "rawvideo", "pipe:1"]);
        let fifo = if with_sound { make_fifo("stream-audio").ok() } else { None };
        if let Some(f) = &fifo {
            // "?": a stream without sound is fine
            cmd.args(["-map", "0:a:0?", "-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", &CHANNELS.to_string()]);
            cmd.arg(f);
        }
        cmd.stdin(if srt.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                *s.error.lock().unwrap() = Some(format!("Không chạy được FFmpeg: {e}"));
                return;
            }
        };
        let last_error = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let le = last_error.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    log::warn!("stream ffmpeg: {line}");
                    *le.lock().unwrap() = line;
                }
            });
        }
        if let Some(path) = fifo.clone() {
            let (channel, sh) = (audio.clone(), s.clone());
            std::thread::spawn(move || read_pcm(std::fs::File::open(&path), channel, sh));
        }
        // SRT: received here, handed to FFmpeg
        let srt_thread = match (&srt, child.stdin.take()) {
            (Some(u), Some(mut stdin)) => {
                let (u, sh) = (u.clone(), s.clone());
                Some(std::thread::spawn(move || {
                    let r = crate::netstream::srt_receive(&u, &sh.stop, || *sh.error.lock().unwrap() = Some("SRT đã kết nối, đang nhận hình…".into()), |bytes| stdin.write_all(bytes).is_ok());
                    if let Err(e) = r {
                        *sh.error.lock().unwrap() = Some(e);
                    }
                    // dropping stdin ends FFmpeg
                }))
            }
            _ => None,
        };
        let mut stdout = child.stdout.take();
        *s.process.lock().unwrap() = Some(child);
        let size = i420_size(w, h);
        let mut got = 0u64;
        if let Some(out) = stdout.as_mut() {
            loop {
                let mut buf = vec![0u8; size];
                if out.read_exact(&mut buf).is_err() || s.stop.load(Ordering::Relaxed) {
                    break;
                }
                seq += 1;
                got += 1;
                if got == 1 {
                    *s.error.lock().unwrap() = None;
                    failures = 0;
                }
                let frame = Frame { width: w, height: h, format: PixelFormat::I420, data: Arc::new(buf), seq };
                s.taps.lock().unwrap().retain(|tx| !matches!(tx.try_send(frame.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
                *s.latest.lock().unwrap() = Some(frame);
                s.frames.store(seq, Ordering::Relaxed);
            }
        }
        if let Some(mut c) = s.process.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(f) = fifo {
            let _ = std::fs::OpenOptions::new().write(true).custom_flags_nonblock().open(&f);
            let _ = std::fs::remove_file(f);
        }
        if let Some(t) = srt_thread {
            let _ = t.join();
        }
        if s.stop.load(Ordering::Relaxed) {
            break;
        }
        failures += 1;
        let why = last_error.lock().unwrap().clone();
        if why.contains("does not contain any stream") {
            with_sound = false;
            failures = 0;
            continue;
        }
        let mut err = s.error.lock().unwrap();
        if got > 0 || err.is_none() {
            *err = Some(if why.is_empty() { format!("Mất tín hiệu — {}", crate::netstream::waiting_text(url)) } else { format!("Mất tín hiệu ({}) — đang thử lại…", why.chars().take(80).collect::<String>()) });
        } else if !why.is_empty() && srt.is_none() {
            *err = Some(format!("{} — đang thử lại…", why.chars().take(90).collect::<String>()));
        }
        drop(err);
        // SRT listener: open again at once (the sender calls back); others: wait a little more each time
        let wait = if srt.as_ref().is_some_and(|u| u.listener) { 300 } else { (1000 * failures).min(5000) };
        let until = std::time::Instant::now() + std::time::Duration::from_millis(wait);
        while std::time::Instant::now() < until && !s.stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

/// FFmpeg reading `source` into `shared` (sound of video files through a named pipe into `audio`)
fn spawn_ffmpeg(kind: InputKind, source: &str, w: u32, h: u32, fps: u32, audio: Option<Arc<Channel>>, shared: &Arc<Shared>) -> Result<(Child, Option<PathBuf>), String> {
    let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;

    // -y: the named pipe already exists
    cmd.arg("-y").args(ffmpeg::capture_input_args(kind, source, w, h, fps));
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p");
    cmd.args(["-map", "0:v:0", "-vf", &filter, "-f", "rawvideo", "pipe:1"]);

    let mut fifo = None;
    if kind == InputKind::Video && audio.is_some() && has_audio_stream(source) {
        let path = make_fifo("video-audio")?;
        cmd.args(["-map", "0:a:0", "-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", &CHANNELS.to_string()]);
        cmd.arg(&path);
        fifo = Some(path);
    }

    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;

    // errors from FFmpeg (camera busy, file missing...)
    let stderr = child.stderr.take().unwrap();
    let s = shared.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            log::warn!("ffmpeg: {line}");
            *s.error.lock().unwrap() = Some(line);
        }
    });

    let mut stdout = child.stdout.take().unwrap();
    let s = shared.clone();
    let size = i420_size(w, h);
    std::thread::Builder::new()
        .name("video-decode".into())
        .spawn(move || {
            let mut seq = 0;
            loop {
                let mut buf = vec![0u8; size];
                if stdout.read_exact(&mut buf).is_err() || s.stop.load(Ordering::Relaxed) {
                    break;
                }
                seq += 1;
                let frame = Frame { width: w, height: h, format: PixelFormat::I420, data: Arc::new(buf), seq };
                s.taps.lock().unwrap().retain(|tx| !matches!(tx.try_send(frame.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
                *s.latest.lock().unwrap() = Some(frame);
                s.frames.store(seq, Ordering::Relaxed);
            }
        })
        .map_err(|e| e.to_string())?;

    if let (Some(path), Some(channel)) = (fifo.clone(), audio) {
        let s = shared.clone();
        std::thread::spawn(move || read_pcm(std::fs::File::open(&path), channel, s));
    }

    Ok((child, fifo))
}

impl Shared {
    /// stop the FFmpeg process and pipe started on a background thread
    fn release(&self) {
        if let Some(mut child) = self.process.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(fifo) = self.fifo.lock().unwrap().take() {
            let _ = std::fs::OpenOptions::new().write(true).custom_flags_nonblock().open(&fifo);
            let _ = std::fs::remove_file(fifo);
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.release();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(fifo) = self.fifo.take() {
            // release a reader still waiting for FFmpeg to open the pipe
            let _ = std::fs::OpenOptions::new().write(true).custom_flags_nonblock().open(&fifo);
            let _ = std::fs::remove_file(fifo);
        }
    }
}

trait NonBlock {
    fn custom_flags_nonblock(&mut self) -> &mut Self;
}
impl NonBlock for std::fs::OpenOptions {
    fn custom_flags_nonblock(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_NONBLOCK)
    }
}

/// named pipe in the temp folder (FFmpeg writes a second stream into it)
pub fn make_fifo(name: &str) -> Result<PathBuf, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!("haidangshow-{}-{}-{}.pipe", std::process::id(), name, COUNTER.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_file(&path);
    let c = std::ffi::CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: valid NUL-terminated path
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(format!("mkfifo: {}", std::io::Error::last_os_error()));
    }
    Ok(path)
}

/// does the media file contain sound?
pub fn has_audio_stream(path: &str) -> bool {
    let Some(mut cmd) = ffmpeg::command() else { return false };
    // "-loglevel info" so the stream list is printed
    cmd.args(["-loglevel", "info", "-i", path]);
    cmd.output().map(|o| String::from_utf8_lossy(&o.stderr).contains("Audio:")).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(mut f: impl FnMut() -> bool, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn test_pattern_delivers_i420_frames_in_real_time() {
        if ffmpeg::ffmpeg_path().is_none() {
            return;
        }
        let src = Source::ffmpeg(InputKind::TestPattern, "testsrc2", 320, 180, 25, None).unwrap();
        let tap = src.tap();
        assert!(wait_for(|| src.frame_count() >= 5, 10), "no frames: {:?}", src.error());
        let f = src.latest().unwrap();
        assert_eq!((f.width, f.height, f.format), (320, 180, PixelFormat::I420));
        assert_eq!(f.data.len(), i420_size(320, 180));
        let start = src.frame_count();
        std::thread::sleep(Duration::from_secs(1));
        let fps = src.frame_count() - start;
        assert!((20..=30).contains(&fps), "fps {fps}");
        assert!(tap.try_iter().count() > 0);
    }

    #[test]
    fn video_file_sound_goes_to_its_channel() {
        if ffmpeg::ffmpeg_path().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("hds-src-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mp4");
        let ok = std::process::Command::new(ffmpeg::ffmpeg_path().unwrap())
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=2", "-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-c:v", "libx264", "-c:a", "aac", "-shortest"])
            .arg(&file)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        assert!(has_audio_stream(file.to_str().unwrap()));

        let engine = crate::audio::Engine::start(false);
        let ch = engine.channel(1);
        let src = Source::ffmpeg(InputKind::Video, file.to_str().unwrap(), 320, 180, 25, Some(ch.clone())).unwrap();
        assert!(wait_for(|| src.frame_count() >= 10, 10), "no frames: {:?}", src.error());
        assert!(wait_for(|| ch.take_peak() > 0.05, 5), "no sound from the video file: {:?}", src.error());
        drop(src);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// a file whose content is slow to arrive (iCloud placeholder) must not block the caller: the
    /// source says it is waiting, then shows the picture once the bytes come
    #[test]
    fn slow_image_files_load_in_the_background() {
        // a named pipe blocks readers until someone writes, like a file iCloud is still downloading
        let pipe = make_fifo("slow.png").unwrap();
        let start = Instant::now();
        let src = Source::image_async(&pipe, 1920, 1080);
        assert!(start.elapsed() < Duration::from_millis(100), "blocked {:?}", start.elapsed());
        assert!(wait_for(|| src.error().is_some_and(|e| e.contains("iCloud")), 6), "no waiting message: {:?}", src.error());
        assert!(src.latest().is_none());
        // the download finishes: a 6K screenshot arrives
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(6016, 3384, image::Rgba([40, 80, 120, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let p = pipe.clone();
        std::thread::spawn(move || std::fs::write(p, png).unwrap());
        assert!(wait_for(|| src.latest().is_some(), 20), "picture never came: {:?}", src.error());
        let f = src.latest().unwrap();
        // scaled to fit 1920x1080, aspect kept; waiting message gone
        assert_eq!((f.width, f.height), (1920, 1080));
        assert_eq!(src.error(), None);
        let _ = std::fs::remove_file(pipe);
    }

    #[test]
    fn missing_image_reports_clearly() {
        let src = Source::image_async(Path::new("/nonexistent/Ảnh.png"), 1920, 1080);
        assert!(wait_for(|| src.error().is_some(), 5));
        assert!(src.error().unwrap().contains("Không thấy file"), "{:?}", src.error());
    }

    /// opening a video must not wait for FFmpeg to look into the file
    /// network inputs end to end: SRT (built-in receiver) and UDP (FFmpeg), picture and sound,
    /// and the SRT listener takes a second connection after the first sender stopped
    #[test]
    #[ignore]
    fn live_network_streams_deliver_picture_and_sound() {
        let Some(ff) = ffmpeg::ffmpeg_path() else { return };
        let send = |to: &str, secs: &str| {
            std::process::Command::new(&ff)
                .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", secs, "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-f", "mpegts", to])
                .spawn()
                .unwrap()
        };
        for (listen, to) in [("srt://0.0.0.0:9131?mode=listener", "srt://127.0.0.1:9131?mode=caller"), ("udp://127.0.0.1:9132", "udp://127.0.0.1:9132?pkt_size=1316")] {
            let engine = crate::audio::Engine::start(false);
            let ch = engine.channel(1);
            let tap = ch.tap();
            let src = Source::stream(listen, 160, 90, 25, ch.clone()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(800));
            let mut tx = send(to, "3");
            assert!(wait_for(|| src.frame_count() > 10, 12), "{listen}: frames {} err {:?}", src.frame_count(), src.error());
            let sound: f32 = tap.try_iter().flat_map(|b| b.iter().copied().collect::<Vec<_>>()).fold(0.0, |m, v| m.max(v.abs()));
            assert!(sound > 0.05, "{listen}: sound {sound}");
            let _ = tx.wait();
            if listen.starts_with("udp") {
                // a stream without sound (most IP cameras) still gives pictures
                let before = src.frame_count();
                let mut tx = std::process::Command::new(&ff)
                    .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25", "-t", "5", "-c:v", "libx264", "-preset", "ultrafast", "-f", "mpegts", to])
                    .spawn()
                    .unwrap();
                assert!(wait_for(|| src.frame_count() > before + 10, 20), "no-sound stream: err {:?}", src.error());
                let _ = tx.wait();
            }
            if listen.starts_with("srt") {
                // the sender stopped; a new one connects again
                let before = src.frame_count();
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let mut tx = send(to, "2");
                assert!(wait_for(|| src.frame_count() > before + 10, 15), "srt reconnect: err {:?}", src.error());
                let _ = tx.wait();
            }
        }
    }

    #[test]
    fn video_opens_without_blocking() {
        if ffmpeg::ffmpeg_path().is_none() {
            return;
        }
        let pipe = make_fifo("slow.mp4").unwrap();
        let start = Instant::now();
        let src = Source::ffmpeg(InputKind::Video, &pipe.to_string_lossy(), 320, 180, 25, Some(Arc::new(Channel::new()))).unwrap();
        assert!(start.elapsed() < Duration::from_millis(100), "blocked {:?}", start.elapsed());
        drop(src);
        // release the reader thread still waiting on the pipe
        let _ = std::fs::OpenOptions::new().write(true).custom_flags_nonblock().open(&pipe);
        let _ = std::fs::remove_file(pipe);
    }

    #[test]
    fn images_are_rgba() {
        let dir = std::env::temp_dir().join(format!("hds-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255])).save(&file).unwrap();
        let src = Source::image(&file).unwrap();
        let f = src.latest().unwrap();
        assert_eq!((f.width, f.height, f.format, f.data.len()), (4, 2, PixelFormat::Rgba, 32));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_camera_reports_and_retries() {
        if ffmpeg::ffmpeg_path().is_none() {
            return;
        }
        let src = Source::ffmpeg(InputKind::Camera, "/dev/video-missing", 320, 180, 25, None).unwrap();
        assert!(wait_for(|| src.error().is_some(), 10), "no error");
        assert!(src.error().unwrap().to_lowercase().contains("camera"), "{:?}", src.error());
        drop(src);
    }

}
