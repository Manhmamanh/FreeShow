//! Title / lower-third designs: a gallery of built-in looks (news, sport, conference, F88…),
//! plus titles built on the user's own material: a transparent PNG frame, a video with an alpha
//! channel (Envato / Motion Array / Mixkit lower thirds) or an HTML template (CasparCG / SPX).
//! Every built-in design animates in and out with `k` (0 = hidden, 1 = fully shown).

use super::{is_light, on, paint, rgba, rounded, Corner, LowerThird, Painter, Reserve, WHITE3};
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, FillRule, GradientStop, LinearGradient, PathBuilder, Pixmap, Point, SpreadMode, Stroke, Transform};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TitleDesign {
    #[default]
    Classic,
    News,
    Minimal,
    Glass,
    Sport,
    Pill,
    Corporate,
    Split,
    Center,
    Band,
    Neon,
    Talk,
    Stack,
    Breaking,
    Elegant,
    Card,
    Chapter,
    Tag,
    /// the user's transparent PNG frame, name and title written on it
    Image,
    /// a video with an alpha channel, name and title appear over it
    Video,
    /// an HTML template (CasparCG / SPX): the page draws everything
    Html,
}

impl TitleDesign {
    pub const BUILTIN: [TitleDesign; 18] = [
        TitleDesign::Classic,
        TitleDesign::News,
        TitleDesign::Minimal,
        TitleDesign::Glass,
        TitleDesign::Sport,
        TitleDesign::Pill,
        TitleDesign::Corporate,
        TitleDesign::Split,
        TitleDesign::Center,
        TitleDesign::Band,
        TitleDesign::Neon,
        TitleDesign::Talk,
        TitleDesign::Stack,
        TitleDesign::Breaking,
        TitleDesign::Elegant,
        TitleDesign::Card,
        TitleDesign::Chapter,
        TitleDesign::Tag,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TitleDesign::Classic => "Cổ điển",
            TitleDesign::News => "Bản tin",
            TitleDesign::Minimal => "Tối giản",
            TitleDesign::Glass => "Kính mờ",
            TitleDesign::Sport => "Thể thao",
            TitleDesign::Pill => "Bo tròn",
            TitleDesign::Corporate => "Doanh nghiệp",
            TitleDesign::Split => "Hai tầng lệch",
            TitleDesign::Center => "Giữa màn",
            TitleDesign::Band => "Dải ngang",
            TitleDesign::Neon => "Viền sáng",
            TitleDesign::Talk => "Talk show",
            TitleDesign::Stack => "Thanh dọc",
            TitleDesign::Breaking => "Tin nóng",
            TitleDesign::Elegant => "Sang trọng",
            TitleDesign::Card => "Thẻ trắng",
            TitleDesign::Chapter => "Tiêu đề lớn",
            TitleDesign::Tag => "Nhãn gọn",
            TitleDesign::Image => "Khung ảnh PNG",
            TitleDesign::Video => "Video nền trong suốt",
            TitleDesign::Html => "Template HTML",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            TitleDesign::Classic => "classic",
            TitleDesign::News => "news",
            TitleDesign::Minimal => "minimal",
            TitleDesign::Glass => "glass",
            TitleDesign::Sport => "sport",
            TitleDesign::Pill => "pill",
            TitleDesign::Corporate => "corporate",
            TitleDesign::Split => "split",
            TitleDesign::Center => "center",
            TitleDesign::Band => "band",
            TitleDesign::Neon => "neon",
            TitleDesign::Talk => "talk",
            TitleDesign::Stack => "stack",
            TitleDesign::Breaking => "breaking",
            TitleDesign::Elegant => "elegant",
            TitleDesign::Card => "card",
            TitleDesign::Chapter => "chapter",
            TitleDesign::Tag => "tag",
            TitleDesign::Image => "image",
            TitleDesign::Video => "video",
            TitleDesign::Html => "html",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::BUILTIN.into_iter().chain([TitleDesign::Image, TitleDesign::Video, TitleDesign::Html]).find(|d| d.id() == s.trim())
    }

    /// uses the file in `LowerThird::media`
    pub fn uses_media(self) -> bool {
        matches!(self, TitleDesign::Image | TitleDesign::Video | TitleDesign::Html)
    }

    /// the tag line shown by designs that have one
    pub fn default_tag(self) -> &'static str {
        match self {
            TitleDesign::Breaking => "TIN NÓNG",
            TitleDesign::News => "TRỰC TIẾP",
            _ => "",
        }
    }
}

/// eased step that starts at `from` (0..1) of the animation
fn stage(k: f32, from: f32) -> f32 {
    let t = ((k - from) / (1.0 - from)).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn alpha(c: Color, a: f32) -> Color {
    let mut c = c;
    c.set_alpha((c.alpha() * a).clamp(0.0, 1.0));
    c
}

fn poly(pm: &mut Pixmap, pts: &[(f32, f32)], c: Color) {
    let mut pb = PathBuilder::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        if i == 0 {
            pb.move_to(*x, *y);
        } else {
            pb.line_to(*x, *y);
        }
    }
    pb.close();
    if let Some(p) = pb.finish() {
        pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

/// parallelogram leaning right by `skew` (x shift over the full height)
fn para(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, skew: f32, c: Color) {
    if w > 0.5 {
        poly(pm, &[(x + skew, y), (x + w + skew, y), (x + w, y + h), (x, y + h)], c);
    }
}

/// rectangle filled with a gradient from `c1` to `c2` (left → right, or top → bottom)
#[allow(clippy::too_many_arguments)]
fn grad(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c1: Color, c2: Color, vertical: bool) {
    if w < 0.5 || h < 0.5 {
        return;
    }
    let end = if vertical { Point::from_xy(x, y + h) } else { Point::from_xy(x + w, y) };
    let Some(shader) = LinearGradient::new(Point::from_xy(x, y), end, vec![GradientStop::new(0.0, c1), GradientStop::new(1.0, c2)], SpreadMode::Pad, Transform::identity()) else { return };
    let mut p = paint(c1);
    p.shader = shader;
    if let Some(path) = rounded(x, y, w, h, r) {
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

/// three-stop horizontal gradient (transparent edges, solid middle)
fn band(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Color) {
    if w < 0.5 || h < 0.5 {
        return;
    }
    let clear = alpha(c, 0.0);
    let stops = vec![GradientStop::new(0.0, clear), GradientStop::new(0.25, c), GradientStop::new(0.75, c), GradientStop::new(1.0, clear)];
    let Some(shader) = LinearGradient::new(Point::from_xy(x, y), Point::from_xy(x + w, y), stops, SpreadMode::Pad, Transform::identity()) else { return };
    let mut p = paint(c);
    p.shader = shader;
    if let Some(path) = rounded(x, y, w, h, 0.0) {
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn outline(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Color) {
    if let Some(path) = rounded(x, y, w, h, r) {
        let stroke = Stroke { width, ..Default::default() };
        pm.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
    }
}

fn circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Color) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r.max(0.1)) {
        pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

/// first letters of the last two words ("Nguyễn Văn An" → "VA")
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    words.iter().rev().take(2).rev().filter_map(|w| w.chars().next()).flat_map(|c| c.to_uppercase()).collect()
}

const ALL: (f32, f32) = (f32::MIN, f32::MAX);

impl Painter {
    /// draw the lower third / title in its design; `k` 0..1 animates it in (and out)
    pub(super) fn draw_title(&mut self, pm: &mut Pixmap, l: &LowerThird, k: f32, margin: f32, res: Reserve) {
        if k <= 0.002 {
            return;
        }
        let st = &l.style;
        let f = self.fonts(&st.font);
        let u = self.s();
        let s = u * st.scale.clamp(0.4, 3.0);
        let name = l.name.trim();
        let title = l.title.trim();
        let has_title = !title.is_empty();
        let np = 46.0 * s;
        let tp = 27.0 * s;
        let nw = Self::text_width(&f.bold, np, name);
        let tw = if has_title { Self::text_width(&f.regular, tp, title) } else { 0.0 };
        let m = margin + 10.0 * u;
        let res = Reserve { top: res.top, bottom: res.bottom + margin * 0.3 };
        let (pw, ph) = (self.w as f32, self.h as f32);
        let accent = rgba(st.accent, 1.0);
        let text = rgba(st.text, 1.0);
        let tag = if l.tag.trim().is_empty() { l.design.default_tag().to_string() } else { l.tag.trim().to_uppercase() };
        let shadow = Color::from_rgba8(0, 0, 0, 150);
        let lh = |px: f32| px * 1.2;
        match l.design {
            TitleDesign::Classic => {}
            TitleDesign::News => {
                let tag_px = 24.0 * s;
                let tagw = if tag.is_empty() { 0.0 } else { Self::text_width(&f.bold, tag_px, &tag) + 36.0 * s };
                let nh = np * 1.5;
                let th = if has_title { tp * 1.65 } else { 0.0 };
                let w1 = nw + 56.0 * s;
                let w = tagw + w1.max(tw + 56.0 * s - tagw);
                let (x, y) = self.place(st, w, nh + th, m, res);
                let k1 = stage(k, 0.0);
                let k2 = stage(k, 0.3);
                if tagw > 0.0 {
                    Self::rect(pm, x, y, tagw, nh * k1, 0.0, accent);
                    Self::text(pm, &f.bold, tag_px, x + 18.0 * s, y + (nh - lh(tag_px)) / 2.0, &tag, alpha(rgba(on(st.accent), 1.0), k1), (x, x + tagw));
                }
                let bx = x + tagw;
                let bw = (w - tagw) * k1;
                Self::rect(pm, bx, y, bw, nh, 0.0, rgba(l.title_bg, 0.97));
                Self::text(pm, &f.bold, np, bx + 28.0 * s, y + (nh - lh(np)) / 2.0, name, rgba(l.title_text, 1.0), (bx, bx + bw));
                if has_title {
                    let w2 = w * k2;
                    Self::rect(pm, x, y + nh, w2, th, 0.0, rgba(st.bg, st.bg_opacity.max(0.9)));
                    Self::text(pm, &f.regular, tp, x + 18.0 * s, y + nh + (th - lh(tp)) / 2.0, title, text, (x, x + w2));
                }
                Self::rect(pm, x, y + nh + th, w * k2, 4.0 * s, 0.0, accent);
            }
            TitleDesign::Minimal => {
                let gap = 14.0 * s;
                let w = nw.max(tw);
                let h = lh(np) + gap + if has_title { lh(tp) + 6.0 * s } else { 0.0 };
                let (x, y) = self.place(st, w, h, m, res);
                let a = stage(k, 0.0);
                let d = 2.0 * s;
                Self::text(pm, &f.bold, np, x + d, y + d, name, alpha(shadow, a), ALL);
                Self::text(pm, &f.bold, np, x, y, name, alpha(text, a), ALL);
                let ly = y + lh(np) + gap * 0.4;
                Self::rect(pm, x, ly, w.max(80.0 * s) * stage(k, 0.15), 4.0 * s, 2.0 * s, accent);
                if has_title {
                    let ty = ly + gap * 0.6 + 4.0 * s;
                    Self::text(pm, &f.regular, tp, x + d, ty + d, title, alpha(shadow, a), ALL);
                    Self::text(pm, &f.regular, tp, x, ty, title, alpha(text, a * 0.92), ALL);
                }
            }
            TitleDesign::Glass => {
                let pad = 26.0 * s;
                let dot = 30.0 * s;
                let w = pad * 2.0 + dot + nw.max(tw);
                let h = pad * 1.4 + lh(np) + if has_title { lh(tp) + 4.0 * s } else { 0.0 };
                let (x, y0) = self.place(st, w, h, m, res);
                let a = stage(k, 0.0);
                let y = y0 + (1.0 - a) * 24.0 * s;
                Self::rect(pm, x, y, w, h, 20.0 * s, alpha(rgba(st.bg, 0.55 * st.bg_opacity.max(0.3)), a));
                outline(pm, x, y, w, h, 20.0 * s, 1.5 * s, Color::from_rgba8(255, 255, 255, (60.0 * a) as u8));
                circle(pm, x + pad + 8.0 * s, y + h / 2.0, 8.0 * s, alpha(accent, a));
                let tx = x + pad + dot;
                Self::text(pm, &f.bold, np, tx, y + pad * 0.7, name, alpha(text, a), ALL);
                if has_title {
                    Self::text(pm, &f.regular, tp, tx, y + pad * 0.7 + lh(np) + 2.0 * s, title, alpha(text, a * 0.8), ALL);
                }
            }
            TitleDesign::Sport => {
                let nh = np * 1.45;
                let th = if has_title { tp * 1.6 } else { 0.0 };
                let skew = 18.0 * s;
                let lead = 26.0 * s;
                // drawn bold and in capitals: measure exactly that
                let name_up = name.to_uppercase();
                let title_up = title.to_uppercase();
                let nw = Self::text_width(&f.bold, np, &name_up);
                let tw = if has_title { Self::text_width(&f.bold, tp, &title_up) } else { 0.0 };
                let w1 = nw + 28.0 * s + 32.0 * s + skew;
                let w2 = tw + 22.0 * s + 28.0 * s + skew;
                let w = lead + w1.max(w2) + skew * 2.0;
                let (x, y) = self.place(st, w, nh + th, m, res);
                let k1 = stage(k, 0.0);
                let k2 = stage(k, 0.3);
                para(pm, x, y, lead, nh, skew, accent);
                let bx = x + lead + 6.0 * s;
                let bw = w1 * k1;
                para(pm, bx, y, bw, nh, skew, rgba(st.bg, st.bg_opacity.max(0.92)));
                Self::text(pm, &f.bold, np, bx + 28.0 * s, y + (nh - lh(np)) / 2.0, &name_up, text, (bx, bx + bw + skew));
                if has_title {
                    let tx = bx + skew * 0.4;
                    let tw2 = w2 * k2;
                    para(pm, tx, y + nh, tw2, th, skew * th / nh, accent);
                    Self::text(pm, &f.bold, tp, tx + 22.0 * s, y + nh + (th - lh(tp)) / 2.0, &title_up, rgba(on(st.accent), 1.0), (tx, tx + tw2 + skew));
                }
            }
            TitleDesign::Pill => {
                let h = (lh(np) + if has_title { lh(tp) } else { 0.0 }) + 22.0 * s;
                let w = h + 18.0 * s + nw.max(tw) + h * 0.45;
                let (x, y) = self.place(st, w, h, m, res);
                let k1 = stage(k, 0.0);
                let a = stage(k, 0.35);
                Self::rect(pm, x, y, (w * k1).max(h * k1), h, h / 2.0, rgba(st.bg, st.bg_opacity.max(0.9)));
                circle(pm, x + h / 2.0, y + h / 2.0, h / 2.0 - 6.0 * s, accent);
                let ini = initials(name);
                let ip = h * 0.36;
                let iw = Self::text_width(&f.bold, ip, &ini);
                Self::text(pm, &f.bold, ip, x + h / 2.0 - iw / 2.0, y + (h - lh(ip)) / 2.0, &ini, alpha(rgba(on(st.accent), 1.0), k1), ALL);
                let tx = x + h + 12.0 * s;
                let ty = y + 11.0 * s;
                Self::text(pm, &f.bold, np, tx, ty, name, alpha(text, a), (x, x + w * k1));
                if has_title {
                    Self::text(pm, &f.regular, tp, tx, ty + lh(np), title, alpha(text, a * 0.8), (x, x + w * k1));
                }
            }
            TitleDesign::Corporate => {
                let nh = np * 1.55;
                let th = if has_title { tp * 1.7 } else { 0.0 };
                let w = (nw + 64.0 * s).max(tw + 64.0 * s);
                let (x, y) = self.place(st, w + 8.0 * s, nh + th, m, res);
                let k1 = stage(k, 0.0);
                let k2 = stage(k, 0.3);
                Self::rect(pm, x, y, 6.0 * s, (nh + th) * k1, 0.0, Color::WHITE);
                let bx = x + 8.0 * s;
                Self::rect(pm, bx, y, w * k1, nh, 0.0, rgba(st.bg, st.bg_opacity.max(0.92)));
                Self::text(pm, &f.bold, np, bx + 30.0 * s, y + (nh - lh(np)) / 2.0, name, text, (bx, bx + w * k1));
                if has_title {
                    Self::rect(pm, bx, y + nh, w * k2, th, 0.0, accent);
                    Self::text(pm, &f.regular, tp, bx + 30.0 * s, y + nh + (th - lh(tp)) / 2.0, title, rgba(on(st.accent), 1.0), (bx, bx + w * k2));
                }
            }
            TitleDesign::Split => {
                let nh = np * 1.5;
                let th = if has_title { tp * 1.7 } else { 0.0 };
                let off = 40.0 * s;
                let w1 = nw + 56.0 * s;
                let w2 = tw + 52.0 * s;
                let w = w1.max(off + w2);
                let (x, y) = self.place(st, w, nh + th, m, res);
                let k1 = stage(k, 0.0);
                let k2 = stage(k, 0.3);
                Self::rect(pm, x, y, w1 * k1, nh, st.radius * s, accent);
                Self::text(pm, &f.bold, np, x + 28.0 * s, y + (nh - lh(np)) / 2.0, name, rgba(on(st.accent), 1.0), (x, x + w1 * k1));
                if has_title {
                    let tx = x + off;
                    Self::rect(pm, tx, y + nh, w2 * k2, th, st.radius * s, rgba(st.bg, st.bg_opacity.max(0.92)));
                    Self::text(pm, &f.regular, tp, tx + 26.0 * s, y + nh + (th - lh(tp)) / 2.0, title, text, (tx, tx + w2 * k2));
                }
            }
            TitleDesign::Center => {
                let np2 = np * 1.1;
                let nw2 = Self::text_width(&f.bold, np2, name);
                let h = lh(np2) + 22.0 * s + if has_title { lh(tp) } else { 0.0 } + 30.0 * s;
                let st2 = super::Style { corner: if st.corner.v() < 0.5 { Corner::TopCenter } else { Corner::BottomCenter }, ..st.clone() };
                let (_, y) = self.place(&st2, pw, h, m, res);
                let a = stage(k, 0.0);
                band(pm, 0.0, y, pw, h, alpha(rgba(st.bg, st.bg_opacity.max(0.6) * 0.85), a));
                let cx = pw / 2.0 + st.dx / 100.0 * pw;
                Self::text(pm, &f.bold, np2, cx - nw2 / 2.0, y + 15.0 * s, name, alpha(text, a), ALL);
                let lw = (nw2.max(tw) * 0.5).max(120.0 * s) * stage(k, 0.2);
                Self::rect(pm, cx - lw / 2.0, y + 15.0 * s + lh(np2) + 6.0 * s, lw, 4.0 * s, 2.0 * s, accent);
                if has_title {
                    Self::text(pm, &f.regular, tp, cx - tw / 2.0, y + 15.0 * s + lh(np2) + 18.0 * s, title, alpha(text, a * 0.9), ALL);
                }
            }
            TitleDesign::Band => {
                let h = np * 1.7;
                let st2 = super::Style { corner: if st.corner.v() < 0.5 { Corner::TopLeft } else { Corner::BottomLeft }, dx: 0.0, ..st.clone() };
                let (_, y) = self.place(&st2, pw, h, m, res);
                let k1 = stage(k, 0.0);
                let a = stage(k, 0.3);
                let w = pw * k1;
                grad(pm, 0.0, y, w, h, 0.0, rgba(st.bg, st.bg_opacity.max(0.6)), rgba(st.bg, 0.0), false);
                Self::rect(pm, 0.0, y, w * 0.6, 3.0 * s, 0.0, accent);
                let x = m + st.dx / 100.0 * pw;
                Self::text(pm, &f.bold, np, x, y + (h - lh(np)) / 2.0, name, alpha(text, a), (0.0, w));
                if has_title {
                    let sx = x + nw + 26.0 * s;
                    Self::rect(pm, sx, y + h * 0.25, 4.0 * s, h * 0.5, 2.0 * s, alpha(accent, a));
                    Self::text(pm, &f.regular, tp, sx + 24.0 * s, y + (h - lh(tp)) / 2.0, title, alpha(text, a * 0.9), (0.0, w));
                }
            }
            TitleDesign::Neon => {
                let pad = 28.0 * s;
                let w = pad * 2.0 + nw.max(tw);
                let h = pad * 1.3 + lh(np) + if has_title { lh(tp) } else { 0.0 };
                let (x, y) = self.place(st, w, h, m, res);
                let a = stage(k, 0.0);
                let r = 16.0 * s;
                Self::rect(pm, x, y, w, h, r, alpha(rgba(st.bg, 0.45 * st.bg_opacity.max(0.4)), a));
                for (width, op) in [(14.0, 0.08), (8.0, 0.18), (4.0, 0.4), (2.0, 1.0)] {
                    outline(pm, x, y, w, h, r, width * s, alpha(accent, op * a));
                }
                Self::text(pm, &f.bold, np, x + pad, y + pad * 0.65, name, alpha(text, a), ALL);
                if has_title {
                    Self::text(pm, &f.regular, tp, x + pad, y + pad * 0.65 + lh(np), title, alpha(accent, a), ALL);
                }
            }
            TitleDesign::Talk => {
                let qp = np * 2.4;
                let qw = Self::text_width(&f.bold, qp, "“") + 10.0 * s;
                let np2 = np * 1.15;
                let nw2 = Self::text_width(&f.bold, np2, name);
                let title_up = title.to_uppercase();
                let tw = if has_title { Self::text_width(&f.bold, tp, &title_up) } else { 0.0 };
                let w = qw + nw2.max(tw);
                let h = lh(np2) + if has_title { lh(tp) + 6.0 * s } else { 0.0 };
                let (x0, y) = self.place(st, w, h, m, res);
                let a = stage(k, 0.0);
                let x = x0 - (1.0 - a) * 40.0 * s;
                grad(pm, x0 - 30.0 * s, y - 16.0 * s, w + 160.0 * s, h + 32.0 * s, 0.0, alpha(rgba(st.bg, st.bg_opacity.max(0.4) * 0.7), a), rgba(st.bg, 0.0), false);
                Self::text(pm, &f.bold, qp, x, y - qp * 0.25, "“", alpha(accent, a), ALL);
                let d = 2.0 * s;
                Self::text(pm, &f.bold, np2, x + qw + d, y + d, name, alpha(shadow, a), ALL);
                Self::text(pm, &f.bold, np2, x + qw, y, name, alpha(text, a), ALL);
                if has_title {
                    Self::text(pm, &f.bold, tp, x + qw, y + lh(np2) + 6.0 * s, &title_up, alpha(accent, a), ALL);
                }
            }
            TitleDesign::Stack => {
                let bar = 8.0 * s;
                let gap = 22.0 * s;
                let h = lh(np) + if has_title { lh(tp) + 4.0 * s } else { 0.0 } + 12.0 * s;
                let w = bar + gap + nw.max(tw);
                let (x, y) = self.place(st, w, h, m, res);
                let k1 = stage(k, 0.0);
                let a = stage(k, 0.3);
                grad(pm, x, y, w + 140.0 * s, h, 0.0, alpha(rgba(st.bg, st.bg_opacity.max(0.4) * 0.8), a), rgba(st.bg, 0.0), false);
                Self::rect(pm, x, y + h * (1.0 - k1) / 2.0, bar, h * k1, bar / 2.0, accent);
                let tx = x + bar + gap - (1.0 - a) * 30.0 * s;
                Self::text(pm, &f.bold, np, tx, y + 6.0 * s, name, alpha(text, a), (x + bar, f32::MAX));
                if has_title {
                    Self::text(pm, &f.regular, tp, tx, y + 6.0 * s + lh(np) + 4.0 * s, title, alpha(text, a * 0.85), (x + bar, f32::MAX));
                }
            }
            TitleDesign::Breaking => {
                let nh = np * 1.5;
                let th = if has_title { tp * 1.7 } else { 0.0 };
                let tag_px = (nh + th) * 0.32;
                let tag_text = if tag.is_empty() { "TIN NÓNG".to_string() } else { tag.clone() };
                let tagw = Self::text_width(&f.bold, tag_px, &tag_text) + 40.0 * s;
                let w1 = nw + 56.0 * s;
                let w = tagw + w1.max(tw + 48.0 * s);
                let (x, y) = self.place(st, w, nh + th, m, res);
                let a = stage(k, 0.0);
                let k1 = stage(k, 0.2);
                let k2 = stage(k, 0.4);
                Self::rect(pm, x, y, tagw, nh + th, 0.0, alpha(accent, a));
                Self::text(pm, &f.bold, tag_px, x + 20.0 * s, y + (nh + th - lh(tag_px)) / 2.0, &tag_text, alpha(rgba(on(st.accent), 1.0), a), ALL);
                let bx = x + tagw;
                let bw = (w - tagw) * k1;
                Self::rect(pm, bx, y, bw, nh, 0.0, rgba(l.title_bg, 0.98));
                Self::text(pm, &f.bold, np, bx + 26.0 * s, y + (nh - lh(np)) / 2.0, name, rgba(l.title_text, 1.0), (bx, bx + bw));
                if has_title {
                    let tw2 = (w - tagw) * k2;
                    Self::rect(pm, bx, y + nh, tw2, th, 0.0, rgba(st.bg, st.bg_opacity.max(0.92)));
                    Self::text(pm, &f.regular, tp, bx + 26.0 * s, y + nh + (th - lh(tp)) / 2.0, title, text, (bx, bx + tw2));
                }
            }
            TitleDesign::Elegant => {
                let np2 = np * 1.05;
                let nw2 = Self::text_width(&f.regular, np2, name);
                let tp2 = tp * 0.85;
                let title_up = title.to_uppercase();
                let tw2 = if has_title { Self::text_width(&f.bold, tp2, &title_up) } else { 0.0 };
                let pad = 34.0 * s;
                let w = pad * 2.0 + nw2.max(tw2);
                let h = 20.0 * s + lh(np2) + if has_title { lh(tp2) + 8.0 * s } else { 0.0 } + 20.0 * s;
                let (x, y) = self.place(st, w, h, m, res);
                let a = stage(k, 0.0);
                let lk = stage(k, 0.1);
                Self::rect(pm, x, y, w, h, 0.0, alpha(rgba(st.bg, 0.6 * st.bg_opacity.max(0.4)), a));
                let cx = x + w / 2.0;
                Self::rect(pm, cx - w * lk / 2.0, y, w * lk, 1.5 * s, 0.0, accent);
                Self::rect(pm, cx - w * lk / 2.0, y + h - 1.5 * s, w * lk, 1.5 * s, 0.0, accent);
                Self::text(pm, &f.regular, np2, cx - nw2 / 2.0, y + 20.0 * s, name, alpha(text, a), ALL);
                if has_title {
                    Self::text(pm, &f.bold, tp2, cx - tw2 / 2.0, y + 20.0 * s + lh(np2) + 8.0 * s, &title_up, alpha(accent, a), ALL);
                }
            }
            TitleDesign::Card => {
                let pad = 24.0 * s;
                let strip = 8.0 * s;
                let w = strip + pad * 2.0 + nw.max(tw);
                let h = pad * 1.3 + lh(np) + if has_title { lh(tp) } else { 0.0 };
                let (x, y0) = self.place(st, w, h, m, res);
                let a = stage(k, 0.0);
                let y = y0 + (1.0 - a) * 30.0 * s;
                let r = 14.0 * s;
                Self::rect(pm, x + 4.0 * s, y + 8.0 * s, w, h, r, Color::from_rgba8(0, 0, 0, (60.0 * a) as u8));
                let card = if is_light(l.title_bg) { l.title_bg } else { WHITE3 };
                Self::rect(pm, x, y, w, h, r, alpha(rgba(card, 1.0), a));
                Self::rect(pm, x, y, strip + r, h, r, alpha(accent, a));
                Self::rect(pm, x + strip, y, r, h, 0.0, alpha(rgba(card, 1.0), a));
                let ink = on(card);
                Self::text(pm, &f.bold, np, x + strip + pad, y + pad * 0.65, name, alpha(rgba(ink, 1.0), a), ALL);
                if has_title {
                    Self::text(pm, &f.regular, tp, x + strip + pad, y + pad * 0.65 + lh(np), title, alpha(rgba(ink, 0.7), a), ALL);
                }
            }
            TitleDesign::Chapter => {
                let a = stage(k, 0.0);
                let np2 = 88.0 * s;
                let tp2 = 34.0 * s;
                let nw2 = Self::text_width(&f.bold, np2, name);
                let tw2 = if has_title { Self::text_width(&f.regular, tp2, title) } else { 0.0 };
                grad(pm, 0.0, 0.0, pw, ph, 0.0, Color::from_rgba8(0, 0, 0, (90.0 * a) as u8), Color::from_rgba8(0, 0, 0, (170.0 * a) as u8), true);
                let cx = pw / 2.0 + st.dx / 100.0 * pw;
                let h = lh(np2) + 30.0 * s + if has_title { lh(tp2) } else { 0.0 };
                let y = (ph - h) / 2.0 + st.dy / 100.0 * ph + (1.0 - a) * 30.0 * s;
                Self::text(pm, &f.bold, np2, cx - nw2 / 2.0, y, name, alpha(text, a), ALL);
                let lw = 160.0 * s * stage(k, 0.25);
                Self::rect(pm, cx - lw / 2.0, y + lh(np2) + 10.0 * s, lw, 5.0 * s, 2.5 * s, accent);
                if has_title {
                    Self::text(pm, &f.regular, tp2, cx - tw2 / 2.0, y + lh(np2) + 30.0 * s, title, alpha(text, a * 0.9), ALL);
                }
            }
            TitleDesign::Tag => {
                let np2 = np * 0.72;
                let tp2 = tp * 0.9;
                let nw2 = Self::text_width(&f.bold, np2, name);
                let h = np2 * 1.55;
                let blk = h;
                let sep = if has_title { 34.0 * s } else { 0.0 };
                let w = blk + 20.0 * s + nw2 + sep + tw * 0.9 + 26.0 * s;
                let (x, y) = self.place(st, w, h, m, res);
                let k1 = stage(k, 0.0);
                Self::rect(pm, x, y, blk, h, st.radius * s * 0.5, accent);
                circle(pm, x + blk / 2.0, y + h / 2.0, h * 0.16, rgba(on(st.accent), k1));
                let bw = (w - blk) * k1;
                Self::rect(pm, x + blk, y, bw, h, 0.0, rgba(st.bg, st.bg_opacity.max(0.9)));
                let tx = x + blk + 20.0 * s;
                Self::text(pm, &f.bold, np2, tx, y + (h - lh(np2)) / 2.0, name, text, (x + blk, x + blk + bw));
                if has_title {
                    let sx = tx + nw2 + sep / 2.0;
                    circle(pm, sx, y + h / 2.0, 3.5 * s, accent);
                    Self::text(pm, &f.regular, tp2, sx + sep / 2.0, y + (h - lh(tp2)) / 2.0, title, alpha(text, 0.85), (x + blk, x + blk + bw));
                }
            }
            TitleDesign::Image => self.draw_frame_title(pm, l, k, m, res),
            TitleDesign::Video => {
                // the clip plays on its own layer; name and title appear over it after the delay
                let x = l.video_text[0] / 100.0 * pw;
                let y = l.video_text[1] / 100.0 * ph;
                let a = stage(k, 0.0);
                let reveal = nw.max(tw) * a;
                let d = 2.0 * s;
                Self::text(pm, &f.bold, np, x + d, y + d, name, alpha(shadow, a), (x, x + reveal + d));
                Self::text(pm, &f.bold, np, x, y, name, text, (x, x + reveal));
                if has_title {
                    Self::text(pm, &f.regular, tp, x + d, y + lh(np) + d, title, alpha(shadow, a), (x, x + reveal + d));
                    Self::text(pm, &f.regular, tp, x, y + lh(np), title, rgba(l.title_text_on_media(), 1.0), (x, x + reveal));
                }
            }
            TitleDesign::Html => {}
        }
    }

    /// the user's PNG frame placed like the other titles, name and title on it
    fn draw_frame_title(&mut self, pm: &mut Pixmap, l: &LowerThird, k: f32, m: f32, res: Reserve) {
        let st = &l.style;
        let pw = self.w as f32;
        let max_w = pw * l.media_size.clamp(5.0, 100.0) / 100.0;
        let path = l.media.clone();
        let Some((fw, fh)) = self.image_size(&path, max_w, self.h as f32 * 0.9) else { return };
        let (x, y) = self.place(st, fw, fh, m, res);
        let a = stage(k, 0.0);
        self.draw_image(pm, &path, x, y, max_w, self.h as f32 * 0.9, a);
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.4, 3.0);
        let np = 46.0 * s;
        let tp = 27.0 * s;
        let tx = x + l.frame_text[0] / 100.0 * fw;
        let ty = y + l.frame_text[1] / 100.0 * fh;
        let reveal = stage(k, 0.3);
        let width = fw - (tx - x);
        let clip = (tx - 2.0, tx + width * reveal);
        Self::text(pm, &f.bold, np, tx, ty, l.name.trim(), rgba(st.text, 1.0), clip);
        if !l.title.trim().is_empty() {
            Self::text(pm, &f.regular, tp, tx, ty + np * 1.2 + l.line_gap * s, l.title.trim(), rgba(l.title_text_on_media(), 1.0), clip);
        }
    }
}

thread_local! {
    static PREVIEW: std::cell::RefCell<Option<Painter>> = const { std::cell::RefCell::new(None) };
}

/// a still of the lower third drawn in `design` on a `w`x`h` picture, cropped around the graphic
/// (16:9, premultiplied RGBA) — the thumbnails of the design gallery
pub fn preview(l: &LowerThird, design: TitleDesign, w: u32, h: u32) -> Option<(u32, u32, Vec<u8>)> {
    let mut pm = Pixmap::new(w, h)?;
    let mut l = l.clone();
    l.enabled = true;
    l.design = design;
    if l.name.trim().is_empty() {
        l.name = "Nguyễn Văn A".into();
    }
    PREVIEW.with(|p| {
        let mut p = p.borrow_mut();
        let painter = match p.as_mut() {
            Some(pt) if pt.w == w && pt.h == h => pt,
            _ => p.insert(Painter::new(w, h)),
        };
        let margin = 48.0 * painter.s();
        if design == TitleDesign::Classic {
            painter.draw_lower(&mut pm, &l, 1.0, margin, Reserve::default());
        } else {
            painter.draw_title(&mut pm, &l, 1.0, margin, Reserve::default());
        }
    });
    crop_16_9(w, h, pm.data())
}

/// the part of a picture that holds something, widened to 16:9 with a little room around it
fn crop_16_9(w: u32, h: u32, data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for y in 0..h {
        let row = &data[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        if let Some(first) = row.chunks_exact(4).position(|p| p[3] > 8) {
            let last = row.chunks_exact(4).rposition(|p| p[3] > 8).unwrap_or(first);
            x0 = x0.min(first as u32);
            x1 = x1.max(last as u32 + 1);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let pad = (w as f32 * 0.03) as u32;
    let (mut cw, mut ch) = (x1 - x0 + pad * 2, y1 - y0 + pad * 2);
    if cw * 9 > ch * 16 {
        ch = cw * 9 / 16;
    } else {
        cw = ch * 16 / 9;
    }
    let (cw, ch) = (cw.min(w), ch.min(h));
    let cx = ((x0 + x1) / 2).saturating_sub(cw / 2).min(w - cw);
    let cy = ((y0 + y1) / 2).saturating_sub(ch / 2).min(h - ch);
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for y in cy..cy + ch {
        let start = ((y * w + cx) * 4) as usize;
        out.extend_from_slice(&data[start..start + (cw * 4) as usize]);
    }
    Some((cw, ch, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designs_have_unique_ids() {
        let mut ids: Vec<&str> = TitleDesign::BUILTIN.iter().map(|d| d.id()).collect();
        ids.extend(["image", "video", "html"]);
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
        for d in TitleDesign::BUILTIN {
            assert_eq!(TitleDesign::from_id(d.id()), Some(d));
        }
        assert_eq!(initials("Nguyễn Văn An"), "VA");
    }

    #[test]
    fn every_design_draws_and_animates() {
        let l = LowerThird::default();
        for d in TitleDesign::BUILTIN {
            let (w, h, data) = preview(&l, d, 640, 360).unwrap_or_else(|| panic!("{} draws nothing", d.id()));
            assert_eq!(data.len(), (w * h * 4) as usize);
            assert!(w * 9 >= h * 16 - 16 && w * 9 <= h * 16 + 16, "{} not 16:9: {w}x{h}", d.id());
            // half way in, still something; at 0 nothing
            let mut p = Painter::new(640, 360);
            let mut pm = Pixmap::new(640, 360).unwrap();
            let mut l2 = l.clone();
            l2.design = d;
            p.draw_title(&mut pm, &l2, 0.5, 12.0, Reserve::default());
            if d != TitleDesign::Classic {
                assert!(pm.data().chunks_exact(4).any(|px| px[3] > 0), "{} empty at k=0.5", d.id());
            }
            let mut pm = Pixmap::new(640, 360).unwrap();
            p.draw_title(&mut pm, &l2, 0.0, 12.0, Reserve::default());
            assert!(pm.data().iter().all(|b| *b == 0), "{} visible at k=0", d.id());
        }
    }

    /// Sport draws in bold capitals: the orange strip must end after the text, not cut it
    #[test]
    fn sport_strip_fits_capital_text() {
        let l = LowerThird { name: "nguyễn hải đăng".into(), title: "giám đốc marketing khu vực miền bắc · f88".into(), design: TitleDesign::Sport, ..LowerThird::default() };
        let (w, h) = (1280u32, 720u32);
        let mut p = Painter::new(w, h);
        let mut pm = Pixmap::new(w, h).unwrap();
        p.draw_title(&mut pm, &l, 1.0, 12.0, Reserve::default());
        let a = l.style.accent;
        let near = |px: &[u8], c: [u8; 3]| (0..3).all(|i| (px[i] as i32 - c[i] as i32).abs() < 24);
        let mut rows = 0;
        for y in 0..h {
            let row = &pm.data()[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
            // title strip rows only (the short lead block beside the name is skipped)
            if row.chunks_exact(4).filter(|px| px[3] == 255 && near(px, a)).count() < 100 {
                continue;
            }
            rows += 1;
            // rightmost solid pixel of a strip row is the strip itself, never a letter
            let last = row.chunks_exact(4).rposition(|px| px[3] == 255).unwrap();
            let px = &row[last * 4..last * 4 + 4];
            assert!(near(px, a) || near(px, l.style.bg), "row {y}: text sticks out of the strip ({px:?})");
        }
        assert!(rows > 10, "no accent strip drawn");
    }
}

#[cfg(test)]
mod sheet {
    use super::*;

    /// contact sheet of every design at 1080p for eyeballing: HDS_SHEET=/path.png cargo test --lib sheet -- --ignored
    #[test]
    #[ignore]
    fn contact_sheet() {
        let Ok(out) = std::env::var("HDS_SHEET") else { return };
        let (w, h) = (1920u32, 1080u32);
        let cols = 3u32;
        let tw = 640u32;
        let th = 360u32;
        let rows = (TitleDesign::BUILTIN.len() as u32).div_ceil(cols);
        let mut sheet = image::RgbaImage::new(tw * cols, th * rows);
        let mut l = LowerThird { name: "Nguyễn Hải Đăng".into(), title: "Giám đốc Marketing · F88".into(), ..LowerThird::default() };
        l.enabled = true;
        for (i, d) in TitleDesign::BUILTIN.iter().enumerate() {
            let mut p = Painter::new(w, h);
            let mut pm = Pixmap::new(w, h).unwrap();
            // a "camera" behind: gradient
            for y in 0..h {
                for x in 0..w {
                    let px = (y * w + x) as usize * 4;
                    let v = (60.0 + 80.0 * x as f32 / w as f32) as u8;
                    pm.data_mut()[px..px + 4].copy_from_slice(&[v / 2, v, (v as f32 * 1.2).min(255.0) as u8, 255]);
                }
            }
            l.design = *d;
            if *d == TitleDesign::Classic {
                p.draw_lower(&mut pm, &l, 1.0, 48.0, Reserve::default());
            } else {
                p.draw_title(&mut pm, &l, 1.0, 48.0, Reserve::default());
            }
            let img = image::RgbaImage::from_raw(w, h, pm.data().to_vec()).unwrap();
            let small = image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle);
            image::imageops::overlay(&mut sheet, &small, ((i as u32 % cols) * tw) as i64, ((i as u32 / cols) * th) as i64);
        }
        sheet.save(out).unwrap();
    }
}
