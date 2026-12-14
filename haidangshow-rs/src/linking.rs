//! Which microphone belongs to a camera (iPhone Continuity Camera, USB webcams, the Mac's own camera).

fn norm(s: &str) -> String {
    s.to_lowercase()
}

fn is_builtin_camera(name: &str) -> bool {
    let n = norm(name);
    n.contains("facetime") || n.contains("built-in") || n.contains("integrated") || n.contains("tích hợp")
}

fn is_builtin_mic(name: &str) -> bool {
    let n = norm(name);
    let mac = ["built-in", "tích hợp", "integrated", "macbook", "imac", "mac mini", "mac studio"].iter().any(|k| n.contains(k));
    mac && !n.contains("iphone") && !n.contains("continuity")
}

/// first word(s) of a device name without "camera"/"microphone"
fn stem(name: &str) -> String {
    let drop = ["camera", "microphone", "micrô", "mic", "webcam", "(", ")"];
    let mut words: Vec<String> = norm(name).split_whitespace().map(|w| w.to_string()).collect();
    words.retain(|w| !drop.iter().any(|d| w == d));
    words.join(" ")
}

/// the microphone of the same device as `camera`, if one is plugged in
pub fn find_linked_mic(camera: &str, mics: &[String]) -> Option<String> {
    if is_builtin_camera(camera) {
        if let Some(m) = mics.iter().find(|m| is_builtin_mic(m)) {
            return Some(m.clone());
        }
    }
    let cam = stem(camera);
    if cam.len() < 3 {
        return None;
    }
    mics.iter().find(|m| {
        let s = stem(m);
        s.len() >= 3 && (s.starts_with(&cam) || cam.starts_with(&s))
    }).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mics() -> Vec<String> {
        vec!["MacBook Air Microphone".into(), "MMM 15Plus Microphone".into(), "BlackHole 2ch".into()]
    }

    #[test]
    fn iphone_camera_gets_its_own_mic() {
        assert_eq!(find_linked_mic("MMM 15Plus Camera", &mics()).as_deref(), Some("MMM 15Plus Microphone"));
    }

    #[test]
    fn facetime_gets_the_macs_mic() {
        assert_eq!(find_linked_mic("FaceTime HD Camera", &mics()).as_deref(), Some("MacBook Air Microphone"));
        let vi = vec!["Micrô iMac (Tích hợp)".to_string()];
        assert_eq!(find_linked_mic("Camera FaceTime HD", &vi).as_deref(), Some("Micrô iMac (Tích hợp)"));
    }

    #[test]
    fn unknown_cameras_get_nothing() {
        assert_eq!(find_linked_mic("OBS Virtual Camera", &mics()), None);
        assert_eq!(find_linked_mic("Cam", &mics()), None);
    }
}
