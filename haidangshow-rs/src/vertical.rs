//! Vertical 9:16 copy of a landscape program, recorded and/or streamed at the same time as the
//! main output (TikTok, Reels, Shorts). A strip of the program is cut out here (so the operator
//! can slide it left / right while live) and scaled to 1080x1920 by FFmpeg.

use crate::audio::Block;
use crate::gpu::FrameSlot;
use crate::recorder::{Progress, Recorder};
use crate::stream::{encoder_args, tee_spec, Output, Platform, Target};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use crossbeam_channel::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerticalSettings {
    /// where the 9:16 strip sits: 0 = left edge, 0.5 = centre, 1 = right edge
    pub position: f32,
    /// start the vertical recording together with REC
    pub with_rec: bool,
    /// where the vertical stream goes (key stays on this machine)
    pub target: Target,
    pub kbps: u32,
}

impl Default for VerticalSettings {
    fn default() -> Self {
        Self { position: 0.5, with_rec: false, target: Target { enabled: true, ..Target::of(Platform::TikTok) }, kbps: 4500 }
    }
}

/// width of the 9:16 strip cut from a w x h program (even), None when the program is not wider
pub fn strip_width(w: u32, h: u32) -> Option<u32> {
    let cw = ((h as u64 * 9 / 16) as u32) & !1;
    (w > cw && cw >= 2).then_some(cw)
}

/// size of the vertical output for a program `h` pixels high
pub fn out_size(h: u32) -> (u32, u32) {
    if h >= 1080 {
        (1080, 1920)
    } else {
        (720, 1280)
    }
}

/// left edge of the strip (even, so the chroma planes line up)
pub fn strip_x(w: u32, cw: u32, position: f32) -> u32 {
    (((w - cw) as f32 * position.clamp(0.0, 1.0)).round() as u32).min(w - cw) & !1
}

/// cut columns x..x+cw out of an I420 picture of w x h
pub fn crop_i420(src: &[u8], w: u32, h: u32, cw: u32, x: u32) -> Vec<u8> {
    let (w, h, cw, x) = (w as usize, h as usize, cw as usize, x as usize);
    let mut out = Vec::with_capacity(cw * h + 2 * (cw / 2) * (h / 2));
    for row in 0..h {
        out.extend_from_slice(&src[row * w + x..row * w + x + cw]);
    }
    let (cw2, w2, h2, x2) = (cw / 2, w / 2, h / 2, x / 2);
    for plane in 0..2 {
        let base = w * h + plane * w2 * h2;
        for row in 0..h2 {
            let s = base + row * w2 + x2;
            out.extend_from_slice(&src[s..s + cw2]);
        }
    }
    out
}

/// takes program frames from `tap`, cuts the strip and hands it to the encoders
pub struct Cropper {
    pub tap: FrameSlot,
    sinks: Arc<Mutex<Vec<FrameSlot>>>,
    position: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub src: (u32, u32),
    pub strip: (u32, u32),
}

impl Cropper {
    pub fn start(w: u32, h: u32, fps: u32, position: f32) -> Result<Self, String> {
        let cw = strip_width(w, h).ok_or("Program đang là khung dọc / vuông — không cần cắt bản dọc")?;
        let tap: FrameSlot = Arc::default();
        let sinks: Arc<Mutex<Vec<FrameSlot>>> = Arc::default();
        let pos = Arc::new(AtomicU32::new(position.to_bits()));
        let stop = Arc::new(AtomicBool::new(false));
        let (t, sk, p, st) = (tap.clone(), sinks.clone(), pos.clone(), stop.clone());
        let period = Duration::from_secs_f64(1.0 / fps.clamp(10, 60) as f64);
        let size = crate::source::i420_size(w, h);
        let thread = std::thread::Builder::new()
            .name("vertical-crop".into())
            .spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    let frame = t.lock().unwrap().take();
                    match frame {
                        Some(f) if f.len() >= size => {
                            let x = strip_x(w, cw, f32::from_bits(p.load(Ordering::Relaxed)));
                            let cut = Arc::new(crop_i420(&f, w, h, cw, x));
                            for s in sk.lock().unwrap().iter() {
                                *s.lock().unwrap() = Some(cut.clone());
                            }
                        }
                        _ => std::thread::sleep(period / 3),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { tap, sinks, position: pos, stop, thread: Some(thread), src: (w, h), strip: (cw, h) })
    }

    pub fn set_position(&self, p: f32) {
        self.position.store(p.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn add_sink(&self, slot: FrameSlot) {
        self.sinks.lock().unwrap().push(slot);
    }

    pub fn remove_sink(&self, slot: &FrameSlot) {
        self.sinks.lock().unwrap().retain(|s| !Arc::ptr_eq(s, slot));
    }

    pub fn idle(&self) -> bool {
        self.sinks.lock().unwrap().is_empty()
    }
}

impl Drop for Cropper {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// scale filter from the strip to the output size
fn scale(strip: (u32, u32)) -> String {
    let (ow, oh) = out_size(strip.1);
    format!("scale={ow}:{oh}:flags=bicubic")
}

/// FFmpeg arguments after the inputs, for the vertical stream
pub fn stream_args(url: &str, strip: (u32, u32), kbps: u32, fps: u32) -> Vec<String> {
    let mut a = vec!["-vf".to_string(), scale(strip)];
    a.extend(encoder_args(kbps.clamp(1000, 12000), fps));
    a.extend(["-flags", "+global_header", "-max_muxing_queue_size", "1024", "-f", "tee"].map(String::from));
    a.push(tee_spec(&[Output { name: "dọc".into(), url: url.to_string(), mpegts: false }]));
    a
}

/// a vertical recording to a file
pub fn start_recording(path: std::path::PathBuf, strip: (u32, u32), fps: u32, kbps: u32, audio: Option<Receiver<Block>>) -> Result<Recorder, String> {
    let cfg = crate::recorder::RecordConfig { path, width: strip.0, height: strip.1, fps, video_bitrate_kbps: kbps, vf: Some(scale(strip)) };
    Recorder::start(cfg, audio)
}

/// the vertical livestream
pub struct VerticalLive {
    pub rec: Recorder,
    pub progress: Arc<Mutex<Progress>>,
    pub started: Instant,
    pub name: String,
}

impl VerticalLive {
    pub fn start(s: &VerticalSettings, strip: (u32, u32), fps: u32, audio: Option<Receiver<Block>>) -> Result<Self, String> {
        let url = s.target.url()?;
        let progress = Arc::new(Mutex::new(Progress::default()));
        let secrets = vec![s.target.key.trim().to_string()];
        let rec = Recorder::start_live(strip.0, strip.1, fps, 128, stream_args(&url, strip, s.kbps, fps), progress.clone(), secrets, audio)?;
        Ok(Self { rec, progress, started: Instant::now(), name: s.target.platform.label().to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_is_nine_by_sixteen_and_slides() {
        assert_eq!(strip_width(1920, 1080), Some(606));
        assert_eq!(strip_width(1280, 720), Some(404));
        assert_eq!(strip_width(1080, 1920), None);
        assert_eq!(strip_x(1920, 606, 0.0), 0);
        assert_eq!(strip_x(1920, 606, 1.0), 1314);
        assert_eq!(strip_x(1920, 606, 0.5), 656);
        assert_eq!(out_size(1080), (1080, 1920));
        assert_eq!(out_size(720), (720, 1280));
    }

    #[test]
    fn crops_all_three_planes() {
        // 8x4 picture: Y = column number, U = 100 + column, V = 200 + column
        let (w, h) = (8u32, 4u32);
        let mut src = vec![];
        for _ in 0..h {
            src.extend((0..w).map(|c| c as u8));
        }
        for base in [100u8, 200] {
            for _ in 0..h / 2 {
                src.extend((0..w / 2).map(|c| base + c as u8));
            }
        }
        let out = crop_i420(&src, w, h, 4, 2);
        assert_eq!(out.len(), crate::source::i420_size(4, 4));
        assert_eq!(&out[..4], &[2, 3, 4, 5]);
        assert_eq!(&out[16..18], &[101, 102]);
        assert_eq!(&out[20..22], &[201, 202]);
    }

    #[test]
    fn stream_goes_to_one_rtmp_destination() {
        let a = stream_args("rtmp://live/app/KEY", (606, 1080), 4500, 30);
        assert_eq!(a[1], "scale=1080:1920:flags=bicubic");
        assert!(a.last().unwrap().ends_with("rtmp://live/app/KEY"));
        assert!(a.iter().any(|x| x == "4500k"));
    }

    /// end to end: a 16:9 picture in, a 1080x1920 mp4 out
    #[test]
    fn records_a_vertical_file() {
        if crate::ffmpeg::command().is_none() {
            return;
        }
        let _turn = crate::ffmpeg::encoder_test_lock();
        let dir = std::env::temp_dir().join(format!("hds-vert-{}", std::process::id()));
        let path = dir.join("v.mp4");
        let (w, h) = (1280u32, 720u32);
        let crop = Cropper::start(w, h, 30, 0.25).unwrap();
        let rec = start_recording(path.clone(), crop.strip, 30, 2000, None).unwrap();
        crop.add_sink(rec.frame_slot());
        let frame = Arc::new(vec![128u8; crate::source::i420_size(w, h)]);
        // 2 s of pictures: a slow (virtual machine) encoder can hold its first packets a while
        for _ in 0..60 {
            *crop.tap.lock().unwrap() = Some(frame.clone());
            std::thread::sleep(Duration::from_millis(33));
        }
        crop.remove_sink(&rec.frame_slot());
        assert!(crop.idle());
        let out = rec.stop().unwrap();
        let probe = crate::ffmpeg::command().unwrap().args(["-loglevel", "info", "-i"]).arg(&out).output().unwrap();
        let info = String::from_utf8_lossy(&probe.stderr);
        assert!(info.contains("720x1280"), "{info}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
