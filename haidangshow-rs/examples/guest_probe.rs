//! Manual check of a guest connection: `cargo run --release --example guest_probe -- STREAM_ID [seconds]`
//! Prints status, decoded frames and audio level; saves the last frame as guest_probe.png.
use haidangshow::audio::Engine;
use haidangshow::guest::{Guest, GuestConfig};
use std::time::{Duration, Instant};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut args = std::env::args().skip(1);
    let id = args.next().expect("stream id");
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(40);
    let engine = Engine::start(false);
    let channel = engine.channel(1);
    let tap = channel.tap();
    let guest = Guest::start(GuestConfig::new(&id, 1280, 720, 30), channel);
    let start = Instant::now();
    let mut peak = 0f32;
    let mut samples = 0usize;
    let mut saved_live = false;
    while start.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_millis(500));
        while let Ok(block) = tap.try_recv() {
            samples += block.len();
            peak = block.iter().fold(peak, |m, s| m.max(s.abs()));
        }
        if !saved_live && guest.source.frame_count() > 200 {
            saved_live = true;
            if let Some(f) = guest.source.latest() {
                save(&f, "guest_live.png");
            }
        }
        println!("{:>5.1}s {:?} frames={} audio_samples={} peak={:.3} label={:?}", start.elapsed().as_secs_f32(), guest.status(), guest.source.frame_count(), samples, peak, guest.label());
    }
    if let Some(f) = guest.source.latest() {
        save(&f, "guest_probe.png");
    }
}

fn save(f: &haidangshow::source::Frame, path: &str) {
    {
        let (w, h) = (f.width as usize, f.height as usize);
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let yy = f.data[y * w + x] as f32;
                let u = f.data[w * h + (y / 2) * (w / 2) + x / 2] as f32 - 128.0;
                let v = f.data[w * h + (w / 2) * (h / 2) + (y / 2) * (w / 2) + x / 2] as f32 - 128.0;
                let c = 1.164 * (yy - 16.0);
                let px = [c + 1.793 * v, c - 0.213 * u - 0.533 * v, c + 2.112 * u];
                for k in 0..3 {
                    rgb[(y * w + x) * 3 + k] = px[k].clamp(0.0, 255.0) as u8;
                }
            }
        }
        image::save_buffer(path, &rgb, w as u32, h as u32, image::ColorType::Rgb8).unwrap();
        println!("saved {path}");
    }
}
