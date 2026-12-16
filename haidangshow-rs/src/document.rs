//! Presentations and documents as slide sources: PowerPoint/Keynote, Word/Pages, Excel/Numbers/CSV, PDF.
//!
//! Office files are converted to PDF first:
//!   1. LibreOffice (free, every format, no questions asked)
//!   2. the file's own app first: Microsoft PowerPoint / Word / Excel for Office files,
//!      Keynote / Pages / Numbers for Apple files; then the other one
//!
//! The file is first made local (iCloud "Optimise Mac storage" keeps only a placeholder).
//!
//! Pages are drawn by PDFium (bundled) once, cached as PNG, and shown letterboxed on a fixed canvas.
//! Animations, transitions and videos inside slides are not kept (each page is a still picture).

use crate::source::{FramePusher, Source};
use pdfium_render::prelude::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const PRESENTATION_EXTENSIONS: &[&str] = &["ppt", "pptx", "key", "odp", "pps", "ppsx"];
pub const DOCUMENT_EXTENSIONS: &[&str] = &["doc", "docx", "rtf", "odt", "pages", "txt"];
pub const SHEET_EXTENSIONS: &[&str] = &["xls", "xlsx", "xlsm", "xlsb", "csv", "tsv", "numbers", "ods"];

pub fn is_document(path: &str) -> bool {
    let ext = extension(path);
    ext == "pdf" || PRESENTATION_EXTENSIONS.contains(&ext.as_str()) || DOCUMENT_EXTENSIONS.contains(&ext.as_str()) || SHEET_EXTENSIONS.contains(&ext.as_str())
}

fn extension(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Slides,
    Document,
    Sheet,
}

fn kind_of(ext: &str) -> Kind {
    if PRESENTATION_EXTENSIONS.contains(&ext) {
        Kind::Slides
    } else if SHEET_EXTENSIONS.contains(&ext) {
        Kind::Sheet
    } else {
        Kind::Document
    }
}

// ------------------------------------------------------------------ PDFium

/// PDFium library: next to the app, or HAIDANGSHOW_PDFIUM, or the system one
fn pdfium() -> Result<&'static Pdfium, String> {
    static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();
    PDFIUM
        .get_or_init(|| {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(p) = std::env::var("HAIDANGSHOW_PDFIUM") {
                candidates.push(PathBuf::from(p));
            }
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(Pdfium::pdfium_platform_library_name_at_path(dir));
                    candidates.push(Pdfium::pdfium_platform_library_name_at_path(&dir.join("../Resources")));
                    candidates.push(Pdfium::pdfium_platform_library_name_at_path(&dir.join("../Frameworks")));
                }
            }
            for c in candidates.iter().filter(|c| c.is_file()) {
                if let Ok(b) = Pdfium::bind_to_library(c) {
                    return Ok(Pdfium::new(b));
                }
            }
            Pdfium::bind_to_system_library().map(Pdfium::new).map_err(|_| "Thiếu thư viện PDFium (libpdfium)".to_string())
        })
        .as_ref()
        .map_err(|e| e.clone())
}

// ------------------------------------------------------------------ office → PDF

fn soffice_paths() -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/Applications/LibreOffice.app/Contents/MacOS/soffice"),
        PathBuf::from("/usr/bin/soffice"),
        PathBuf::from("/usr/bin/libreoffice"),
        PathBuf::from("/opt/homebrew/bin/soffice"),
        PathBuf::from("/usr/local/bin/soffice"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join("Applications/LibreOffice.app/Contents/MacOS/soffice"));
    }
    v
}

fn run_with_timeout(mut cmd: Command, timeout: Duration) -> bool {
    let Ok(mut child) = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else { return false };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn with_libreoffice(input: &Path, out_dir: &Path, output: &Path) -> bool {
    let Some(soffice) = soffice_paths().into_iter().find(|p| p.is_file()) else { return false };
    // own profile: works even while the user has LibreOffice open
    let profile = out_dir.join("lo-profile");
    let mut cmd = Command::new(soffice);
    cmd.arg(format!("-env:UserInstallation=file://{}", profile.display()));
    cmd.args(["--headless", "--norestore", "--convert-to", "pdf", "--outdir"]).arg(out_dir).arg(input);
    let ok = run_with_timeout(cmd, Duration::from_secs(120));
    let _ = std::fs::remove_dir_all(&profile);
    let produced = out_dir.join(format!("{}.pdf", input.file_stem().unwrap_or_default().to_string_lossy()));
    if ok && produced.is_file() && produced != output {
        let _ = std::fs::rename(&produced, output);
    }
    output.is_file()
}

fn apple_quote(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

fn with_iwork(input: &Path, output: &Path, kind: Kind) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let app = iwork_app(kind);
    if !installed(app) {
        return false;
    }
    let script = format!(
        "tell application \"{app}\"\nset theDoc to open (POSIX file \"{}\")\nexport theDoc to (POSIX file \"{}\") as PDF\nclose theDoc saving no\nend tell",
        apple_quote(input),
        apple_quote(output)
    );
    let mut cmd = Command::new("osascript");
    cmd.args(["-e", &script]);
    run_with_timeout(cmd, Duration::from_secs(120));
    output.is_file()
}

/// Microsoft Office is sandboxed: outside its shared container it asks "Grant File Access" (often
/// behind other windows, so the conversion seemed stuck). Inside the container it never asks.
fn office_container() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("HOME")?).join("Library/Group Containers/UBF8T346G9.Office");
    base.is_dir().then(|| base.join("Haidangshow"))
}

fn microsoft_app(kind: Kind) -> &'static str {
    match kind {
        Kind::Slides => "Microsoft PowerPoint",
        Kind::Sheet => "Microsoft Excel",
        Kind::Document => "Microsoft Word",
    }
}

fn iwork_app(kind: Kind) -> &'static str {
    match kind {
        Kind::Slides => "Keynote",
        Kind::Sheet => "Numbers",
        Kind::Document => "Pages",
    }
}

fn installed(app: &str) -> bool {
    cfg!(target_os = "macos") && Path::new(&format!("/Applications/{app}.app")).exists()
}

fn with_microsoft(input: &Path, output: &Path, kind: Kind) -> bool {
    let app = microsoft_app(kind);
    if !installed(app) {
        return false;
    }
    // work on a copy inside Office's container
    let work = office_container().map(|d| d.join(format!("{}-{}", std::process::id(), rand::random::<u32>())));
    let ext = extension(&input.to_string_lossy());
    let (src, out) = match &work {
        Some(d) if std::fs::create_dir_all(d).is_ok() && std::fs::copy(input, d.join(format!("input.{ext}"))).is_ok() => (d.join(format!("input.{ext}")), d.join("output.pdf")),
        _ => (input.to_path_buf(), output.to_path_buf()),
    };
    let ok = run_microsoft(app, &src, &out, kind) && (out == output || std::fs::copy(&out, output).is_ok());
    if let Some(d) = work {
        let _ = std::fs::remove_dir_all(d);
    }
    ok && output.is_file()
}

fn run_microsoft(app: &str, input: &Path, output: &Path, kind: Kind) -> bool {
    let (i, o) = (apple_quote(input), apple_quote(output));
    let script = match kind {
        Kind::Slides => format!("tell application \"{app}\"\nset theDoc to open (POSIX file \"{i}\")\nsave theDoc in (POSIX file \"{o}\") as save as PDF\nclose theDoc saving no\nend tell"),
        Kind::Document => format!("tell application \"{app}\"\nopen (POSIX file \"{i}\")\nset theDoc to active document\nsave as theDoc file name \"{o}\" file format format PDF\nclose theDoc saving no\nend tell"),
        Kind::Sheet => format!("tell application \"{app}\"\nopen (POSIX file \"{i}\")\nset theDoc to active workbook\nsave theDoc in \"{o}\" as PDF file format\nclose theDoc saving no\nend tell"),
    };
    let mut cmd = Command::new("osascript");
    cmd.args(["-e", &script]);
    run_with_timeout(cmd, Duration::from_secs(120));
    output.is_file()
}

/// Apple's own formats go to Keynote / Pages / Numbers first, everything else to Microsoft Office
fn apple_format(ext: &str) -> bool {
    matches!(ext, "key" | "pages" | "numbers")
}

/// office file → PDF in `out_dir`; `status` gets what is being tried
pub fn convert_to_pdf(input: &Path, out_dir: &Path, status: &mut dyn FnMut(String)) -> Result<PathBuf, String> {
    let ext = extension(&input.to_string_lossy());
    let kind = kind_of(&ext);
    let output = out_dir.join("document.pdf");
    let _ = std::fs::remove_file(&output);
    if soffice_paths().iter().any(|p| p.is_file()) {
        status("Đang chuyển file bằng LibreOffice…".into());
        if with_libreoffice(input, out_dir, &output) {
            return Ok(output);
        }
    }
    let (ms, iw) = (microsoft_app(kind), iwork_app(kind));
    let order = if apple_format(&ext) { [iw, ms] } else { [ms, iw] };
    for app in order {
        if !installed(app) {
            continue;
        }
        status(format!("Đang mở bằng {app}… (lần đầu macOS hỏi quyền điều khiển {app}: bấm OK)"));
        let done = if app == ms { with_microsoft(input, &output, kind) } else { with_iwork(input, &output, kind) };
        if done {
            return Ok(output);
        }
    }
    let apps = match kind {
        Kind::Slides => "Keynote, PowerPoint hoặc LibreOffice",
        Kind::Sheet => "Numbers, Excel hoặc LibreOffice",
        Kind::Document => "Pages, Word hoặc LibreOffice",
    };
    Err(format!("Không chuyển được file. Cần cài {apps} (miễn phí: libreoffice.org)"))
}

// ------------------------------------------------------------------ cache

pub fn cache_root() -> PathBuf {
    directories::ProjectDirs::from("app", "haidangshow", "Haidangshow").map(|d| d.cache_dir().to_path_buf()).unwrap_or_else(std::env::temp_dir).join("documents")
}

/// folder for this file version and canvas size
fn cache_dir(path: &Path, w: u32, h: u32) -> PathBuf {
    use sha2::{Digest, Sha256};
    let meta = std::fs::metadata(path).ok();
    let stamp = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let size = meta.map(|m| m.len()).unwrap_or(0);
    // bump RENDER_VERSION when the page drawing changes, so old caches are not reused
    const RENDER_VERSION: u32 = 5;
    let key = format!("v{RENDER_VERSION}|{}|{stamp}|{size}|{w}x{h}", path.display());
    cache_root().join(&hex::encode(Sha256::digest(key.as_bytes()))[..20])
}

// ------------------------------------------------------------------ document source

#[derive(Clone, Debug, PartialEq)]
pub enum DocStatus {
    Converting,
    /// waiting for something outside the app (iCloud download, Office / Keynote)
    Working(String),
    Rendering { done: usize, total: usize },
    Ready,
    Error(String),
}

impl DocStatus {
    pub fn label(&self) -> String {
        match self {
            DocStatus::Converting => "Đang chuyển file…".into(),
            DocStatus::Working(text) => text.clone(),
            DocStatus::Rendering { done, total } => format!("Đang tạo trang {done}/{total}…"),
            DocStatus::Ready => String::new(),
            DocStatus::Error(e) => e.clone(),
        }
    }
}

struct Shared {
    status: Mutex<DocStatus>,
    /// rendered page images (in order; grows while rendering)
    pages: Mutex<Vec<PathBuf>>,
    total: AtomicUsize,
    page: AtomicUsize,
    /// wakes the display thread (page change / new page rendered)
    wake: (Mutex<bool>, Condvar),
    stop: AtomicBool,
}

impl Shared {
    fn notify(&self) {
        *self.wake.0.lock().unwrap() = true;
        self.wake.1.notify_all();
    }
}

/// a presentation/document input; pages are pictures of `w`x`h`
pub struct Document {
    shared: Arc<Shared>,
    pub source: Arc<Source>,
}

impl Document {
    pub fn open(path: &str, w: u32, h: u32, start_page: usize) -> Self {
        let (source, pusher) = Source::pushed(w, h);
        let shared = Arc::new(Shared {
            status: Mutex::new(DocStatus::Converting),
            pages: Mutex::new(Vec::new()),
            total: AtomicUsize::new(0),
            page: AtomicUsize::new(start_page),
            wake: (Mutex::new(false), Condvar::new()),
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        let p = PathBuf::from(path);
        std::thread::Builder::new()
            .name("document".into())
            .spawn(move || {
                if let Err(e) = prepare(&p, w, h, &s) {
                    *s.status.lock().unwrap() = DocStatus::Error(e);
                    s.notify();
                }
            })
            .expect("thread");
        let s = shared.clone();
        std::thread::Builder::new().name("document-show".into()).spawn(move || display(s, pusher)).expect("thread");
        Self { shared, source: Arc::new(source) }
    }

    pub fn status(&self) -> DocStatus {
        self.shared.status.lock().unwrap().clone()
    }

    /// pages in the document (0 until known)
    pub fn page_count(&self) -> usize {
        self.shared.total.load(Ordering::Relaxed)
    }

    pub fn page(&self) -> usize {
        self.shared.page.load(Ordering::Relaxed)
    }

    pub fn set_page(&self, page: usize) {
        let total = self.page_count();
        let page = if total > 0 { page.min(total - 1) } else { page };
        self.shared.page.store(page, Ordering::Relaxed);
        self.shared.notify();
    }

    /// next page; false at the end
    pub fn next(&self) -> bool {
        let (p, total) = (self.page(), self.page_count());
        if p + 1 < total {
            self.set_page(p + 1);
            true
        } else {
            false
        }
    }

    pub fn prev(&self) {
        self.set_page(self.page().saturating_sub(1));
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.notify();
    }
}

/// convert + render every page (or reuse the cache)
fn prepare(path: &Path, w: u32, h: u32, s: &Shared) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("Không thấy file: {}", crate::files::nfc(&path.display().to_string())));
    }
    let working = |text: String| {
        *s.status.lock().unwrap() = DocStatus::Working(text);
        s.notify();
    };
    let dir = cache_dir(path, w, h);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let page_file = |i: usize| dir.join(format!("page-{:04}.png", i + 1));

    // already rendered
    if let Some(n) = std::fs::read_to_string(dir.join("pages.txt")).ok().and_then(|t| t.trim().parse::<usize>().ok()) {
        if (0..n).all(|i| page_file(i).is_file()) {
            s.total.store(n, Ordering::Relaxed);
            *s.pages.lock().unwrap() = (0..n).map(page_file).collect();
            *s.status.lock().unwrap() = DocStatus::Ready;
            s.notify();
            return Ok(());
        }
    }

    // the file's content must be on this Mac (iCloud) and readable (macOS privacy) before
    // reading it (pages already drawn above need neither)
    crate::files::ensure_local(path, &mut |t| working(t))?;

    // spreadsheets: drawn directly (fast, no Office needed); other formats or unreadable files
    // go through the PDF conversion below
    let ext = extension(&path.to_string_lossy());
    if crate::sheet::is_sheet(&ext) {
        *s.status.lock().unwrap() = DocStatus::Rendering { done: 0, total: 0 };
        match crate::sheet::render(path, w, h) {
            Ok(pages) => {
                let total = pages.len();
                s.total.store(total, Ordering::Relaxed);
                for (i, img) in pages.iter().enumerate() {
                    if s.stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let file = page_file(i);
                    save_png_fast(img, &file)?;
                    s.pages.lock().unwrap().push(file);
                    *s.status.lock().unwrap() = DocStatus::Rendering { done: i + 1, total };
                    s.notify();
                }
                std::fs::write(dir.join("pages.txt"), total.to_string()).map_err(|e| e.to_string())?;
                *s.status.lock().unwrap() = DocStatus::Ready;
                s.notify();
                return Ok(());
            }
            Err(e) if ext == "csv" || ext == "tsv" => return Err(e),
            Err(e) => log::warn!("sheet: {e}, trying PDF conversion"),
        }
        *s.status.lock().unwrap() = DocStatus::Converting;
    }
    let pdf = if ext == "pdf" { path.to_path_buf() } else { convert_to_pdf(path, &dir, &mut |t| working(t))? };
    let pdfium = pdfium()?;
    let doc = pdfium.load_pdf_from_file(&pdf, None).map_err(|e| format!("Không đọc được PDF: {e}"))?;
    let total = doc.pages().len() as usize;
    if total == 0 {
        return Err("File không có trang nào".into());
    }
    s.total.store(total, Ordering::Relaxed);
    *s.status.lock().unwrap() = DocStatus::Rendering { done: 0, total };
    // spreadsheets come out as small tables on big paper: draw larger and cut away the empty margins
    let sheet = kind_of(&extension(&path.to_string_lossy())) == Kind::Sheet;
    for (i, page) in doc.pages().iter().enumerate() {
        if s.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let err = |e: PdfiumError| format!("Lỗi vẽ trang {}: {e}", i + 1);
        // scale the page (up or down) so it fills the canvas
        let (pw, ph) = (page.width().value.max(1.0), page.height().value.max(1.0));
        let k = (w as f32 / pw).min(h as f32 / ph);
        let config = PdfRenderConfig::new().set_target_width(((pw * k) as i32).clamp(1, w as i32)).set_maximum_height(h as i32).render_form_data(true);
        let mut img = page.render_with_config(&config).and_then(|b| b.as_image()).map_err(err)?.to_rgba8();
        if sheet {
            // find the table on a normal-size picture, then draw the page again big enough for the
            // table alone to fill the canvas sharply
            if let Some((x0, y0, x1, y1)) = content_box(&img) {
                let (bw, bh) = ((x1 - x0) as f32, (y1 - y0) as f32);
                let k = (w as f32 / bw).min(h as f32 / bh).clamp(1.0, 12.0);
                let big_w = ((img.width() as f32 * k) as i32).min(12000);
                let big = page.render_with_config(&PdfRenderConfig::new().set_target_width(big_w).render_form_data(true)).and_then(|b| b.as_image()).map_err(err)?.to_rgba8();
                img = fit(&trim_margins(&big), w, h);
            }
        }
        let file = page_file(i);
        save_png_fast(&img, &file)?;
        s.pages.lock().unwrap().push(file);
        *s.status.lock().unwrap() = DocStatus::Rendering { done: i + 1, total };
        s.notify();
    }
    std::fs::write(dir.join("pages.txt"), total.to_string()).map_err(|e| e.to_string())?;
    *s.status.lock().unwrap() = DocStatus::Ready;
    s.notify();
    Ok(())
}

fn save_png_fast(img: &image::RgbaImage, path: &Path) -> Result<(), String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let enc = PngEncoder::new_with_quality(std::io::BufWriter::new(file), CompressionType::Fast, FilterType::Adaptive);
    img.write_with_encoder(enc).map_err(|e| e.to_string())
}

/// shows the current page whenever it changes or gets rendered
fn display(s: Arc<Shared>, pusher: FramePusher) {
    let mut shown: Option<(usize, PathBuf)> = None;
    loop {
        {
            let mut woke = s.wake.0.lock().unwrap();
            if !*woke {
                woke = s.wake.1.wait_timeout(woke, Duration::from_millis(500)).unwrap().0;
            }
            *woke = false;
        }
        if s.stop.load(Ordering::Relaxed) || pusher.is_stopped() {
            return;
        }
        // the file may have fewer pages than the saved page number
        let total = s.total.load(Ordering::Relaxed);
        let mut page = s.page.load(Ordering::Relaxed);
        if total > 0 && page >= total {
            page = total - 1;
            s.page.store(page, Ordering::Relaxed);
        }
        let file = s.pages.lock().unwrap().get(page).cloned();
        let Some(file) = file else { continue };
        if shown.as_ref().is_some_and(|(p, f)| *p == page && *f == file) {
            continue;
        }
        match image::open(&file) {
            Ok(img) => {
                pusher.push_rgba(letterbox(&img.to_rgba8(), pusher.width, pusher.height));
                shown = Some((page, file));
            }
            Err(e) => log::warn!("page {}: {e}", file.display()),
        }
    }
}

/// bounding box of the non-white content
fn content_box(img: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[0] < 235 || p[1] < 235 || p[2] < 235 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// crop to the non-white content (plus a small margin)
fn trim_margins(img: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let Some((x0, y0, x1, y1)) = content_box(img) else { return img.clone() };
    let pad = ((x1 - x0).max(y1 - y0) / 25).max(8);
    let (x0, y0) = (x0.saturating_sub(pad), y0.saturating_sub(pad));
    let (x1, y1) = ((x1 + pad).min(w - 1), (y1 + pad).min(h - 1));
    image::imageops::crop_imm(img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
}

/// scale to fit inside `w`x`h` (never larger than the canvas)
fn fit(img: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    let scale = (w as f32 / img.width() as f32).min(h as f32 / img.height() as f32);
    let (nw, nh) = (((img.width() as f32 * scale) as u32).clamp(1, w), ((img.height() as f32 * scale) as u32).clamp(1, h));
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle)
}

/// page centered on a black canvas of `w`x`h`
fn letterbox(img: &image::RgbaImage, w: u32, h: u32) -> Vec<u8> {
    let mut canvas = vec![0u8; (w * h * 4) as usize];
    for px in canvas.chunks_exact_mut(4) {
        px[3] = 255;
    }
    let (iw, ih) = (img.width().min(w), img.height().min(h));
    let (ox, oy) = ((w - iw) / 2, (h - ih) / 2);
    for y in 0..ih {
        let src = &img.as_raw()[(y * img.width() * 4) as usize..][..(iw * 4) as usize];
        let start = (((oy + y) * w + ox) * 4) as usize;
        canvas[start..start + (iw * 4) as usize].copy_from_slice(src);
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_centers_the_page() {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let c = letterbox(&img, 4, 2);
        // columns 1 and 2 red, 0 and 3 black
        assert_eq!(&c[0..4], &[0, 0, 0, 255]);
        assert_eq!(&c[4..8], &[255, 0, 0, 255]);
        assert_eq!(&c[12..16], &[0, 0, 0, 255]);
    }

    #[test]
    fn trims_white_margins() {
        let mut img = image::RgbaImage::from_pixel(400, 400, image::Rgba([255, 255, 255, 255]));
        for y in 100..120 {
            for x in 50..150 {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        let t = trim_margins(&img);
        assert!(t.width() < 130 && t.height() < 60, "{}x{}", t.width(), t.height());
        let f = fit(&t, 640, 360);
        assert!(f.width() == 640 || f.height() == 360);
    }

    #[test]
    fn kinds() {
        assert!(is_document("a.PPTX"));
        assert!(is_document("b.pdf"));
        assert!(is_document("c.xlsx"));
        assert!(!is_document("d.mp4"));
        assert_eq!(kind_of("key"), Kind::Slides);
        assert_eq!(kind_of("numbers"), Kind::Sheet);
    }
}
