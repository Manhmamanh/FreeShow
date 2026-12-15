//! `cargo run --release --example doc_probe -- FILE [page]`: converts/renders and saves the page as doc_probe.png
use haidangshow::document::{DocStatus, Document};
use std::time::{Duration, Instant};
fn main() {
    let mut a = std::env::args().skip(1);
    let file = a.next().expect("file");
    let page: usize = a.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let t = Instant::now();
    let doc = Document::open(&file, 1280, 720, page);
    loop {
        let s = doc.status();
        if matches!(s, DocStatus::Ready | DocStatus::Error(_)) || t.elapsed() > Duration::from_secs(180) {
            println!("{:?} pages={} in {:.1}s", s, doc.page_count(), t.elapsed().as_secs_f32());
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(400));
    if let Some(f) = doc.source.latest() {
        image::save_buffer("doc_probe.png", &f.data, f.width, f.height, image::ColorType::Rgba8).unwrap();
        println!("saved doc_probe.png");
    }
}
