//! Remote guests over WebRTC, compatible with VDO.Ninja invite links (https://vdo.ninja, open source).
//!
//! The guest opens `https://vdo.ninja/?push=ID&webcam` on a phone or laptop. The mixer joins the same
//! public signaling server as a viewer ("play"), answers the guest's offer and receives VP8/H264 video
//! and Opus audio. Decoding is done by FFmpeg (already bundled): VP8 in IVF / H264 Annex-B / Opus in Ogg
//! go into FFmpeg's stdin; I420 frames and f32 PCM come out.
//!
//! Signaling follows the VDO.Ninja SDK (MPL-2.0, github.com/steveseguin/ninjasdk):
//! - stream id on the server = id + first 6 hex chars of sha256(password + salt)
//! - SDP and ICE candidates are AES-256-CBC encrypted, key = sha256(password + salt), hex encoded + "vector"
//! - viewer → publisher candidates carry `type: "remote"`, publisher → viewer `type: "local"`
//! - after the data channel opens, signaling (renegotiation, ping/pong) also goes over it

use crate::audio::{Channel, CHANNELS, SAMPLE_RATE};
use crate::ffmpeg;
use crate::source::{i420_size, pump_pcm, FramePusher, Source};
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_H264, MIME_TYPE_OPUS, MIME_TYPE_VP8};
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::rtp_transceiver::rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType};
use webrtc::track::track_remote::TrackRemote;

pub const GUEST_SERVER: &str = "https://vdo.ninja/";
pub const SIGNALING: &str = "wss://wss.vdo.ninja";
pub const DEFAULT_PASSWORD: &str = "someEncryptionKey123";
pub const SALT: &str = "vdo.ninja";

/// link the guest opens to send camera + microphone (same format as the old app)
pub fn invite_url(stream_id: &str, name: &str) -> String {
    invite_url_with_return(stream_id, name, None)
}

/// invite link that also plays the mixer's return feed (program + mix-minus) on the guest's page
pub fn invite_url_with_return(stream_id: &str, name: &str, return_id: Option<&str>) -> String {
    let mut url = format!("{GUEST_SERVER}?push={}&webcam&quality=1", encode(stream_id));
    if let Some(r) = return_id {
        url.push_str("&view=");
        url.push_str(&encode(r));
    }
    if !name.is_empty() {
        url.push_str("&label=");
        url.push_str(&encode(name));
    }
    url
}

/// percent-encoding for URL query values
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// random stream id ("hd" + 10 chars without look-alike letters)
pub fn new_stream_id() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    let mut id = String::from("hd");
    for _ in 0..10 {
        id.push(CHARS[rng.gen_range(0..CHARS.len())] as char);
    }
    id
}

// ------------------------------------------------------------------ crypto

fn sha256(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

/// stream id as the server knows it (password hash suffix)
pub fn hashed_stream_id(stream_id: &str, password: &str, salt: &str) -> String {
    format!("{stream_id}{}", &hex::encode(sha256(&format!("{password}{salt}")))[..6])
}

/// key for the AES encryption of SDP/ICE. The SDK converts the phrase with charCode & 255.
pub fn aes_key(password: &str, salt: &str) -> [u8; 32] {
    let phrase: Vec<u8> = format!("{password}{salt}").chars().map(|c| (c as u32 & 255) as u8).collect();
    Sha256::digest(&phrase).into()
}

type Enc = cbc::Encryptor<aes::Aes256>;
type Dec = cbc::Decryptor<aes::Aes256>;

/// (hex data, hex vector)
pub fn encrypt(key: &[u8; 32], text: &str) -> (String, String) {
    let iv: [u8; 16] = rand::random();
    let data: Vec<u8> = text.chars().map(|c| (c as u32 & 255) as u8).collect();
    let out = Enc::new(key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(&data);
    (hex::encode(out), hex::encode(iv))
}

pub fn decrypt(key: &[u8; 32], data_hex: &str, vector_hex: &str) -> Option<String> {
    let data = hex::decode(data_hex).ok()?;
    let iv: [u8; 16] = hex::decode(vector_hex).ok()?.try_into().ok()?;
    let out = Dec::new(key.into(), &iv.into()).decrypt_padded_vec_mut::<Pkcs7>(&data).ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

// ------------------------------------------------------------------ public API

#[derive(Clone, Debug, PartialEq)]
pub enum GuestStatus {
    /// connecting to the signaling server
    Connecting,
    /// waiting for the guest to open the link
    Waiting,
    /// the guest is connecting (WebRTC handshake)
    Joining,
    /// picture/sound arriving
    Live,
    Error(String),
}

impl GuestStatus {
    pub fn label(&self) -> String {
        match self {
            GuestStatus::Connecting => "Đang kết nối máy chủ…".into(),
            GuestStatus::Waiting => "Chờ khách mở link".into(),
            GuestStatus::Joining => "Khách đang vào…".into(),
            GuestStatus::Live => "LIVE".into(),
            GuestStatus::Error(e) => format!("Lỗi: {e}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct GuestConfig {
    pub stream_id: String,
    pub password: String,
    pub salt: String,
    pub server: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// ICE servers (STUN); empty in tests (same machine)
    pub ice_servers: Vec<String>,
}

impl GuestConfig {
    pub fn new(stream_id: &str, width: u32, height: u32, fps: u32) -> Self {
        Self {
            stream_id: stream_id.to_string(),
            password: DEFAULT_PASSWORD.into(),
            salt: SALT.into(),
            server: SIGNALING.into(),
            width,
            height,
            fps,
            ice_servers: vec!["stun:stun.l.google.com:19302".into(), "stun:stun.cloudflare.com:3478".into()],
        }
    }
}

struct GuestShared {
    status: Mutex<GuestStatus>,
    /// label the guest typed / was given (from the data channel "info")
    label: Mutex<Option<String>>,
    stop: AtomicBool,
    stop_notify: tokio::sync::Notify,
}

/// a guest slot: keeps (re)connecting until dropped
pub struct Guest {
    shared: Arc<GuestShared>,
    pub source: Arc<Source>,
}

pub(crate) fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("guest-net").enable_all().build().expect("tokio runtime"))
}

impl Guest {
    pub fn start(config: GuestConfig, audio: Arc<Channel>) -> Self {
        let (source, pusher) = Source::pushed(config.width, config.height);
        pusher.push_black();
        let shared = Arc::new(GuestShared { status: Mutex::new(GuestStatus::Connecting), label: Mutex::new(None), stop: AtomicBool::new(false), stop_notify: tokio::sync::Notify::new() });
        let s = shared.clone();
        runtime().spawn(async move {
            run(config, s, pusher, audio).await;
        });
        Self { shared, source: Arc::new(source) }
    }

    pub fn status(&self) -> GuestStatus {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn label(&self) -> Option<String> {
        self.shared.label.lock().unwrap().clone()
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.stop_notify.notify_waiters();
    }
}

fn set_status(shared: &GuestShared, status: GuestStatus) {
    let mut s = shared.status.lock().unwrap();
    if *s != status {
        log::info!("guest: {status:?}");
        *s = status;
    }
}

// ------------------------------------------------------------------ connection loop

/// what the peer connection callbacks send to the signaling loop
enum Event {
    /// message for the server (already has UUID etc.)
    Ws(Value),
    State(RTCPeerConnectionState),
}

struct Peer {
    pc: Arc<RTCPeerConnection>,
    uuid: String,
    session: Option<String>,
    remote_set: bool,
    pending: Vec<RTCIceCandidateInit>,
    /// decoders for this connection (stopped when it closes)
    media: Arc<MediaSet>,
}

#[derive(Default)]
struct MediaSet {
    stop: Arc<AtomicBool>,
    children: Mutex<Vec<Child>>,
}

impl MediaSet {
    fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        for mut c in self.children.lock().unwrap().drain(..) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for MediaSet {
    fn drop(&mut self) {
        self.close();
    }
}

async fn run(config: GuestConfig, shared: Arc<GuestShared>, pusher: FramePusher, audio: Arc<Channel>) {
    let key = aes_key(&config.password, &config.salt);
    let hashed = hashed_stream_id(&config.stream_id, &config.password, &config.salt);
    while !shared.stop.load(Ordering::Relaxed) {
        set_status(&shared, GuestStatus::Connecting);
        match session(&config, &key, &hashed, &shared, &pusher, &audio).await {
            Ok(()) => {}
            Err(e) => {
                log::warn!("guest {}: {e}", config.stream_id);
                set_status(&shared, GuestStatus::Error(e));
            }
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

/// one connection to the signaling server; returns when it drops (or the guest slot is removed)
async fn session(config: &GuestConfig, key: &[u8; 32], hashed: &str, shared: &Arc<GuestShared>, pusher: &FramePusher, audio: &Arc<Channel>) -> Result<(), String> {
    let ws = tokio::time::timeout(Duration::from_secs(15), connect_ws(&config.server)).await.map_err(|_| "Hết thời gian kết nối máy chủ khách mời".to_string())??;
    let (mut ws_tx, mut ws_rx) = ws.split();
    let play = json!({"request": "play", "streamID": hashed}).to_string();
    ws_tx.send(Message::text(play.clone())).await.map_err(|e| e.to_string())?;
    set_status(shared, GuestStatus::Waiting);

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Event>();
    let mut peer: Option<Peer> = None;
    let mut last_play = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(1));

    let result = loop {
        tokio::select! {
            _ = shared.stop_notify.notified() => break Ok(()),
            msg = ws_rx.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Ping(p))) => { let _ = ws_tx.send(Message::Pong(p)).await; continue; }
                    Some(Ok(Message::Close(_))) | None => break Err("Máy chủ khách mời ngắt kết nối".into()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break Err(format!("Mất kết nối máy chủ khách mời: {e}")),
                };
                let Ok(mut msg) = serde_json::from_str::<Value>(&text) else { continue };
                decrypt_fields(&mut msg, key);
                if let Err(e) = handle_signal(msg, config, key, shared, &mut peer, &ev_tx, pusher, audio).await {
                    log::warn!("guest signaling: {e}");
                }
            }
            ev = ev_rx.recv() => match ev {
                Some(Event::Ws(v)) => { let _ = ws_tx.send(Message::text(v.to_string())).await; }
                Some(Event::State(state)) => match state {
                    RTCPeerConnectionState::Connected => set_status(shared, GuestStatus::Live),
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed | RTCPeerConnectionState::Disconnected => {
                        if let Some(p) = peer.take() {
                            close_peer(p).await;
                            pusher.push_black();
                        }
                        set_status(shared, GuestStatus::Waiting);
                        last_play = Instant::now() - Duration::from_secs(60);
                    }
                    _ => {}
                },
                None => {}
            },
            _ = tick.tick() => {
                // a stop notification sent while this loop was busy is not queued: check the flag too
                if shared.stop.load(Ordering::Relaxed) {
                    break Ok(());
                }
                // the guest may not be online yet: ask again until an offer comes
                if peer.is_none() && last_play.elapsed() > Duration::from_secs(5) {
                    last_play = Instant::now();
                    if ws_tx.send(Message::text(play.clone())).await.is_err() {
                        break Err("Mất kết nối máy chủ khách mời".into());
                    }
                }
            }
        }
    };
    if let Some(p) = peer.take() {
        close_peer(p).await;
        pusher.push_black();
    }
    let _ = ws_tx.close().await;
    result
}

pub(crate) type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// WebSocket to the signaling server, through the HTTPS proxy when one is set (company networks)
pub(crate) async fn connect_ws(url: &str) -> Result<Ws, String> {
    let err = |e: String| format!("Không kết nối được máy chủ khách mời: {e}");
    let secure = url.starts_with("wss://");
    let rest = url.split("://").nth(1).ok_or_else(|| err("URL sai".into()))?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse::<u16>().unwrap()),
        _ => (authority.to_string(), if secure { 443 } else { 80 }),
    };
    let local = host == "localhost" || host.starts_with("127.");
    let proxy = ["HTTPS_PROXY", "https_proxy"].iter().find_map(|k| std::env::var(k).ok()).filter(|p| !p.is_empty() && !local);
    let stream = match proxy {
        Some(proxy) => {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let addr = proxy.trim_start_matches("http://").trim_end_matches('/');
            let addr = addr.rsplit('@').next().unwrap_or(addr).to_string();
            let mut s = tokio::net::TcpStream::connect(&addr).await.map_err(|e| err(format!("proxy {addr}: {e}")))?;
            s.write_all(format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n").as_bytes()).await.map_err(|e| err(e.to_string()))?;
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
                let n = s.read(&mut byte).await.map_err(|e| err(e.to_string()))?;
                if n == 0 {
                    return Err(err("proxy đóng kết nối".into()));
                }
                head.push(byte[0]);
            }
            let status = String::from_utf8_lossy(&head);
            if !status.lines().next().is_some_and(|l| l.contains(" 200")) {
                return Err(err(format!("proxy: {}", status.lines().next().unwrap_or_default())));
            }
            s
        }
        None => tokio::net::TcpStream::connect((host.as_str(), port)).await.map_err(|e| err(e.to_string()))?,
    };
    let (ws, _) = tokio_tungstenite::client_async_tls(url, stream).await.map_err(|e| err(e.to_string()))?;
    Ok(ws)
}

async fn close_peer(p: Peer) {
    p.media.close();
    let _ = p.pc.close().await;
}

/// decrypt "description", "candidates", "candidate" when the message carries a "vector"
pub(crate) fn decrypt_fields(msg: &mut Value, key: &[u8; 32]) {
    let Some(vector) = msg.get("vector").and_then(|v| v.as_str()).map(|s| s.to_string()) else { return };
    for field in ["description", "candidates", "candidate"] {
        if let Some(data) = msg.get(field).and_then(|v| v.as_str()) {
            if let Some(plain) = decrypt(key, data, &vector).and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                msg[field] = plain;
            }
        }
    }
}

pub(crate) fn parse_candidate(v: &Value) -> Option<RTCIceCandidateInit> {
    let candidate = v.get("candidate")?.as_str()?.to_string();
    if candidate.is_empty() {
        return None;
    }
    Some(RTCIceCandidateInit {
        candidate,
        sdp_mid: v.get("sdpMid").and_then(|m| m.as_str()).map(|s| s.to_string()),
        sdp_mline_index: v.get("sdpMLineIndex").and_then(|m| m.as_u64()).map(|n| n as u16),
        username_fragment: None,
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_signal(msg: Value, config: &GuestConfig, key: &[u8; 32], shared: &Arc<GuestShared>, peer: &mut Option<Peer>, ev_tx: &mpsc::UnboundedSender<Event>, pusher: &FramePusher, audio: &Arc<Channel>) -> Result<(), String> {
    let uuid = msg.get("UUID").and_then(|u| u.as_str()).unwrap_or_default().to_string();
    let session = msg.get("session").and_then(|s| s.as_str()).map(|s| s.to_string());

    if let Some(desc) = msg.get("description").filter(|d| d.is_object()) {
        if desc.get("type").and_then(|t| t.as_str()) != Some("offer") {
            return Ok(());
        }
        // a new session (guest reloaded the page): replace the old connection
        let replace = peer.as_ref().is_some_and(|p| p.uuid != uuid || (session.is_some() && p.session != session));
        if replace {
            if let Some(p) = peer.take() {
                close_peer(p).await;
            }
        }
        if peer.is_none() {
            set_status(shared, GuestStatus::Joining);
            let media = Arc::new(MediaSet::default());
            let pc = new_peer_connection(config, key, &uuid, session.clone(), ev_tx.clone(), shared.clone(), media.clone(), pusher.clone(), audio.clone()).await?;
            *peer = Some(Peer { pc, uuid: uuid.clone(), session: session.clone(), remote_set: false, pending: Vec::new(), media });
        }
        let p = peer.as_mut().unwrap();
        let answer = answer_offer(&p.pc, desc).await?;
        p.remote_set = true;
        for c in p.pending.drain(..) {
            let _ = p.pc.add_ice_candidate(c).await;
        }
        let (data, vector) = encrypt(key, &answer.to_string());
        let mut out = json!({"UUID": uuid, "description": data, "vector": vector});
        if let Some(s) = &session {
            out["session"] = json!(s);
        }
        if let Some(sid) = msg.get("streamID") {
            out["streamID"] = sid.clone();
        }
        let _ = ev_tx.send(Event::Ws(out));
        return Ok(());
    }

    let mut candidates = Vec::new();
    if let Some(list) = msg.get("candidates").and_then(|c| c.as_array()) {
        candidates.extend(list.iter().filter_map(parse_candidate));
    }
    if let Some(c) = msg.get("candidate").filter(|c| c.is_object()) {
        candidates.extend(parse_candidate(c));
    }
    if !candidates.is_empty() {
        if let Some(p) = peer.as_mut().filter(|p| p.uuid == uuid) {
            if session.is_some() && p.session.is_some() && session != p.session {
                return Ok(());
            }
            for c in candidates {
                if p.remote_set {
                    let _ = p.pc.add_ice_candidate(c).await;
                } else {
                    p.pending.push(c);
                }
            }
        }
        return Ok(());
    }

    if msg.get("bye").is_some() || msg.get("hangup").is_some() {
        if let Some(p) = peer.take() {
            close_peer(p).await;
            pusher.push_black();
        }
        set_status(shared, GuestStatus::Waiting);
        return Ok(());
    }
    if let Some(req) = msg.get("request").and_then(|r| r.as_str()) {
        if matches!(req, "alert" | "error") {
            log::warn!("guest server {req}: {}", msg.get("message").and_then(|m| m.as_str()).unwrap_or_default());
        }
    }
    Ok(())
}

/// set the remote offer and return our answer as {"type":"answer","sdp":...}
async fn answer_offer(pc: &RTCPeerConnection, desc: &Value) -> Result<Value, String> {
    let sdp = desc.get("sdp").and_then(|s| s.as_str()).ok_or("offer without sdp")?;
    let offer = RTCSessionDescription::offer(sdp.to_string()).map_err(|e| e.to_string())?;
    pc.set_remote_description(offer).await.map_err(|e| e.to_string())?;
    let answer = pc.create_answer(None).await.map_err(|e| e.to_string())?;
    pc.set_local_description(answer.clone()).await.map_err(|e| e.to_string())?;
    Ok(json!({"type": "answer", "sdp": answer.sdp}))
}

#[allow(clippy::too_many_arguments)]
async fn new_peer_connection(config: &GuestConfig, key: &[u8; 32], uuid: &str, session: Option<String>, ev_tx: mpsc::UnboundedSender<Event>, shared: Arc<GuestShared>, media: Arc<MediaSet>, pusher: FramePusher, audio: Arc<Channel>) -> Result<Arc<RTCPeerConnection>, String> {
    let mut m = MediaEngine::default();
    // only codecs we decode: VP8 (browsers' default for VDO.Ninja), H264 (Safari/iPhone), Opus
    let codecs = [
        (MIME_TYPE_VP8, 90000, 0, "", 96, RTPCodecType::Video),
        (MIME_TYPE_H264, 90000, 0, "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f", 102, RTPCodecType::Video),
        (MIME_TYPE_H264, 90000, 0, "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42001f", 127, RTPCodecType::Video),
        (MIME_TYPE_H264, 90000, 0, "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=640032", 123, RTPCodecType::Video),
        (MIME_TYPE_OPUS, 48000, 2, "minptime=10;useinbandfec=1", 111, RTPCodecType::Audio),
    ];
    for (mime, rate, channels, fmtp, pt, kind) in codecs {
        let feedback = if kind == RTPCodecType::Video {
            use webrtc::rtp_transceiver::RTCPFeedback;
            vec![
                RTCPFeedback { typ: "goog-remb".into(), parameter: "".into() },
                RTCPFeedback { typ: "ccm".into(), parameter: "fir".into() },
                RTCPFeedback { typ: "nack".into(), parameter: "".into() },
                RTCPFeedback { typ: "nack".into(), parameter: "pli".into() },
            ]
        } else {
            vec![]
        };
        m.register_codec(
            RTCRtpCodecParameters { capability: RTCRtpCodecCapability { mime_type: mime.into(), clock_rate: rate, channels, sdp_fmtp_line: fmtp.into(), rtcp_feedback: feedback }, payload_type: pt, ..Default::default() },
            kind,
        )
        .map_err(|e| e.to_string())?;
    }
    let mut registry = Registry::new();
    registry = register_default_interceptors(registry, &mut m).map_err(|e| e.to_string())?;
    // browsers hide LAN addresses behind "xxx.local" names: resolve them (guest on the same Wi-Fi)
    let mut settings = webrtc::api::setting_engine::SettingEngine::default();
    settings.set_ice_multicast_dns_mode(webrtc::ice::mdns::MulticastDnsMode::QueryOnly);
    let api = APIBuilder::new().with_media_engine(m).with_interceptor_registry(registry).with_setting_engine(settings).build();
    let ice_servers = if config.ice_servers.is_empty() { vec![] } else { vec![RTCIceServer { urls: config.ice_servers.clone(), ..Default::default() }] };
    let pc = Arc::new(api.new_peer_connection(RTCConfiguration { ice_servers, ..Default::default() }).await.map_err(|e| e.to_string())?);

    // our ICE candidates → publisher (encrypted, type "remote" = from a viewer)
    {
        let ev_tx = ev_tx.clone();
        let key = *key;
        let uuid = uuid.to_string();
        let session = session.clone();
        pc.on_ice_candidate(Box::new(move |c| {
            let ev_tx = ev_tx.clone();
            let uuid = uuid.clone();
            let session = session.clone();
            Box::pin(async move {
                let Some(c) = c else { return };
                let Ok(init) = c.to_json() else { return };
                let list = json!([{"candidate": init.candidate, "sdpMLineIndex": init.sdp_mline_index, "sdpMid": init.sdp_mid}]);
                let (data, vector) = encrypt(&key, &list.to_string());
                let mut out = json!({"UUID": uuid, "type": "remote", "candidates": data, "vector": vector});
                if let Some(s) = session {
                    out["session"] = json!(s);
                }
                let _ = ev_tx.send(Event::Ws(out));
            })
        }));
    }

    {
        let ev_tx = ev_tx.clone();
        pc.on_peer_connection_state_change(Box::new(move |state| {
            let _ = ev_tx.send(Event::State(state));
            Box::pin(async {})
        }));
    }

    // publisher's control channel ("sendChannel"): preferences, ping/pong, renegotiation
    {
        let key = *key;
        let weak = Arc::downgrade(&pc);
        let shared = shared.clone();
        pc.on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
            let weak = weak.clone();
            let shared = shared.clone();
            Box::pin(async move {
                if !(dc.label().is_empty() || dc.label() == "sendChannel") {
                    return;
                }
                let dc_open = dc.clone();
                dc.on_open(Box::new(move || {
                    let dc = dc_open.clone();
                    Box::pin(async move {
                        let prefs = json!({"audio": true, "video": true, "downloads": false, "info": {"label": "Haidangshow"}});
                        let _ = dc.send_text(prefs.to_string()).await;
                    })
                }));
                let dc_msg = dc.clone();
                dc.on_message(Box::new(move |m: DataChannelMessage| {
                    let dc = dc_msg.clone();
                    let weak = weak.clone();
                    let shared = shared.clone();
                    Box::pin(async move {
                        let Ok(text) = std::str::from_utf8(&m.data) else { return };
                        let Ok(mut msg) = serde_json::from_str::<Value>(text) else { return };
                        decrypt_fields(&mut msg, &key);
                        handle_dc(msg, &dc, &weak, &key, &shared).await;
                    })
                }));
            })
        }));
    }

    // incoming tracks → decoders
    {
        let weak = Arc::downgrade(&pc);
        pc.on_track(Box::new(move |track, _receiver, _transceiver| {
            let media = media.clone();
            let pusher = pusher.clone();
            let audio = audio.clone();
            let weak = weak.clone();
            Box::pin(async move {
                let mime = track.codec().capability.mime_type.to_lowercase();
                log::info!("guest track {mime}");
                if track.kind() == RTPCodecType::Video {
                    tokio::spawn(video_track(track, mime, weak, media, pusher));
                } else {
                    tokio::spawn(audio_track(track, media, audio));
                }
            })
        }));
    }
    Ok(pc)
}

async fn handle_dc(msg: Value, dc: &Arc<RTCDataChannel>, pc: &std::sync::Weak<RTCPeerConnection>, key: &[u8; 32], shared: &Arc<GuestShared>) {
    if let Some(ping) = msg.get("ping") {
        let _ = dc.send_text(json!({"pong": ping}).to_string()).await;
        return;
    }
    if let Some(label) = msg.get("info").and_then(|i| i.get("label")).and_then(|l| l.as_str()) {
        *shared.label.lock().unwrap() = Some(label.chars().take(60).collect());
    }
    let Some(pc) = pc.upgrade() else { return };
    if let Some(desc) = msg.get("description").filter(|d| d.is_object()) {
        if desc.get("type").and_then(|t| t.as_str()) == Some("offer") {
            match answer_offer(&pc, desc).await {
                Ok(answer) => {
                    let (data, vector) = encrypt(key, &answer.to_string());
                    let _ = dc.send_text(json!({"description": data, "vector": vector}).to_string()).await;
                }
                Err(e) => log::warn!("guest renegotiation: {e}"),
            }
        }
        return;
    }
    let mut list = Vec::new();
    if let Some(a) = msg.get("candidates").and_then(|c| c.as_array()) {
        list.extend(a.iter().filter_map(parse_candidate));
    }
    if let Some(c) = msg.get("candidate").filter(|c| c.is_object()) {
        list.extend(parse_candidate(c));
    }
    for c in list {
        let _ = pc.add_ice_candidate(c).await;
    }
}

// ------------------------------------------------------------------ decoding

/// bytes → FFmpeg stdin on a plain thread (FFmpeg's pipe blocks)
fn stdin_writer(mut stdin: std::process::ChildStdin) -> crossbeam_channel::Sender<Vec<u8>> {
    let (tx, rx) = crossbeam_channel::bounded::<Vec<u8>>(256);
    std::thread::spawn(move || {
        for chunk in rx {
            if stdin.write_all(&chunk).is_err() {
                break;
            }
        }
    });
    tx
}

/// IVF container (32-byte file header + 12-byte frame headers), time base 1/90000
fn ivf_header(fourcc: &[u8; 4]) -> Vec<u8> {
    let mut h = Vec::with_capacity(32);
    h.extend_from_slice(b"DKIF");
    h.extend_from_slice(&0u16.to_le_bytes());
    h.extend_from_slice(&32u16.to_le_bytes());
    h.extend_from_slice(fourcc);
    h.extend_from_slice(&640u16.to_le_bytes());
    h.extend_from_slice(&480u16.to_le_bytes());
    h.extend_from_slice(&90000u32.to_le_bytes());
    h.extend_from_slice(&1u32.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h
}

fn ivf_frame(data: &[u8], pts: u64) -> Vec<u8> {
    let mut f = Vec::with_capacity(12 + data.len());
    f.extend_from_slice(&(data.len() as u32).to_le_bytes());
    f.extend_from_slice(&pts.to_le_bytes());
    f.extend_from_slice(data);
    f
}

/// FFmpeg reading `format` from stdin; returns the child with stdin/stdout piped
fn decoder(input_format: &str, out_args: &[String]) -> Result<Child, String> {
    let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;
    cmd.args(["-fflags", "nobuffer", "-flags", "low_delay", "-probesize", "32", "-analyzeduration", "0", "-use_wallclock_as_timestamps", "1", "-f", input_format, "-i", "pipe:0"]);
    cmd.args(out_args);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))
}

fn log_stderr(child: &mut Child, what: &'static str) {
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                log::debug!("ffmpeg {what}: {line}");
            }
        });
    }
}

async fn video_track(track: Arc<TrackRemote>, mime: String, pc: std::sync::Weak<RTCPeerConnection>, media: Arc<MediaSet>, pusher: FramePusher) {
    use webrtc::media::io::sample_builder::SampleBuilder;
    let (w, h, fps) = (pusher.width, pusher.height, 30);
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p");
    let out: Vec<String> = ["-vf", &filter, "-f", "rawvideo", "pipe:1"].iter().map(|s| s.to_string()).collect();
    let is_h264 = mime.contains("h264");
    let mut child = match decoder(if is_h264 { "h264" } else { "ivf" }, &out) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("guest video decoder: {e}");
            return;
        }
    };
    log_stderr(&mut child, "guest video");
    let input = stdin_writer(child.stdin.take().unwrap());
    let mut stdout = child.stdout.take().unwrap();
    media.children.lock().unwrap().push(child);

    // decoded frames → mixer
    let decoded = Arc::new(std::sync::atomic::AtomicU64::new(0));
    {
        let pusher = pusher.clone();
        let stop = media.stop.clone();
        let decoded = decoded.clone();
        std::thread::spawn(move || {
            let size = i420_size(w, h);
            loop {
                let mut buf = vec![0u8; size];
                if stdout.read_exact(&mut buf).is_err() || stop.load(Ordering::Relaxed) || pusher.is_stopped() {
                    break;
                }
                decoded.fetch_add(1, Ordering::Relaxed);
                pusher.push(buf);
            }
        });
    }

    if !is_h264 {
        let _ = input.send(ivf_header(b"VP80"));
    }
    let ssrc = track.ssrc();
    let request_keyframe = |pc: &std::sync::Weak<RTCPeerConnection>| {
        let pc = pc.upgrade();
        async move {
            if let Some(pc) = pc {
                let _ = pc.write_rtcp(&[Box::new(PictureLossIndication { sender_ssrc: 0, media_ssrc: ssrc })]).await;
            }
        }
    };
    request_keyframe(&pc).await;
    let mut last_pli = Instant::now();
    let mut first_ts: Option<u32> = None;

    macro_rules! pump {
        ($depacketizer:expr) => {{
            let mut builder = SampleBuilder::new(128, $depacketizer, 90000);
            loop {
                if media.stop.load(Ordering::Relaxed) {
                    break;
                }
                let packet = match tokio::time::timeout(Duration::from_secs(1), track.read_rtp()).await {
                    Ok(Ok((p, _))) => p,
                    Ok(Err(_)) => break,
                    Err(_) => continue,
                };
                builder.push(packet);
                while let Some(sample) = builder.pop() {
                    // lost packets / no picture yet: ask the guest's browser for a keyframe (max 1/s)
                    if (sample.prev_dropped_packets > 0 || decoded.load(Ordering::Relaxed) == 0) && last_pli.elapsed() > Duration::from_secs(1) {
                        last_pli = Instant::now();
                        request_keyframe(&pc).await;
                    }
                    let bytes = if is_h264 {
                        sample.data.to_vec()
                    } else {
                        let base = *first_ts.get_or_insert(sample.packet_timestamp);
                        ivf_frame(&sample.data, sample.packet_timestamp.wrapping_sub(base) as u64)
                    };
                    if input.try_send(bytes).is_err() {
                        // decoder can't keep up: drop and resync on a keyframe
                        if last_pli.elapsed() > Duration::from_secs(1) {
                            last_pli = Instant::now();
                            request_keyframe(&pc).await;
                        }
                    }
                }
            }
        }};
    }
    if is_h264 {
        pump!(webrtc::rtp::codecs::h264::H264Packet::default());
    } else {
        pump!(webrtc::rtp::codecs::vp8::Vp8Packet::default());
    }
}

/// Ogg needs Seek in webrtc-rs' writer; it never seeks, so a pipe works
struct PipeWriter(crossbeam_channel::Sender<Vec<u8>>);
impl Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.send(buf.to_vec()).map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl std::io::Seek for PipeWriter {
    fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

async fn audio_track(track: Arc<TrackRemote>, media: Arc<MediaSet>, audio: Arc<Channel>) {
    use webrtc::media::io::ogg_writer::OggWriter;
    use webrtc::media::io::Writer as _;
    let out: Vec<String> = ["-f", "f32le", "-ar", &SAMPLE_RATE.to_string(), "-ac", &CHANNELS.to_string(), "pipe:1"].iter().map(|s| s.to_string()).collect();
    let mut child = match decoder("ogg", &out) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("guest audio decoder: {e}");
            return;
        }
    };
    log_stderr(&mut child, "guest audio");
    let input = stdin_writer(child.stdin.take().unwrap());
    let stdout = child.stdout.take().unwrap();
    let stop = media.stop.clone();
    std::thread::spawn(move || pump_pcm(stdout, audio, stop));
    media.children.lock().unwrap().push(child);

    let Ok(mut ogg) = OggWriter::new(PipeWriter(input), 48000, 2) else { return };
    loop {
        if media.stop.load(Ordering::Relaxed) {
            break;
        }
        match tokio::time::timeout(Duration::from_secs(1), track.read_rtp()).await {
            Ok(Ok((p, _))) => {
                if p.payload.is_empty() {
                    continue;
                }
                if ogg.write_rtp(&p).is_err() {
                    break;
                }
            }
            Ok(Err(_)) => break,
            Err(_) => continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_link_matches_the_old_app() {
        assert_eq!(invite_url("hdabc", "Anh Minh"), "https://vdo.ninja/?push=hdabc&webcam&quality=1&label=Anh%20Minh");
        assert_eq!(invite_url("hdabc", ""), "https://vdo.ninja/?push=hdabc&webcam&quality=1");
        let id = new_stream_id();
        assert_eq!(id.len(), 12);
        assert!(id.starts_with("hd"));
    }

    #[test]
    fn encrypt_roundtrip() {
        let key = aes_key(DEFAULT_PASSWORD, SALT);
        let (data, vector) = encrypt(&key, r#"{"type":"answer","sdp":"v=0\r\n"}"#);
        assert_eq!(vector.len(), 32);
        assert_eq!(decrypt(&key, &data, &vector).unwrap(), r#"{"type":"answer","sdp":"v=0\r\n"}"#);
        assert!(decrypt(&aes_key("other", SALT), &data, &vector).is_none_or(|t| !t.contains("answer")));
    }
}
