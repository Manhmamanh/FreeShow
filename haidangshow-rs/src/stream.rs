//! Livestream: the program is encoded ONCE (Apple hardware encoder on Mac) and the same packets go
//! at the same time to YouTube, Facebook, TikTok, any RTMP(S) server and/or OBS on this or another
//! machine (MPEG-TS over UDP → OBS "Media Source"). FFmpeg's tee muxer does the fan-out, so adding a
//! platform costs upload bandwidth only, not CPU/GPU.
//!
//! Picture: the compositor reads the program back once per frame and shares it with REC, NDI and the
//! stream (no extra GPU work). Sound: the master bus, like REC.

use crate::audio::Block;
use crate::recorder::{Progress, Recorder};
use crossbeam_channel::Receiver;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Platform {
    #[default]
    YouTube,
    Facebook,
    TikTok,
    Custom,
}

impl Platform {
    pub const ALL: [Platform; 4] = [Platform::YouTube, Platform::Facebook, Platform::TikTok, Platform::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Platform::YouTube => "YouTube",
            Platform::Facebook => "Facebook",
            Platform::TikTok => "TikTok",
            Platform::Custom => "RTMP khác",
        }
    }

    /// ingest server filled in for the operator (TikTok gives one per stream)
    pub fn default_server(self) -> &'static str {
        match self {
            Platform::YouTube => "rtmp://a.rtmp.youtube.com/live2",
            Platform::Facebook => "rtmps://live-api-s.facebook.com:443/rtmp/",
            Platform::TikTok | Platform::Custom => "",
        }
    }

    /// where the stream key is found
    pub fn help(self) -> &'static str {
        match self {
            Platform::YouTube => "YouTube Studio → Phát trực tiếp → Khoá luồng (Stream key)",
            Platform::Facebook => "Facebook → Video trực tiếp → Phần mềm phát trực tiếp → Khoá luồng (dùng RTMPS)",
            Platform::TikTok => "TikTok LIVE Producer / LIVE Studio → Server URL + Stream key (đổi mỗi lần live, tài khoản cần đủ điều kiện live bằng phần mềm)",
            Platform::Custom => "Twitch, Restream, máy chủ riêng… dán Server (rtmp:// hoặc rtmps://) và khoá",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Target {
    pub enabled: bool,
    pub platform: Platform,
    pub server: String,
    pub key: String,
}

impl Default for Target {
    fn default() -> Self {
        Self::of(Platform::YouTube)
    }
}

impl Target {
    pub fn of(platform: Platform) -> Self {
        Self { enabled: false, platform, server: platform.default_server().into(), key: String::new() }
    }

    /// full ingest URL, or why it cannot be built
    pub fn url(&self) -> Result<String, String> {
        let key = self.key.trim();
        // a whole URL pasted into the key field
        if key.starts_with("rtmp://") || key.starts_with("rtmps://") {
            return Ok(key.to_string());
        }
        let server = self.server.trim();
        if server.is_empty() {
            return Err(format!("{}: thiếu Server URL", self.platform.label()));
        }
        if !(server.starts_with("rtmp://") || server.starts_with("rtmps://")) {
            return Err(format!("{}: Server phải bắt đầu bằng rtmp:// hoặc rtmps://", self.platform.label()));
        }
        if key.is_empty() {
            return Err(format!("{}: thiếu khoá luồng (stream key)", self.platform.label()));
        }
        Ok(format!("{}/{key}", server.trim_end_matches('/')))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Quality {
    /// 1080p, 6 Mbit/s
    #[default]
    Full,
    /// 1080p, 4.5 Mbit/s (weaker upload)
    FullLow,
    /// 720p, 3 Mbit/s
    Hd,
    /// 480p, 1.2 Mbit/s (4G)
    Sd,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::Full, Quality::FullLow, Quality::Hd, Quality::Sd];

    pub fn label(self) -> &'static str {
        match self {
            Quality::Full => "1080p · 6 Mbps",
            Quality::FullLow => "1080p · 4,5 Mbps",
            Quality::Hd => "720p · 3 Mbps",
            Quality::Sd => "480p · 1,2 Mbps (4G)",
        }
    }

    pub fn height(self) -> u32 {
        match self {
            Quality::Full | Quality::FullLow => 1080,
            Quality::Hd => 720,
            Quality::Sd => 480,
        }
    }

    pub fn kbps(self) -> u32 {
        match self {
            Quality::Full => 6000,
            Quality::FullLow => 4500,
            Quality::Hd => 3000,
            Quality::Sd => 1200,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamSettings {
    pub targets: Vec<Target>,
    pub quality: Quality,
    pub audio_kbps: u32,
    /// send to OBS as MPEG-TS over UDP
    pub obs: bool,
    /// address of the machine running OBS (127.0.0.1 = this Mac)
    pub obs_host: String,
    pub obs_port: u16,
    /// start again by itself when the connection drops
    pub auto_reconnect: bool,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            targets: vec![Target::of(Platform::YouTube), Target::of(Platform::Facebook), Target::of(Platform::TikTok)],
            quality: Quality::Full,
            audio_kbps: 128,
            obs: false,
            obs_host: "127.0.0.1".into(),
            obs_port: 9000,
            auto_reconnect: true,
        }
    }
}

impl StreamSettings {
    /// URL to type in OBS → Media Source → Input
    pub fn obs_url(&self) -> String {
        format!("udp://{}:{}", self.obs_listen_host(), self.obs_port)
    }

    /// OBS listens on its own machine: 127.0.0.1 here means OBS is on this Mac
    fn obs_listen_host(&self) -> &str {
        let h = self.obs_host.trim();
        if h.is_empty() || h == "localhost" {
            "127.0.0.1"
        } else {
            h
        }
    }
}

/// one destination of the tee muxer
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub url: String,
    pub mpegts: bool,
}

/// enabled destinations; errors for the ones that cannot be used
pub fn outputs(s: &StreamSettings) -> (Vec<Output>, Vec<String>) {
    let mut out = vec![];
    let mut errors = vec![];
    for t in s.targets.iter().filter(|t| t.enabled) {
        match t.url() {
            Ok(url) => out.push(Output { name: t.platform.label().into(), url, mpegts: false }),
            Err(e) => errors.push(e),
        }
    }
    if s.obs {
        out.push(Output { name: "OBS".into(), url: format!("udp://{}:{}?pkt_size=1316", s.obs_listen_host(), s.obs_port), mpegts: true });
    }
    (out, errors)
}

/// secrets (stream keys) to hide in messages
pub fn secrets(s: &StreamSettings) -> Vec<String> {
    s.targets.iter().map(|t| t.key.trim().to_string()).filter(|k| !k.is_empty()).collect()
}

fn escape_tee(url: &str) -> String {
    let mut s = String::with_capacity(url.len());
    for c in url.chars() {
        if matches!(c, '\\' | '\'' | '|' | '[' | ']') {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// the tee muxer's destination list
pub fn tee_spec(outputs: &[Output]) -> String {
    outputs
        .iter()
        .map(|o| {
            if o.mpegts {
                // parameter sets before every keyframe: OBS can join at any time
                format!("[f=mpegts:onfail=ignore:bsfs/v=dump_extra=freq=keyframe]{}", escape_tee(&o.url))
            } else {
                format!("[f=flv:onfail=ignore:flvflags=no_duration_filesize]{}", escape_tee(&o.url))
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// size of the stream: the program scaled down to the quality's height (never up), even numbers
pub fn stream_size(src_w: u32, src_h: u32, q: Quality) -> (u32, u32) {
    if src_h <= q.height() {
        return (src_w & !1, src_h & !1);
    }
    let h = q.height();
    let w = ((src_w as u64 * h as u64 / src_h as u64) as u32 + 1) & !1;
    (w, h)
}

/// encoder settings for live platforms: constant bitrate, keyframe every 2 s, no B-frames
pub fn encoder_args(kbps: u32, fps: u32) -> Vec<String> {
    let b = format!("{kbps}k");
    let buf = format!("{}k", kbps * 2);
    let gop = (fps.max(1) * 2).to_string();
    let mut a: Vec<&str> = if cfg!(target_os = "macos") {
        // Apple hardware encoder: the CPU stays free for the mixer
        vec!["-c:v", "h264_videotoolbox", "-realtime", "1", "-profile:v", "high", "-allow_sw", "1"]
    } else {
        vec!["-c:v", "libx264", "-preset", "veryfast", "-tune", "zerolatency", "-profile:v", "high", "-sc_threshold", "0"]
    };
    a.extend(["-b:v", &b, "-maxrate", &b, "-bufsize", &buf, "-g", &gop, "-keyint_min", &gop, "-bf", "0", "-pix_fmt", "yuv420p"]);
    a.into_iter().map(String::from).collect()
}

/// everything after the inputs
pub fn output_args(outputs: &[Output], src: (u32, u32), q: Quality, fps: u32) -> Vec<String> {
    let mut a = vec![];
    let (w, h) = stream_size(src.0, src.1, q);
    if (w, h) != src {
        a.extend(["-vf".to_string(), format!("scale={w}:{h}:flags=bilinear")]);
    }
    a.extend(encoder_args(q.kbps(), fps));
    a.extend(["-flags", "+global_header", "-max_muxing_queue_size", "1024", "-f", "tee"].map(String::from));
    a.push(tee_spec(outputs));
    a
}

pub struct Streamer {
    rec: Recorder,
    pub progress: Arc<Mutex<Progress>>,
    /// where it goes ("YouTube", "Facebook", "OBS")
    pub names: Vec<String>,
    pub size: (u32, u32),
    pub kbps: u32,
}

impl Streamer {
    /// start the stream; frames come from `frame_slot()`, sound from `audio`
    pub fn start(s: &StreamSettings, src: (u32, u32), fps: u32, audio: Option<Receiver<Block>>) -> Result<Self, String> {
        let (outs, errors) = outputs(s);
        if let Some(e) = errors.first() {
            return Err(e.clone());
        }
        if outs.is_empty() {
            return Err("Chưa chọn nơi phát: bật YouTube / Facebook / TikTok / RTMP hoặc OBS".into());
        }
        let progress = Arc::new(Mutex::new(Progress::default()));
        let args = output_args(&outs, src, s.quality, fps);
        let rec = Recorder::start_live(src.0, src.1, fps, s.audio_kbps.clamp(64, 320), args, progress.clone(), secrets(s), audio)?;
        Ok(Self { rec, progress, names: outs.into_iter().map(|o| o.name).collect(), size: stream_size(src.0, src.1, s.quality), kbps: s.quality.kbps() })
    }

    pub fn frame_slot(&self) -> crate::gpu::FrameSlot {
        self.rec.frame_slot()
    }

    pub fn elapsed(&self) -> Duration {
        self.rec.elapsed()
    }

    pub fn is_alive(&mut self) -> bool {
        self.rec.is_alive()
    }

    pub fn last_error(&self) -> Option<String> {
        self.rec.last_error()
    }

    pub fn progress(&self) -> Progress {
        self.progress.lock().unwrap().clone()
    }

    pub fn stop(self) {
        let _ = self.rec.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::i420_size;
    use std::time::Instant;

    #[test]
    fn urls_and_tee() {
        let mut t = Target::of(Platform::YouTube);
        assert!(t.url().is_err());
        t.key = "abcd-1234".into();
        assert_eq!(t.url().unwrap(), "rtmp://a.rtmp.youtube.com/live2/abcd-1234");
        let mut f = Target::of(Platform::Facebook);
        f.key = "FB-1?s_bl=1&a=x|y".into();
        assert_eq!(f.url().unwrap(), "rtmps://live-api-s.facebook.com:443/rtmp/FB-1?s_bl=1&a=x|y");
        let mut k = Target::of(Platform::TikTok);
        k.key = "rtmp://push.example/game/stream-1".into();
        assert_eq!(k.url().unwrap(), "rtmp://push.example/game/stream-1");
        k.key = "abc".into();
        assert!(k.url().unwrap_err().contains("Server"));
        let outs = vec![Output { name: "FB".into(), url: f.url().unwrap(), mpegts: false }, Output { name: "OBS".into(), url: "udp://127.0.0.1:9000?pkt_size=1316".into(), mpegts: true }];
        let spec = tee_spec(&outs);
        assert!(spec.contains("a=x\\|y"), "{spec}");
        assert_eq!(spec.matches('|').count() - spec.matches("\\|").count(), 1);
        assert_eq!(stream_size(1920, 1080, Quality::Hd), (1280, 720));
        assert_eq!(stream_size(1280, 720, Quality::Full), (1280, 720));
        assert_eq!(stream_size(1920, 1080, Quality::Sd), (854, 480));
        assert_eq!(crate::recorder::mask("rtmp://x/live2/abcd-1234: I/O error", &["abcd-1234".into()]), "rtmp://x/live2/••••: I/O error");
    }

    /// real FFmpeg: one encode to a local RTMP server and to UDP (what OBS reads) at the same time
    #[test]
    fn streams_to_rtmp_and_udp() {
        let Some(ff) = crate::ffmpeg::ffmpeg_path() else { return };
        let _turn = crate::ffmpeg::encoder_test_lock();
        let dir = std::env::temp_dir().join(format!("hds-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (rtmp_port, udp_port) = (free(), free());
        let flv = dir.join("rtmp.flv");
        let ts = dir.join("udp.ts");
        // RTMP "platform" and OBS stand-ins
        let mut server = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-listen", "1", "-timeout", "15", "-i", &format!("rtmp://127.0.0.1:{rtmp_port}/live2/key-123"), "-c", "copy"]).arg(&flv).spawn().unwrap();
        let mut obs = std::process::Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-i", &format!("udp://127.0.0.1:{udp_port}?timeout=8000000"), "-t", "2", "-c", "copy"]).arg(&ts).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(600));

        let mut s = StreamSettings::default();
        s.targets[2].enabled = false;
        s.targets.push(Target { enabled: true, platform: Platform::Custom, server: format!("rtmp://127.0.0.1:{rtmp_port}/live2"), key: "key-123".into() });
        s.obs = true;
        s.obs_port = udp_port;
        s.quality = Quality::Hd;
        let engine = crate::audio::Engine::start(false);
        let mut st = Streamer::start(&s, (640, 360), 25, Some(engine.tap_master())).unwrap();
        assert_eq!(st.names, vec!["RTMP khác", "OBS"]);
        let slot = st.frame_slot();
        let start = Instant::now();
        let mut i = 0u8;
        while start.elapsed() < Duration::from_secs(4) {
            *slot.lock().unwrap() = Some(Arc::new(vec![i; i420_size(640, 360)]));
            i = i.wrapping_add(7);
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(st.is_alive(), "{:?}", st.last_error());
        let p = st.progress();
        eprintln!("[test] live progress {p:?}");
        assert!(p.frames > 50 && p.speed > 0.8, "{p:?}");
        assert!(p.failed.is_empty(), "{p:?}");
        st.stop();
        let _ = server.wait();
        let _ = obs.wait();
        for f in [&flv, &ts] {
            let out = std::process::Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=codec_name,width,height", "-of", "csv=p=0"]).arg(f).output();
            let Ok(out) = out else { continue };
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            eprintln!("[test] {}: {}", f.display(), text.replace('\n', " / "));
            assert!(text.contains("h264,640,360"), "{}: {text}", f.display());
            assert!(text.contains("aac"), "{}: {text}", f.display());
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
