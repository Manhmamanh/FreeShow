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

/// FFmpeg input arguments for a capture/test source
pub fn capture_input_args(kind: crate::state::InputKind, source: &str, w: u32, h: u32, fps: u32) -> Vec<String> {
    use crate::state::InputKind::*;
    let s = |v: &str| v.to_string();
    match kind {
        Camera if cfg!(target_os = "macos") => vec![
            s("-f"),
            s("avfoundation"),
            s("-framerate"),
            fps.to_string(),
            s("-pixel_format"),
            s("nv12"),
            s("-i"),
            format!("{source}:none"),
        ],
        Camera => vec![s("-f"), s("v4l2"), s("-framerate"), fps.to_string(), s("-i"), s(source)],
        Screen => vec![s("-f"), s("avfoundation"), s("-framerate"), fps.to_string(), s("-capture_cursor"), s("1"), s("-pixel_format"), s("nv12"), s("-i"), format!("{source}:none")],
        TestPattern => vec![s("-re"), s("-f"), s("lavfi"), s("-i"), format!("{}=size={w}x{h}:rate={fps}", if source.is_empty() { "testsrc2" } else { source })],
        Video => vec![s("-re"), s("-stream_loop"), s("-1"), s("-i"), s(source)],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_avfoundation_devices() {
        let text = "[AVFoundation indev @ 0x1] AVFoundation video devices:\n[AVFoundation indev @ 0x1] [0] FaceTime HD Camera\n[AVFoundation indev @ 0x1] [1] MMM 15Plus Camera\n[AVFoundation indev @ 0x1] [2] Capture screen 0\n[AVFoundation indev @ 0x1] AVFoundation audio devices:\n[AVFoundation indev @ 0x1] [0] MacBook Air Microphone\n";
        let d = parse_avfoundation_list(text);
        assert_eq!(d.cameras, vec![Device { id: "0".into(), name: "FaceTime HD Camera".into() }, Device { id: "1".into(), name: "MMM 15Plus Camera".into() }]);
        assert_eq!(d.screens, vec![Device { id: "2".into(), name: "Capture screen 0".into() }]);
    }
}
