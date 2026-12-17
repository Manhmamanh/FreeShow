//! What to draw on the program output: layers, transition positions and PiP boxes (pure maths, tested).

use crate::state::{ease, Pip, PipShape, TransitionKind, TransitionState};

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
    /// only draw where x <= this (content box of a scene layout)
    pub clip_right: f32,
    /// outline: 0 rounded rectangle, 1 diamond
    pub shape: u32,
    /// [r, g, b, 1] solid colour instead of the picture; [radius, 0, 0, 2] blurred picture
    pub extra: [f32; 4],
    /// IRIS transition: only draw inside a circle at the middle of `rect`, its radius this share
    /// (0..1] of half the diagonal of `rect`; 0 = no circle
    pub iris: f32,
}

impl Layer {
    /// a transparent picture covering the whole output
    pub fn overlay(input: u32) -> Self {
        Self::full(input, [0.0, 0.0, 1.0, 1.0])
    }

    fn full(input: u32, rect: [f32; 4]) -> Self {
        Self { input, rect, uv: [0.0, 0.0, 1.0, 1.0], opacity: 1.0, border: 0.0, radius: 0.0, border_color: [1.0; 3], clip_left: 0.0, clip_right: 1.0, shape: 0, extra: [0.0; 4], iris: 0.0 }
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
/// texture coordinates of cropped inputs: the layer's 0..1 maps into the crop
pub fn crop_layers(layers: &mut [Layer], crops: &std::collections::HashMap<u32, [f32; 4]>) {
    for l in layers {
        if let Some(c) = crops.get(&l.input) {
            let (cw, ch) = (c[2] - c[0], c[3] - c[1]);
            l.uv = [c[0] + l.uv[0] * cw, c[1] + l.uv[1] * ch, c[0] + l.uv[2] * cw, c[1] + l.uv[3] * ch];
        }
    }
}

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
    let mut layers = base_layers(program, transition, &size_of, target);
    layers.extend(pip_layers(pips, &size_of, target));
    layers
}

/// the program picture (with its transition) filling the output
pub fn base_layers(program: Option<u32>, transition: Option<&TransitionState>, size_of: &impl Fn(u32) -> Option<(u32, u32)>, target: (u32, u32)) -> Vec<Layer> {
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
                TransitionKind::Dip => {
                    // a solid layer of the dip colour, the old picture fading out over it, then the new one in
                    let any = a.as_ref().or(b.as_ref()).map(|l| l.input);
                    if let Some(id) = any {
                        let mut solid = Layer::full(id, full);
                        solid.extra = [t.opts[0], t.opts[1], t.opts[2], 1.0];
                        layers.push(solid);
                    }
                    if p < 0.5 {
                        layers.extend(a.map(|mut l| {
                            l.opacity = 1.0 - p * 2.0;
                            l
                        }));
                    } else {
                        layers.extend(b.map(|mut l| {
                            l.opacity = p * 2.0 - 1.0;
                            l
                        }));
                    }
                }
                TransitionKind::Iris => {
                    layers.extend(a);
                    layers.extend(b.map(|l| iris(l, p)));
                }
                TransitionKind::Cube => {
                    // flat "cube": the old side folds to the left while the new side opens from the right
                    layers.extend(a.map(|mut l| {
                        l.rect = [l.rect[0] * (1.0 - p), l.rect[1], l.rect[2] * (1.0 - p), l.rect[3]];
                        l.opacity = 1.0 - 0.45 * p;
                        l
                    }));
                    layers.extend(b.map(|mut l| {
                        l.rect = [1.0 - p + l.rect[0] * p, l.rect[1], 1.0 - p + l.rect[2] * p, l.rect[3]];
                        l.opacity = 0.55 + 0.45 * p;
                        l
                    }));
                }
                TransitionKind::Stinger => {
                    // the stinger video is drawn on top by the caller; underneath, a cut at its cut point
                    let cut = if t.opts[3] > 0.0 { t.opts[3] } else { 0.5 };
                    layers.extend(if t.progress < cut { a } else { b });
                }
            }
        }
        None => layers.extend(program.and_then(base)),
    }
    layers
}

/// the new picture inside a circle growing from the middle (`p` 0..1)
///
/// The picture keeps its own rectangle and texture coordinates: the circle is a mask drawn by the
/// shader, so it never leaves the picture (letterbox bars stay black on a 9:16 output) and stays
/// round inside a layout's rounded content box.
fn iris(mut l: Layer, p: f32) -> Layer {
    // a circle of radius 0 still hides the picture (0 would mean "no circle")
    l.iris = p.clamp(1.0e-4, 1.0);
    l
}

/// "Fit + Blur": under a picture that does not fill its space (a 16:9 camera on a 9:16 output,
/// a portrait phone video on 16:9), the same picture blown up and blurred fills the sides
pub fn blur_fill(layers: &mut Vec<Layer>, ids: &std::collections::HashSet<u32>, size_of: &impl Fn(u32) -> Option<(u32, u32)>, target: (u32, u32)) {
    if ids.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(layers.len() * 2);
    for l in layers.drain(..) {
        if ids.contains(&l.input) && l.extra[3] == 0.0 && l.radius < 1.0e5 {
            let (w, h) = (l.rect[2] - l.rect[0], l.rect[3] - l.rect[1]);
            let k = w.max(h);
            if (k - w).abs() > 0.004 || (k - h).abs() > 0.004 {
                if let Some(size) = size_of(l.input) {
                    let (cx, cy) = ((l.rect[0] + l.rect[2]) / 2.0, (l.rect[1] + l.rect[3]) / 2.0);
                    let slot = [cx - k / 2.0, cy - k / 2.0, cx + k / 2.0, cy + k / 2.0];
                    let mut bg = l.clone();
                    bg.rect = slot;
                    bg.uv = cover_uv(size, slot, target);
                    bg.border = 0.0;
                    bg.radius = 0.0;
                    bg.extra = [0.045, 0.0, 0.0, 2.0];
                    out.push(bg);
                }
            }
        }
        out.push(l);
    }
    *layers = out;
}

/// picture-in-picture boxes on top
/// width and height (0..1 of the output) of a PiP box
pub fn pip_size(pip: &Pip, target: (u32, u32)) -> (f32, f32) {
    let screen = target.0 as f32 / target.1.max(1) as f32;
    let aspect = pip.shape.aspect();
    let w = pip.w / 100.0;
    // upright and square boxes: `w` sizes the box against a 16:9 one of the same width setting,
    // so switching shape keeps a similar footprint
    let h16 = w * screen * 9.0 / 16.0;
    if aspect >= 16.0 / 9.0 {
        (w, w * screen / aspect)
    } else {
        (h16 * aspect / screen, h16)
    }
}

pub fn pip_layers(pips: &[Pip], size_of: &impl Fn(u32) -> Option<(u32, u32)>, target: (u32, u32)) -> Vec<Layer> {
    let mut layers = vec![];
    for pip in pips.iter().filter(|p| p.enabled) {
        let Some(size) = size_of(pip.input_id) else { continue };
        // a box of the shape's aspect, `w` percent of the output width (tall shapes: of the height)
        let (x, y) = (pip.x / 100.0, pip.y / 100.0);
        let (w, h) = pip_size(pip, target);
        let rect = [x, y, x + w, y + h];
        let radius = if pip.shape == PipShape::Circle { 1.0e6 } else { pip.radius };
        let shape = u32::from(pip.shape == PipShape::Diamond);
        layers.push(Layer { input: pip.input_id, rect, uv: cover_uv(size, rect, target), opacity: 1.0, border: pip.border, radius, border_color: pip.border_color, clip_left: 0.0, clip_right: 1.0, shape, extra: [0.0; 4], iris: 0.0 });
    }
    layers
}

// ------------------------------------------------------------------ scene layouts

/// where the program and the people go (0..1 of the output)
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Boxes {
    /// box of the program (keeps its transitions); None = not shown
    pub content: Option<[f32; 4]>,
    /// camera / guest boxes, filled edge to edge (cropped)
    pub people: Vec<(u32, [f32; 4])>,
}

impl Boxes {
    pub fn full() -> Self {
        Self { content: Some([0.0, 0.0, 1.0, 1.0]), people: vec![] }
    }

    pub fn is_full(&self) -> bool {
        self.people.is_empty() && self.content == Some([0.0, 0.0, 1.0, 1.0])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SceneKind {
    /// program only
    #[default]
    Full,
    /// content | presenter, half and half
    Split,
    /// content 2/3 | presenter 1/3 (tall)
    Wide,
    /// big content + a column of 16:9 people
    Sidebar,
    /// people only, in a grid (talk show, webinar)
    Grid,
}

impl SceneKind {
    pub const ALL: [SceneKind; 5] = [SceneKind::Full, SceneKind::Split, SceneKind::Wide, SceneKind::Sidebar, SceneKind::Grid];

    pub fn label(self) -> &'static str {
        match self {
            SceneKind::Full => "Toàn màn hình",
            SceneKind::Split => "Chia đôi",
            SceneKind::Wide => "Nội dung lớn",
            SceneKind::Sidebar => "Cột khách",
            SceneKind::Grid => "Lưới khách",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            SceneKind::Full => "full",
            SceneKind::Split => "split",
            SceneKind::Wide => "wide",
            SceneKind::Sidebar => "sidebar",
            SceneKind::Grid => "grid",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id().eq_ignore_ascii_case(s.trim()))
    }
}

fn norm(r: [f32; 4], t: (f32, f32)) -> [f32; 4] {
    [r[0] / t.0, r[1] / t.1, r[2] / t.0, r[3] / t.1]
}

/// biggest 16:9 box centred in (x, y, w, h), pixels
fn box169(x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
    let (bw, bh) = if w / h > 16.0 / 9.0 { (h * 16.0 / 9.0, h) } else { (w, w * 9.0 / 16.0) };
    let (bx, by) = (x + (w - bw) / 2.0, y + (h - bh) / 2.0);
    [bx, by, bx + bw, by + bh]
}

/// boxes of a layout; `people_left` puts the people on the left side
pub fn scene_boxes(kind: SceneKind, people: &[u32], people_left: bool, target: (u32, u32)) -> Boxes {
    let (w, h) = (target.0.max(16) as f32, target.1.max(16) as f32);
    let t = (w, h);
    let m = 0.035 * h;
    let gap = 0.022 * h;
    if kind == SceneKind::Full || people.is_empty() {
        return Boxes::full();
    }
    let people = &people[..people.len().min(9)];
    let n = people.len() as f32;
    let inner_w = w - 2.0 * m - gap;
    let column = |share: f32| -> (f32, f32, f32, f32) {
        // (content x, content w, people x, people w)
        let cw = inner_w * share;
        let pw = inner_w - cw;
        if people_left {
            (m + pw + gap, cw, m, pw)
        } else {
            (m, cw, m + cw + gap, pw)
        }
    };
    match kind {
        SceneKind::Full => Boxes::full(),
        SceneKind::Split | SceneKind::Wide => {
            let (cx, cw, px, pw) = column(if kind == SceneKind::Split { 0.5 } else { 0.66 });
            let content = box169(cx, m, cw, h - 2.0 * m);
            // people fill the side, stacked, as tall as the content box when alone
            let (top, bottom) = if people.len() == 1 { (content[1], content[3]) } else { (m, h - m) };
            let ph = ((bottom - top) - gap * (n - 1.0)) / n;
            let boxes = people.iter().enumerate().map(|(i, id)| (*id, norm([px, top + i as f32 * (ph + gap), px + pw, top + i as f32 * (ph + gap) + ph], t))).collect();
            Boxes { content: Some(norm(content, t)), people: boxes }
        }
        SceneKind::Sidebar => {
            let (cx, cw, px, pw) = column(0.74);
            let content = box169(cx, m, cw, h - 2.0 * m);
            let mut bw = pw;
            let mut bh = bw * 9.0 / 16.0;
            let need = bh * n + gap * (n - 1.0);
            if need > h - 2.0 * m {
                bh = ((h - 2.0 * m) - gap * (n - 1.0)) / n;
                bw = bh * 16.0 / 9.0;
            }
            let top = (h - (bh * n + gap * (n - 1.0))) / 2.0;
            let x = px + (pw - bw) / 2.0;
            let boxes = people.iter().enumerate().map(|(i, id)| (*id, norm([x, top + i as f32 * (bh + gap), x + bw, top + i as f32 * (bh + gap) + bh], t))).collect();
            Boxes { content: Some(norm(content, t)), people: boxes }
        }
        SceneKind::Grid => {
            let cols = match people.len() {
                1 => 1,
                2..=4 => 2,
                _ => 3,
            };
            let rows = people.len().div_ceil(cols);
            let cell_w = (w - 2.0 * m - gap * (cols as f32 - 1.0)) / cols as f32;
            let cell_h = (h - 2.0 * m - gap * (rows as f32 - 1.0)) / rows as f32;
            let tile = box169(0.0, 0.0, cell_w, cell_h);
            let (tw, th) = (tile[2] - tile[0], tile[3] - tile[1]);
            let top = (h - (th * rows as f32 + gap * (rows as f32 - 1.0))) / 2.0;
            let mut boxes = vec![];
            for (i, id) in people.iter().enumerate() {
                let (r, c) = (i / cols, i % cols);
                let in_row = (people.len() - r * cols).min(cols) as f32;
                let left = (w - (tw * in_row + gap * (in_row - 1.0))) / 2.0;
                let x = left + c as f32 * (tw + gap);
                let y = top + r as f32 * (th + gap);
                boxes.push((*id, norm([x, y, x + tw, y + th], t)));
            }
            Boxes { content: None, people: boxes }
        }
    }
}

/// a box sliding in from / out to the nearest side
fn offscreen(r: [f32; 4]) -> [f32; 4] {
    let dx = if (r[0] + r[2]) / 2.0 >= 0.5 { 1.04 - r[0] } else { -(r[2] + 0.04) };
    shifted(r, dx)
}

fn lerp4(a: [f32; 4], b: [f32; 4], k: f32) -> [f32; 4] {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k, a[3] + (b[3] - a[3]) * k]
}

/// boxes moving from one layout to another
#[derive(Clone, Debug, PartialEq)]
pub struct BoxAnim {
    pub from: Boxes,
    pub to: Boxes,
    /// start time (now_secs) and length, seconds
    pub start: f64,
    pub duration: f32,
}

impl Default for BoxAnim {
    fn default() -> Self {
        Self { from: Boxes::full(), to: Boxes::full(), start: 0.0, duration: 0.5 }
    }
}

impl BoxAnim {
    pub fn progress(&self, now: f64) -> f32 {
        ((now - self.start) as f32 / self.duration.max(0.001)).clamp(0.0, 1.0)
    }

    pub fn moving(&self, now: f64) -> bool {
        self.progress(now) < 1.0
    }

    /// go to `to` from wherever the boxes are now
    pub fn set(&mut self, to: Boxes, now: f64, duration: f32) {
        if to == self.to {
            return;
        }
        self.from = self.at(now);
        self.to = to;
        self.start = now;
        self.duration = duration;
    }

    pub fn at(&self, now: f64) -> Boxes {
        let k = ease(self.progress(now));
        if k >= 1.0 {
            return self.to.clone();
        }
        let content = match (self.from.content, self.to.content) {
            (Some(a), Some(b)) => Some(lerp4(a, b, k)),
            (Some(a), None) => Some(lerp4(a, offscreen(a), k)),
            (None, Some(b)) => Some(lerp4(offscreen(b), b, k)),
            (None, None) => None,
        };
        let mut people = vec![];
        for (id, b) in &self.to.people {
            let a = self.from.people.iter().find(|(i, _)| i == id).map(|(_, r)| *r).unwrap_or_else(|| offscreen(*b));
            people.push((*id, lerp4(a, *b, k)));
        }
        for (id, a) in &self.from.people {
            if !self.to.people.iter().any(|(i, _)| i == id) {
                people.push((*id, lerp4(*a, offscreen(*a), k)));
            }
        }
        Boxes { content, people }
    }
}

/// what the compositor needs to draw a scene layout
#[derive(Clone, Debug, PartialEq)]
pub struct SceneDraw {
    pub anim: BoxAnim,
    /// sRGB 0..1
    pub background: [f32; 3],
    /// px at the output size
    pub border: f32,
    pub radius: f32,
    pub border_color: [f32; 3],
    /// outline of the people's pictures
    pub people_shape: PipShape,
}

/// biggest box of `aspect` (width / height) centred in `r` (0..1 of a `target` sized output)
pub fn fit_aspect(r: [f32; 4], aspect: f32, target: (u32, u32)) -> [f32; 4] {
    let (tw, th) = (target.0 as f32, target.1.max(1) as f32);
    let (w, h) = ((r[2] - r[0]) * tw, (r[3] - r[1]) * th);
    let (nw, nh) = if w / h.max(1e-6) > aspect { (h * aspect, h) } else { (w, w / aspect) };
    let (cx, cy) = ((r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5);
    [cx - nw / tw * 0.5, cy - nh / th * 0.5, cx + nw / tw * 0.5, cy + nh / th * 0.5]
}

/// put the program layers into the content box (transitions stay inside it)
pub fn place_in(layers: &mut [Layer], c: [f32; 4], radius: f32, border: f32, border_color: [f32; 3]) {
    let (cw, ch) = (c[2] - c[0], c[3] - c[1]);
    for l in layers {
        l.rect = [c[0] + l.rect[0] * cw, c[1] + l.rect[1] * ch, c[0] + l.rect[2] * cw, c[1] + l.rect[3] * ch];
        l.clip_left = c[0] + l.clip_left * cw;
        l.clip_right = c[0] + l.clip_right * cw;
        l.radius = radius;
        l.border = border;
        l.border_color = border_color;
    }
}

/// the scene layout's layers: program in its box, then the people
pub fn scene_layers(program: Vec<Layer>, boxes: &Boxes, sc: &SceneDraw, size_of: &impl Fn(u32) -> Option<(u32, u32)>, target: (u32, u32)) -> Vec<Layer> {
    let mut layers = vec![];
    if let Some(c) = boxes.content {
        let mut program = program;
        place_in(&mut program, c, sc.radius, sc.border, sc.border_color);
        layers.extend(program);
    }
    for (id, r) in &boxes.people {
        let Some(size) = size_of(*id) else { continue };
        let shape = sc.people_shape;
        let r = if shape == PipShape::Rect { *r } else { fit_aspect(*r, shape.aspect(), target) };
        let radius = if shape == PipShape::Circle { 1.0e6 } else { sc.radius };
        layers.push(Layer { input: *id, rect: r, uv: cover_uv(size, r, target), opacity: 1.0, border: sc.border, radius, border_color: sc.border_color, clip_left: 0.0, clip_right: 1.0, shape: u32::from(shape == PipShape::Diamond), extra: [0.0; 4], iris: 0.0 });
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
    fn pip_shapes_size_and_people_outlines() {
        let mut pip = Pip::preset(1, 0);
        let t = (1920, 1080);
        // 16:9 box, then square / round / diamond keep the height, upright is 9:16
        let (w, h) = pip_size(&pip, t);
        assert!((w * 1920.0 / (h * 1080.0) - 16.0 / 9.0).abs() < 0.01);
        for (shape, aspect) in [(PipShape::Square, 1.0), (PipShape::Circle, 1.0), (PipShape::Diamond, 1.0), (PipShape::Portrait, 9.0 / 16.0)] {
            pip.shape = shape;
            let (w2, h2) = pip_size(&pip, t);
            assert!((h2 - h).abs() < 1e-4, "{shape:?} keeps the height");
            assert!((w2 * 1920.0 / (h2 * 1080.0) - aspect).abs() < 0.01, "{shape:?}");
        }
        let one = |id| (id == 1).then_some((1280, 720));
        pip.shape = PipShape::Circle;
        let l = &pip_layers(&[pip.clone()], &one, t)[0];
        assert!(l.radius > 1000.0 && l.shape == 0);
        pip.shape = PipShape::Diamond;
        assert_eq!(pip_layers(&[pip], &one, t)[0].shape, 1);
        // a round person in a tall sidebar box: a centred square
        let r = fit_aspect([0.7, 0.0, 1.0, 1.0], 1.0, t);
        assert!(((r[2] - r[0]) * 1920.0 - (r[3] - r[1]) * 1080.0).abs() < 0.5);
        assert!((r[0] + r[2] - 1.7).abs() < 1e-4 && (r[1] + r[3] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn crop_maps_uv_into_the_part() {
        let mut l = vec![Layer::full(3, [0.0, 0.0, 1.0, 1.0])];
        l[0].uv = [0.0, 0.25, 1.0, 0.75];
        let crops = std::collections::HashMap::from([(3, [0.5, 0.0, 1.0, 0.5])]);
        crop_layers(&mut l, &crops);
        assert!(close(l[0].uv, [0.5, 0.125, 1.0, 0.375]), "{:?}", l[0].uv);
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
        let t = |kind, progress| TransitionState { from: 1, to: 2, kind, progress, auto: None, opts: [0.0; 4] };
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

    /// IRIS masks the new picture with a circle and keeps its rectangle: a 4:3 picture stays in its
    /// own letterboxed area, and a layout's content box still contains it
    #[test]
    fn iris_keeps_the_new_picture_in_its_place() {
        let t = |progress| TransitionState { from: 1, to: 2, kind: TransitionKind::Iris, progress, auto: None, opts: [0.0; 4] };
        let size = |id| Some(if id == 2 { (640, 480) } else { (1920, 1080) });
        let l = program_layers(Some(1), Some(&t(0.8)), &[], size, T);
        assert_eq!((l[0].iris, l[1].input), (0.0, 2));
        assert!(close(l[1].rect, [0.125, 0.0, 0.875, 1.0]), "{:?}", l[1].rect);
        assert!(close(l[1].uv, [0.0, 0.0, 1.0, 1.0]));
        assert!(l[1].iris > 0.0 && l[1].iris <= 1.0);
        // the very start still hides the picture (0 would mean "no circle")
        assert!(program_layers(Some(1), Some(&t(0.0)), &[], size, T)[1].iris > 0.0);
        // in a content box: inside the box, with the box's corners
        let mut boxed = l.clone();
        place_in(&mut boxed, [0.05, 0.1, 0.65, 0.7], 18.0, 0.0, [1.0; 3]);
        for b in &boxed {
            assert!(b.rect[0] >= 0.05 - 1e-6 && b.rect[2] <= 0.65 + 1e-6 && b.rect[1] >= 0.1 - 1e-6 && b.rect[3] <= 0.7 + 1e-6, "{:?}", b.rect);
            assert_eq!(b.radius, 18.0);
        }
        assert_eq!(boxed[1].iris, l[1].iris);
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
        let t = TransitionState { from: 1, to: 0, kind: TransitionKind::Fade, progress: 0.75, auto: None, opts: [0.0; 4] };
        let l = program_layers(Some(1), Some(&t), &[], |id| (id == 1).then_some((1920, 1080)), T);
        assert_eq!(l.len(), 1);
        assert!((l[0].opacity - 0.25).abs() < 1e-6);
    }

    #[test]
    fn scene_boxes_fit_and_animate() {
        let inside = |r: [f32; 4]| r[0] >= -1e-4 && r[1] >= -1e-4 && r[2] <= 1.0001 && r[3] <= 1.0001 && r[2] > r[0] && r[3] > r[1];
        let overlap = |a: [f32; 4], b: [f32; 4]| a[0] < b[2] - 1e-4 && b[0] < a[2] - 1e-4 && a[1] < b[3] - 1e-4 && b[1] < a[3] - 1e-4;
        for kind in SceneKind::ALL {
            for n in 1..=6u32 {
                let ids: Vec<u32> = (10..10 + n).collect();
                for left in [false, true] {
                    let b = scene_boxes(kind, &ids, left, T);
                    let mut all: Vec<[f32; 4]> = b.people.iter().map(|p| p.1).collect();
                    all.extend(b.content);
                    for (i, r) in all.iter().enumerate() {
                        assert!(inside(*r), "{kind:?} {n} {r:?}");
                        for q in &all[i + 1..] {
                            assert!(!overlap(*r, *q), "{kind:?} {n}: {r:?} {q:?}");
                        }
                    }
                    if let Some(c) = b.content {
                        if kind != SceneKind::Full {
                            let aspect = (c[2] - c[0]) * 1920.0 / ((c[3] - c[1]) * 1080.0);
                            assert!((aspect - 16.0 / 9.0).abs() < 0.01, "content stays 16:9");
                            // people on the chosen side
                            let p = b.people[0].1;
                            assert_eq!(p[0] < c[0], left, "{kind:?}");
                        }
                    }
                }
            }
        }
        assert!(scene_boxes(SceneKind::Split, &[], false, T).is_full());
        assert!(scene_boxes(SceneKind::Grid, &[1, 2], false, T).content.is_none());

        // animation: from full to split and back, smooth and ends exactly
        let mut a = BoxAnim::default();
        let split = scene_boxes(SceneKind::Split, &[7], false, T);
        a.set(split.clone(), 10.0, 0.5);
        let mid = a.at(10.25);
        let c = mid.content.unwrap();
        assert!(c[2] < 1.0 && c[2] > split.content.unwrap()[2], "content shrinking: {c:?}");
        assert!(mid.people[0].1[0] > split.people[0].1[0], "presenter sliding in");
        assert_eq!(a.at(11.0), split);
        a.set(Boxes::full(), 11.0, 0.5);
        assert_eq!(a.at(11.25).people.len(), 1, "presenter slides out");
        assert!(a.at(12.0).is_full());

        // the program keeps its transition inside its box
        let mut layers = vec![Layer::overlay(1)];
        layers[0].clip_left = 0.5;
        place_in(&mut layers, [0.5, 0.25, 1.0, 0.75], 8.0, 2.0, [1.0; 3]);
        assert!(close(layers[0].rect, [0.5, 0.25, 1.0, 0.75]));
        assert!((layers[0].clip_left - 0.75).abs() < 1e-6 && (layers[0].clip_right - 1.0).abs() < 1e-6);
    }

    #[test]
    fn missing_sources_are_skipped() {
        let l = program_layers(Some(9), None, &[], |_| None, T);
        assert!(l.is_empty());
    }
}
