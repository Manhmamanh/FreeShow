//! Window capture source (macOS): one app window, even when other windows cover it.
//! The source is stored as "window id|app|title" so a window that was closed and opened again
//! (new id) is found again by its app and title.

use crate::macos::{self, WindowInfo};
use crate::source::{FramePusher, Source};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn spec(w: &WindowInfo) -> String {
    format!("{}|{}|{}", w.id, w.owner, w.title)
}

fn parse(spec: &str) -> (u32, String, String) {
    let mut it = spec.splitn(3, '|');
    let id = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (id, it.next().unwrap_or_default().to_string(), it.next().unwrap_or_default().to_string())
}

/// the window this spec means now: same id, else same app + title, else same app
pub fn resolve(spec: &str, windows: &[WindowInfo]) -> Option<u32> {
    let (id, owner, title) = parse(spec);
    windows
        .iter()
        .find(|w| w.id == id)
        .or_else(|| windows.iter().find(|w| w.owner == owner && w.title == title))
        .or_else(|| windows.iter().find(|w| w.owner == owner))
        .map(|w| w.id)
}

pub struct WindowCapture {
    pub source: Arc<Source>,
    status: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl WindowCapture {
    pub fn start(spec: &str, w: u32, h: u32, fps: u32) -> Self {
        let (source, pusher) = Source::pushed(w, h);
        let status = Arc::new(Mutex::new(Some("Đang tìm cửa sổ…".to_string())));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, s, spec) = (status.clone(), stop.clone(), spec.to_string());
        let fps = fps.clamp(1, 30);
        std::thread::Builder::new().name("window-capture".into()).spawn(move || run(&spec, fps, pusher, &st, &s)).ok();
        Self { source: Arc::new(source), status, stop }
    }

    /// None while capturing, otherwise what is wrong
    pub fn problem(&self) -> Option<String> {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(spec: &str, fps: u32, pusher: FramePusher, status: &Mutex<Option<String>>, stop: &AtomicBool) {
    if !cfg!(target_os = "macos") {
        *status.lock().unwrap() = Some("Quay cửa sổ chỉ có trên macOS".into());
        return;
    }
    if !macos::screen_capture_allowed(true) {
        *status.lock().unwrap() = Some("Cần quyền Ghi màn hình: Cài đặt hệ thống → Quyền riêng tư → Ghi màn hình → bật Haidangshow Mixer, rồi mở lại app".into());
    }
    let period = Duration::from_secs_f32(1.0 / fps as f32);
    let mut id = None;
    let mut last_lookup = Instant::now() - Duration::from_secs(10);
    let mut black = false;
    while !stop.load(Ordering::Relaxed) && !pusher.is_stopped() {
        let started = Instant::now();
        if id.is_none() && last_lookup.elapsed() > Duration::from_secs(1) {
            last_lookup = Instant::now();
            id = resolve(spec, &macos::list_windows());
        }
        match id.and_then(macos::capture_window) {
            Some((w, h, rgba)) => {
                *status.lock().unwrap() = None;
                black = false;
                pusher.push_rgba_fit(w, h, rgba);
            }
            None => {
                id = None;
                let mut st = status.lock().unwrap();
                if st.as_deref().is_none_or(|s| !s.starts_with("Cần quyền")) {
                    *st = Some("Cửa sổ đã đóng hoặc đang thu nhỏ".into());
                }
                drop(st);
                if !black {
                    pusher.push_black();
                    black = true;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        if let Some(rest) = period.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: u32, owner: &str, title: &str) -> WindowInfo {
        WindowInfo { id, owner: owner.into(), title: title.into(), width: 800, height: 600 }
    }

    #[test]
    fn finds_a_reopened_window() {
        let s = spec(&win(10, "Keynote", "Bai giang"));
        let now = [win(20, "Safari", "Tin tuc"), win(31, "Keynote", "Khac"), win(30, "Keynote", "Bai giang")];
        assert_eq!(resolve(&s, &now), Some(30));
        assert_eq!(resolve(&s, &now[..2]), Some(31));
        assert_eq!(resolve(&s, &now[..1]), None);
        assert_eq!(resolve(&spec(&win(20, "Safari", "x")), &now), Some(20));
    }
}
