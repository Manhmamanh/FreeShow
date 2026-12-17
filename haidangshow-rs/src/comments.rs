//! Audience comments from Social Stream Ninja (YouTube, Facebook, TikTok, Twitch… chat in one
//! place). The mixer listens on the relay server's chat channel:
//! `wss://io.socialstream.ninja/join/<session>/4` — the Social Stream Ninja extension must have
//! "Enable remote API control" and "Send chat messages to API server" switched on.
//! Comments also come in through the LAN API (`comment` action) or are typed in by hand.

use crate::overlay::{plain_text, Comment};
use futures_util::StreamExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

pub const SSN_SERVER: &str = "wss://io.socialstream.ninja";
/// channel the extension sends chat on
pub const SSN_CHAT_CHANNEL: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedStatus {
    Connecting,
    Connected,
    Error(String),
}

impl FeedStatus {
    pub fn label(&self) -> String {
        match self {
            FeedStatus::Connecting => "Đang kết nối Social Stream Ninja…".into(),
            FeedStatus::Connected => "Đã kết nối · chờ bình luận".into(),
            FeedStatus::Error(e) => format!("Lỗi: {e} · thử lại sau 5 giây"),
        }
    }
}

/// a chat message from Social Stream Ninja as a comment (None for events / private messages)
pub fn parse_ssn(text: &str) -> Option<Comment> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    // either the message itself or {"action":"content","value":{…}}
    let m = match v.get("action").and_then(|a| a.as_str()) {
        Some(a) if a.starts_with("content") => v.get("value")?,
        Some(_) => return None,
        None => &v,
    };
    let s = |k: &str| m.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if m.get("private").and_then(|p| p.as_bool()) == Some(true) {
        return None;
    }
    let name = plain_text(&s("chatname"));
    let raw = s("chatmessage");
    let text = if m.get("textonly").and_then(|t| t.as_bool()) == Some(true) { raw.split_whitespace().collect::<Vec<_>>().join(" ") } else { plain_text(&raw) };
    let donation = plain_text(&s("hasDonation"));
    if text.is_empty() && donation.is_empty() {
        return None;
    }
    if name.is_empty() && text.is_empty() {
        return None;
    }
    let id = m.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
    Some(Comment { id, name: if name.is_empty() { "Khán giả".into() } else { name }, text, platform: s("type").to_ascii_lowercase(), donation })
}

/// a session id as typed (or the whole dock / overlay link pasted): just the id
pub fn session_from(input: &str) -> String {
    let t = input.trim();
    if let Some(i) = t.find("session=") {
        return t[i + 8..].split(['&', '#']).next().unwrap_or("").trim().to_string();
    }
    t.to_string()
}

/// listens to one Social Stream Ninja session until dropped
pub struct SsnFeed {
    pub session: String,
    pub comments: Receiver<Comment>,
    status: Arc<Mutex<FeedStatus>>,
    stop: Arc<AtomicBool>,
}

impl SsnFeed {
    pub fn start(session: &str) -> Self {
        Self::start_at(SSN_SERVER, session)
    }

    /// `server` is ws(s)://host (tests use a local one)
    pub fn start_at(server: &str, session: &str) -> Self {
        let session = session_from(session);
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(FeedStatus::Connecting));
        let stop = Arc::new(AtomicBool::new(false));
        let url = format!("{server}/join/{session}/{SSN_CHAT_CHANNEL}");
        let (st, sp) = (status.clone(), stop.clone());
        crate::guest::runtime().spawn(async move { listen(url, tx, st, sp).await });
        Self { session, comments: rx, status, stop }
    }

    pub fn status(&self) -> FeedStatus {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for SsnFeed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

async fn listen(url: String, tx: Sender<Comment>, status: Arc<Mutex<FeedStatus>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        *status.lock().unwrap() = FeedStatus::Connecting;
        match tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(url.as_str())).await {
            Ok(Ok((mut ws, _))) => {
                *status.lock().unwrap() = FeedStatus::Connected;
                let mut tick = tokio::time::interval(Duration::from_millis(500));
                let err = loop {
                    tokio::select! {
                        msg = ws.next() => match msg {
                            Some(Ok(Message::Text(t))) => {
                                if let Some(c) = parse_ssn(&t) {
                                    if tx.send(c).is_err() {
                                        return;
                                    }
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => break "máy chủ đóng kết nối".to_string(),
                            Some(Ok(_)) => {}
                            Some(Err(e)) => break e.to_string(),
                        },
                        _ = tick.tick() => {
                            if stop.load(Ordering::Relaxed) {
                                let _ = ws.close(None).await;
                                return;
                            }
                        }
                    }
                };
                *status.lock().unwrap() = FeedStatus::Error(err);
            }
            Ok(Err(e)) => *status.lock().unwrap() = FeedStatus::Error(e.to_string()),
            Err(_) => *status.lock().unwrap() = FeedStatus::Error("hết thời gian chờ".into()),
        }
        for _ in 0..10 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_social_stream_ninja_messages() {
        let c = parse_ssn(r#"{"chatname":"Lan Anh","chatmessage":"Xin chào <img src='x' alt=\":)\"> mọi người","type":"youtube","id":42}"#).unwrap();
        assert_eq!((c.name.as_str(), c.text.as_str(), c.platform.as_str(), c.id), ("Lan Anh", "Xin chào :) mọi người", "youtube", 42));
        let c = parse_ssn(r#"{"action":"content","value":{"chatname":"Bo","chatmessage":"hi","type":"Facebook","hasDonation":"$5"}}"#).unwrap();
        assert_eq!((c.platform.as_str(), c.donation.as_str()), ("facebook", "$5"));
        assert!(parse_ssn(r#"{"chatname":"A","chatmessage":"secret","private":true}"#).is_none());
        assert!(parse_ssn(r#"{"action":"clear"}"#).is_none());
        assert!(parse_ssn(r#"{"chatname":"A","chatmessage":""}"#).is_none());
        assert!(parse_ssn("not json").is_none());
        assert_eq!(session_from("https://socialstream.ninja/dock.html?session=AbC123&server"), "AbC123");
        assert_eq!(session_from(" AbC123 "), "AbC123");
    }

    /// a local server speaking like io.socialstream.ninja: the feed joins /join/<session>/4,
    /// takes the chat, and comes back after the server drops it
    #[test]
    fn feed_joins_the_chat_channel_and_reconnects() {
        use futures_util::SinkExt;
        let rt = crate::guest::runtime();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (path_tx, path_rx) = channel::<String>();
        rt.spawn(async move {
            for round in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let ptx = path_tx.clone();
                let cb = move |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    let _ = ptx.send(req.uri().path().to_string());
                    Ok(resp)
                };
                let mut ws = tokio_tungstenite::accept_hdr_async(tcp, cb).await.unwrap();
                let msg = format!(r#"{{"chatname":"Khách {round}","chatmessage":"Xin chào lần {round}","type":"facebook","id":{round}}}"#);
                ws.send(Message::text(msg)).await.unwrap();
                ws.send(Message::text(r#"{"action":"clear"}"#)).await.unwrap();
                tokio::time::sleep(Duration::from_millis(200)).await;
                let _ = ws.close(None).await;
            }
        });
        let feed = SsnFeed::start_at(&format!("ws://127.0.0.1:{port}"), "https://socialstream.ninja/dock.html?session=TEST01");
        let first = feed.comments.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((first.name.as_str(), first.text.as_str(), first.platform.as_str()), ("Khách 0", "Xin chào lần 0", "facebook"));
        assert_eq!(path_rx.recv_timeout(Duration::from_secs(1)).unwrap(), "/join/TEST01/4");
        // the server closed: the feed waits 5 s and joins again
        let second = feed.comments.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(second.name, "Khách 1");
        assert!(feed.comments.try_recv().is_err(), "the clear action is not a comment");
    }
}
