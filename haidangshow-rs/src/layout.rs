//! What to draw on the program output: layers, transition positions and PiP boxes (pure maths, tested).

use crate::state::{ease, Pip, TransitionKind, TransitionState};

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub input: u32,
    /// target rectangle 0..1 (x0, y0, x1, y1)
    pub rect: [f32; 4],
    /// texture coordinates (u0, v0, u1, v1)
    pub uv: [f32; 4],
    pub opacity: f32,
    pub border: f32,
    pub radius: f32,
    pub border_color: [f32; 3],
    /// wipe: only draw where x >= this (0..1)
    pub clip_left: f32,
}

impl Layer {
    /// a transparent picture covering the whole output
    pub fn overlay(input: u32) -> Self {
        Self::full(input, [0.0, 0.0, 1.0, 1.0])
    }

    fn full(input: u32, rect: [f32; 4]) -> Self {
        Self { input, rect, uv: [0.0, 0.0, 1.0, 1.0], opacity: 1.0, border: 0.0, radius: 0.0, border_color: [1.0; 3], clip_left: 0.0 }
    }
}

/// biggest rectangle with the source's aspect ratio inside `dst` (letterbox)
pub fn contain(src: (u32, u32), dst: [f32; 4], target: (u32, u32)) -> [f32; 4] {
    let (sw, sh) = (src.0.max(1) as f32, src.1.max(1) as f32);
    let dw = (dst[2] - dst[0]) * target.0 as f32;
    let dh = (dst[3] - dst[1]) * target.1 as f32;
    let scale = (dw / sw).min(dh / sh);
    let (w, h) = (sw * scale / target.0 as f32, sh * scale / target.1 as f32);
    let cx = (dst[0] + dst[2]) / 2.0;
    let cy = (dst[1] + dst[3]) / 2.0;
    [cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0]
}

/// texture coordinates that fill `dst` completely (crop the overflow)
pub fn cover_uv(src: (u32, u32), dst: [f32; 4], target: (u32, u32)) -> [f32; 4] {
    let src_aspect = src.0.max(1) as f32 / src.1.max(1) as f32;
    let dst_aspect = ((dst[2] - dst[0]) * target.0 as f32) / ((dst[3] - dst[1]) * target.1 as f32).max(1e-6);
    if src_aspect > dst_aspect {
        let keep = dst_aspect / src_aspect;
        [(1.0 - keep) / 2.0, 0.0, (1.0 + keep) / 2.0, 1.0]
    } else {
        let keep = src_aspect / dst_aspect;
        [0.0, (1.0 - keep) / 2.0, 1.0, (1.0 + keep) / 2.0]
    }
}

fn shifted(r: [f32; 4], dx: f32) -> [f32; 4] {
    [r[0] + dx, r[1], r[2] + dx, r[3]]
}

fn scaled(r: [f32; 4], s: f32) -> [f32; 4] {
    let cx = (r[0] + r[2]) / 2.0;
    let cy = (r[1] + r[3]) / 2.0;
    let hw = (r[2] - r[0]) / 2.0 * s;
    let hh = (r[3] - r[1]) / 2.0 * s;
    [cx - hw, cy - hh, cx + hw, cy + hh]
}

/// show only `view` (x0, y0, x1, y1 of the output, 0..1) blown up to the whole output
pub fn zoom_layers(layers: &mut [Layer], view: [f32; 4]) {
    let (vw, vh) = ((view[2] - view[0]).max(0.01), (view[3] - view[1]).max(0.01));
    for l in layers {
        l.rect = [(l.rect[0] - view[0]) / vw, (l.rect[1] - view[1]) / vh, (l.rect[2] - view[0]) / vw, (l.rect[3] - view[1]) / vh];
        l.border /= vw;
        l.radius /= vw;
    }
}

/// layers of the program output, bottom to top
pub fn program_layers(program: Option<u32>, transition: Option<&TransitionState>, pips: &[Pip], size_of: impl Fn(u32) -> Option<(u32, u32)>, target: (u32, u32)) -> Vec<Layer> {
    let full = [0.0, 0.0, 1.0, 1.0];
    let base = |id: u32| size_of(id).map(|s| Layer::full(id, contain(s, full, target)));
    let mut layers = vec![];

    match transition {
        Some(t) => {
            let p = if t.auto.is_some() { ease(t.progress) } else { t.progress.clamp(0.0, 1.0) };
            let a = base(t.from);
            let b = base(t.to);
            match t.kind {
                TransitionKind::Cut => layers.extend(if p < 0.5 { a } else { b }),
                TransitionKind::Fade => {
                    // fade to/from black (FTB): the side without a picture is black
                    let to_black = b.is_none();
                    layers.extend(a.map(|mut l| {
                        if to_black {
                            l.opacity = 1.0 - p;
                        }
                        l
                    }));
                    layers.extend(b.map(|mut l| {
                        l.opacity = p;
                        l
                    }));
                }
                TransitionKind::Wipe => {
                    layers.extend(a);
                    layers.extend(b.map(|mut l| {
                        l.clip_left = 1.0 - p;
                        l
                    }));
                }
                TransitionKind::Slide => {
                    layers.extend(a);
                    layers.extend(b.map(|mut l| {
                        l.rect = shifted(l.rect, 1.0 - p);
                        l
                    }));
                }
                TransitionKind::Push => {
                    layers.extend(a.map(|mut l| {
                        l.rect = shifted(l.rect, -p);
                        l
                    }));
                    layers.extend(b.map(|mut l| {
                        l.rect = shifted(l.rect, 1.0 - p);
                        l
                    }));
                }
                TransitionKind::Zoom => {
                    layers.extend(a);
                    layers.extend(b.map(|mut l| {
                        l.opacity = p;
                        l.rect = scaled(l.rect, 0.6 + 0.4 * p);
                        l
                    }));
                }
            }
        }
        None => layers.extend(program.and_then(base)),
    }

    for pip in pips.iter().filter(|p| p.enabled) {
        let Some(size) = size_of(pip.input_id) else { continue };
        // a 16:9 box, `w` percent of the output width
        let (x, y, w) = (pip.x / 100.0, pip.y / 100.0, pip.w / 100.0);
        let h = w * target.0 as f32 / target.1 as f32 * 9.0 / 16.0;
        let rect = [x, y, x + w, y + h];
        layers.push(Layer { input: pip.input_id, rect, uv: cover_uv(size, rect, target), opacity: 1.0, border: pip.border, radius: pip.radius, border_color: pip.border_color, clip_left: 0.0 });
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: (u32, u32) = (1920, 1080);

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn contain_letterboxes_4_3_into_16_9() {
        let r = contain((640, 480), [0.0, 0.0, 1.0, 1.0], T);
        assert!(close(r, [0.125, 0.0, 0.875, 1.0]), "{r:?}");
        assert!(close(contain((1280, 720), [0.0, 0.0, 1.0, 1.0], T), [0.0, 0.0, 1.0, 1.0]));
    }

    #[test]
    fn cover_crops_the_overflow() {
        let uv = cover_uv((1920, 1080), [0.0, 0.0, 0.5, 1.0], T);
        // half-width box of a 16:9 frame: 8:9 -> keep half of the width
        assert!(close(uv, [0.25, 0.0, 0.75, 1.0]), "{uv:?}");
    }

    #[test]
    fn no_transition_shows_program_only() {
        let l = program_layers(Some(1), None, &[], |_| Some((1920, 1080)), T);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].input, 1);
    }

    #[test]
    fn transitions_place_both_layers() {
        let t = |kind, progress| TransitionState { from: 1, to: 2, kind, progress, auto: None };
        let size = |_| Some((1920, 1080));
        let fade = program_layers(Some(1), Some(&t(TransitionKind::Fade, 0.3)), &[], size, T);
        assert_eq!((fade[0].input, fade[1].input, fade[1].opacity), (1, 2, 0.3));
        let push = program_layers(Some(1), Some(&t(TransitionKind::Push, 0.25)), &[], size, T);
        assert!((push[0].rect[0] + 0.25).abs() < 1e-6 && (push[1].rect[0] - 0.75).abs() < 1e-6);
        let wipe = program_layers(Some(1), Some(&t(TransitionKind::Wipe, 0.4)), &[], size, T);
        assert!((wipe[1].clip_left - 0.6).abs() < 1e-6);
        let cut = program_layers(Some(1), Some(&t(TransitionKind::Cut, 0.6)), &[], size, T);
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].input, 2);
    }

    #[test]
    fn pips_are_drawn_on_top_with_border() {
        let pip = Pip::preset(3, 0);
        let l = program_layers(Some(1), None, std::slice::from_ref(&pip), |_| Some((1280, 720)), T);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].input, 3);
        assert_eq!(l[1].border, pip.border);
        // 28% wide, 16:9 box
        let w = (l[1].rect[2] - l[1].rect[0]) * 1920.0;
        let h = (l[1].rect[3] - l[1].rect[1]) * 1080.0;
        assert!((w / h - 16.0 / 9.0).abs() < 0.01, "{w}x{h}");
        let disabled = Pip { enabled: false, ..pip };
        assert_eq!(program_layers(Some(1), None, &[disabled], |_| Some((1280, 720)), T).len(), 1);
    }

    #[test]
    fn fade_to_black_fades_the_program_out() {
        let t = TransitionState { from: 1, to: 0, kind: TransitionKind::Fade, progress: 0.75, auto: None };
        let l = program_layers(Some(1), Some(&t), &[], |id| (id == 1).then_some((1920, 1080)), T);
        assert_eq!(l.len(), 1);
        assert!((l[0].opacity - 0.25).abs() < 1e-6);
    }

    #[test]
    fn missing_sources_are_skipped() {
        let l = program_layers(Some(9), None, &[], |_| None, T);
        assert!(l.is_empty());
    }
}
