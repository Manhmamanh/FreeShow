//! Finding FFmpeg and listing capture devices.
//!
//! Haidangshow uses FFmpeg as a separate process for capture (camera/screen), file decoding and encoding.
//! The macOS app bundles a static FFmpeg next to the executable; Homebrew and the FFmpeg downloaded by the
//! old (Electron) Haidangshow are used as fallbacks.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

fn candidates() -> Vec<PathBuf> {
    let mut list = vec![];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            list.push(dir.join("ffmpeg"));
            // Haidangshow.app/Contents/MacOS/haidangshow -> Contents/Resources/ffmpeg
            list.push(dir.join("../Resources/ffmpeg"));
        }
    }
    if let Some(dirs) = directories::BaseDirs::new() {
        // downloaded by the Electron version of Haidangshow
        list.push(dirs.data_dir().join("Haidangshow").join("bin").join("ffmpeg"));
    }
    for p in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/opt/local/bin/ffmpeg", "/usr/bin/ffmpeg"] {
        list.push(PathBuf::from(p));
    }
    list
}

/// FFmpeg executable, or None when it is not installed
pub fn ffmpeg_path() -> Option<PathBuf> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            if let Ok(custom) = std::env::var("HAIDANGSHOW_FFMPEG") {
                return Some(PathBuf::from(custom));
            }
            candidates().into_iter().find(|p| p.is_file()).or_else(|| {
                // on PATH
                Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().ok().filter(|s| s.success()).map(|_| PathBuf::from("ffmpeg"))
            })
        })
        .clone()
}

/// length of a media file in seconds (from FFmpeg's "Duration: 00:00:01.50")
pub fn media_duration(path: &str) -> Option<f32> {
    let out = Command::new(ffmpeg_path()?).args(["-hide_banner", "-nostdin", "-i", path]).stdout(Stdio::null()).stderr(Stdio::piped()).output().ok()?;
    parse_duration(&String::from_utf8_lossy(&out.stderr))
}

fn parse_duration(text: &str) -> Option<f32> {
    let at = text.find("Duration: ")? + 10;
    let t = text[at..].split(',').next()?.trim();
    let mut secs = 0.0f32;
    for part in t.split(':') {
        secs = secs * 60.0 + part.parse::<f32>().ok()?;
    }
    (secs > 0.0).then_some(secs)
}

pub fn command() -> Option<Command> {
    let mut cmd = Command::new(ffmpeg_path()?);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
    Some(cmd)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// what FFmpeg needs to open it (avfoundation index, v4l2 path)
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct Devices {
    pub cameras: Vec<Device>,
    pub screens: Vec<Device>,
}

/// parse `ffmpeg -f avfoundation -list_devices true -i ""` (macOS)
pub fn parse_avfoundation_list(stderr: &str) -> Devices {
    let mut out = Devices::default();
    let mut in_video = false;
    for line in stderr.lines() {
        if line.contains("AVFoundation video devices") {
            in_video = true;
            continue;
        }
        if line.contains("AVFoundation audio devices") {
            in_video = false;
            continue;
        }
        if !in_video {
            continue;
        }
        // "[AVFoundation indev @ 0x...] [0] FaceTime HD Camera"
        let Some(rest) = line.split("] [").nth(1) else { continue };
        let Some((index, name)) = rest.split_once("] ") else { continue };
        if index.parse::<u32>().is_err() {
            continue;
        }
        let device = Device { id: index.to_string(), name: name.trim().to_string() };
        if device.name.starts_with("Capture screen") {
            out.screens.push(device);
        } else {
            out.cameras.push(device);
        }
    }
    out
}

pub fn list_devices() -> Devices {
    if cfg!(target_os = "macos") {
        let Some(path) = ffmpeg_path() else { return Devices::default() };
        let output = Command::new(path).args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""]).stdout(Stdio::null()).stderr(Stdio::piped()).output();
        return output.map(|o| parse_avfoundation_list(&String::from_utf8_lossy(&o.stderr))).unwrap_or_default();
    }
    // Linux: video4linux devices
    let mut cameras = vec![];
    if let Ok(entries) = std::fs::read_dir("/dev") {
        let mut names: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("video")).collect();
        names.sort();
        for n in names {
            let sys_name = std::fs::read_to_string(format!("/sys/class/video4linux/{n}/name")).unwrap_or_else(|_| n.clone());
            cameras.push(Device { id: format!("/dev/{n}"), name: sys_name.trim().to_string() });
        }
    }
    Devices { cameras, screens: vec![] }
}

/// macOS camera input; `mode` = "-video_size WxH -framerate F" picked from the camera's own list
pub fn camera_input_args(source: &str, mode: Option<&[String]>, fps: u32) -> Vec<String> {
    let mut args = vec!["-f".to_string(), "avfoundation".into()];
    match mode {
        Some(m) => args.extend(m.iter().cloned()),
        None => args.extend(["-framerate".to_string(), fps.to_string()]),
    }
    args.extend(["-pixel_format".to_string(), "nv12".into(), "-i".into(), format!("{source}:none")]);
    args
}

/// FFmpeg input arguments for a capture/test source
pub fn capture_input_args(kind: crate::state::InputKind, source: &str, w: u32, h: u32, fps: u32) -> Vec<String> {
    use crate::state::InputKind::*;
    let s = |v: &str| v.to_string();
    match kind {
        Camera if cfg!(target_os = "macos") => camera_input_args(source, None, fps),
        Camera => vec![s("-f"), s("v4l2"), s("-framerate"), fps.to_string(), s("-i"), s(source)],
        Screen => vec![s("-f"), s("avfoundation"), s("-framerate"), fps.to_string(), s("-capture_cursor"), s("1"), s("-pixel_format"), s("nv12"), s("-i"), format!("{source}:none")],
        TestPattern => vec![s("-re"), s("-f"), s("lavfi"), s("-i"), format!("{}=size={w}x{h}:rate={fps}", if source.is_empty() { "testsrc2" } else { source })],
        Video => vec![s("-re"), s("-stream_loop"), s("-1"), s("-i"), s(source)],
        _ => vec![],
    }
}

/// one capture mode a camera offers: width, height, frame-rate range
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraMode {
    pub width: u32,
    pub height: u32,
    pub min_fps: f64,
    pub max_fps: f64,
}

/// modes listed by avfoundation after "Supported modes:" ("  1280x720@[1.000000 30.000000]fps")
pub fn parse_camera_modes(lines: &[String]) -> Vec<CameraMode> {
    let mut out = vec![];
    for l in lines {
        let Some(at) = l.find("@[") else { continue };
        let size = l[..at].rsplit(|c: char| c.is_whitespace() || c == ']').next().unwrap_or("");
        let Some((w, h)) = size.split_once('x') else { continue };
        let Some(end) = l[at + 2..].find(']') else { continue };
        let range: Vec<f64> = l[at + 2..at + 2 + end].split_whitespace().filter_map(|v| v.parse().ok()).collect();
        if let (Ok(width), Ok(height), [min_fps, max_fps]) = (w.trim().parse(), h.trim().parse(), range.as_slice()) {
            let m = CameraMode { width, height, min_fps: *min_fps, max_fps: *max_fps };
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    out
}

/// the mode closest to `w`x`h` that can run at `fps` (else the fastest), as avfoundation arguments
pub fn pick_camera_mode(modes: &[CameraMode], w: u32, h: u32, fps: u32) -> Option<Vec<String>> {
    let fps = fps as f64;
    let best = modes.iter().min_by(|a, b| {
        let score = |m: &CameraMode| {
            let fits = m.min_fps <= fps + 0.01 && m.max_fps >= fps - 0.01;
            // too small is worse than too big; frame rate matters most
            let size = (m.height as f64 - h as f64).abs() / h as f64 + if m.height < h { 0.5 } else { 0.0 } + (m.width as f64 / m.height.max(1) as f64 - w as f64 / h.max(1) as f64).abs();
            (if fits { 0.0 } else { 10.0 + (fps - m.max_fps.min(fps)) }) + size
        };
        score(a).total_cmp(&score(b))
    })?;
    let rate = if best.min_fps <= fps + 0.01 && best.max_fps >= fps - 0.01 { fps.clamp(best.min_fps, best.max_fps) } else { best.max_fps };
    Some(vec!["-video_size".into(), format!("{}x{}", best.width, best.height), "-framerate".into(), format!("{rate:.6}")])
}

/// what went wrong opening a camera, in plain Vietnamese
pub fn camera_error(lines: &[String]) -> String {
    let all = lines.join("\n");
    let has = |k: &str| all.to_lowercase().contains(&k.to_lowercase());
    if has("not authorized") || has("permission") || has("Failed to create AV capture input device") || has("access denied") {
        "Chưa được phép dùng Camera: Cài đặt hệ thống → Quyền riêng tư & Bảo mật → Camera → bật Haidangshow Mixer.".into()
    } else if has("busy") || has("in use") {
        "Camera đang bị app khác dùng (Zoom, FaceTime, Teams, OBS…). Tắt app đó, camera sẽ tự kết nối lại.".into()
    } else if has("Selected framerate") || has("Selected video size") || has("Supported modes") {
        "Camera không nhận chế độ hình này, đang thử chế độ khác…".into()
    } else if has("No such file") || has("Invalid device index") || has("Could not find video device") {
        "Không thấy camera (đã rút ra?). Cắm lại hoặc chọn camera khác.".into()
    } else if has("Input/output error") {
        "Không mở được camera. Kiểm tra quyền Camera (Cài đặt hệ thống → Quyền riêng tư → Camera), app khác có đang dùng camera không, hoặc cắm lại camera.".into()
    } else {
        lines.last().cloned().unwrap_or_else(|| "Camera không gửi hình".into())
    }
}

/// The tests that run a real-time FFmpeg encode take turns: several at once on a small CI
/// machine starve each other (and the VideoToolbox sessions) and miss their timing checks.
#[cfg(test)]
pub(crate) fn encoder_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_duration() {
        assert_eq!(parse_duration("  Duration: 00:00:01.50, start: 0.000000, bitrate: 1 kb/s"), Some(1.5));
        assert_eq!(parse_duration("Duration: 01:02:03.00,"), Some(3723.0));
        assert_eq!(parse_duration("Duration: N/A, bitrate"), None);
    }

    #[test]
    fn parses_avfoundation_devices() {
        let text = "[AVFoundation indev @ 0x1] AVFoundation video devices:\n[AVFoundation indev @ 0x1] [0] FaceTime HD Camera\n[AVFoundation indev @ 0x1] [1] MMM 15Plus Camera\n[AVFoundation indev @ 0x1] [2] Capture screen 0\n[AVFoundation indev @ 0x1] AVFoundation audio devices:\n[AVFoundation indev @ 0x1] [0] MacBook Air Microphone\n";
        let d = parse_avfoundation_list(text);
        assert_eq!(d.cameras, vec![Device { id: "0".into(), name: "FaceTime HD Camera".into() }, Device { id: "1".into(), name: "MMM 15Plus Camera".into() }]);
        assert_eq!(d.screens, vec![Device { id: "2".into(), name: "Capture screen 0".into() }]);
    }

    #[test]
    fn camera_modes() {
        let lines: Vec<String> = "[avfoundation @ 0x1] Selected framerate (29.970030) is not supported by the device.\n[avfoundation @ 0x1] Supported modes:\n[avfoundation @ 0x1]   1920x1080@[1.000000 30.000000]fps\n[avfoundation @ 0x1]   1280x720@[1.000000 30.000000]fps\n[avfoundation @ 0x1]   640x480@[1.000000 30.000000]fps\n[avfoundation @ 0x1]   1552x1552@[1.000000 30.000000]fps\n0:none: Input/output error"
            .lines()
            .map(String::from)
            .collect();
        let modes = parse_camera_modes(&lines);
        assert_eq!(modes.len(), 4);
        assert_eq!(pick_camera_mode(&modes, 1280, 720, 30).unwrap(), vec!["-video_size", "1280x720", "-framerate", "30.000000"]);
        // 60 fps asked: fastest mode near the size
        assert_eq!(pick_camera_mode(&modes, 1280, 720, 60).unwrap()[1], "1280x720");
        assert!(camera_error(&lines).contains("chế độ"));
        assert!(camera_error(&["0:none: Input/output error".into()]).contains("quyền Camera"));
        assert!(pick_camera_mode(&[], 1280, 720, 30).is_none());
    }
}
