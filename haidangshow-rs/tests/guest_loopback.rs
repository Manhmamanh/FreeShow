//! End-to-end guest test without the internet: a local relay that behaves like the VDO.Ninja
//! signaling server, and a "guest" publisher (webrtc-rs) sending VP8 + Opus made by FFmpeg.
//! Signaling is encrypted exactly like VDO.Ninja links (default password, salt "vdo.ninja").

use futures_util::{SinkExt, StreamExt};
use haidangshow::audio::Engine;
use haidangshow::guest::{aes_key, decrypt, encrypt, hashed_stream_id, Guest, GuestConfig, GuestStatus, DEFAULT_PASSWORD, SALT};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_OPUS, MIME_TYPE_VP8};
use webrtc::api::APIBuilder;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::media::io::ivf_reader::IVFReader;
use webrtc::media::io::ogg_reader::OggReader;
use webrtc::media::Sample;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;

type Clients = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>;

/// relay: "seed" registers a stream, "play" asks the seeder for an offer, anything with "UUID" is forwarded
async fn relay(listener: tokio::net::TcpListener) {
    let clients: Clients = Default::default();
    let seeds: Arc<Mutex<HashMap<String, String>>> = Default::default();
    let mut n = 0;
    loop {
        let Ok((tcp, _)) = listener.accept().await else { return };
        n += 1;
        let me = format!("client-{n}");
        let (clients, seeds) = (clients.clone(), seeds.clone());
        tokio::spawn(async move {
            let Ok(ws) = tokio_tungstenite::accept_async(tcp).await else { return };
            let (mut tx, mut rx) = ws.split();
            let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
            clients.lock().unwrap().insert(me.clone(), out_tx);
            tokio::spawn(async move {
                while let Some(m) = out_rx.recv().await {
                    if tx.send(Message::text(m)).await.is_err() {
                        break;
                    }
                }
            });
            while let Some(Ok(Message::Text(text))) = rx.next().await {
                let Ok(mut msg) = serde_json::from_str::<Value>(&text) else { continue };
                match msg.get("request").and_then(|r| r.as_str()) {
                    Some("seed") => {
                        seeds.lock().unwrap().insert(msg["streamID"].as_str().unwrap().to_string(), me.clone());
                    }
                    Some("play") => {
                        let seeder = seeds.lock().unwrap().get(msg["streamID"].as_str().unwrap()).cloned();
                        if let Some(tx) = seeder.and_then(|s| clients.lock().unwrap().get(&s).cloned()) {
                            let _ = tx.send(json!({"request": "offerSDP", "UUID": me}).to_string());
                        }
                    }
                    _ => {
                        let Some(target) = msg.get("UUID").and_then(|u| u.as_str()).map(|s| s.to_string()) else { continue };
                        msg["UUID"] = json!(me);
                        if let Some(tx) = clients.lock().unwrap().get(&target).cloned() {
                            let _ = tx.send(msg.to_string());
                        }
                    }
                }
            }
            clients.lock().unwrap().remove(&me);
        });
    }
}

fn ffmpeg_ok(args: &[&str]) -> bool {
    let Some(mut cmd) = haidangshow::ffmpeg::command() else { return false };
    cmd.args(args).status().map(|s| s.success()).unwrap_or(false)
}

/// the guest: publishes VP8 + Opus files in real time, answers pings on the data channel
async fn publisher(server: String, stream: String, ivf: std::path::PathBuf, ogg: std::path::PathBuf, got_prefs: Arc<AtomicBool>, got_pong: Arc<AtomicBool>) {
    let key = aes_key(DEFAULT_PASSWORD, SALT);
    let (ws, _) = tokio_tungstenite::connect_async(server.as_str()).await.unwrap();
    let (mut ws_tx, mut ws_rx) = ws.split();
    ws_tx.send(Message::text(json!({"request": "seed", "streamID": hashed_stream_id(&stream, DEFAULT_PASSWORD, SALT)}).to_string())).await.unwrap();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let mut pc_opt = None;
    let session = "s3ss10n1";
    loop {
        tokio::select! {
            Some(v) = out_rx.recv() => { ws_tx.send(Message::text(v.to_string())).await.unwrap(); }
            Some(Ok(Message::Text(text))) = ws_rx.next() => {
                let msg: Value = serde_json::from_str(&text).unwrap();
                let from = msg["UUID"].as_str().unwrap_or_default().to_string();
                if msg.get("request").and_then(|r| r.as_str()) == Some("offerSDP") {
                    let mut m = MediaEngine::default();
                    m.register_default_codecs().unwrap();
                    let api = APIBuilder::new().with_media_engine(m).build();
                    let pc = Arc::new(api.new_peer_connection(Default::default()).await.unwrap());
                    let video = Arc::new(TrackLocalStaticSample::new(RTCRtpCodecCapability { mime_type: MIME_TYPE_VP8.into(), ..Default::default() }, "video".into(), "guest".into()));
                    let audio = Arc::new(TrackLocalStaticSample::new(RTCRtpCodecCapability { mime_type: MIME_TYPE_OPUS.into(), clock_rate: 48000, channels: 2, ..Default::default() }, "audio".into(), "guest".into()));
                    pc.add_track(video.clone()).await.unwrap();
                    pc.add_track(audio.clone()).await.unwrap();
                    let dc = pc.create_data_channel("sendChannel", None).await.unwrap();
                    let (p, g) = (got_pong.clone(), got_prefs.clone());
                    dc.on_message(Box::new(move |m| {
                        let v: Value = serde_json::from_slice(&m.data).unwrap_or_default();
                        if v.get("pong") == Some(&json!(4242)) { p.store(true, Ordering::Relaxed); }
                        if v.get("video") == Some(&json!(true)) && v.get("audio") == Some(&json!(true)) { g.store(true, Ordering::Relaxed); }
                        Box::pin(async {})
                    }));
                    let dc2 = dc.clone();
                    dc.on_open(Box::new(move || {
                        let dc = dc2.clone();
                        Box::pin(async move {
                            let _ = dc.send_text(json!({"info": {"label": "Khách Test"}}).to_string()).await;
                            let _ = dc.send_text(json!({"ping": 4242}).to_string()).await;
                        })
                    }));
                    let (tx, to) = (out_tx.clone(), from.clone());
                    pc.on_ice_candidate(Box::new(move |c| {
                        let (tx, to) = (tx.clone(), to.clone());
                        Box::pin(async move {
                            let Some(c) = c else { return };
                            let c = c.to_json().unwrap();
                            let list = json!([{"candidate": c.candidate, "sdpMid": c.sdp_mid, "sdpMLineIndex": c.sdp_mline_index}]);
                            let (data, vector) = encrypt(&aes_key(DEFAULT_PASSWORD, SALT), &list.to_string());
                            let _ = tx.send(json!({"UUID": to, "type": "local", "candidates": data, "vector": vector, "session": "s3ss10n1"}));
                        })
                    }));
                    let offer = pc.create_offer(None).await.unwrap();
                    pc.set_local_description(offer.clone()).await.unwrap();
                    let (data, vector) = encrypt(&key, &json!({"type": "offer", "sdp": offer.sdp}).to_string());
                    out_tx.send(json!({"UUID": from, "description": data, "vector": vector, "session": session, "streamID": hashed_stream_id(&stream, DEFAULT_PASSWORD, SALT)})).unwrap();

                    // media in real time
                    let ivf = ivf.clone();
                    tokio::spawn(async move {
                        let (mut reader, _) = IVFReader::new(std::io::BufReader::new(std::fs::File::open(ivf).unwrap())).unwrap();
                        let mut tick = tokio::time::interval(Duration::from_millis(33));
                        while let Ok((frame, _)) = reader.parse_next_frame() {
                            tick.tick().await;
                            let _ = video.write_sample(&Sample { data: frame.freeze(), duration: Duration::from_millis(33), ..Default::default() }).await;
                        }
                    });
                    let ogg = ogg.clone();
                    tokio::spawn(async move {
                        let (mut reader, _) = OggReader::new(std::io::BufReader::new(std::fs::File::open(ogg).unwrap()), true).unwrap();
                        let mut tick = tokio::time::interval(Duration::from_millis(20));
                        let mut last = 0u64;
                        while let Ok((page, header)) = reader.parse_next_page() {
                            let samples = header.granule_position.saturating_sub(last);
                            last = header.granule_position;
                            if samples == 0 { continue; }
                            tick.tick().await;
                            let _ = audio.write_sample(&Sample { data: page.freeze(), duration: Duration::from_millis(samples * 1000 / 48000), ..Default::default() }).await;
                        }
                    });
                    pc_opt = Some(pc);
                } else if let Some(pc) = &pc_opt {
                    let mut msg = msg.clone();
                    if let (Some(d), Some(v)) = (msg["description"].as_str(), msg["vector"].as_str()) {
                        assert_eq!(msg["session"], json!(session), "answer must echo the session");
                        let answer: Value = serde_json::from_str(&decrypt(&key, d, v).unwrap()).unwrap();
                        pc.set_remote_description(RTCSessionDescription::answer(answer["sdp"].as_str().unwrap().to_string()).unwrap()).await.unwrap();
                    } else if let (Some(c), Some(v)) = (msg["candidates"].as_str(), msg["vector"].as_str()) {
                        assert_eq!(msg["type"], json!("remote"), "viewer candidates are type remote");
                        msg["candidates"] = serde_json::from_str(&decrypt(&key, c, v).unwrap()).unwrap();
                        for c in msg["candidates"].as_array().unwrap() {
                            let _ = pc.add_ice_candidate(RTCIceCandidateInit { candidate: c["candidate"].as_str().unwrap().into(), sdp_mid: c["sdpMid"].as_str().map(|s| s.into()), sdp_mline_index: c["sdpMLineIndex"].as_u64().map(|n| n as u16), username_fragment: None }).await;
                        }
                    }
                }
            }
            else => break,
        }
    }
}

#[test]
fn guest_receives_picture_and_sound_through_vdo_ninja_style_signaling() {
    let dir = std::env::temp_dir().join(format!("hds-guest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (ivf, ogg) = (dir.join("v.ivf"), dir.join("a.ogg"));
    // 12 s of moving colour bars in VP8 and a 440 Hz tone in Opus
    let made = ffmpeg_ok(&["-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30", "-t", "12", "-c:v", "libvpx", "-deadline", "realtime", "-g", "30", "-b:v", "800k", ivf.to_str().unwrap()])
        && ffmpeg_ok(&["-y", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "12", "-ac", "2", "-c:a", "libopus", "-page_duration", "20000", ogg.to_str().unwrap()]);
    if !made {
        eprintln!("skipped: FFmpeg without libvpx/libopus");
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let server = format!("ws://{}", listener.local_addr().unwrap());
    rt.spawn(relay(listener));
    let stream = "hdloopback01".to_string();
    let (got_prefs, got_pong) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    rt.spawn(publisher(server.clone(), stream.clone(), ivf, ogg, got_prefs.clone(), got_pong.clone()));

    let engine = Engine::start(false);
    let channel = engine.channel(7);
    let tap = channel.tap();
    let mut cfg = GuestConfig::new(&stream, 640, 360, 30);
    cfg.server = server;
    cfg.ice_servers.clear();
    let guest = Guest::start(cfg, channel);

    let start = Instant::now();
    let mut peak = 0f32;
    while start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(200));
        while let Ok(b) = tap.try_recv() {
            peak = b.iter().fold(peak, |m, s| m.max(s.abs()));
        }
        if guest.source.frame_count() > 90 && peak > 0.05 && got_pong.load(Ordering::Relaxed) {
            break;
        }
    }
    println!("status {:?} frames {} peak {peak} prefs {} pong {} label {:?}", guest.status(), guest.source.frame_count(), got_prefs.load(Ordering::Relaxed), got_pong.load(Ordering::Relaxed), guest.label());
    assert_eq!(guest.status(), GuestStatus::Live);
    assert!(guest.source.frame_count() > 90, "decoded frames");
    let f = guest.source.latest().unwrap();
    assert_eq!((f.width, f.height), (640, 360));
    // colour bars, not the black placeholder: luma varies across the picture
    let luma = &f.data[..640 * 360];
    let (min, max) = luma.iter().fold((255u8, 0u8), |(a, b), &y| (a.min(y), b.max(y)));
    assert!(max as i32 - min as i32 > 100, "picture has content ({min}..{max})");
    assert!(peak > 0.05, "guest sound reaches the mixer (peak {peak})");
    assert!(got_prefs.load(Ordering::Relaxed), "viewer sends audio/video preferences on the data channel");
    assert!(got_pong.load(Ordering::Relaxed), "viewer answers ping with pong");
    assert_eq!(guest.label().as_deref(), Some("Khách Test"));
    drop(guest);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_a_guest_closes_its_connection() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    // count open websocket connections on the server side
    let open = Arc::new(std::sync::atomic::AtomicI32::new(0));
    let o = open.clone();
    rt.spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let o = o.clone();
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else { return };
                o.fetch_add(1, Ordering::SeqCst);
                while let Some(Ok(_)) = ws.next().await {}
                o.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    let engine = Engine::start(false);
    let mut cfg = GuestConfig::new("hdnobody", 64, 36, 30);
    cfg.server = format!("ws://{addr}");
    let guest = Guest::start(cfg, engine.channel(1));
    let t = Instant::now();
    while guest.status() != GuestStatus::Waiting && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(guest.status(), GuestStatus::Waiting);
    assert_eq!(open.load(Ordering::SeqCst), 1);
    drop(guest);
    let t = Instant::now();
    while open.load(Ordering::SeqCst) > 0 && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(open.load(Ordering::SeqCst), 0, "connection closed after the guest slot is removed");
}
