//! Documents: PDF pages drawn by PDFium, office files through LibreOffice (skipped when missing).
use haidangshow::document::{DocStatus, Document};
use std::time::{Duration, Instant};

/// tiny valid PDF: `colors.len()` pages of 320x180 pt, each filled with one colour
fn make_pdf(colors: &[(f32, f32, f32)]) -> Vec<u8> {
    let n = colors.len();
    let mut objs: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", (0..n).map(|i| format!("{} 0 R", 3 + i * 2)).collect::<Vec<_>>().join(" ")),
    ];
    for (i, (r, g, b)) in colors.iter().enumerate() {
        let content = format!("{r} {g} {b} rg 0 0 320 180 re f");
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 180] /Contents {} 0 R >>", 4 + i * 2));
        objs.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

fn wait_ready(doc: &Document, secs: u64) -> DocStatus {
    let t = Instant::now();
    loop {
        let s = doc.status();
        if matches!(s, DocStatus::Ready | DocStatus::Error(_)) || t.elapsed() > Duration::from_secs(secs) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// RGB at the canvas centre of the latest frame
fn center(doc: &Document) -> [u8; 3] {
    let t = Instant::now();
    loop {
        if let Some(f) = doc.source.latest() {
            let i = (((f.height / 2) * f.width + f.width / 2) * 4) as usize;
            return [f.data[i], f.data[i + 1], f.data[i + 2]];
        }
        assert!(t.elapsed() < Duration::from_secs(5), "no frame");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_color(doc: &Document, want: [u8; 3]) -> [u8; 3] {
    let t = Instant::now();
    loop {
        let c = center(doc);
        if c.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() < 10) || t.elapsed() > Duration::from_secs(5) {
            return c;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("hds-doc-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn pdf_pages_are_shown_and_navigated() {
    let dir = tmp("pdf");
    let pdf = dir.join("slides.pdf");
    std::fs::write(&pdf, make_pdf(&[(1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)])).unwrap();
    let doc = Document::open(pdf.to_str().unwrap(), 640, 360, 0);
    let status = wait_ready(&doc, 30);
    if let DocStatus::Error(e) = &status {
        if e.contains("PDFium") {
            eprintln!("skipped: {e}");
            return;
        }
    }
    assert_eq!(status, DocStatus::Ready);
    assert_eq!(doc.page_count(), 3);
    assert_eq!(wait_color(&doc, [255, 0, 0]), [255, 0, 0]);
    assert!(doc.next());
    assert_eq!(wait_color(&doc, [0, 255, 0]), [0, 255, 0]);
    assert!(doc.next());
    assert_eq!(wait_color(&doc, [0, 0, 255]), [0, 0, 255]);
    assert!(!doc.next(), "stays on the last page");
    doc.prev();
    assert_eq!(wait_color(&doc, [0, 255, 0]), [0, 255, 0]);
    // 16:9 page on a 16:9 canvas: no bars; frame is the canvas size
    let f = doc.source.latest().unwrap();
    assert_eq!((f.width, f.height), (640, 360));

    // second open uses the cache and starts on the given page
    drop(doc);
    let doc = Document::open(pdf.to_str().unwrap(), 640, 360, 2);
    assert_eq!(wait_ready(&doc, 5), DocStatus::Ready);
    assert_eq!(wait_color(&doc, [0, 0, 255]), [0, 0, 255]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn office_files_through_libreoffice() {
    let has_lo = ["/usr/bin/soffice", "/Applications/LibreOffice.app/Contents/MacOS/soffice", "/opt/homebrew/bin/soffice"].iter().any(|p| std::path::Path::new(p).is_file());
    if !has_lo {
        eprintln!("skipped: no LibreOffice");
        return;
    }
    let dir = tmp("office");
    let csv = dir.join("bang-so-lieu.csv");
    std::fs::write(&csv, "Kênh,Lead,Sale\nFacebook,120,30\nZalo,80,25\nPGD,60,40\n").unwrap();
    let doc = Document::open(csv.to_str().unwrap(), 640, 360, 0);
    let status = wait_ready(&doc, 120);
    if let DocStatus::Error(e) = &status {
        if e.contains("PDFium") {
            eprintln!("skipped: {e}");
            return;
        }
    }
    assert_eq!(status, DocStatus::Ready, "csv → pdf → pages");
    assert!(doc.page_count() >= 1);
    // a white page with dark text: mostly white, some dark pixels
    let f = doc.source.latest().unwrap();
    let dark = f.data.chunks_exact(4).filter(|p| p[0] < 100).count();
    let white = f.data.chunks_exact(4).filter(|p| p[0] > 240).count();
    assert!(white > 10_000 && dark > 50, "white {white} dark {dark}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_converter_gives_a_clear_error() {
    let doc = Document::open("/khong/ton/tai.pptx", 64, 36, 0);
    match wait_ready(&doc, 5) {
        DocStatus::Error(e) => assert!(e.contains("Không thấy file"), "{e}"),
        s => panic!("{s:?}"),
    }
}
