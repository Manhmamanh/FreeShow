//! Network streams as inputs: SRT (built in: caller or listener, passphrase, latency), and RTSP,
//! RTMP, HLS / HTTP, UDP through FFmpeg. The input reconnects by itself when the stream drops.
//!
//! The FFmpeg bundled with the macOS app has no SRT, so SRT is received here (srt-tokio) and its
//! MPEG-TS bytes are fed to FFmpeg's standard input.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrtUrl {
    /// wait for the sender (OBS, Larix, encoder) to call this machine
    pub listener: bool,
    pub host: String,
    pub port: u16,
    pub passphrase: Option<String>,
    pub latency_ms: u32,
    pub stream_id: Option<String>,
}

impl SrtUrl {
    /// srt://host:port?mode=listener&passphrase=…&latency=… (latency in ms; FFmpeg-style µs values
    /// above 20 000 are understood too)
    pub fn parse(url: &str) -> Option<Self> {
        let rest = url.trim().strip_prefix("srt://")?;
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        let addr = addr.trim_end_matches('/');
        let (host, port) = addr.rsplit_once(':')?;
        let port: u16 = port.parse().ok()?;
        let mut out = Self { listener: false, host: host.trim_matches(['[', ']']).to_string(), port, passphrase: None, latency_ms: 120, stream_id: None };
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let v = percent_decode(v);
            match k.to_ascii_lowercase().as_str() {
                "mode" => out.listener = v.eq_ignore_ascii_case("listener") || v.eq_ignore_ascii_case("server"),
                "passphrase" | "pass" if !v.is_empty() => out.passphrase = Some(v),
                "latency" | "rcvlatency" => {
                    if let Ok(n) = v.parse::<u64>() {
                        out.latency_ms = if n > 20_000 { (n / 1000) as u32 } else { n as u32 };
                    }
                }
                "streamid" if !v.is_empty() => out.stream_id = Some(v),
                _ => {}
            }
        }
        // srt://:9000 or srt://0.0.0.0:9000 can only be a listener
        if out.host.is_empty() || out.host == "0.0.0.0" {
            out.listener = true;
        }
        Some(out)
    }

    pub fn to_url(&self) -> String {
        let host = if self.listener && self.host.is_empty() { "0.0.0.0" } else { &self.host };
        let mut u = format!("srt://{host}:{}?mode={}&latency={}", self.port, if self.listener { "listener" } else { "caller" }, self.latency_ms);
        if let Some(p) = &self.passphrase {
            u.push_str("&passphrase=");
            u.push_str(&percent_encode(p));
        }
        if let Some(s) = &self.stream_id {
            u.push_str("&streamid=");
            u.push_str(&percent_encode(s));
        }
        u
    }

    /// short text for the source tile
    pub fn describe(&self) -> String {
        if self.listener {
            format!("SRT chờ ở cổng {}", self.port)
        } else {
            format!("SRT {}:{}", self.host, self.port)
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn percent_encode(s: &str) -> String {
    s.bytes().map(|c| if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") }).collect()
}

/// what kind of address this is (None when it is not a network stream)
pub fn protocol(url: &str) -> Option<&'static str> {
    let u = url.trim().to_ascii_lowercase();
    [("srt://", "SRT"), ("rtsp://", "RTSP"), ("rtsps://", "RTSP"), ("rtmp://", "RTMP"), ("rtmps://", "RTMP"), ("udp://", "UDP"), ("rtp://", "RTP"), ("http://", "HTTP"), ("https://", "HTTP")].into_iter().find(|(p, _)| u.starts_with(p)).map(|(_, n)| if n == "HTTP" && u.contains(".m3u8") { "HLS" } else { n })
}

/// FFmpeg input options for a stream it opens itself (everything but SRT)
pub fn ffmpeg_input_args(url: &str) -> Vec<String> {
    let s = |v: &str| v.to_string();
    // quick start: 1 s / 1 MB to find the streams ("-fflags nobuffer" / "-flags low_delay" are
    // left out: with them H.264 with B-frames gives no picture at all)
    let low_delay = [s("-probesize"), s("1000000"), s("-analyzeduration"), s("1000000")];
    let mut a = vec![];
    match protocol(url) {
        Some("RTSP") => {
            // TCP: no lost packets through Wi-Fi / routers; 8 s without data = reconnect
            a.extend([s("-rtsp_transport"), s("tcp"), s("-timeout"), s("8000000")]);
            a.extend(low_delay);
        }
        Some("HLS") | Some("HTTP") => {
            // read at the stream's own speed (a recorded HLS would otherwise race)
            a.extend([s("-re"), s("-reconnect"), s("1"), s("-reconnect_streamed"), s("1"), s("-reconnect_delay_max"), s("5"), s("-rw_timeout"), s("10000000")]);
        }
        Some("RTMP") | Some("UDP") | Some("RTP") => a.extend(low_delay),
        _ => {}
    }
    a.extend([s("-i"), url.trim().to_string()]);
    a
}

/// what to show while waiting / after the stream dropped
pub fn waiting_text(url: &str) -> String {
    match SrtUrl::parse(url) {
        Some(s) if s.listener => format!("Đang chờ máy gửi SRT vào cổng {}…", s.port),
        Some(s) => format!("Đang gọi SRT {}:{}…", s.host, s.port),
        None => format!("Đang kết nối {}…", protocol(url).unwrap_or("luồng")),
    }
}

async fn wait_stop(stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// receive one SRT connection, handing every received chunk (MPEG-TS) to `sink` until the sender
/// stops, 6 s pass without data, `sink` returns false or `stop` is set. `connected` is called once
/// the other side is there.
pub fn srt_receive(url: &SrtUrl, stop: &AtomicBool, mut connected: impl FnMut(), mut sink: impl FnMut(&[u8]) -> bool) -> Result<(), String> {
    use futures_util::StreamExt;
    use srt_tokio::SrtSocket;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let mut b = SrtSocket::builder().latency(Duration::from_millis(url.latency_ms.clamp(20, 8000) as u64));
        if let Some(p) = &url.passphrase {
            if !(10..=79).contains(&p.chars().count()) {
                return Err("Mật khẩu SRT phải dài 10–79 ký tự".to_string());
            }
            b = b.encryption(16, p.clone());
        }
        let open = async {
            if url.listener {
                b.listen_on(url.port).await
            } else {
                let addr = format!("{}:{}", url.host, url.port);
                // resolve names (srt-tokio wants an address)
                let ip = tokio::net::lookup_host(&addr).await?.next().ok_or_else(|| std::io::Error::other("không tìm thấy máy"))?;
                b.call(ip, url.stream_id.as_deref()).await
            }
        };
        let mut socket = tokio::select! {
            s = open => s.map_err(|e| format!("SRT: {e}"))?,
            _ = wait_stop(stop) => return Ok(()),
        };
        connected();
        loop {
            let next = tokio::select! {
                p = tokio::time::timeout(Duration::from_secs(6), socket.next()) => p,
                _ = wait_stop(stop) => return Ok(()),
            };
            match next {
                Ok(Some(Ok((_, bytes)))) => {
                    if !sink(&bytes) {
                        return Ok(());
                    }
                }
                Ok(Some(Err(e))) => return Err(format!("SRT: {e}")),
                Ok(None) => return Ok(()),
                Err(_) => return Err("SRT: 6 giây không có dữ liệu".into()),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_addresses() {
        let u = SrtUrl::parse("srt://192.168.1.20:9000?mode=caller&latency=200&passphrase=mat%20khau%2012").unwrap();
        assert_eq!((u.listener, u.host.as_str(), u.port, u.latency_ms), (false, "192.168.1.20", 9000, 200));
        assert_eq!(u.passphrase.as_deref(), Some("mat khau 12"));
        assert_eq!(SrtUrl::parse(&u.to_url()).unwrap(), u);
        // FFmpeg-style latency in µs, listener without host
        let l = SrtUrl::parse("srt://:9001?latency=120000").unwrap();
        assert!(l.listener);
        assert_eq!((l.port, l.latency_ms), (9001, 120));
        assert!(SrtUrl::parse("rtsp://cam/stream").is_none());
        assert!(SrtUrl::parse("srt://host").is_none());
    }

    #[test]
    fn protocols_and_ffmpeg_options() {
        assert_eq!(protocol("rtsp://10.0.0.5:554/h264"), Some("RTSP"));
        assert_eq!(protocol("https://x.y/live/index.m3u8"), Some("HLS"));
        assert_eq!(protocol("SRT://a:1"), Some("SRT"));
        assert_eq!(protocol("/Users/a/video.mp4"), None);
        let a = ffmpeg_input_args("rtsp://10.0.0.5/stream");
        assert!(a.windows(2).any(|w| w == ["-rtsp_transport", "tcp"]));
        assert_eq!(a.last().unwrap(), "rtsp://10.0.0.5/stream");
        assert!(ffmpeg_input_args("https://x/a.m3u8").contains(&"-re".to_string()));
    }

    /// FFmpeg (with libsrt) sends a test picture over SRT; our listener receives MPEG-TS
    #[test]
    #[ignore]
    fn live_srt_listener_receives_ffmpeg() {
        let Some(ff) = crate::ffmpeg::ffmpeg_path() else { return };
        let url = SrtUrl::parse("srt://0.0.0.0:9123?mode=listener&passphrase=haidangshow123").unwrap();
        let stop = AtomicBool::new(false);
        let mut child = std::process::Command::new(ff)
            .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25", "-t", "4", "-c:v", "libx264", "-f", "mpegts", "srt://127.0.0.1:9123?mode=caller&passphrase=haidangshow123&pbkeylen=16"])
            .spawn()
            .unwrap();
        let mut got = 0usize;
        let mut ok = false;
        let r = srt_receive(&url, &stop, || ok = true, |b| {
            got += b.len();
            got < 200_000
        });
        let _ = child.kill();
        let _ = child.wait();
        assert!(ok, "connected: {r:?}");
        assert!(got > 10_000, "received {got} bytes: {r:?}");
    }
}
