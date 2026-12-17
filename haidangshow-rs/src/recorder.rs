//! MP4 recording through FFmpeg: program (REC) and per-camera ISO files.
//!
//! Video is written at a constant frame rate driven by the wall clock (the newest frame is repeated when
//! no new one arrived), and audio comes from the wall-clock paced audio engine, so the file is exactly as
//! long as the time recorded and picture and sound stay in sync.

use crate::audio::Block;
use crate::ffmpeg;
use crate::source::{i420_size, make_fifo};
use crossbeam_channel::Receiver;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct RecordConfig {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate_kbps: u32,
    /// FFmpeg video filter (the vertical copy scales its strip up)
    pub vf: Option<String>,
}

/// live encoder figures (from FFmpeg -progress)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// output bitrate of one copy, kbit/s
    pub kbps: f32,
    /// 1.0 = real time; below ~0.95 the machine or the network cannot keep up
    pub speed: f32,
    pub frames: u64,
    pub dropped: u64,
    /// outputs that failed (tee): "#1 …"
    pub failed: Vec<String>,
}

/// how one FFmpeg process is fed and ended
struct Spawn {
    width: u32,
    height: u32,
    fps: u32,
    audio_kbps: u32,
    /// everything after the inputs: encoders, muxer, destination
    output: Vec<String>,
    path: PathBuf,
    /// live: parse -progress, hide these secrets in messages, give up stopping sooner
    live: Option<(Arc<Mutex<Progress>>, Vec<String>)>,
}

pub struct Recorder {
    latest: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
    stop: Arc<AtomicBool>,
    frames_written: Arc<AtomicU64>,
    video_thread: Option<JoinHandle<()>>,
    audio_thread: Option<JoinHandle<()>>,
    child: Option<Child>,
    fifo: Option<PathBuf>,
    started: Instant,
    pub path: PathBuf,
    error: Arc<Mutex<Option<String>>>,
    stop_wait: Duration,
}

/// hide stream keys in what is shown or logged
pub fn mask(line: &str, secrets: &[String]) -> String {
    let mut l = line.to_string();
    for s in secrets.iter().filter(|s| s.len() >= 4) {
        l = l.replace(s.as_str(), "••••");
    }
    l
}

fn black_i420(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![16u8; i420_size(w, h)];
    for b in v[(w * h) as usize..].iter_mut() {
        *b = 128;
    }
    v
}

pub(crate) fn video_encoder_args(bitrate_kbps: u32, fps: u32) -> Vec<String> {
    let b = format!("{bitrate_kbps}k");
    let gop = (fps * 2).to_string();
    if cfg!(target_os = "macos") {
        // Apple hardware encoder: almost no CPU. Apple's software encoder takes over when no
        // hardware session can be had (all in use by REC + ISO + vertical + live, a virtual
        // machine): without it the recording fails with "cannot create compression session"
        ["-c:v", "h264_videotoolbox", "-realtime", "1", "-allow_sw", "1", "-b:v", &b, "-g", &gop].iter().map(|s| s.to_string()).collect()
    } else {
        ["-c:v", "libx264", "-preset", "veryfast", "-b:v", &b, "-g", &gop].iter().map(|s| s.to_string()).collect()
    }
}

impl Recorder {
    /// start recording; frames are given with `push_frame` (I420, config size), audio from `audio`
    pub fn start(cfg: RecordConfig, audio: Option<Receiver<Block>>) -> Result<Self, String> {
        if let Some(dir) = cfg.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Không tạo được thư mục ghi: {e}"))?;
        }
        let mut output = cfg.vf.iter().flat_map(|f| ["-vf".to_string(), f.clone()]).collect::<Vec<_>>();
        output.extend(video_encoder_args(cfg.video_bitrate_kbps, cfg.fps));
        output.extend(["-pix_fmt", "yuv420p", "-movflags", "+faststart"].map(String::from));
        output.push(cfg.path.to_string_lossy().into_owned());
        Self::spawn(Spawn { width: cfg.width, height: cfg.height, fps: cfg.fps, audio_kbps: 192, output, path: cfg.path, live: None }, audio)
    }

    /// live encoder: same feeding as a recording, `output` = encoder + muxer arguments
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_live(width: u32, height: u32, fps: u32, audio_kbps: u32, output: Vec<String>, progress: Arc<Mutex<Progress>>, secrets: Vec<String>, audio: Option<Receiver<Block>>) -> Result<Self, String> {
        Self::spawn(Spawn { width, height, fps, audio_kbps, output, path: PathBuf::from("live"), live: Some((progress, secrets)) }, audio)
    }

    fn spawn(sp: Spawn, audio: Option<Receiver<Block>>) -> Result<Self, String> {
        let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;
        let (w, h, fps) = (sp.width, sp.height, sp.fps);
        cmd.args(["-y", "-thread_queue_size", "512", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", &format!("{w}x{h}"), "-r", &fps.to_string(), "-i", "pipe:0"]);
        let fifo = if audio.is_some() {
            let path = make_fifo("rec-audio")?;
            cmd.args(["-thread_queue_size", "1024", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i"]).arg(&path);
            Some(path)
        } else {
            None
        };
        cmd.args(["-map", "0:v"]);
        if fifo.is_some() {
            cmd.args(["-map", "1:a", "-c:a", "aac", "-b:a", &format!("{}k", sp.audio_kbps), "-ar", "48000"]);
        }
        if sp.live.is_some() {
            cmd.args(["-progress", "pipe:1", "-stats_period", "1"]);
        }
        cmd.args(&sp.output);

        let live = sp.live.is_some();
        let mut child = cmd.stdin(Stdio::piped()).stdout(if live { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::piped()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;
        let error = Arc::new(Mutex::new(None));
        let secrets = sp.live.as_ref().map(|l| l.1.clone()).unwrap_or_default();
        {
            let stderr = child.stderr.take().unwrap();
            let error = error.clone();
            let progress = sp.live.as_ref().map(|l| l.0.clone());
            let secrets = secrets.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                    let line = mask(&line, &secrets);
                    log::warn!("ffmpeg {}: {line}", if live { "live" } else { "rec" });
                    if let (Some(p), Some(i)) = (&progress, line.find("Slave muxer #")) {
                        let mut p = p.lock().unwrap();
                        if p.failed.len() < 8 {
                            p.failed.push(line[i + 12..].to_string());
                        }
                    }
                    *error.lock().unwrap() = Some(line);
                }
            });
        }
        if let (Some(stdout), Some((progress, _))) = (child.stdout.take(), &sp.live) {
            let progress = progress.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                    let Some((k, v)) = line.split_once('=') else { continue };
                    let mut p = progress.lock().unwrap();
                    match k {
                        "bitrate" => p.kbps = v.trim().trim_end_matches("kbits/s").trim().parse().unwrap_or(p.kbps),
                        "speed" => p.speed = v.trim().trim_end_matches('x').trim().parse().unwrap_or(p.speed),
                        "frame" => p.frames = v.trim().parse().unwrap_or(p.frames),
                        "drop_frames" => p.dropped = v.trim().parse().unwrap_or(p.dropped),
                        _ => {}
                    }
                }
            });
        }
        let cfg_path = sp.path;
        let latest: Arc<Mutex<Option<Arc<Vec<u8>>>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let frames_written = Arc::new(AtomicU64::new(0));
        let started = Instant::now();

        let video_thread = {
            let mut stdin = child.stdin.take().unwrap();
            let (latest, stop, frames_written) = (latest.clone(), stop.clone(), frames_written.clone());
            let black = Arc::new(black_i420(w, h));
            let size = i420_size(w, h);
            std::thread::Builder::new()
                .name("rec-video".into())
                .spawn(move || {
                    let frame_time = Duration::from_secs_f64(1.0 / fps as f64);
                    let mut k: u32 = 0;
                    while !stop.load(Ordering::Relaxed) {
                        let due = started + frame_time * k;
                        let now = Instant::now();
                        if due > now {
                            std::thread::sleep(due - now);
                            continue;
                        }
                        let frame = latest.lock().unwrap().clone().filter(|f| f.len() == size).unwrap_or_else(|| black.clone());
                        if stdin.write_all(&frame).is_err() {
                            break;
                        }
                        k += 1;
                        frames_written.store(k as u64, Ordering::Relaxed);
                    }
                    // dropping stdin = end of video for FFmpeg
                })
                .map_err(|e| e.to_string())?
        };

        let audio_thread = match (audio, fifo.clone()) {
            (Some(rx), Some(path)) => {
                let stop = stop.clone();
                Some(
                    std::thread::Builder::new()
                        .name("rec-audio".into())
                        .spawn(move || {
                            // blocks until FFmpeg opens the pipe
                            let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(&path) else { return };
                            let mut bytes = Vec::with_capacity(4096 * 4);
                            loop {
                                let block = match rx.recv_timeout(Duration::from_millis(50)) {
                                    Ok(b) => b,
                                    Err(crossbeam_channel::RecvTimeoutError::Timeout) if !stop.load(Ordering::Relaxed) => continue,
                                    _ => break,
                                };
                                bytes.clear();
                                for s in block.iter() {
                                    bytes.extend_from_slice(&s.to_le_bytes());
                                }
                                if file.write_all(&bytes).is_err() {
                                    break;
                                }
                                if stop.load(Ordering::Relaxed) && rx.is_empty() {
                                    break;
                                }
                            }
                        })
                        .map_err(|e| e.to_string())?,
                )
            }
            _ => None,
        };

        let stop_wait = Duration::from_secs(if live { 5 } else { 60 });
        Ok(Self { latest, stop, frames_written, video_thread: Some(video_thread), audio_thread, child: Some(child), fifo, started, path: cfg_path, error, stop_wait })
    }

    /// newest picture (I420 of the configured size); the writer repeats it until a new one comes
    pub fn push_frame(&self, data: Arc<Vec<u8>>) {
        *self.latest.lock().unwrap() = Some(data);
    }

    /// shared "newest frame" slot (the compositor or an ISO feeder thread writes into it)
    pub fn frame_slot(&self) -> Arc<Mutex<Option<Arc<Vec<u8>>>>> {
        self.latest.clone()
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn frames_written(&self) -> u64 {
        self.frames_written.load(Ordering::Relaxed)
    }

    pub fn last_error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }

    /// is FFmpeg still running?
    pub fn is_alive(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    /// stop and wait until the file is finished (playable)
    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.finish()
    }

    fn finish(&mut self) -> Result<PathBuf, String> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.video_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.audio_thread.take() {
            let _ = t.join();
        }
        let mut ok = true;
        if let Some(mut child) = self.child.take() {
            // FFmpeg writes the end of the MP4 after both inputs ended
            let deadline = Instant::now() + self.stop_wait;
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        ok = status.success();
                        break;
                    }
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                    _ => {
                        let _ = child.kill();
                        ok = false;
                        break;
                    }
                }
            }
        }
        if let Some(f) = self.fifo.take() {
            let _ = std::fs::remove_file(f);
        }
        if ok {
            Ok(self.path.clone())
        } else {
            Err(self.last_error().unwrap_or_else(|| "FFmpeg dừng bất thường".into()))
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.finish();
        }
    }
}

/// file name like "Haidangshow_REC_2026-12-14_20-15-03.mp4"
pub fn timestamped_name(prefix: &str) -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r writes into tm
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!("Haidangshow_{prefix}_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}.mp4", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

pub fn default_folder() -> PathBuf {
    directories::UserDirs::new().and_then(|d| d.video_dir().map(|p| p.to_path_buf())).or_else(|| directories::BaseDirs::new().map(|d| d.home_dir().join("Movies"))).unwrap_or_else(std::env::temp_dir).join("Haidangshow")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Engine;

    fn probe(path: &std::path::Path) -> (f64, f64, f64) {
        let out = std::process::Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=codec_type,duration", "-of", "csv=p=0"]).arg(path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut v = 0.0;
        let mut a = 0.0;
        for line in text.lines() {
            let parts: Vec<&str> = line.split(',').collect();
            let d: f64 = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0.0);
            if parts[0] == "video" {
                v = d
            } else if parts[0] == "audio" {
                a = d
            }
        }
        let vol = std::process::Command::new(ffmpeg::ffmpeg_path().unwrap()).args(["-hide_banner", "-i"]).arg(path).args(["-map", "0:a?", "-af", "volumedetect", "-f", "null", "-"]).output().unwrap();
        let stderr = String::from_utf8_lossy(&vol.stderr);
        let mean = stderr.split("mean_volume: ").nth(1).and_then(|s| s.split(' ').next()).and_then(|s| s.parse().ok()).unwrap_or(-91.0);
        (v, a, mean)
    }

    fn has_tools() -> bool {
        ffmpeg::ffmpeg_path().is_some() && std::process::Command::new("ffprobe").arg("-version").output().is_ok()
    }

    #[test]
    fn records_picture_and_sound_for_the_whole_time() {
        if !has_tools() {
            return;
        }
        let _turn = crate::ffmpeg::encoder_test_lock();
        let engine = Engine::start(false);
        let ch = engine.channel(1);
        ch.set_gain(1.0);
        let dir = std::env::temp_dir().join(format!("hds-rec-{}", std::process::id()));
        let path = dir.join("rec.mp4");
        let rec = Recorder::start(RecordConfig { path: path.clone(), width: 320, height: 180, fps: 25, video_bitrate_kbps: 800, vf: None }, Some(engine.tap_master())).unwrap();

        // 1 s tone, 1 s nothing, 1 s tone, while frames arrive irregularly
        let tone: Vec<f32> = (0..480).flat_map(|i| {
            let v = (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48000.0).sin() * 0.25;
            [v, v]
        }).collect();
        let start = Instant::now();
        let mut i = 0u8;
        while start.elapsed() < Duration::from_secs(3) {
            let t = start.elapsed().as_secs_f32();
            if !(1.0..2.0).contains(&t) {
                ch.push(&tone);
            }
            if i.is_multiple_of(3) {
                rec.push_frame(Arc::new(vec![i; i420_size(320, 180)]));
            }
            i = i.wrapping_add(1);
            std::thread::sleep(Duration::from_millis(10));
        }
        let recorded = rec.elapsed().as_secs_f64();
        let out = rec.stop().unwrap();
        let (v, a, mean) = probe(&out);
        eprintln!("[test] recorded {recorded:.2}s video {v:.2}s audio {a:.2}s mean {mean} dB");
        assert!((v - recorded).abs() < 0.3, "video {v} vs {recorded}");
        assert!((a - recorded).abs() < 0.4, "audio {a} vs {recorded}");
        assert!(mean > -30.0, "sound missing: {mean} dB");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn records_silence_and_black_when_nothing_arrives() {
        if !has_tools() {
            return;
        }
        let _turn = crate::ffmpeg::encoder_test_lock();
        let engine = Engine::start(false);
        let dir = std::env::temp_dir().join(format!("hds-rec2-{}", std::process::id()));
        let path = dir.join("empty.mp4");
        let rec = Recorder::start(RecordConfig { path: path.clone(), width: 320, height: 180, fps: 30, video_bitrate_kbps: 500, vf: None }, Some(engine.tap_master())).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let out = rec.stop().unwrap();
        let (v, a, mean) = probe(&out);
        eprintln!("[test] empty: video {v:.2}s audio {a:.2}s mean {mean} dB");
        assert!(v > 1.8 && a > 1.7, "video {v} audio {a}");
        assert!(mean < -80.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn names_are_timestamped() {
        let n = timestamped_name("REC");
        assert!(n.starts_with("Haidangshow_REC_20") && n.ends_with(".mp4"), "{n}");
    }
}
