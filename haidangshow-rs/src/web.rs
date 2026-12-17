//! Website source: a hidden (headless) Chrome / Edge / Chromium / Brave already installed on the Mac,
//! driven over the DevTools protocol. Page.startScreencast sends a JPEG every time the page changes;
//! frames are decoded and shown on a fixed canvas. The page's sound is muted (not captured).

use crate::guest::{connect_ws, runtime};
use crate::source::{FramePusher, Source};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// installed Chromium-based browser (env HAIDANGSHOW_CHROME first)
pub fn find_browser() -> Option<PathBuf> {
    let mut list: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("HAIDANGSHOW_CHROME") {
        list.push(p.into());
    }
    let apps = [
        "Google Chrome.app/Contents/MacOS/Google Chrome",
        "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "Chromium.app/Contents/MacOS/Chromium",
        "Brave Browser.app/Contents/MacOS/Brave Browser",
        "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    ];
    for app in apps {
        list.push(PathBuf::from("/Applications").join(app));
        if let Some(home) = std::env::var_os("HOME") {
            list.push(PathBuf::from(home).join("Applications").join(app));
        }
    }
    for p in ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/microsoft-edge", "/opt/pw-browsers/chromium"] {
        list.push(p.into());
    }
    list.into_iter().find(|p| p.is_file())
}

/// "vnexpress.net" → "https://vnexpress.net"
pub fn normalize_url(input: &str) -> String {
    let t = input.trim();
    if t.contains("://") || t.starts_with("about:") || t.starts_with("data:") {
        t.to_string()
    } else if t.starts_with("localhost") || t.starts_with("127.") {
        format!("http://{t}")
    } else {
        format!("https://{t}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WebStatus {
    Starting,
    Loading,
    Ready,
    Error(String),
}

impl WebStatus {
    pub fn label(&self) -> String {
        match self {
            WebStatus::Starting => "Đang mở trình duyệt…".into(),
            WebStatus::Loading => "Đang tải trang…".into(),
            WebStatus::Ready => String::new(),
            WebStatus::Error(e) => e.clone(),
        }
    }
}

enum Cmd {
    Navigate(String),
    Reload,
    Scroll(f64),
    /// run JavaScript in the page (graphics templates)
    Eval(String),
}

struct Shared {
    status: Mutex<WebStatus>,
    title: Mutex<String>,
    stop: AtomicBool,
}

pub struct WebPage {
    shared: Arc<Shared>,
    cmd: mpsc::UnboundedSender<Cmd>,
    pub source: Arc<Source>,
}

impl WebPage {
    pub fn open(url: &str, w: u32, h: u32) -> Self {
        Self::start(url, w, h, false)
    }

    /// page on a transparent background (graphics templates laid over the program)
    pub fn open_transparent(url: &str, w: u32, h: u32) -> Self {
        Self::start(url, w, h, true)
    }

    /// graphics template on a transparent background that may load the module scripts next to it
    /// (`file://` pages are otherwise blocked from importing their own `.mjs` files)
    pub fn open_template(url: &str, w: u32, h: u32) -> Self {
        Self::start_with(url, w, h, true, true)
    }

    fn start(url: &str, w: u32, h: u32, transparent: bool) -> Self {
        Self::start_with(url, w, h, transparent, false)
    }

    fn start_with(url: &str, w: u32, h: u32, transparent: bool, local_files: bool) -> Self {
        let (source, pusher) = Source::pushed(w, h);
        let shared = Arc::new(Shared { status: Mutex::new(WebStatus::Starting), title: Mutex::new(String::new()), stop: AtomicBool::new(false) });
        let (tx, rx) = mpsc::unbounded_channel();
        let s = shared.clone();
        let url = normalize_url(url);
        runtime().spawn(async move {
            if let Err(e) = run(url, w, h, transparent, local_files, s.clone(), pusher, rx).await {
                log::warn!("web: {e}");
                *s.status.lock().unwrap() = WebStatus::Error(e);
            }
        });
        Self { shared, cmd: tx, source: Arc::new(source) }
    }

    pub fn status(&self) -> WebStatus {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn title(&self) -> String {
        self.shared.title.lock().unwrap().clone()
    }

    pub fn navigate(&self, url: &str) {
        let _ = self.cmd.send(Cmd::Navigate(normalize_url(url)));
    }

    pub fn reload(&self) {
        let _ = self.cmd.send(Cmd::Reload);
    }

    /// scroll by `dy` pixels (positive = down)
    pub fn scroll(&self, dy: f64) {
        let _ = self.cmd.send(Cmd::Scroll(dy));
    }

    /// run JavaScript in the page
    pub fn eval(&self, js: &str) {
        let _ = self.cmd.send(Cmd::Eval(js.to_string()));
    }
}

impl Drop for WebPage {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// the browser process (killed with its temporary profile when dropped)
struct Browser {
    child: Child,
    profile: PathBuf,
    /// closes the browser if the app itself dies without dropping this (crash, Force Quit)
    watchdog: Option<Child>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // the browser first, its watchdog after: when the app exits while this runs (quitting
        // ends the async task that owns the browser half way), whichever is left still goes
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(w) = self.watchdog.as_mut() {
            let _ = w.kill();
            let _ = w.wait();
        }
        // the browser's helper processes can still be writing for a moment
        for _ in 0..3 {
            if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
}

/// a small shell loop that closes the browser `chrome` once this app is gone, so a crash or a
/// Force Quit does not leave a headless Chrome running in the background
#[cfg(unix)]
fn watchdog(chrome: u32) -> Option<Child> {
    let app = std::process::id();
    let script = format!("while kill -0 {app} 2>/dev/null && kill -0 {chrome} 2>/dev/null; do sleep 2; done; kill -0 {app} 2>/dev/null || kill {chrome} 2>/dev/null; exit 0");
    Command::new("/bin/sh").arg("-c").arg(script).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
}

#[cfg(not(unix))]
fn watchdog(_chrome: u32) -> Option<Child> {
    None
}

const PROFILE_PREFIX: &str = "haidangshow-web-";

/// browsers and temporary profiles left by an earlier run that did not shut down cleanly
/// (crash, Force Quit): called once when the app starts
pub fn clean_stale_profiles() {
    let me = std::process::id();
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return };
    let stale: Vec<PathBuf> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let pid = name.strip_prefix(PROFILE_PREFIX).and_then(|r| r.split('-').next()).and_then(|n| n.parse::<u32>().ok());
            pid.is_some_and(|pid| pid != me && !process_alive(pid))
        })
        .collect();
    if stale.is_empty() {
        return;
    }
    #[cfg(unix)]
    if let Ok(out) = Command::new("ps").args(["-axo", "pid=,command="]).output() {
        let args: Vec<String> = stale.iter().map(|p| format!("--user-data-dir={}", p.display())).collect();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let line = line.trim_start();
            let (pid, command) = line.split_once(' ').unwrap_or((line, ""));
            if command.split_whitespace().any(|a| args.iter().any(|x| x == a)) {
                if let Ok(pid) = pid.trim().parse::<i32>() {
                    // SAFETY: plain libc call on a browser started with one of our dead profiles
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                }
            }
        }
    }
    for p in stale {
        let _ = std::fs::remove_dir_all(p);
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks that the process exists
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    true
}

fn launch(w: u32, h: u32, local_files: bool) -> Result<(Browser, String), String> {
    let exe = find_browser().ok_or("Cần cài Google Chrome hoặc Microsoft Edge để mở website")?;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let profile = std::env::temp_dir().join(format!("{PROFILE_PREFIX}{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let mut cmd = Command::new(&exe);
    cmd.args([
        "--headless=new",
        "--remote-debugging-port=0",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-renderer-backgrounding",
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        "--hide-scrollbars",
        "--mute-audio",
        "--autoplay-policy=no-user-gesture-required",
        "--force-device-scale-factor=1",
    ]);
    if local_files {
        cmd.arg("--allow-file-access-from-files");
    }
    cmd.arg(format!("--window-size={w},{h}"));
    cmd.arg(format!("--user-data-dir={}", profile.display()));
    #[cfg(unix)]
    // SAFETY: plain libc call
    if unsafe { libc::geteuid() } == 0 {
        cmd.arg("--no-sandbox");
    }
    cmd.arg("about:blank");
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Không mở được trình duyệt: {e}"))?;
    let stderr = child.stderr.take().unwrap();
    let watchdog = watchdog(child.id());
    let browser = Browser { child, profile, watchdog };
    // "DevTools listening on ws://127.0.0.1:PORT/devtools/browser/ID"
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut sent = false;
        for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
            if !sent {
                if let Some(i) = line.find("ws://") {
                    let _ = tx.send(line[i..].trim().to_string());
                    sent = true;
                }
            }
        }
    });
    let ws = rx.recv_timeout(Duration::from_secs(20)).map_err(|_| "Trình duyệt không phản hồi".to_string())?;
    Ok((browser, ws))
}

struct Cdp {
    tx: futures_util::stream::SplitSink<crate::guest::Ws, Message>,
    next_id: u64,
}

impl Cdp {
    async fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64, String> {
        self.next_id += 1;
        let mut msg = json!({"id": self.next_id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        self.tx.send(Message::text(msg.to_string())).await.map_err(|e| e.to_string())?;
        Ok(self.next_id)
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(url: String, w: u32, h: u32, transparent: bool, local_files: bool, shared: Arc<Shared>, pusher: FramePusher, mut cmds: mpsc::UnboundedReceiver<Cmd>) -> Result<(), String> {
    let (browser, ws_url) = tokio::task::spawn_blocking(move || launch(w, h, local_files)).await.map_err(|e| e.to_string())??;
    let _browser = browser;
    let ws = connect_ws(&ws_url).await?;
    let (tx, mut rx) = ws.split();
    let mut cdp = Cdp { tx, next_id: 0 };

    // the page the browser opened
    let get_targets = cdp.send("Target.getTargets", json!({}), None).await?;
    let mut session: Option<String> = None;
    let mut attach_id = 0;
    let decoding = Arc::new(AtomicBool::new(false));
    let pending: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    // screencast (re)start bookkeeping: navigations detach the page for a moment, so restarts are
    // scheduled, retried on error, and repeated if no frame shows up
    let mut kick_at: Option<Instant> = None;
    let mut start_id = 0u64;
    let mut frame_wait: Option<Instant> = None;
    let mut kicks = 0u32;
    // a transparent page needs PNG frames (JPEG has no alpha)
    let cast = if transparent { json!({"format": "png", "maxWidth": w, "maxHeight": h, "everyNthFrame": 1}) } else { json!({"format": "jpeg", "quality": 85, "maxWidth": w, "maxHeight": h, "everyNthFrame": 1}) };
    let background = if transparent { json!({"color": {"r": 0, "g": 0, "b": 0, "a": 0}}) } else { json!({"color": {"r": 255, "g": 255, "b": 255, "a": 1}}) };
    // scripts sent before the page is attached run once it is
    let mut queued: Vec<String> = Vec::new();

    loop {
        tokio::select! {
            msg = rx.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(_)) => continue,
                    _ => return Err("Trình duyệt đã đóng".into()),
                };
                let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
                if std::env::var("HDS_WEB_DEBUG").is_ok() && !text.contains("screencastFrame") {
                    eprintln!("CDP < {}", &text[..text.len().min(300)]);
                }
                let id = msg.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
                if id != 0 && id == start_id && msg.get("error").is_some() {
                    kick_at = Some(Instant::now() + Duration::from_millis(200));
                }
                if id == get_targets {
                    let target = msg["result"]["targetInfos"].as_array().and_then(|a| a.iter().find(|t| t["type"] == "page")).and_then(|t| t["targetId"].as_str()).map(|s| s.to_string());
                    let target = match target {
                        Some(t) => t,
                        None => return Err("Không tìm thấy tab trình duyệt".into()),
                    };
                    attach_id = cdp.send("Target.attachToTarget", json!({"targetId": target, "flatten": true}), None).await?;
                } else if id != 0 && id == attach_id {
                    let sid = msg["result"]["sessionId"].as_str().ok_or("attach failed")?.to_string();
                    let s = Some(sid.as_str());
                    cdp.send("Page.enable", json!({}), s).await?;
                    cdp.send("Emulation.setDeviceMetricsOverride", json!({"width": w, "height": h, "deviceScaleFactor": 1, "mobile": false}), s).await?;
                    cdp.send("Emulation.setDefaultBackgroundColorOverride", background.clone(), s).await?;
                    cdp.send("Page.startScreencast", cast.clone(), s).await?;
                    cdp.send("Page.navigate", json!({"url": url}), s).await?;
                    *shared.status.lock().unwrap() = WebStatus::Loading;
                    for js in queued.drain(..) {
                        cdp.send("Runtime.evaluate", json!({"expression": js}), s).await?;
                    }
                    session = Some(sid);
                }
                match msg.get("method").and_then(|m| m.as_str()) {
                    Some("Page.screencastFrame") => {
                        let p = &msg["params"];
                        let ack = p["sessionId"].clone();
                        frame_wait = None;
                        cdp.send("Page.screencastFrameAck", json!({"sessionId": ack}), session.as_deref()).await?;
                        // keep only the newest frame while decoding (a still page sends its last frame once:
                        // it must never be dropped)
                        *pending.lock().unwrap() = Some(p["data"].as_str().unwrap_or_default().to_string());
                        if decoding.swap(true, Ordering::AcqRel) {
                            continue;
                        }
                        let (pusher, decoding, shared, pending) = (pusher.clone(), decoding.clone(), shared.clone(), pending.clone());
                        tokio::task::spawn_blocking(move || loop {
                            let next = pending.lock().unwrap().take();
                            let Some(data) = next else {
                                decoding.store(false, Ordering::Release);
                                // a frame may have arrived between take() and store(false)
                                if pending.lock().unwrap().is_some() && !decoding.swap(true, Ordering::AcqRel) {
                                    continue;
                                }
                                break;
                            };
                            if let Some(rgba) = decode_frame(&data, pusher.width, pusher.height, transparent) {
                                pusher.push_rgba(rgba);
                                let mut st = shared.status.lock().unwrap();
                                if *st == WebStatus::Loading {
                                    *st = WebStatus::Ready;
                                }
                            }
                        });
                    }
                    Some("Page.loadEventFired") => {
                        let mut st = shared.status.lock().unwrap();
                        if *st == WebStatus::Loading {
                            *st = WebStatus::Ready;
                        }
                    }
                    Some("Page.frameNavigated") if msg["params"]["frame"].get("parentId").is_none() => {
                        let u = msg["params"]["frame"]["url"].as_str().unwrap_or_default();
                        *shared.title.lock().unwrap() = u.to_string();
                        // a navigation can swap the renderer: start the screencast again shortly
                        kick_at = Some(Instant::now() + Duration::from_millis(100));
                        kicks = 0;
                    }
                    Some("Page.frameStoppedLoading") => {
                        kick_at.get_or_insert(Instant::now() + Duration::from_millis(100));
                        kicks = 0;
                    }
                    Some("Inspector.targetCrashed") => return Err("Trang web bị lỗi (crash)".into()),
                    _ => {}
                }
            }
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { return Ok(()) };
                let s = session.as_deref();
                match cmd {
                    Cmd::Navigate(u) => {
                        *shared.status.lock().unwrap() = WebStatus::Loading;
                        cdp.send("Page.navigate", json!({"url": u}), s).await?;
                    }
                    Cmd::Reload => { cdp.send("Page.reload", json!({"ignoreCache": true}), s).await?; }
                    Cmd::Scroll(dy) => {
                        cdp.send("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": w / 2, "y": h / 2, "deltaX": 0, "deltaY": dy}), s).await?;
                    }
                    Cmd::Eval(js) if s.is_none() => queued.push(js),
                    Cmd::Eval(js) => {
                        cdp.send("Runtime.evaluate", json!({"expression": js}), s).await?;
                    }
                }
            }
            _ = tick.tick() => {
                if shared.stop.load(Ordering::Relaxed) || pusher.is_stopped() {
                    let _ = cdp.send("Browser.close", json!({}), None).await;
                    return Ok(());
                }
                let now = Instant::now();
                if frame_wait.is_some_and(|t| now - t > Duration::from_millis(1000)) && kicks < 5 {
                    kick_at = Some(now);
                    frame_wait = None;
                }
                if session.is_some() && kick_at.is_some_and(|t| now >= t) {
                    let s = session.as_deref();
                    kick_at = None;
                    kicks += 1;
                    cdp.send("Page.stopScreencast", json!({}), s).await?;
                    start_id = cdp.send("Page.startScreencast", cast.clone(), s).await?;
                    frame_wait = Some(now);
                }
            }
        }
    }
}

/// base64 JPEG (or PNG with alpha) → RGBA canvas of `w`x`h` (centered when the frame is smaller)
fn decode_frame(b64: &str, w: u32, h: u32, transparent: bool) -> Option<Vec<u8>> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let format = if transparent { image::ImageFormat::Png } else { image::ImageFormat::Jpeg };
    let img = image::load_from_memory_with_format(&bytes, format).ok()?.to_rgba8();
    if img.width() == w && img.height() == h {
        return Some(img.into_raw());
    }
    let mut canvas = vec![if transparent { 0u8 } else { 255u8 }; (w * h * 4) as usize];
    let (iw, ih) = (img.width().min(w), img.height().min(h));
    let (ox, oy) = ((w - iw) / 2, (h - ih) / 2);
    for y in 0..ih {
        let src = &img.as_raw()[(y * img.width() * 4) as usize..][..(iw * 4) as usize];
        let start = (((oy + y) * w + ox) * 4) as usize;
        canvas[start..start + (iw * 4) as usize].copy_from_slice(src);
    }
    Some(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(normalize_url("vnexpress.net"), "https://vnexpress.net");
        assert_eq!(normalize_url(" http://a.b/c "), "http://a.b/c");
        assert_eq!(normalize_url("localhost:8080"), "http://localhost:8080");
    }
}
