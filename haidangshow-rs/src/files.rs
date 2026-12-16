//! Reading the user's files safely: never on the window's thread, patient with files that iCloud
//! still has to download, with errors a person can act on, and Vietnamese names in composed form.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use unicode_normalization::UnicodeNormalization;

/// how long to wait for iCloud before giving up
const CLOUD_LIMIT: Duration = Duration::from_secs(120);

/// composed (NFC) text: macOS hands out file names decomposed ("a" + combining accent), which draws
/// the marks beside the letters ("Baó caó" instead of "Báo cáo")
pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// file name without folder and extension, composed
pub fn display_name(path: &Path) -> String {
    nfc(&path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string_lossy().to_string()))
}

#[cfg(target_os = "macos")]
const CLOUD_ERRORS: [i32; 3] = [89, 11, 60]; // ECANCELED, EDEADLK, ETIMEDOUT
#[cfg(not(target_os = "macos"))]
const CLOUD_ERRORS: [i32; 3] = [125, 35, 110];

/// errors of a file that is still in the cloud (evicted from the Mac, download cancelled / pending)
fn cloud_wait(e: &std::io::Error) -> bool {
    e.raw_os_error().is_some_and(|c| CLOUD_ERRORS.contains(&c))
}

/// what to tell the person
pub fn explain(path: &Path, e: &std::io::Error) -> String {
    let name = nfc(&path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
    if cloud_wait(e) {
        return cloud_message(&name);
    }
    match e.raw_os_error() {
        Some(1) | Some(13) => format!(
            "macOS chưa cho app đọc “{name}”. Mở Cài đặt hệ thống → Quyền riêng tư & Bảo mật → Tệp và thư mục → bật Haidangshow Mixer, rồi thêm lại file."
        ),
        Some(2) => format!("Không thấy file “{name}” (đã xoá hoặc đổi chỗ?)"),
        _ => format!("Không đọc được “{name}”: {e}"),
    }
}

fn cloud_message(name: &str) -> String {
    format!("“{name}” nằm trên iCloud, máy chưa tải về được. Trong Finder: chuột phải file → Tải về ngay, rồi thêm lại (hoặc chép file vào thư mục khác).")
}

/// ask iCloud to bring the file onto this Mac (harmless for normal files)
fn request_download(path: &Path) {
    if cfg!(target_os = "macos") {
        if let Ok(mut child) = std::process::Command::new("/usr/bin/brctl")
            .arg("download")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

fn read_some(path: &Path, max: Option<usize>) -> std::io::Result<Vec<u8>> {
    match max {
        None => std::fs::read(path),
        Some(n) => {
            let mut buf = Vec::with_capacity(n);
            std::fs::File::open(path)?.take(n as u64).read_to_end(&mut buf)?;
            Ok(buf)
        }
    }
}

/// Read a file (all of it, or its first `max` bytes), waiting for iCloud to download it when needed.
/// A read that hangs is waited for on a helper thread; `on_wait` gets a progress text meanwhile.
/// Call from a background thread only.
pub fn read_local(path: &Path, max: Option<usize>, on_wait: &mut dyn FnMut(String)) -> Result<Vec<u8>, String> {
    let start = Instant::now();
    let mut asked = false;
    let mut wait = |asked: &mut bool| {
        if !*asked {
            request_download(path);
            *asked = true;
        }
        on_wait(format!("Đang tải file từ iCloud… {} giây", start.elapsed().as_secs()));
    };
    loop {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let p = path.to_path_buf();
        std::thread::Builder::new()
            .name("file-read".into())
            .spawn(move || {
                let _ = tx.send(read_some(&p, max));
            })
            .map_err(|e| e.to_string())?;
        let result = loop {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(r) => break Some(r),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) if start.elapsed() < CLOUD_LIMIT => {
                    if start.elapsed() >= Duration::from_secs(2) {
                        wait(&mut asked);
                    }
                }
                Err(_) => break None,
            }
        };
        match result {
            Some(Ok(bytes)) => return Ok(bytes),
            Some(Err(e)) if cloud_wait(&e) && start.elapsed() < CLOUD_LIMIT => {
                wait(&mut asked);
                std::thread::sleep(Duration::from_millis(1500));
            }
            Some(Err(e)) => return Err(explain(path, &e)),
            None => return Err(cloud_message(&nfc(&path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()))),
        }
    }
}

/// make sure the file's content is on this Mac and readable (reading the start brings the whole
/// file down from iCloud)
pub fn ensure_local(path: &Path, on_wait: &mut dyn FnMut(String)) -> Result<(), String> {
    read_local(path, Some(64 * 1024), on_wait).map(|_| ())
}

/// still picture formats macOS can convert with `sips` when the built-in decoders can't read them
pub fn needs_sips(ext: &str) -> bool {
    matches!(ext, "heic" | "heif" | "tif" | "tiff" | "avif")
}

/// decode a picture file; pictures larger than `max_w`x`max_h` are scaled down (keeps memory and
/// GPU uploads small: a 6K screenshot is 100 MB as RGBA)
pub fn load_picture(path: &Path, max_w: u32, max_h: u32, on_wait: &mut dyn FnMut(String)) -> Result<image::RgbaImage, String> {
    let bytes = read_local(path, None, on_wait)?;
    let decoded = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().map_err(|e| e.to_string()).and_then(|r| r.decode().map_err(|e| e.to_string()));
    let img = match decoded {
        Ok(img) => img,
        Err(e) => sips_png(path).ok_or_else(|| format!("Không mở được ảnh “{}”: {e}", display_name(path)))?,
    };
    let (w, h) = (img.width(), img.height());
    let k = (max_w as f32 / w as f32).min(max_h as f32 / h as f32);
    Ok(if k < 1.0 { img.thumbnail(((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1)).to_rgba8() } else { img.to_rgba8() })
}

/// macOS: HEIC (iPhone photos), TIFF... → PNG with the built-in `sips`
fn sips_png(path: &Path) -> Option<image::DynamicImage> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::env::temp_dir().join(format!("haidangshow-{}-{}.png", std::process::id(), rand::random::<u32>()));
    let ok = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "png"]).arg(path).arg("--out").arg(&out).output().is_ok_and(|o| o.status.success());
    let img = ok.then(|| image::open(&out).ok()).flatten();
    let _ = std::fs::remove_file(&out);
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_mac_file_names() {
        // "Báo cáo khảo sát" as macOS stores it (decomposed)
        let nfd = "Ba\u{301}o ca\u{301}o kha\u{309}o sa\u{301}t";
        assert_eq!(nfc(nfd), "Báo cáo khảo sát");
        assert_eq!(display_name(Path::new(&format!("/Users/a/Desktop/{nfd}.xlsx"))), "Báo cáo khảo sát");
    }

    #[test]
    fn cloud_errors_get_a_helpful_message() {
        let e = std::io::Error::from_raw_os_error(CLOUD_ERRORS[0]);
        let m = explain(Path::new("/x/Screenshot.png"), &e);
        assert!(m.contains("iCloud") && m.contains("Tải về ngay"), "{m}");
        let m = explain(Path::new("/x/a.png"), &std::io::Error::from_raw_os_error(1));
        assert!(m.contains("Tệp và thư mục"), "{m}");
    }

    #[test]
    fn reads_and_scales_pictures() {
        let dir = std::env::temp_dir().join(format!("hds-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("big.png");
        image::RgbaImage::from_pixel(4000, 1000, image::Rgba([10, 20, 30, 255])).save(&file).unwrap();
        let mut waits = 0;
        let img = load_picture(&file, 1920, 1080, &mut |_| waits += 1).unwrap();
        assert_eq!(img.dimensions(), (1920, 480));
        assert_eq!(waits, 0);
        // small pictures stay as they are
        let small = dir.join("small.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([1, 2, 3, 255])).save(&small).unwrap();
        assert_eq!(load_picture(&small, 1920, 1080, &mut |_| {}).unwrap().dimensions(), (8, 4));
        // missing file: clear message, no waiting
        let err = load_picture(&dir.join("missing.png"), 100, 100, &mut |_| {}).unwrap_err();
        assert!(err.contains("Không thấy file"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
