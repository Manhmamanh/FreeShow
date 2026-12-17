//! Background removal without a green screen: a source's frames go through person segmentation
//! (Apple Vision on macOS) and come out as RGBA with the background transparent.
//! Two threads: one applies the latest mask to every frame (keeps the source's frame rate), the
//! other makes masks as fast as Vision allows (it is slower than the camera in accurate mode).

use crate::source::{Frame, FramePusher, PixelFormat, Source};
use crate::vision::{Mask, Quality, Segmenter};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// person segmentation exists here (macOS 12+; HAIDANGSHOW_FAKE_MATTE=1 fakes it for tests)
pub fn available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| fake() || Segmenter::new(Quality::Fast).is_some())
}

fn fake() -> bool {
    !cfg!(target_os = "macos") && std::env::var_os("HAIDANGSHOW_FAKE_MATTE").is_some()
}

/// test mask: an ellipse in the middle (person-sized)
fn fake_mask() -> Mask {
    let (w, h) = (64u32, 36u32);
    let mut data = vec![0u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 + 0.5 - w as f32 / 2.0) / (w as f32 * 0.22);
            let dy = (y as f32 + 0.5 - h as f32 * 0.6) / (h as f32 * 0.5);
            let d = (dx * dx + dy * dy).sqrt();
            data[(y * w + x) as usize] = ((1.2 - d) / 0.4 * 255.0).clamp(0.0, 255.0) as u8;
        }
    }
    Mask { width: w, height: h, data }
}

/// what can be changed while running
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatteParams {
    /// mask value (0-1) below which a pixel is background
    pub cutoff: f32,
    /// width of the soft edge above the cutoff (0 = hard edge)
    pub softness: f32,
}

impl Default for MatteParams {
    fn default() -> Self {
        Self { cutoff: 0.35, softness: 0.3 }
    }
}

/// I420 or RGBA frame as plain RGBA
pub fn frame_rgba(f: &Frame) -> Vec<u8> {
    let (w, h) = (f.width as usize, f.height as usize);
    match f.format {
        PixelFormat::Rgba => f.data.to_vec(),
        PixelFormat::RgbaPremul => {
            let mut v = f.data.to_vec();
            for p in v.chunks_exact_mut(4) {
                let a = p[3] as u32;
                if a > 0 && a < 255 {
                    for c in &mut p[..3] {
                        *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
            v
        }
        PixelFormat::I420 => {
            let mut out = vec![0u8; w * h * 4];
            let d = &f.data;
            if d.len() < crate::source::i420_size(f.width, f.height) {
                return out;
            }
            let (cw, ch) = ((w / 2).max(1), (h / 2).max(1));
            let (yp, up, vp) = (&d[..w * h], &d[w * h..w * h + cw * ch], &d[w * h + cw * ch..w * h + 2 * cw * ch]);
            for y in 0..h {
                for x in 0..w {
                    let c = yp[y * w + x] as i32 - 16;
                    let ci = (y / 2).min(ch - 1) * cw + (x / 2).min(cw - 1);
                    let (u, v) = (up[ci] as i32 - 128, vp[ci] as i32 - 128);
                    // BT.709, limited range
                    let r = (298 * c + 459 * v + 128) >> 8;
                    let g = (298 * c - 55 * u - 136 * v + 128) >> 8;
                    let b = (298 * c + 541 * u + 128) >> 8;
                    let o = (y * w + x) * 4;
                    out[o] = r.clamp(0, 255) as u8;
                    out[o + 1] = g.clamp(0, 255) as u8;
                    out[o + 2] = b.clamp(0, 255) as u8;
                    out[o + 3] = 255;
                }
            }
            out
        }
    }
}

/// write the mask (scaled, bilinear) into the alpha of an RGBA picture
pub fn apply_mask(rgba: &mut [u8], w: u32, h: u32, mask: &Mask, p: MatteParams) {
    if mask.width == 0 || mask.height == 0 || mask.data.len() < (mask.width * mask.height) as usize {
        return;
    }
    // mask value → alpha, once for all 256 values
    let lo = p.cutoff.clamp(0.0, 0.99);
    let hi = (lo + p.softness.max(0.0)).min(1.0);
    let lut: Vec<u8> = (0..256)
        .map(|i| {
            let m = i as f32 / 255.0;
            let a = if hi - lo < 1e-3 { if m >= lo { 1.0 } else { 0.0 } } else { ((m - lo) / (hi - lo)).clamp(0.0, 1.0) };
            let a = a * a * (3.0 - 2.0 * a);
            (a * 255.0).round() as u8
        })
        .collect();
    let (mw, mh) = (mask.width as usize, mask.height as usize);
    // per column: left mask index and weight (8-bit)
    let cols: Vec<(usize, u32)> = (0..w as usize)
        .map(|x| {
            let fx = ((x as f32 + 0.5) * mw as f32 / w as f32 - 0.5).clamp(0.0, (mw - 1) as f32);
            let x0 = (fx as usize).min(mw.saturating_sub(2));
            (x0, ((fx - x0 as f32) * 256.0) as u32)
        })
        .collect();
    let x_next = usize::from(mw > 1);
    for y in 0..h as usize {
        let fy = ((y as f32 + 0.5) * mh as f32 / h as f32 - 0.5).clamp(0.0, (mh - 1) as f32);
        let y0 = (fy as usize).min(mh.saturating_sub(2));
        let wy = ((fy - y0 as f32) * 256.0) as u32;
        let y1 = if mh > 1 { y0 + 1 } else { y0 };
        let (r0, r1) = (&mask.data[y0 * mw..y0 * mw + mw], &mask.data[y1 * mw..y1 * mw + mw]);
        let row = &mut rgba[y * w as usize * 4..(y + 1) * w as usize * 4];
        for (px, &(x0, wx)) in row.chunks_exact_mut(4).zip(&cols) {
            let x1 = x0 + x_next;
            let top = r0[x0] as u32 * (256 - wx) + r0[x1] as u32 * wx;
            let bot = r1[x0] as u32 * (256 - wx) + r1[x1] as u32 * wx;
            let m = (top * (256 - wy) + bot * wy) >> 16;
            px[3] = lut[m.min(255) as usize];
        }
    }
}

/// latest mask and its number (to tell a new one from the last)
type SharedMask = Arc<Mutex<Option<(u64, Arc<Mask>)>>>;

/// a source with its background removed
pub struct Matte {
    pub source: Arc<Source>,
    params: Arc<Mutex<MatteParams>>,
    stop: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
}

impl Matte {
    pub fn start(input: Arc<Source>, quality: Quality, params: MatteParams) -> Self {
        let (source, pusher) = Source::pushed(input.width, input.height);
        let params = Arc::new(Mutex::new(params));
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let mask: SharedMask = Arc::new(Mutex::new(None));
        // newest picture waiting for a mask (the mask thread skips the ones it could not keep up with)
        let (to_seg, seg_rx) = crossbeam_channel::bounded::<(Arc<Vec<u8>>, u32, u32)>(1);

        {
            let (mask, stop, error) = (mask.clone(), stop.clone(), error.clone());
            std::thread::Builder::new()
                .name("matte-mask".into())
                .spawn(move || {
                    if fake() {
                        *mask.lock().unwrap() = Some((1, Arc::new(fake_mask())));
                        while !stop.load(Ordering::Relaxed) {
                            let _ = seg_rx.recv_timeout(Duration::from_millis(200));
                        }
                        return;
                    }
                    let Some(mut seg) = Segmenter::new(quality) else {
                        *error.lock().unwrap() = Some("Tách nền AI cần macOS 12 trở lên".into());
                        return;
                    };
                    let mut generation = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        let Ok((rgba, w, h)) = seg_rx.recv_timeout(Duration::from_millis(200)) else { continue };
                        if let Some(m) = seg.segment(&rgba, w, h) {
                            generation += 1;
                            *mask.lock().unwrap() = Some((generation, Arc::new(m)));
                        }
                    }
                })
                .ok();
        }
        {
            let (params, stop) = (params.clone(), stop.clone());
            std::thread::Builder::new().name("matte".into()).spawn(move || run(input, pusher, mask, params, to_seg, stop)).ok();
        }
        Self { source: Arc::new(source), params, stop, error }
    }

    pub fn set_params(&self, p: MatteParams) {
        *self.params.lock().unwrap() = p;
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }
}

impl Drop for Matte {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(input: Arc<Source>, pusher: FramePusher, mask: SharedMask, params: Arc<Mutex<MatteParams>>, to_seg: crossbeam_channel::Sender<(Arc<Vec<u8>>, u32, u32)>, stop: Arc<AtomicBool>) {
    let rx = input.tap();
    let mut last = 0u64;
    let mut last_mask: Option<(u64, MatteParams)> = None;
    let mut still: Option<Vec<u8>> = None;
    while !stop.load(Ordering::Relaxed) && !pusher.is_stopped() {
        // still pictures never send to taps: look at the latest frame too
        let frame = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(f) => Some(f),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => input.latest().filter(|f| f.seq != last),
            Err(_) => break,
        };
        let p = *params.lock().unwrap();
        if let Some(f) = frame {
            last = f.seq;
            let rgba = frame_rgba(&f);
            if (f.width, f.height) != (pusher.width, pusher.height) || rgba.len() != (f.width * f.height * 4) as usize {
                continue;
            }
            let rgba = Arc::new(rgba);
            let _ = to_seg.try_send((rgba.clone(), f.width, f.height));
            still = Some(rgba.to_vec());
            let mut out = Arc::try_unwrap(rgba).unwrap_or_else(|a| a.to_vec());
            let m = mask.lock().unwrap().clone();
            if let Some((g, m)) = &m {
                apply_mask(&mut out, f.width, f.height, m, p);
                last_mask = Some((*g, p));
            }
            pusher.push_rgba(out);
        } else if let Some(pic) = &still {
            // no new frame (still picture): redraw when the mask or the settings changed
            let m = mask.lock().unwrap().clone();
            if let Some((g, m)) = m {
                let key = (g, p);
                if last_mask != Some(key) {
                    let mut out = pic.clone();
                    apply_mask(&mut out, pusher.width, pusher.height, &m, p);
                    last_mask = Some(key);
                    pusher.push_rgba(out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_becomes_alpha() {
        // left half background, right half person
        let mask = Mask { width: 4, height: 2, data: vec![0, 0, 255, 255, 0, 0, 255, 255] };
        let (w, h) = (8, 4);
        let mut px = vec![200u8; (w * h * 4) as usize];
        apply_mask(&mut px, w, h, &mask, MatteParams { cutoff: 0.5, softness: 0.0 });
        let alpha = |x: u32, y: u32| px[((y * w + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(7, 3), 255);
        // colours are untouched
        assert_eq!(px[0], 200);
        // soft edge: a value between
        let mut px = vec![0u8; (w * h * 4) as usize];
        apply_mask(&mut px, w, h, &mask, MatteParams { cutoff: 0.1, softness: 0.8 });
        let mid = px[((w / 2) * 4 + 3) as usize];
        assert!(mid > 0 && mid < 255, "{mid}");
    }

    #[test]
    fn i420_white_and_black() {
        let (w, h) = (4u32, 2u32);
        let mut d = vec![235u8; (w * h) as usize];
        d.extend(vec![128u8; 2 * 2]);
        let f = Frame { width: w, height: h, format: PixelFormat::I420, data: Arc::new(d), seq: 1 };
        let rgba = frame_rgba(&f);
        assert_eq!(&rgba[..4], &[255, 255, 255, 255]);
    }
}
