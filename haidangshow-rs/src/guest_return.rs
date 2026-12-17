//! Return feed for remote guests: the mixer publishes the program picture plus a mix-minus
//! (everyone except that guest) as its own VDO.Ninja stream. The guest's invite link also views
//! it (`&view=…`), so the guest sees and hears the show and can answer the host, without a
//! second call app.
//!
//! - one VP8 encoder for the program picture, shared by every guest (640 px, 15 fps)
//! - one Opus encoder per guest (their mix-minus)
//! - one publisher connection per guest: `seed` the stream, answer `offerSDP` with an offer,
//!   ICE candidates go out as `type: "local"` (publisher → viewer), all encrypted like the guest side

use crate::audio::{Block, CHANNELS, SAMPLE_RATE};
use crate::ffmpeg;
use crate::gpu::FrameSlot;
use crate::guest::{aes_key, connect_ws, decrypt_fields, encrypt, hashed_stream_id, parse_candidate, runtime, DEFAULT_PASSWORD, SALT, SIGNALING};
use bytes::Bytes;
use crossbeam_channel::Receiver;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_OPUS, MIME_TYPE_VP8};
use webrtc::api::APIBuilder;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;

/// frame rate and largest side of the picture sent back to guests
pub const RETURN_FPS: u32 = 15;
pub const RETURN_SIZE: u32 = 640;

/// stream id of a guest's return feed
pub fn return_id(guest_stream: &str) -> String {
    format!("{guest_stream}r")
}

// ------------------------------------------------------------------ program picture → VP8

/// program frames in, VP8 frames out (to every guest's connection)
pub struct VideoHub {
    /// the compositor puts each program frame (I420, width x height) here
    pub slot: FrameSlot,
    pub width: u32,
    pub height: u32,
    frames: broadcast::Sender<Bytes>,
    stop: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
}

impl VideoHub {
    pub fn start(width: u32, height: u32) -> Result<Arc<Self>, String> {
        let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;
        let filter = format!("scale=w={RETURN_SIZE}:h={RETURN_SIZE}:force_original_aspect_ratio=decrease:flags=fast_bilinear,scale=trunc(iw/2)*2:trunc(ih/2)*2");
        cmd.args(["-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", &format!("{width}x{height}"), "-r", &RETURN_FPS.to_string(), "-i", "pipe:0", "-an", "-vf", &filter]);
        cmd.args(["-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "700k", "-maxrate", "1000k", "-bufsize", "700k", "-g", "30", "-keyint_min", "30", "-lag-in-frames", "0", "-error-resilient", "1", "-auto-alt-ref", "0", "-f", "ivf", "pipe:1"]);
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (frames, _) = broadcast::channel(60);
        let hub = Arc::new(Self { slot: Arc::default(), width, height, frames: frames.clone(), stop: Arc::new(AtomicBool::new(false)), child: Mutex::new(Some(child)) });
        // steady 15 fps into the encoder: the latest program frame (or the last one again)
        {
            let (slot, stop) = (hub.slot.clone(), hub.stop.clone());
            let size = crate::source::i420_size(width, height);
            std::thread::Builder::new()
                .name("return-video-in".into())
                .spawn(move || {
                    let mut last: Arc<Vec<u8>> = Arc::new(black(size, width, height));
                    let step = Duration::from_secs_f64(1.0 / RETURN_FPS as f64);
                    let mut next = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        if let Some(f) = slot.lock().unwrap().take() {
                            if f.len() == size {
                                last = f;
                            }
                        }
                        if stdin.write_all(&last).is_err() {
                            break;
                        }
                        next += step;
                        let now = Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else {
                            next = now;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        // IVF frames out
        std::thread::Builder::new()
            .name("return-video-out".into())
            .spawn(move || {
                let mut head = [0u8; 32];
                if stdout.read_exact(&mut head).is_err() || &head[..4] != b"DKIF" {
                    return;
                }
                loop {
                    let mut fh = [0u8; 12];
                    if stdout.read_exact(&mut fh).is_err() {
                        return;
                    }
                    let len = u32::from_le_bytes([fh[0], fh[1], fh[2], fh[3]]) as usize;
                    let mut data = vec![0u8; len];
                    if stdout.read_exact(&mut data).is_err() {
                        return;
                    }
                    let _ = frames.send(Bytes::from(data));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(hub)
    }

    fn subscribe(&self) -> broadcast::Receiver<Bytes> {
        self.frames.subscribe()
    }
}

impl Drop for VideoHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn black(size: usize, w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![16u8; size];
    for b in v[(w * h) as usize..].iter_mut() {
        *b = 128;
    }
    v
}

// ------------------------------------------------------------------ mix-minus → Opus

/// Opus packets of one guest's mix-minus
struct AudioEnc {
    packets: broadcast::Sender<Bytes>,
    stop: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
}

impl AudioEnc {
    fn start(blocks: Receiver<Block>) -> Result<Self, String> {
        let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;
        cmd.args(["-loglevel", "error", "-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", &CHANNELS.to_string(), "-i", "pipe:0"]);
        cmd.args(["-c:a", "libopus", "-b:a", "64k", "-application", "voip", "-frame_duration", "20", "-page_duration", "20000", "-flush_packets", "1", "-f", "ogg", "pipe:1"]);
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (packets, _) = broadcast::channel(100);
        let stop = Arc::new(AtomicBool::new(false));
        {
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("return-audio-in".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let Ok(b) = blocks.recv_timeout(Duration::from_millis(200)) else { continue };
                        let bytes: Vec<u8> = b.iter().flat_map(|s| s.to_le_bytes()).collect();
                        if stdin.write_all(&bytes).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        {
            let packets = packets.clone();
            std::thread::Builder::new()
                .name("return-audio-out".into())
                .spawn(move || {
                    let mut ogg = OggReader::default();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = match stdout.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        for p in ogg.push(&buf[..n]) {
                            let _ = packets.send(Bytes::from(p));
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Self { packets, stop, child: Mutex::new(Some(child)) })
    }
}

impl Drop for AudioEnc {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Ogg pages → Opus packets (skips the OpusHead / OpusTags header packets)
#[derive(Default)]
pub struct OggReader {
    buf: Vec<u8>,
    partial: Vec<u8>,
    headers: usize,
}

impl OggReader {
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut out = vec![];
        loop {
            // resync on the capture pattern
            match self.buf.windows(4).position(|w| w == b"OggS") {
                Some(0) => {}
                Some(i) => {
                    self.buf.drain(..i);
                }
                None => {
                    let keep = self.buf.len().min(3);
                    self.buf.drain(..self.buf.len() - keep);
                    return out;
                }
            }
            if self.buf.len() < 27 {
                return out;
            }
            let nseg = self.buf[26] as usize;
            if self.buf.len() < 27 + nseg {
                return out;
            }
            let lacing: Vec<usize> = self.buf[27..27 + nseg].iter().map(|b| *b as usize).collect();
            let body: usize = lacing.iter().sum();
            let start = 27 + nseg;
            if self.buf.len() < start + body {
                return out;
            }
            let continued = self.buf[5] & 1 != 0;
            if !continued {
                self.partial.clear();
            }
            let mut pos = start;
            for l in lacing {
                self.partial.extend_from_slice(&self.buf[pos..pos + l]);
                pos += l;
                if l < 255 {
                    let packet = std::mem::take(&mut self.partial);
                    if self.headers < 2 && (packet.starts_with(b"OpusHead") || packet.starts_with(b"OpusTags")) {
                        self.headers += 1;
                    } else if !packet.is_empty() {
                        out.push(packet);
                    }
                }
            }
            self.buf.drain(..start + body);
        }
    }
}

// ------------------------------------------------------------------ publisher

#[derive(Clone, Debug, PartialEq)]
pub enum ReturnStatus {
    Connecting,
    /// published, the guest is not watching
    Ready,
    /// the guest's page is receiving the feed
    Watching,
    Error(String),
}

impl ReturnStatus {
    pub fn label(&self) -> String {
        match self {
            ReturnStatus::Connecting => "Đường về: đang kết nối…".into(),
            ReturnStatus::Ready => "Đường về: chờ khách".into(),
            ReturnStatus::Watching => "Khách đang nghe/xem chương trình".into(),
            ReturnStatus::Error(e) => format!("Đường về lỗi: {e}"),
        }
    }
}

struct RetShared {
    status: Mutex<ReturnStatus>,
    viewers: AtomicUsize,
    stop: AtomicBool,
    stop_notify: tokio::sync::Notify,
}

/// the program + mix-minus published for one guest; stops when dropped
pub struct ReturnFeed {
    shared: Arc<RetShared>,
    _audio: Arc<AudioEnc>,
}

#[derive(Clone)]
pub struct ReturnConfig {
    pub stream_id: String,
    pub server: String,
    pub password: String,
    pub ice_servers: Vec<String>,
}

impl ReturnConfig {
    pub fn new(stream_id: &str) -> Self {
        Self { stream_id: stream_id.to_string(), server: SIGNALING.into(), password: DEFAULT_PASSWORD.into(), ice_servers: vec!["stun:stun.l.google.com:19302".into(), "stun:stun.cloudflare.com:3478".into()] }
    }
}

impl ReturnFeed {
    pub fn start(config: ReturnConfig, video: Arc<VideoHub>, audio: Receiver<Block>) -> Result<Self, String> {
        let audio = Arc::new(AudioEnc::start(audio)?);
        let shared = Arc::new(RetShared { status: Mutex::new(ReturnStatus::Connecting), viewers: AtomicUsize::new(0), stop: AtomicBool::new(false), stop_notify: tokio::sync::Notify::new() });
        let (s, a) = (shared.clone(), audio.clone());
        runtime().spawn(async move { run(config, s, video, a).await });
        Ok(Self { shared, _audio: audio })
    }

    pub fn status(&self) -> ReturnStatus {
        self.shared.status.lock().unwrap().clone()
    }
}

impl Drop for ReturnFeed {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.stop_notify.notify_waiters();
    }
}

fn set_status(shared: &RetShared, st: ReturnStatus) {
    let mut s = shared.status.lock().unwrap();
    if *s != st {
        log::info!("guest return: {st:?}");
        *s = st;
    }
}

async fn run(config: ReturnConfig, shared: Arc<RetShared>, video: Arc<VideoHub>, audio: Arc<AudioEnc>) {
    while !shared.stop.load(Ordering::Relaxed) {
        set_status(&shared, ReturnStatus::Connecting);
        if let Err(e) = session(&config, &shared, &video, &audio).await {
            log::warn!("guest return {}: {e}", config.stream_id);
            set_status(&shared, ReturnStatus::Error(e));
        }
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            _ = shared.stop_notify.notified() => break,
        }
    }
}

enum Event {
    Ws(Value),
    State(String, RTCPeerConnectionState),
}

struct Viewer {
    pc: Arc<RTCPeerConnection>,
    session: String,
    remote_set: bool,
    pending: Vec<webrtc::ice_transport::ice_candidate::RTCIceCandidateInit>,
    stop: Arc<AtomicBool>,
}

async fn close_viewer(v: Viewer) {
    v.stop.store(true, Ordering::Relaxed);
    let _ = v.pc.close().await;
}

async fn session(config: &ReturnConfig, shared: &Arc<RetShared>, video: &Arc<VideoHub>, audio: &Arc<AudioEnc>) -> Result<(), String> {
    let key = aes_key(&config.password, SALT);
    let hashed = hashed_stream_id(&config.stream_id, &config.password, SALT);
    let ws = tokio::time::timeout(Duration::from_secs(15), connect_ws(&config.server)).await.map_err(|_| "Hết thời gian kết nối máy chủ".to_string())??;
    let (mut ws_tx, mut ws_rx) = ws.split();
    ws_tx.send(Message::text(json!({"request": "seed", "streamID": hashed}).to_string())).await.map_err(|e| e.to_string())?;
    set_status(shared, ReturnStatus::Ready);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Event>();
    let mut viewers: HashMap<String, Viewer> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let result = loop {
        tokio::select! {
            _ = shared.stop_notify.notified() => break Ok(()),
            msg = ws_rx.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Ping(p))) => { let _ = ws_tx.send(Message::Pong(p)).await; continue; }
                    Some(Ok(Message::Close(_))) | None => break Err("Máy chủ ngắt kết nối".into()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break Err(format!("Mất kết nối máy chủ: {e}")),
                };
                let Ok(mut msg) = serde_json::from_str::<Value>(&text) else { continue };
                decrypt_fields(&mut msg, &key);
                let uuid = msg.get("UUID").and_then(|u| u.as_str()).unwrap_or_default().to_string();
                match msg.get("request").and_then(|r| r.as_str()) {
                    Some("offerSDP") if !uuid.is_empty() => {
                        if let Some(old) = viewers.remove(&uuid) {
                            close_viewer(old).await;
                        }
                        match offer_to(config, &key, &hashed, &uuid, &ev_tx, video, audio).await {
                            Ok(v) => { viewers.insert(uuid, v); }
                            Err(e) => log::warn!("guest return offer: {e}"),
                        }
                        continue;
                    }
                    Some("alert") | Some("error") => {
                        let m = msg.get("message").and_then(|m| m.as_str()).unwrap_or_default().to_string();
                        log::warn!("guest return server: {m}");
                        if m.to_lowercase().contains("already in use") {
                            break Err("Mã đường về đang được dùng ở máy khác".into());
                        }
                        continue;
                    }
                    _ => {}
                }
                let Some(v) = viewers.get_mut(&uuid) else { continue };
                if let Some(s) = msg.get("session").and_then(|s| s.as_str()) {
                    if s != v.session {
                        continue;
                    }
                }
                if let Some(desc) = msg.get("description").filter(|d| d.is_object()) {
                    if desc.get("type").and_then(|t| t.as_str()) == Some("answer") {
                        if let Some(sdp) = desc.get("sdp").and_then(|s| s.as_str()) {
                            if let Ok(answer) = RTCSessionDescription::answer(sdp.to_string()) {
                                if v.pc.set_remote_description(answer).await.is_ok() {
                                    v.remote_set = true;
                                    for c in v.pending.drain(..) {
                                        let _ = v.pc.add_ice_candidate(c).await;
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
                let mut list = vec![];
                if let Some(a) = msg.get("candidates").and_then(|c| c.as_array()) {
                    list.extend(a.iter().filter_map(parse_candidate));
                }
                if let Some(c) = msg.get("candidate").filter(|c| c.is_object()) {
                    list.extend(parse_candidate(c));
                }
                for c in list {
                    if v.remote_set {
                        let _ = v.pc.add_ice_candidate(c).await;
                    } else {
                        v.pending.push(c);
                    }
                }
                if msg.get("bye").is_some() || msg.get("hangup").is_some() {
                    if let Some(v) = viewers.remove(&uuid) {
                        close_viewer(v).await;
                    }
                }
            }
            ev = ev_rx.recv() => match ev {
                Some(Event::Ws(v)) => { let _ = ws_tx.send(Message::text(v.to_string())).await; }
                Some(Event::State(
                    uuid,
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed | RTCPeerConnectionState::Disconnected,
                )) => {
                    if let Some(v) = viewers.remove(&uuid) {
                        close_viewer(v).await;
                    }
                }
                _ => {}
            },
            _ = tick.tick() => {
                if shared.stop.load(Ordering::Relaxed) {
                    break Ok(());
                }
            }
        }
        let mut watching = 0;
        for v in viewers.values() {
            if v.pc.connection_state() == RTCPeerConnectionState::Connected {
                watching += 1;
            }
        }
        shared.viewers.store(watching, Ordering::Relaxed);
        set_status(shared, if watching > 0 { ReturnStatus::Watching } else { ReturnStatus::Ready });
    };
    for (_, v) in viewers.drain() {
        close_viewer(v).await;
    }
    shared.viewers.store(0, Ordering::Relaxed);
    let _ = ws_tx.close().await;
    result
}

fn session_id() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut r = rand::thread_rng();
    (0..12).map(|_| CHARS[r.gen_range(0..CHARS.len())] as char).collect()
}

/// a new viewer (the guest's page): connection with the program tracks, offer sent to them
async fn offer_to(config: &ReturnConfig, key: &[u8; 32], hashed: &str, uuid: &str, ev_tx: &mpsc::UnboundedSender<Event>, video: &Arc<VideoHub>, audio: &Arc<AudioEnc>) -> Result<Viewer, String> {
    let mut m = MediaEngine::default();
    m.register_default_codecs().map_err(|e| e.to_string())?;
    let mut registry = Registry::new();
    registry = register_default_interceptors(registry, &mut m).map_err(|e| e.to_string())?;
    let mut settings = webrtc::api::setting_engine::SettingEngine::default();
    settings.set_ice_multicast_dns_mode(webrtc::ice::mdns::MulticastDnsMode::QueryOnly);
    let api = APIBuilder::new().with_media_engine(m).with_interceptor_registry(registry).with_setting_engine(settings).build();
    let ice_servers = if config.ice_servers.is_empty() { vec![] } else { vec![RTCIceServer { urls: config.ice_servers.clone(), ..Default::default() }] };
    let pc = Arc::new(api.new_peer_connection(RTCConfiguration { ice_servers, ..Default::default() }).await.map_err(|e| e.to_string())?);
    let stop = Arc::new(AtomicBool::new(false));
    let session = session_id();

    let vtrack = Arc::new(TrackLocalStaticSample::new(RTCRtpCodecCapability { mime_type: MIME_TYPE_VP8.into(), clock_rate: 90000, ..Default::default() }, "video".into(), "haidangshow".into()));
    let atrack = Arc::new(TrackLocalStaticSample::new(RTCRtpCodecCapability { mime_type: MIME_TYPE_OPUS.into(), clock_rate: 48000, channels: 2, ..Default::default() }, "audio".into(), "haidangshow".into()));
    for t in [vtrack.clone() as Arc<dyn TrackLocal + Send + Sync>, atrack.clone() as Arc<dyn TrackLocal + Send + Sync>] {
        let sender = pc.add_track(t).await.map_err(|e| e.to_string())?;
        // RTCP has to be read for the interceptors (NACK, reports) to work
        let stop = stop.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 1500];
            while !stop.load(Ordering::Relaxed) {
                if sender.read(&mut buf).await.is_err() {
                    break;
                }
            }
        });
    }
    // feed the tracks
    {
        let mut rx = video.subscribe();
        let (stop, t) = (stop.clone(), vtrack.clone());
        tokio::spawn(async move {
            let dur = Duration::from_secs_f64(1.0 / RETURN_FPS as f64);
            while !stop.load(Ordering::Relaxed) {
                match rx.recv().await {
                    Ok(data) => {
                        let _ = t.write_sample(&Sample { data, duration: dur, ..Default::default() }).await;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
    }
    {
        let mut rx = audio.packets.subscribe();
        let (stop, t) = (stop.clone(), atrack.clone());
        tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                match rx.recv().await {
                    Ok(data) => {
                        let _ = t.write_sample(&Sample { data, duration: Duration::from_millis(20), ..Default::default() }).await;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
    }
    // control channel: the viewer's pings
    let dc = pc.create_data_channel("sendChannel", None).await.map_err(|e| e.to_string())?;
    {
        let d = dc.clone();
        dc.on_message(Box::new(move |m| {
            let d = d.clone();
            Box::pin(async move {
                let Ok(v) = serde_json::from_slice::<Value>(&m.data) else { return };
                if let Some(ping) = v.get("ping") {
                    let _ = d.send_text(json!({"pong": ping}).to_string()).await;
                }
            })
        }));
    }
    {
        let (ev_tx, key, uuid, session) = (ev_tx.clone(), *key, uuid.to_string(), session.clone());
        pc.on_ice_candidate(Box::new(move |c| {
            let (ev_tx, uuid, session) = (ev_tx.clone(), uuid.clone(), session.clone());
            Box::pin(async move {
                let Some(c) = c else { return };
                let Ok(init) = c.to_json() else { return };
                let list = json!([{"candidate": init.candidate, "sdpMLineIndex": init.sdp_mline_index, "sdpMid": init.sdp_mid}]);
                let (data, vector) = encrypt(&key, &list.to_string());
                let _ = ev_tx.send(Event::Ws(json!({"UUID": uuid, "type": "local", "candidates": data, "vector": vector, "session": session})));
            })
        }));
    }
    {
        let (ev_tx, uuid) = (ev_tx.clone(), uuid.to_string());
        pc.on_peer_connection_state_change(Box::new(move |st| {
            let _ = ev_tx.send(Event::State(uuid.clone(), st));
            Box::pin(async {})
        }));
    }
    let offer = pc.create_offer(None).await.map_err(|e| e.to_string())?;
    pc.set_local_description(offer.clone()).await.map_err(|e| e.to_string())?;
    let (data, vector) = encrypt(key, &json!({"type": "offer", "sdp": offer.sdp}).to_string());
    let _ = ev_tx.send(Event::Ws(json!({"UUID": uuid, "session": session, "streamID": hashed, "description": data, "vector": vector})));
    Ok(Viewer { pc, session, remote_set: false, pending: vec![], stop })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(header_type: u8, packets: &[&[u8]]) -> Vec<u8> {
        let mut lacing = vec![];
        for p in packets {
            let mut n = p.len();
            while n >= 255 {
                lacing.push(255u8);
                n -= 255;
            }
            lacing.push(n as u8);
        }
        let mut v = b"OggS".to_vec();
        v.push(0);
        v.push(header_type);
        v.extend_from_slice(&[0u8; 20]);
        v.push(lacing.len() as u8);
        v.extend_from_slice(&lacing);
        for p in packets {
            v.extend_from_slice(p);
        }
        v
    }

    #[test]
    fn ogg_pages_split_into_opus_packets() {
        let mut r = OggReader::default();
        let mut stream = page(2, &[b"OpusHead....."]);
        stream.extend(page(0, &[b"OpusTags...."]));
        let big = vec![7u8; 300];
        stream.extend(page(0, &[b"aaa", &big, b"bb"]));
        // fed in odd chunks
        let mut out = vec![];
        for c in stream.chunks(7) {
            out.extend(r.push(c));
        }
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], b"aaa");
        assert_eq!(out[1].len(), 300);
        assert_eq!(out[2], b"bb");
        assert_eq!(return_id("hdabc"), "hdabcr");
    }

    /// real round trip through the public VDO.Ninja server: the mixer publishes a return feed,
    /// the app's own guest receiver views it and gets picture and sound.
    /// Needs network: `cargo test --release --lib guest_return -- --ignored`
    #[test]
    #[ignore]
    fn round_trip_through_vdo_ninja() {
        let _ = env_logger::builder().is_test(true).try_init();
        let id = format!("hdtest{}", rand::random::<u32>());
        let (w, h) = (320u32, 180u32);
        let hub = VideoHub::start(w, h).unwrap();
        // a bright picture
        let mut frame = vec![200u8; crate::source::i420_size(w, h)];
        for b in frame[(w * h) as usize..].iter_mut() {
            *b = 128;
        }
        let frame = Arc::new(frame);
        let (atx, arx) = crossbeam_channel::bounded::<Block>(400);
        let feed = ReturnFeed::start(ReturnConfig::new(&return_id(&id)), hub.clone(), arx).unwrap();
        // tone into the mix-minus
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (stop, hub) = (stop.clone(), hub.clone());
            std::thread::spawn(move || {
                let mut t = 0f32;
                while !stop.load(Ordering::Relaxed) {
                    let mut b = vec![0f32; 480 * 2];
                    for f in 0..480 {
                        let s = (t * 2.0 * std::f32::consts::PI * 440.0 / 48000.0).sin() * 0.5;
                        b[f * 2] = s;
                        b[f * 2 + 1] = s;
                        t += 1.0;
                    }
                    let _ = atx.try_send(Arc::new(b));
                    *hub.slot.lock().unwrap() = Some(frame.clone());
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
        }
        // the viewer: our guest receiver playing the return stream
        let engine = crate::audio::Engine::start(false);
        let ch = engine.channel(1);
        ch.set_gain(1.0);
        let viewer = crate::guest::Guest::start(crate::guest::GuestConfig::new(&return_id(&id), w, h, 15), ch.clone());
        let start = Instant::now();
        let mut got_sound = false;
        let mut got_picture = false;
        while start.elapsed() < Duration::from_secs(40) && !(got_sound && got_picture) {
            std::thread::sleep(Duration::from_millis(500));
            got_sound |= ch.take_peak() > 0.2;
            if let Some(f) = viewer.source.latest() {
                got_picture |= f.data.get((w * h / 2) as usize).is_some_and(|y| *y > 150);
            }
            eprintln!("viewer {:?} feed {:?} sound {got_sound} picture {got_picture}", viewer.status(), feed.status());
        }
        stop.store(true, Ordering::Relaxed);
        assert!(got_picture, "no picture came back");
        assert!(got_sound, "no sound came back");
    }
}
