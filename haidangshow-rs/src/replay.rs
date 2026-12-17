//! Instant replay: each recorded camera is squeezed to MJPEG by FFmpeg into a RAM ring buffer
//! (the last N seconds); a player decodes a stretch of it at 25…100 % speed into a source.

use crate::source::{Frame, FramePusher, PixelFormat};
use crossbeam_channel::Receiver;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// widest picture kept (replays are shown full screen, 720p is plenty and keeps RAM low)
const MAX_W: u32 = 1280;

pub type Jpeg = Arc<Vec<u8>>;

/// the last seconds of one camera
#[derive(Default)]
pub struct Buffer {
    frames: Mutex<VecDeque<(Instant, Jpeg)>>,
}

impl Buffer {
    fn add(&self, at: Instant, jpg: Vec<u8>, keep: Duration) {
        let mut f = self.frames.lock().unwrap();
        f.push_back((at, Arc::new(jpg)));
        while f.front().is_some_and(|(t, _)| at.duration_since(*t) > keep) {
            f.pop_front();
        }
    }

    /// seconds held and bytes used
    pub fn stats(&self) -> (f32, usize) {
        let f = self.frames.lock().unwrap();
        let secs = match (f.front(), f.back()) {
            (Some((a, _)), Some((b, _))) => b.duration_since(*a).as_secs_f32(),
            _ => 0.0,
        };
        (secs, f.iter().map(|(_, j)| j.len()).sum())
    }

    /// pictures between `from` and `to`, with their offset from the first
    pub fn clip(&self, from: Instant, to: Instant) -> Vec<(Duration, Jpeg)> {
        let f = self.frames.lock().unwrap();
        let picked: Vec<&(Instant, Jpeg)> = f.iter().filter(|(t, _)| *t >= from && *t <= to).collect();
        let Some(first) = picked.first().map(|(t, _)| *t) else { return vec![] };
        picked.into_iter().map(|(t, j)| (t.duration_since(first), j.clone())).collect()
    }
}

/// split an MJPEG byte stream into whole JPEG pictures (SOI … EOI)
#[derive(Default)]
struct Splitter {
    buf: Vec<u8>,
}

impl Splitter {
    fn feed(&mut self, data: &[u8], mut out: impl FnMut(Vec<u8>)) {
        self.buf.extend_from_slice(data);
        loop {
            let Some(start) = self.buf.windows(2).position(|w| w == [0xFF, 0xD8]) else {
                // keep a trailing 0xFF: the 0xD8 of the next picture may come in the next read
                let keep = usize::from(self.buf.last() == Some(&0xFF));
                let n = self.buf.len() - keep;
                self.buf.drain(..n);
                return;
            };
            if start > 0 {
                self.buf.drain(..start);
            }
            // 0xFF in the picture data is always followed by 0x00 (byte stuffing), so the first EOI ends it
            let Some(end) = self.buf[2..].windows(2).position(|w| w == [0xFF, 0xD9]) else { return };
            let end = end + 2 + 2;
            out(self.buf.drain(..end).collect());
        }
    }
}

/// records one camera into its buffer
pub struct Recorder {
    pub buffer: Arc<Buffer>,
    stop: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Recorder {
    pub fn start(frames: Receiver<Frame>, keep_secs: f32, fps: u32) -> Self {
        let buffer = Arc::new(Buffer::default());
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let (b, s, e, c) = (buffer.clone(), stop.clone(), error.clone(), child.clone());
        let keep = Duration::from_secs_f32(keep_secs.clamp(3.0, 120.0));
        let fps = fps.clamp(10, 60);
        let _ = std::thread::Builder::new().name("replay-rec".into()).spawn(move || record_loop(frames, keep, fps, b, s, e, c));
        Self { buffer, stop, error, child }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record_loop(frames: Receiver<Frame>, keep: Duration, fps: u32, buffer: Arc<Buffer>, stop: Arc<AtomicBool>, error: Arc<Mutex<Option<String>>>, child: Arc<Mutex<Option<Child>>>) {
    let gap = Duration::from_secs_f64(1.0 / fps as f64);
    let mut last: Option<Instant> = None;
    let mut shape: Option<(u32, u32, PixelFormat)> = None;
    let mut stdin: Option<std::process::ChildStdin> = None;
    while !stop.load(Ordering::Relaxed) {
        let Ok(frame) = frames.recv_timeout(Duration::from_millis(200)) else { continue };
        let now = Instant::now();
        if last.is_some_and(|l| now.duration_since(l) < gap.mul_f32(0.9)) {
            continue;
        }
        last = Some(now);
        let this = (frame.width, frame.height, frame.format);
        if shape != Some(this) || stdin.is_none() {
            stdin = None;
            if let Some(mut c) = child.lock().unwrap().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            shape = Some(this);
            match spawn_encoder(this, fps, buffer.clone(), keep) {
                Ok((c, i)) => {
                    *child.lock().unwrap() = Some(c);
                    stdin = Some(i);
                    *error.lock().unwrap() = None;
                }
                Err(e) => {
                    *error.lock().unwrap() = Some(e);
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }
        }
        if let Some(i) = stdin.as_mut() {
            if i.write_all(&frame.data).is_err() {
                stdin = None;
            }
        }
    }
}

fn spawn_encoder((w, h, format): (u32, u32, PixelFormat), fps: u32, buffer: Arc<Buffer>, keep: Duration) -> Result<(Child, std::process::ChildStdin), String> {
    let mut cmd = crate::ffmpeg::command().ok_or("Chưa có FFmpeg")?;
    let pix = match format {
        PixelFormat::I420 => "yuv420p",
        PixelFormat::Rgba | PixelFormat::RgbaPremul => "rgba",
    };
    cmd.args(["-f", "rawvideo", "-pix_fmt", pix, "-s", &format!("{w}x{h}"), "-r", &fps.to_string(), "-i", "pipe:0"]);
    if w > MAX_W {
        cmd.args(["-vf", &format!("scale={MAX_W}:-2")]);
    }
    cmd.args(["-f", "mjpeg", "-q:v", "5", "-pix_fmt", "yuvj420p", "pipe:1"]);
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    std::thread::Builder::new()
        .name("replay-jpeg".into())
        .spawn(move || {
            let mut split = Splitter::default();
            let mut chunk = vec![0u8; 256 * 1024];
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                split.feed(&chunk[..n], |jpg| buffer.add(Instant::now(), jpg, keep));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((child, stdin))
}

/// plays a clip into a pushed source
pub struct Player {
    stop: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    done: Arc<AtomicBool>,
    pub length: Duration,
    pub speed: f32,
}

impl Player {
    pub fn play(clip: Vec<(Duration, Jpeg)>, speed: f32, pusher: FramePusher) -> Self {
        let speed = speed.clamp(0.1, 1.0);
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU32::new(0));
        let done = Arc::new(AtomicBool::new(clip.is_empty()));
        let length = clip.last().map(|(o, _)| *o).unwrap_or_default();
        let (s, p, d) = (stop.clone(), progress.clone(), done.clone());
        let _ = std::thread::Builder::new().name("replay-play".into()).spawn(move || {
            let start = Instant::now();
            let n = clip.len();
            for (i, (offset, jpg)) in clip.iter().enumerate() {
                if s.load(Ordering::Relaxed) {
                    break;
                }
                let due = start + offset.div_f32(speed);
                let now = Instant::now();
                if due > now {
                    std::thread::sleep(due - now);
                }
                // running late: skip pictures (the last one is always shown)
                let next_due = clip.get(i + 1).map(|(o, _)| start + o.div_f32(speed));
                if i + 1 < n && next_due.is_some_and(|t| Instant::now() > t) {
                    continue;
                }
                if let Ok(img) = image::load_from_memory_with_format(jpg, image::ImageFormat::Jpeg) {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    pusher.push_rgba_fit(w, h, rgba.into_raw());
                }
                p.store((((i + 1) as f32 / n as f32) * 1000.0) as u32, Ordering::Relaxed);
            }
            d.store(true, Ordering::Relaxed);
        });
        Self { stop, progress, done, length, speed }
    }

    /// 0..1
    pub fn progress(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{i420_size, Source};

    #[test]
    fn splits_a_jpeg_stream() {
        let a = vec![0xFF, 0xD8, 1, 2, 0xFF, 0x00, 3, 0xFF, 0xD9];
        let b = vec![0xFF, 0xD8, 9, 0xFF, 0xD9];
        let mut s = Splitter::default();
        let mut got = vec![];
        let mut stream = vec![7, 7];
        stream.extend(&a);
        stream.extend(&b);
        for chunk in stream.chunks(3) {
            s.feed(chunk, |j| got.push(j));
        }
        assert_eq!(got, vec![a, b]);
    }

    #[test]
    fn clip_offsets() {
        let b = Buffer::default();
        let t0 = Instant::now();
        let keep = Duration::from_secs(2);
        for i in 0..10 {
            b.add(t0 + Duration::from_millis(i * 500), vec![i as u8], keep);
        }
        // only the last 2 s are kept
        let (secs, _) = b.stats();
        assert!(secs <= 2.0 + 1e-3, "{secs}");
        let c = b.clip(t0 + Duration::from_millis(3500), t0 + Duration::from_millis(4500));
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].0, Duration::ZERO);
        assert_eq!(c[2].0, Duration::from_millis(1000));
        assert_eq!(*c[1].1, vec![8]);
    }

    #[test]
    fn records_and_plays_back_slowly() {
        if crate::ffmpeg::command().is_none() {
            return;
        }
        let _turn = crate::ffmpeg::encoder_test_lock();
        let (w, h) = (320, 180);
        let (src, pusher) = Source::pushed(w, h);
        let rec = Recorder::start(src.tap(), 10.0, 25);
        // 1 s of frames getting brighter
        for i in 0..25u32 {
            let mut f = vec![128u8; i420_size(w, h)];
            f[..(w * h) as usize].fill((i * 9) as u8);
            pusher.push(f);
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_millis(600));
        let (secs, bytes) = rec.buffer.stats();
        assert!(secs > 0.6 && bytes > 1000, "buffer {secs} s {bytes} B, error {:?}", rec.error.lock().unwrap());
        let clip = rec.buffer.clip(Instant::now() - Duration::from_secs(5), Instant::now());
        assert!(clip.len() >= 15, "{} pictures", clip.len());
        // half speed: the clip takes about twice as long
        let (out, out_pusher) = Source::pushed(640, 360);
        let started = Instant::now();
        let player = Player::play(clip, 0.5, out_pusher);
        while !player.done() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let took = started.elapsed().as_secs_f32();
        let length = player.length.as_secs_f32();
        assert!(took > length * 1.7, "took {took} s for {length} s");
        assert!(out.frame_count() > 10);
        let f = out.latest().unwrap();
        assert_eq!((f.width, f.height), (640, 360));
        assert!(player.progress() > 0.99);
    }
}
