//! Program graphics ("Lớp phủ") and presenter ink.
//!
//! Logo, clock + dates (solar and lunar), location, weather, timer, scoreboard, lower third and
//! ticker, plus the presenter tools (pointer, laser, spotlight, pen, highlighter, chalk, board).
//! Everything is drawn on the CPU (tiny-skia shapes + ab_glyph text) into ONE transparent RGBA
//! picture that the compositor lays over the program, so it reaches the projector, the
//! recording and NDI alike. A background thread redraws only when something changed.

use crate::gpu::now_secs;
use crate::lunar;
use crate::source::{FramePusher, Source};
use ab_glyph::{point, Font, FontRef, Glyph, PxScale, ScaleFont};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_skia::{BlendMode, Color, FillRule, GradientStop, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, SpreadMode, Stroke, Transform};

/// id of the overlay picture among the compositor's sources (never an input id)
pub const OVERLAY_ID: u32 = u32::MAX - 1;

// ------------------------------------------------------------------ settings (saved)

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];
    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => "↖ Trên trái",
            Corner::TopRight => "↗ Trên phải",
            Corner::BottomLeft => "↙ Dưới trái",
            Corner::BottomRight => "↘ Dưới phải",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Logo {
    pub enabled: bool,
    pub path: String,
    pub corner: Corner,
    /// width, % of the picture width
    pub size: f32,
    pub opacity: f32,
}

impl Default for Logo {
    fn default() -> Self {
        Self { enabled: false, path: String::new(), corner: Corner::TopRight, size: 12.0, opacity: 1.0 }
    }
}

/// clock, dates, location and weather in one panel
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub enabled: bool,
    pub corner: Corner,
    pub time: bool,
    pub seconds: bool,
    pub date: bool,
    pub lunar: bool,
    pub location: bool,
    pub place: String,
    pub weather: bool,
    /// city used for the weather (empty = same as `place`)
    pub weather_city: String,
}

impl Default for Info {
    fn default() -> Self {
        Self { enabled: false, corner: Corner::TopLeft, time: true, seconds: true, date: true, lunar: true, location: false, place: "Hà Nội".into(), weather: false, weather_city: String::new() }
    }
}

impl Info {
    pub fn city(&self) -> &str {
        if self.weather_city.trim().is_empty() {
            self.place.trim()
        } else {
            self.weather_city.trim()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TimerMode {
    #[default]
    Down,
    Up,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timer {
    pub enabled: bool,
    pub mode: TimerMode,
    /// countdown length, seconds
    pub duration_s: u32,
    pub label: String,
    /// big in the middle of the picture (else small in `corner`)
    pub big: bool,
    pub corner: Corner,
}

impl Default for Timer {
    fn default() -> Self {
        Self { enabled: false, mode: TimerMode::Down, duration_s: 300, label: "Thời gian".into(), big: false, corner: Corner::BottomRight }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Score {
    pub enabled: bool,
    pub team_a: String,
    pub team_b: String,
    pub score_a: i32,
    pub score_b: i32,
    pub color_a: [u8; 3],
    pub color_b: [u8; 3],
    /// "Hiệp 1", "Set 2"…
    pub period: String,
    /// show the timer under the score
    pub clock: bool,
}

impl Default for Score {
    fn default() -> Self {
        Self { enabled: false, team_a: "ĐỘI A".into(), team_b: "ĐỘI B".into(), score_a: 0, score_b: 0, color_a: [0xd6, 0x2b, 0x2b], color_b: [0x1e, 0x6f, 0xd9], period: "Hiệp 1".into(), clock: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LowerThird {
    pub enabled: bool,
    pub name: String,
    pub title: String,
}

impl Default for LowerThird {
    fn default() -> Self {
        Self { enabled: false, name: "Nguyễn Văn A".into(), title: "Giám đốc chi nhánh".into() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ticker {
    pub enabled: bool,
    pub label: String,
    pub text: String,
    /// points per second at 1080p
    pub speed: f32,
}

impl Default for Ticker {
    fn default() -> Self {
        Self { enabled: false, label: "TIN NHANH".into(), text: "Chào mừng quý khách đến với chương trình".into(), speed: 120.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlays {
    pub logo: Logo,
    pub info: Info,
    pub timer: Timer,
    pub score: Score,
    pub lower: LowerThird,
    pub ticker: Ticker,
    /// panel colour (default F88 dark blue)
    pub panel: [u8; 3],
    /// accent colour (default F88 orange)
    pub accent: [u8; 3],
}

impl Default for Overlays {
    fn default() -> Self {
        Self { logo: Logo::default(), info: Info::default(), timer: Timer::default(), score: Score::default(), lower: LowerThird::default(), ticker: Ticker::default(), panel: [0x00, 0x3a, 0x70], accent: [0xf3, 0x70, 0x21] }
    }
}

impl Overlays {
    pub fn any(&self) -> bool {
        (self.logo.enabled && !self.logo.path.is_empty()) || self.info.enabled || self.timer.enabled || self.score.enabled || self.lower.enabled || self.ticker.enabled
    }
}

// ------------------------------------------------------------------ runtime (not saved)

/// stopwatch / countdown: running since `started` (now_secs) plus `accumulated`
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct TimerRun {
    pub started: Option<f64>,
    pub accumulated: f64,
}

impl TimerRun {
    pub fn elapsed(&self, now: f64) -> f64 {
        self.accumulated + self.started.map(|s| (now - s).max(0.0)).unwrap_or(0.0)
    }
    pub fn running(&self) -> bool {
        self.started.is_some()
    }
    pub fn start(&mut self) {
        if self.started.is_none() {
            self.started = Some(now_secs());
        }
    }
    pub fn pause(&mut self) {
        if let Some(s) = self.started.take() {
            self.accumulated += (now_secs() - s).max(0.0);
        }
    }
    pub fn toggle(&mut self) {
        if self.running() {
            self.pause()
        } else {
            self.start()
        }
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// text shown, and whether the countdown is in its last part / finished
    pub fn display(&self, t: &Timer, now: f64) -> (String, bool, bool) {
        let e = self.elapsed(now);
        match t.mode {
            TimerMode::Up => (fmt_clock(e), false, false),
            TimerMode::Down => {
                let left = (t.duration_s as f64 - e).max(0.0);
                let warn = left <= (t.duration_s as f64 * 0.1).clamp(10.0, 60.0);
                (fmt_clock(left.ceil()), warn, left <= 0.0)
            }
        }
    }
}

pub fn fmt_clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// "mm:ss", "h:mm:ss" or plain seconds / minutes ("5p", "90")
pub fn parse_duration(text: &str) -> Option<u32> {
    let t = text.trim().to_lowercase();
    if let Some(m) = t.strip_suffix('p').or_else(|| t.strip_suffix("ph")).or_else(|| t.strip_suffix("phút")) {
        return m.trim().parse::<f32>().ok().map(|m| (m * 60.0) as u32);
    }
    let parts: Vec<&str> = t.split(':').collect();
    let nums: Option<Vec<u32>> = parts.iter().map(|p| p.trim().parse::<u32>().ok()).collect();
    let nums = nums?;
    Some(match nums.as_slice() {
        [s] => *s,
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub temp_c: f32,
    pub code: u32,
    pub humidity: f32,
    pub wind_kmh: f32,
}

impl Weather {
    pub fn describe(&self) -> &'static str {
        weather_text(self.code)
    }
}

/// WMO weather code → Vietnamese
pub fn weather_text(code: u32) -> &'static str {
    match code {
        0 => "Trời quang",
        1 => "Ít mây",
        2 => "Có mây",
        3 => "Nhiều mây",
        45 | 48 => "Sương mù",
        51 | 53 | 55 | 56 | 57 => "Mưa phùn",
        61 | 66 => "Mưa nhỏ",
        63 => "Mưa vừa",
        65 | 67 => "Mưa to",
        71 | 73 | 75 | 77 => "Tuyết",
        80 | 81 => "Mưa rào",
        82 => "Mưa rào mạnh",
        85 | 86 => "Mưa tuyết",
        95 => "Dông",
        96 | 99 => "Dông, mưa đá",
        _ => "—",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Off,
    Pointer,
    Laser,
    Spotlight,
    Zoom,
    Pen,
    Highlighter,
    Chalk,
    Eraser,
}

impl Tool {
    pub const ALL: [Tool; 8] = [Tool::Pointer, Tool::Laser, Tool::Spotlight, Tool::Zoom, Tool::Pen, Tool::Highlighter, Tool::Chalk, Tool::Eraser];
    pub fn label(self) -> &'static str {
        match self {
            Tool::Off => "Tắt",
            Tool::Pointer => "Con trỏ",
            Tool::Laser => "Laser",
            Tool::Spotlight => "Tiêu điểm",
            Tool::Zoom => "Zoom",
            Tool::Pen => "Bút",
            Tool::Highlighter => "Dạ quang",
            Tool::Chalk => "Phấn",
            Tool::Eraser => "Tẩy",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Tool::Off => "✋",
            Tool::Pointer => "🖱",
            Tool::Laser => "🔴",
            Tool::Spotlight => "🔦",
            Tool::Zoom => "🔍",
            Tool::Pen => "✏",
            Tool::Highlighter => "🖊",
            Tool::Chalk => "✒",
            Tool::Eraser => "⌫",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Tool::Off => "Tắt công cụ",
            Tool::Pointer => "Hiện mũi tên chuột lên màn chiếu (P)",
            Tool::Laser => "Chấm laser đỏ có vệt mờ (L)",
            Tool::Spotlight => "Làm tối xung quanh, chỉ sáng vùng quanh chuột; lăn chuột đổi cỡ (S)",
            Tool::Zoom => "Lăn chuột để phóng to, kéo để di chuyển, nhấp đúp để về 100% (Z)",
            Tool::Pen => "Vẽ nét bút (D)",
            Tool::Highlighter => "Tô dạ quang trong suốt (H)",
            Tool::Chalk => "Vẽ nét phấn (K) — bật Bảng đen để giảng bài",
            Tool::Eraser => "Xoá nét vẽ chạm vào (E)",
        }
    }
    pub fn draws(self) -> bool {
        matches!(self, Tool::Pen | Tool::Highlighter | Tool::Chalk)
    }
    /// the cursor itself is drawn on the program
    pub fn shows_cursor(self) -> bool {
        matches!(self, Tool::Pointer | Tool::Laser | Tool::Spotlight)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Board {
    #[default]
    None,
    Black,
    White,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InkStroke {
    pub tool: Tool,
    pub color: [u8; 3],
    /// px at 1080p
    pub width: f32,
    /// 0..1 of the program picture
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    pub tool: Tool,
    pub cursor: Option<[f32; 2]>,
    pub strokes: Vec<InkStroke>,
    /// laser trail: position, time (now_secs)
    pub trail: Vec<([f32; 2], f64)>,
    /// spotlight radius, fraction of the picture height
    pub spot_radius: f32,
    pub board: Board,
}

impl Default for Ink {
    fn default() -> Self {
        Self { tool: Tool::Off, cursor: None, strokes: vec![], trail: vec![], spot_radius: 0.16, board: Board::None }
    }
}

impl Ink {
    pub fn visible(&self) -> bool {
        !self.strokes.is_empty() || self.board != Board::None || (self.tool.shows_cursor() && self.cursor.is_some()) || !self.trail.is_empty()
    }
    /// remove the strokes passing within `r` (fraction of height) of `p`
    pub fn erase_at(&mut self, p: [f32; 2], r: f32, aspect: f32) {
        self.strokes.retain(|s| !s.points.iter().any(|q| ((q[0] - p[0]) * aspect).hypot(q[1] - p[1]) < r));
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Scene {
    pub overlays: Overlays,
    pub timer: TimerRun,
    pub weather: Option<Weather>,
    pub ink: Ink,
}

impl Scene {
    pub fn visible(&self) -> bool {
        self.overlays.any() || self.ink.visible()
    }
}

// ------------------------------------------------------------------ local time

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub min: i64,
    pub sec: i64,
}

pub fn local_now() -> LocalTime {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r only writes into tm
    unsafe { libc::localtime_r(&secs, &mut tm) };
    LocalTime { year: tm.tm_year as i64 + 1900, month: tm.tm_mon as i64 + 1, day: tm.tm_mday as i64, hour: tm.tm_hour as i64, min: tm.tm_min as i64, sec: tm.tm_sec as i64 }
}

// ------------------------------------------------------------------ renderer thread

/// keeps the overlay picture up to date on a background thread
pub struct OverlayRenderer {
    pub source: Arc<Source>,
    pub width: u32,
    pub height: u32,
    scene: Arc<Mutex<(Scene, u64)>>,
    last: Scene,
    visible: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl OverlayRenderer {
    pub fn start(width: u32, height: u32) -> Self {
        let (source, pusher) = Source::pushed(width, height);
        let scene = Arc::new(Mutex::new((Scene::default(), 0)));
        let visible = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (sc, vis, st) = (scene.clone(), visible.clone(), stop.clone());
        std::thread::Builder::new().name("overlay".into()).spawn(move || run(pusher, width, height, sc, vis, st)).expect("overlay thread");
        Self { source: Arc::new(source), width, height, scene, last: Scene::default(), visible, stop }
    }

    /// hand over the latest scene (cheap when unchanged)
    pub fn update(&mut self, scene: &Scene) {
        if *scene == self.last {
            return;
        }
        self.last = scene.clone();
        let mut s = self.scene.lock().unwrap();
        s.0 = scene.clone();
        s.1 += 1;
    }

    /// something is drawn: the compositor should lay the overlay over the program
    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
}

impl Drop for OverlayRenderer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(pusher: FramePusher, w: u32, h: u32, scene: Arc<Mutex<(Scene, u64)>>, visible: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
    let mut painter = Painter::new(w, h);
    let mut last_key = None;
    while !stop.load(Ordering::Relaxed) {
        let (s, gen) = {
            let g = scene.lock().unwrap();
            (g.0.clone(), g.1)
        };
        let now = now_secs();
        let animating = painter.animating(&s, now);
        let clock = local_now();
        // redraw when the scene changed, every second for clocks, every frame for motion
        let key = (gen, if s.overlays.info.enabled || s.overlays.timer.enabled || s.overlays.score.clock { clock.sec + clock.min * 60 } else { 0 }, if animating { (now * 30.0) as i64 } else { 0 });
        if Some(key) != last_key {
            last_key = Some(key);
            if s.visible() {
                let rgba = painter.render(&s, now, clock);
                pusher.push_rgba(rgba);
                visible.store(true, Ordering::Relaxed);
            } else {
                visible.store(false, Ordering::Relaxed);
            }
        }
        std::thread::sleep(Duration::from_millis(if animating { 15 } else { 40 }));
    }
}

// ------------------------------------------------------------------ drawing

fn fonts() -> (FontRef<'static>, FontRef<'static>) {
    (FontRef::try_from_slice(include_bytes!("../assets/fonts/Inter-Regular.otf")).expect("font"), FontRef::try_from_slice(include_bytes!("../assets/fonts/Inter-SemiBold.otf")).expect("font"))
}

fn rgba(c: [u8; 3], a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8)
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(c);
    p.anti_alias = true;
    p
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

const NAVY_TEXT: [u8; 3] = [0x0b, 0x1f, 0x3a];

struct Painter {
    w: u32,
    h: u32,
    regular: FontRef<'static>,
    bold: FontRef<'static>,
    /// logo picture, keyed by path and width
    logo: Option<(String, u32, Option<Pixmap>)>,
    /// when each element appeared (for slide/fade-in)
    shown: HashMap<&'static str, f64>,
}

impl Painter {
    fn new(w: u32, h: u32) -> Self {
        let (regular, bold) = fonts();
        Self { w, h, regular, bold, logo: None, shown: HashMap::new() }
    }

    fn s(&self) -> f32 {
        self.h as f32 / 1080.0
    }

    /// true while something moves (ticker, laser trail, entry animations)
    fn animating(&mut self, s: &Scene, now: f64) -> bool {
        let o = &s.overlays;
        for (name, on) in [("lower", o.lower.enabled), ("score", o.score.enabled), ("info", o.info.enabled), ("timer", o.timer.enabled), ("ticker", o.ticker.enabled), ("logo", o.logo.enabled)] {
            if on {
                self.shown.entry(name).or_insert(now);
            } else {
                self.shown.remove(name);
            }
        }
        let entering = self.shown.values().any(|t| now - t < 0.6);
        let done_flash = o.timer.enabled && s.timer.display(&o.timer, now).2;
        entering || (o.ticker.enabled && !o.ticker.text.trim().is_empty()) || !s.ink.trail.is_empty() || done_flash || (o.timer.enabled && s.timer.running())
    }

    /// 0..1 entry progress of an element (eased)
    fn enter(&self, name: &str, now: f64) -> f32 {
        let t = self.shown.get(name).map(|t| ((now - t) / 0.45).clamp(0.0, 1.0)).unwrap_or(1.0) as f32;
        1.0 - (1.0 - t).powi(3)
    }

    fn text_width(&self, bold: bool, px: f32, text: &str) -> f32 {
        let font = if bold { &self.bold } else { &self.regular };
        let f = font.as_scaled(PxScale::from(px));
        let mut w = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let id = f.glyph_id(c);
            if let Some(p) = prev {
                w += f.kern(p, id);
            }
            w += f.h_advance(id);
            prev = Some(id);
        }
        w
    }

    /// text with its top-left at (x, y); only pixels with clip.0 <= x < clip.1 are drawn
    #[allow(clippy::too_many_arguments)]
    fn text(&self, pm: &mut Pixmap, bold: bool, px: f32, x: f32, y: f32, text: &str, color: Color, clip: (f32, f32)) {
        let font = if bold { &self.bold } else { &self.regular };
        let f = font.as_scaled(PxScale::from(px));
        let baseline = y + f.ascent();
        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let data = pm.data_mut();
        let (cr, cg, cb, ca) = (color.red(), color.green(), color.blue(), color.alpha());
        let mut caret = x;
        let mut prev = None;
        for c in text.chars() {
            let id = f.glyph_id(c);
            if let Some(p) = prev {
                caret += f.kern(p, id);
            }
            let glyph: Glyph = id.with_scale_and_position(PxScale::from(px), point(caret, baseline));
            caret += f.h_advance(id);
            prev = Some(id);
            if caret < clip.0 - px || caret - px * 2.0 > clip.1 {
                continue;
            }
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let b = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let (px_, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px_ < 0 || py < 0 || px_ >= w || py >= h || (px_ as f32) < clip.0 || (px_ as f32) >= clip.1 {
                    return;
                }
                let sa = (ca * cov).clamp(0.0, 1.0);
                if sa <= 0.0 {
                    return;
                }
                let i = ((py * w + px_) * 4) as usize;
                let inv = 1.0 - sa;
                data[i] = (cr * sa * 255.0 + data[i] as f32 * inv) as u8;
                data[i + 1] = (cg * sa * 255.0 + data[i + 1] as f32 * inv) as u8;
                data[i + 2] = (cb * sa * 255.0 + data[i + 2] as f32 * inv) as u8;
                data[i + 3] = (sa * 255.0 + data[i + 3] as f32 * inv) as u8;
            });
        }
    }

    fn rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
        if let Some(p) = rounded(x, y, w, h, r) {
            pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn corner_pos(&self, corner: Corner, w: f32, h: f32, margin: f32, bottom_reserve: f32) -> (f32, f32) {
        let (pw, ph) = (self.w as f32, self.h as f32);
        match corner {
            Corner::TopLeft => (margin, margin),
            Corner::TopRight => (pw - margin - w, margin),
            Corner::BottomLeft => (margin, ph - margin - h - bottom_reserve),
            Corner::BottomRight => (pw - margin - w, ph - margin - h - bottom_reserve),
        }
    }

    fn render(&mut self, scene: &Scene, now: f64, clock: LocalTime) -> Vec<u8> {
        let mut pm = Pixmap::new(self.w, self.h).expect("pixmap");
        let o = &scene.overlays;
        let s = self.s();
        let margin = 48.0 * s;
        let ticker_h = if o.ticker.enabled { 58.0 * s } else { 0.0 };

        // board first: it covers the program
        match scene.ink.board {
            Board::None => {}
            Board::Black => {
                pm.fill(Color::from_rgba8(0x1f, 0x3b, 0x2d, 255));
                // faint chalk dust
                let mut paint = paint(Color::from_rgba8(255, 255, 255, 10));
                paint.anti_alias = false;
                let mut seed = 7u32;
                for _ in 0..1500 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let x = (seed >> 8) % self.w;
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let y = (seed >> 8) % self.h;
                    if let Some(r) = Rect::from_xywh(x as f32, y as f32, 3.0 * s, 3.0 * s) {
                        pm.fill_rect(r, &paint, Transform::identity(), None);
                    }
                }
            }
            Board::White => pm.fill(Color::from_rgba8(0xf7, 0xf7, 0xf2, 255)),
        }

        if o.logo.enabled && !o.logo.path.is_empty() {
            self.draw_logo(&mut pm, o, margin, ticker_h);
        }
        if o.info.enabled {
            self.draw_info(&mut pm, scene, now, clock, margin, ticker_h);
        }
        if o.score.enabled {
            self.draw_score(&mut pm, scene, now, margin);
        }
        if o.timer.enabled {
            self.draw_timer(&mut pm, scene, now, margin, ticker_h);
        }
        if o.lower.enabled {
            self.draw_lower(&mut pm, o, now, margin, ticker_h);
        }
        if o.ticker.enabled {
            self.draw_ticker(&mut pm, o, now, ticker_h);
        }
        self.draw_ink(&mut pm, &scene.ink, now);

        // tiny-skia keeps premultiplied colours; the compositor wants straight alpha
        let mut data = pm.take();
        for px in data.chunks_exact_mut(4) {
            let a = px[3];
            if a != 0 && a != 255 {
                let k = 255.0 / a as f32;
                px[0] = (px[0] as f32 * k).min(255.0) as u8;
                px[1] = (px[1] as f32 * k).min(255.0) as u8;
                px[2] = (px[2] as f32 * k).min(255.0) as u8;
            }
        }
        data
    }

    fn draw_logo(&mut self, pm: &mut Pixmap, o: &Overlays, margin: f32, ticker_h: f32) {
        let target_w = (self.w as f32 * o.logo.size.clamp(2.0, 60.0) / 100.0).round() as u32;
        if self.logo.as_ref().is_none_or(|(p, w, _)| *p != o.logo.path || *w != target_w) {
            self.logo = Some((o.logo.path.clone(), target_w, load_logo(&o.logo.path, target_w)));
        }
        let Some((_, _, Some(logo))) = &self.logo else { return };
        let (x, y) = self.corner_pos(o.logo.corner, logo.width() as f32, logo.height() as f32, margin * 0.7, ticker_h);
        let p = PixmapPaint { opacity: o.logo.opacity.clamp(0.05, 1.0), blend_mode: BlendMode::SourceOver, quality: tiny_skia::FilterQuality::Bilinear };
        pm.draw_pixmap(x as i32, y as i32, logo.as_ref(), &p, Transform::identity(), None);
    }

    fn draw_info(&self, pm: &mut Pixmap, scene: &Scene, now: f64, c: LocalTime, margin: f32, ticker_h: f32) {
        let o = &scene.overlays;
        let i = &o.info;
        let s = self.s();
        // lines: (text, bold, size, colour)
        let mut lines: Vec<(String, bool, f32, Color)> = vec![];
        let mut top = String::new();
        if i.time {
            top = if i.seconds { format!("{:02}:{:02}:{:02}", c.hour, c.min, c.sec) } else { format!("{:02}:{:02}", c.hour, c.min) };
        }
        let weather = if i.weather { scene.weather.as_ref() } else { None };
        if !top.is_empty() {
            lines.push((top, true, 46.0 * s, Color::WHITE));
        }
        if i.date {
            lines.push((format!("{}, {:02}/{:02}/{}", lunar::weekday_name(c.day, c.month, c.year), c.day, c.month, c.year), false, 23.0 * s, Color::WHITE));
        }
        if i.lunar {
            lines.push((format!("Âm lịch: {}", lunar::describe(c.day, c.month, c.year, true)), false, 21.0 * s, rgba(o.accent, 1.0).lighten()));
        }
        if i.location && !i.place.trim().is_empty() {
            lines.push((i.place.trim().to_string(), false, 21.0 * s, Color::WHITE));
        }
        if let Some(w) = weather {
            lines.push((format!("{:.0}°C · {} · Ẩm {:.0}%", w.temp_c, w.describe(), w.humidity), false, 21.0 * s, Color::WHITE));
        } else if i.weather {
            lines.push(("Đang lấy thời tiết…".into(), false, 19.0 * s, Color::from_rgba8(255, 255, 255, 170)));
        }
        if lines.is_empty() {
            return;
        }
        let pad = 18.0 * s;
        let bar = 7.0 * s;
        let icon = 26.0 * s;
        let gap = 4.0 * s;
        let text_w = lines.iter().enumerate().map(|(n, (t, b, px, _))| self.text_width(*b, *px, t) + if self.line_has_icon(i, weather.is_some(), n, &lines) { icon } else { 0.0 }).fold(0.0, f32::max);
        let box_w = text_w + pad * 2.0 + bar;
        let box_h = lines.iter().map(|l| l.2 * 1.22 + gap).sum::<f32>() + pad * 2.0 - gap;
        let k = self.enter("info", now);
        let (mut x, y) = self.corner_pos(i.corner, box_w, box_h, margin, ticker_h);
        let left = matches!(i.corner, Corner::TopLeft | Corner::BottomLeft);
        x += if left { -(1.0 - k) * (box_w + margin) } else { (1.0 - k) * (box_w + margin) };
        Self::rect(pm, x, y, box_w, box_h, 10.0 * s, rgba(o.panel, 0.88));
        Self::rect(pm, x, y, bar, box_h, 3.0 * s, rgba(o.accent, 1.0));
        let mut ty = y + pad;
        for (n, (t, b, px, col)) in lines.iter().enumerate() {
            let mut tx = x + bar + pad;
            if self.line_has_icon(i, weather.is_some(), n, &lines) {
                let cy = ty + px * 0.62;
                if t.contains("°C") {
                    if let Some(w) = weather {
                        draw_weather_icon(pm, tx + icon * 0.38, cy, icon * 0.42, w.code);
                    }
                } else {
                    draw_pin(pm, tx + icon * 0.35, cy, icon * 0.32, o.accent);
                }
                tx += icon;
            }
            self.text(pm, *b, *px, tx, ty, t, *col, (0.0, f32::MAX));
            ty += px * 1.22 + gap;
        }
    }

    /// location and weather lines carry an icon
    fn line_has_icon(&self, i: &Info, has_weather: bool, n: usize, lines: &[(String, bool, f32, Color)]) -> bool {
        let t = &lines[n].0;
        (i.location && t == i.place.trim()) || (has_weather && t.contains("°C"))
    }

    fn draw_score(&self, pm: &mut Pixmap, scene: &Scene, now: f64, margin: f32) {
        let o = &scene.overlays;
        let sc = &o.score;
        let s = self.s();
        let h = 64.0 * s;
        let name_px = 30.0 * s;
        let score_px = 42.0 * s;
        let name_w = self.text_width(true, name_px, &sc.team_a).max(self.text_width(true, name_px, &sc.team_b)).max(120.0 * s) + 44.0 * s;
        let score_w = (self.text_width(true, score_px, &sc.score_a.to_string()).max(self.text_width(true, score_px, &sc.score_b.to_string())) + 34.0 * s).max(70.0 * s);
        let total = name_w * 2.0 + score_w * 2.0 + 6.0 * s;
        let k = self.enter("score", now);
        let x0 = (self.w as f32 - total) / 2.0;
        let y0 = margin * 0.6 - (1.0 - k) * (h + margin);
        // shadow + panel
        Self::rect(pm, x0 + 3.0 * s, y0 + 4.0 * s, total, h, 10.0 * s, Color::from_rgba8(0, 0, 0, 90));
        Self::rect(pm, x0, y0, total, h, 10.0 * s, rgba(o.panel, 0.95));
        // team colour strips
        Self::rect(pm, x0, y0 + h - 7.0 * s, name_w, 7.0 * s, 0.0, rgba(sc.color_a, 1.0));
        Self::rect(pm, x0 + total - name_w, y0 + h - 7.0 * s, name_w, 7.0 * s, 0.0, rgba(sc.color_b, 1.0));
        // names
        let ty = y0 + (h - 7.0 * s - name_px * 1.2) / 2.0;
        let wa = self.text_width(true, name_px, &sc.team_a);
        self.text(pm, true, name_px, x0 + (name_w - wa) / 2.0, ty, &sc.team_a, Color::WHITE, (0.0, f32::MAX));
        let wb = self.text_width(true, name_px, &sc.team_b);
        self.text(pm, true, name_px, x0 + total - name_w + (name_w - wb) / 2.0, ty, &sc.team_b, Color::WHITE, (0.0, f32::MAX));
        // scores
        let sx = x0 + name_w;
        Self::rect(pm, sx, y0, score_w * 2.0 + 6.0 * s, h, 0.0, rgba(o.accent, 1.0));
        Self::rect(pm, sx + score_w, y0 + 10.0 * s, 6.0 * s, h - 20.0 * s, 0.0, rgba(o.panel, 0.6));
        for (n, v) in [sc.score_a, sc.score_b].iter().enumerate() {
            let t = v.to_string();
            let tw = self.text_width(true, score_px, &t);
            let cx = sx + n as f32 * (score_w + 6.0 * s) + (score_w - tw) / 2.0;
            self.text(pm, true, score_px, cx, y0 + (h - score_px * 1.2) / 2.0, &t, Color::WHITE, (0.0, f32::MAX));
        }
        // period / clock under the middle
        let mut sub = sc.period.trim().to_string();
        if sc.clock {
            let (t, _, _) = scene.timer.display(&o.timer, now);
            sub = if sub.is_empty() { t } else { format!("{sub}  ·  {t}") };
        }
        if !sub.is_empty() {
            let px = 22.0 * s;
            let tw = self.text_width(true, px, &sub) + 28.0 * s;
            let bx = x0 + (total - tw) / 2.0;
            Self::rect(pm, bx, y0 + h - 2.0 * s, tw, px * 1.5, 6.0 * s, Color::from_rgba8(255, 255, 255, 240));
            self.text(pm, true, px, bx + 14.0 * s, y0 + h - 2.0 * s + px * 0.14, &sub, rgba(NAVY_TEXT, 1.0), (0.0, f32::MAX));
        }
    }

    fn draw_timer(&self, pm: &mut Pixmap, scene: &Scene, now: f64, margin: f32, ticker_h: f32) {
        let o = &scene.overlays;
        let t = &o.timer;
        let s = self.s();
        let (text, warn, done) = scene.timer.display(t, now);
        let flash_off = done && (now * 2.0) as i64 % 2 == 1;
        let shown = if done { "HẾT GIỜ".to_string() } else { text };
        let accent = if warn || done { [0xe5, 0x29, 0x3f] } else { o.accent };
        if t.big {
            let px = 190.0 * s;
            let tw = self.text_width(true, px, &shown);
            let lw = self.text_width(false, 40.0 * s, &t.label);
            let bw = tw.max(lw) + 120.0 * s;
            let bh = px * 1.25 + if t.label.is_empty() { 0.0 } else { 60.0 * s } + 40.0 * s;
            let (x, y) = ((self.w as f32 - bw) / 2.0, (self.h as f32 - bh) / 2.0);
            Self::rect(pm, x, y, bw, bh, 24.0 * s, rgba(o.panel, 0.9));
            Self::rect(pm, x, y + bh - 10.0 * s, bw, 10.0 * s, 0.0, rgba(accent, 1.0));
            let mut ty = y + 20.0 * s;
            if !t.label.is_empty() {
                self.text(pm, false, 40.0 * s, x + (bw - lw) / 2.0, ty, &t.label, Color::from_rgba8(255, 255, 255, 220), (0.0, f32::MAX));
                ty += 60.0 * s;
            }
            if !flash_off {
                self.text(pm, true, px, x + (bw - tw) / 2.0, ty, &shown, if warn || done { rgba(accent, 1.0).lighten() } else { Color::WHITE }, (0.0, f32::MAX));
            }
        } else {
            let px = 52.0 * s;
            let label_px = 20.0 * s;
            let tw = self.text_width(true, px, &shown).max(self.text_width(true, px, "00:00"));
            let lw = if t.label.is_empty() { 0.0 } else { self.text_width(false, label_px, &t.label) };
            let bw = tw.max(lw) + 44.0 * s;
            let bh = px * 1.2 + if lw > 0.0 { label_px * 1.3 } else { 0.0 } + 24.0 * s;
            let (x, y) = self.corner_pos(t.corner, bw, bh, margin, ticker_h);
            Self::rect(pm, x, y, bw, bh, 10.0 * s, rgba(o.panel, 0.9));
            Self::rect(pm, x, y + bh - 6.0 * s, bw, 6.0 * s, 0.0, rgba(accent, 1.0));
            let mut ty = y + 10.0 * s;
            if lw > 0.0 {
                self.text(pm, false, label_px, x + (bw - lw) / 2.0, ty, &t.label, Color::from_rgba8(255, 255, 255, 210), (0.0, f32::MAX));
                ty += label_px * 1.3;
            }
            if !flash_off {
                let w = self.text_width(true, px, &shown);
                self.text(pm, true, px, x + (bw - w) / 2.0, ty, &shown, if warn || done { rgba(accent, 1.0).lighten() } else { Color::WHITE }, (0.0, f32::MAX));
            }
        }
    }

    fn draw_lower(&self, pm: &mut Pixmap, o: &Overlays, now: f64, margin: f32, ticker_h: f32) {
        let l = &o.lower;
        let s = self.s();
        let name_px = 46.0 * s;
        let title_px = 27.0 * s;
        let nw = self.text_width(true, name_px, &l.name) + 56.0 * s;
        let tw = if l.title.trim().is_empty() { 0.0 } else { self.text_width(false, title_px, &l.title) + 56.0 * s };
        let name_h = name_px * 1.55;
        let title_h = if tw > 0.0 { title_px * 1.6 } else { 0.0 };
        let k = self.enter("lower", now);
        let x = margin + 10.0 * s;
        let y = self.h as f32 - margin * 1.3 - ticker_h - name_h - title_h;
        // slide in from the left, clipped by a growing width
        let grow = k;
        let bar = 12.0 * s;
        Self::rect(pm, x, y, bar, (name_h + title_h) * grow.max(0.01), 0.0, rgba(o.accent, 1.0));
        let w1 = nw * grow;
        Self::rect(pm, x + bar, y, w1, name_h, 0.0, rgba(o.panel, 0.95));
        self.text(pm, true, name_px, x + bar + 28.0 * s - (1.0 - grow) * nw, y + (name_h - name_px * 1.2) / 2.0, &l.name, Color::WHITE, (x + bar, x + bar + w1));
        if tw > 0.0 {
            let w2 = tw * grow;
            Self::rect(pm, x + bar, y + name_h, w2, title_h, 0.0, Color::from_rgba8(255, 255, 255, 245));
            self.text(pm, false, title_px, x + bar + 28.0 * s - (1.0 - grow) * tw, y + name_h + (title_h - title_px * 1.2) / 2.0, &l.title, rgba(NAVY_TEXT, 1.0), (x + bar, x + bar + w2));
        }
    }

    fn draw_ticker(&self, pm: &mut Pixmap, o: &Overlays, now: f64, h: f32) {
        let t = &o.ticker;
        let s = self.s();
        let y = self.h as f32 - h;
        let w = self.w as f32;
        Self::rect(pm, 0.0, y, w, h, 0.0, rgba(o.panel, 0.95));
        let label_px = 26.0 * s;
        let lw = if t.label.trim().is_empty() { 0.0 } else { self.text_width(true, label_px, &t.label) + 44.0 * s };
        let px = 28.0 * s;
        let text = t.text.trim();
        if !text.is_empty() {
            let gap = 120.0 * s;
            let item = self.text_width(false, px, text) + gap;
            let offset = ((now * t.speed.clamp(20.0, 600.0) as f64 * s as f64) % item as f64) as f32;
            let mut x = w - offset;
            // start beyond the right edge, repeat leftwards to fill
            while x > lw {
                x -= item;
            }
            while x < w {
                self.text(pm, false, px, x, y + (h - px * 1.2) / 2.0, text, Color::WHITE, (lw, w));
                // separator dot
                if let Some(p) = PathBuilder::from_circle(x + item - gap / 2.0, y + h / 2.0, 5.0 * s) {
                    pm.fill_path(&p, &paint(rgba(o.accent, 1.0)), FillRule::Winding, Transform::identity(), None);
                }
                x += item;
            }
        }
        if lw > 0.0 {
            Self::rect(pm, 0.0, y, lw, h, 0.0, rgba(o.accent, 1.0));
            self.text(pm, true, label_px, 22.0 * s, y + (h - label_px * 1.2) / 2.0, &t.label, Color::WHITE, (0.0, f32::MAX));
        }
        Self::rect(pm, 0.0, y, w, 3.0 * s, 0.0, rgba(o.accent, 1.0));
    }

    fn draw_ink(&self, pm: &mut Pixmap, ink: &Ink, now: f64) {
        let (w, h) = (self.w as f32, self.h as f32);
        let s = self.s();
        let at = |p: [f32; 2]| (p[0] * w, p[1] * h);
        for (n, st) in ink.strokes.iter().enumerate() {
            if st.points.is_empty() {
                continue;
            }
            match st.tool {
                Tool::Chalk => self.chalk(pm, st, n as u32),
                _ => {
                    let mut pb = PathBuilder::new();
                    let (x, y) = at(st.points[0]);
                    pb.move_to(x, y);
                    if st.points.len() == 1 {
                        pb.line_to(x + 0.1, y + 0.1);
                    }
                    for p in &st.points[1..] {
                        let (x, y) = at(*p);
                        pb.line_to(x, y);
                    }
                    let Some(path) = pb.finish() else { continue };
                    let (alpha, width, cap) = if st.tool == Tool::Highlighter { (0.38, st.width * 3.2, LineCap::Square) } else { (1.0, st.width, LineCap::Round) };
                    let stroke = Stroke { width: width * s, line_cap: cap, line_join: LineJoin::Round, ..Default::default() };
                    pm.stroke_path(&path, &paint(rgba(st.color, alpha)), &stroke, Transform::identity(), None);
                }
            }
        }
        // laser trail
        if !ink.trail.is_empty() {
            for pair in ink.trail.windows(2) {
                let age = (now - pair[1].1).clamp(0.0, 0.6) as f32 / 0.6;
                let (a, b) = (at(pair[0].0), at(pair[1].0));
                let mut pb = PathBuilder::new();
                pb.move_to(a.0, a.1);
                pb.line_to(b.0, b.1);
                if let Some(path) = pb.finish() {
                    let stroke = Stroke { width: (9.0 * (1.0 - age) + 2.0) * s, line_cap: LineCap::Round, ..Default::default() };
                    pm.stroke_path(&path, &paint(Color::from_rgba8(255, 30, 40, ((1.0 - age) * 150.0) as u8)), &stroke, Transform::identity(), None);
                }
            }
        }
        let Some(cursor) = ink.cursor else { return };
        let (cx, cy) = at(cursor);
        match ink.tool {
            Tool::Laser => {
                for (r, a) in [(26.0, 50u8), (16.0, 110), (9.0, 255)] {
                    if let Some(p) = PathBuilder::from_circle(cx, cy, r * s) {
                        pm.fill_path(&p, &paint(Color::from_rgba8(255, 25, 35, a)), FillRule::Winding, Transform::identity(), None);
                    }
                }
                if let Some(p) = PathBuilder::from_circle(cx, cy, 3.5 * s) {
                    pm.fill_path(&p, &paint(Color::from_rgba8(255, 235, 235, 255)), FillRule::Winding, Transform::identity(), None);
                }
            }
            Tool::Spotlight => {
                // darken everything except a soft circle
                let mut dark = Pixmap::new(self.w, self.h).expect("pixmap");
                dark.fill(Color::from_rgba8(0, 0, 0, 185));
                let r = ink.spot_radius.clamp(0.03, 0.6) * h;
                let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(0.82, Color::BLACK), GradientStop::new(1.0, Color::TRANSPARENT)];
                if let Some(shader) = RadialGradient::new(Point::from_xy(cx, cy), Point::from_xy(cx, cy), r, stops, SpreadMode::Pad, Transform::identity()) {
                    let p = Paint { shader, blend_mode: BlendMode::DestinationOut, anti_alias: true, ..Default::default() };
                    if let Some(rect) = Rect::from_xywh(cx - r, cy - r, r * 2.0, r * 2.0) {
                        dark.fill_rect(rect, &p, Transform::identity(), None);
                    }
                }
                pm.draw_pixmap(0, 0, dark.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                // thin ring
                if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
                    let stroke = Stroke { width: 2.0 * s, ..Default::default() };
                    pm.stroke_path(&p, &paint(Color::from_rgba8(255, 255, 255, 60)), &stroke, Transform::identity(), None);
                }
            }
            Tool::Pointer => {
                // arrow cursor, tip at the pointer
                let k = 2.2 * s;
                let pts = [(0.0, 0.0), (0.0, 17.0), (4.2, 13.2), (7.2, 20.0), (10.0, 18.8), (7.0, 12.2), (12.5, 12.2)];
                let mut pb = PathBuilder::new();
                pb.move_to(cx, cy);
                for (x, y) in &pts[1..] {
                    pb.line_to(cx + x * k, cy + y * k);
                }
                pb.close();
                if let Some(path) = pb.finish() {
                    let shadow = path.clone().transform(Transform::from_translate(2.0 * s, 3.0 * s));
                    if let Some(sp) = shadow {
                        pm.fill_path(&sp, &paint(Color::from_rgba8(0, 0, 0, 90)), FillRule::Winding, Transform::identity(), None);
                    }
                    pm.fill_path(&path, &paint(Color::WHITE), FillRule::Winding, Transform::identity(), None);
                    let stroke = Stroke { width: 1.6 * s, line_join: LineJoin::Round, ..Default::default() };
                    pm.stroke_path(&path, &paint(Color::BLACK), &stroke, Transform::identity(), None);
                }
            }
            _ => {}
        }
    }

    /// chalk: a thin base line plus scattered grains
    fn chalk(&self, pm: &mut Pixmap, st: &InkStroke, seed: u32) {
        let (w, h) = (self.w as f32, self.h as f32);
        let s = self.s();
        let width = st.width * s * 1.3;
        let mut rng = seed.wrapping_mul(2654435761).wrapping_add(12345);
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng % 10_000) as f32 / 10_000.0
        };
        let mut grain = paint(rgba(st.color, 0.6));
        grain.anti_alias = false;
        let mut pb = PathBuilder::new();
        let pts: Vec<(f32, f32)> = st.points.iter().map(|p| (p[0] * w, p[1] * h)).collect();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        if pts.len() == 1 {
            pb.line_to(pts[0].0 + 0.1, pts[0].1);
        }
        if let Some(path) = pb.finish() {
            let stroke = Stroke { width: width * 0.55, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
            pm.stroke_path(&path, &paint(rgba(st.color, 0.55)), &stroke, Transform::identity(), None);
        }
        let step = (1.2 * s).max(0.8);
        for seg in pts.windows(2) {
            let (a, b) = (seg[0], seg[1]);
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let n = (len / step).ceil().max(1.0) as usize;
            for i in 0..n {
                let t = i as f32 / n as f32;
                let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                for _ in 0..3 {
                    let ox = (next() - 0.5) * width;
                    let oy = (next() - 0.5) * width;
                    if next() < 0.6 {
                        let g = (1.0 + next() * 1.6) * s;
                        if let Some(r) = Rect::from_xywh(x + ox, y + oy, g, g) {
                            grain.set_color(rgba(st.color, 0.35 + next() * 0.55));
                            pm.fill_rect(r, &grain, Transform::identity(), None);
                        }
                    }
                }
            }
        }
    }
}

trait Lighten {
    fn lighten(self) -> Color;
}

impl Lighten for Color {
    /// a lighter tint, readable on the dark panel
    fn lighten(self) -> Color {
        Color::from_rgba(self.red() * 0.6 + 0.4, self.green() * 0.6 + 0.4, self.blue() * 0.6 + 0.4, self.alpha()).unwrap_or(self)
    }
}

fn draw_pin(pm: &mut Pixmap, x: f32, y: f32, r: f32, color: [u8; 3]) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + r * 1.5);
    pb.line_to(x - r * 0.8, y + r * 0.35);
    pb.line_to(x + r * 0.8, y + r * 0.35);
    pb.close();
    if let Some(p) = pb.finish() {
        pm.fill_path(&p, &paint(rgba(color, 1.0)), FillRule::Winding, Transform::identity(), None);
    }
    if let Some(p) = PathBuilder::from_circle(x, y - r * 0.05, r) {
        pm.fill_path(&p, &paint(rgba(color, 1.0)), FillRule::Winding, Transform::identity(), None);
    }
    if let Some(p) = PathBuilder::from_circle(x, y - r * 0.05, r * 0.4) {
        pm.fill_path(&p, &paint(Color::WHITE), FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_weather_icon(pm: &mut Pixmap, x: f32, y: f32, r: f32, code: u32) {
    let sun = Color::from_rgba8(0xff, 0xc4, 0x2e, 255);
    let cloud = Color::from_rgba8(0xe6, 0xec, 0xf5, 255);
    let circle = |pm: &mut Pixmap, cx: f32, cy: f32, rr: f32, c: Color| {
        if let Some(p) = PathBuilder::from_circle(cx, cy, rr) {
            pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    };
    let cloudy = code >= 2;
    if code <= 2 {
        let (sx, sy) = if cloudy { (x + r * 0.35, y - r * 0.35) } else { (x, y) };
        circle(pm, sx, sy, r * 0.55, sun);
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::PI / 4.0;
            let mut pb = PathBuilder::new();
            pb.move_to(sx + a.cos() * r * 0.75, sy + a.sin() * r * 0.75);
            pb.line_to(sx + a.cos() * r * 0.98, sy + a.sin() * r * 0.98);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint(sun), &Stroke { width: r * 0.13, line_cap: LineCap::Round, ..Default::default() }, Transform::identity(), None);
            }
        }
    }
    if cloudy {
        circle(pm, x - r * 0.35, y + r * 0.15, r * 0.42, cloud);
        circle(pm, x + r * 0.05, y - r * 0.1, r * 0.55, cloud);
        circle(pm, x + r * 0.5, y + r * 0.18, r * 0.38, cloud);
        if let Some(rect) = Rect::from_xywh(x - r * 0.35, y + r * 0.1, r * 0.85, r * 0.45) {
            pm.fill_rect(rect, &paint(cloud), Transform::identity(), None);
        }
    }
    let rain = matches!(code, 51..=67 | 80..=82 | 95..=99);
    if rain {
        for i in 0..3 {
            let dx = x - r * 0.35 + i as f32 * r * 0.38;
            let mut pb = PathBuilder::new();
            pb.move_to(dx, y + r * 0.72);
            pb.line_to(dx - r * 0.12, y + r * 1.0);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint(Color::from_rgba8(0x6c, 0xb6, 0xff, 255)), &Stroke { width: r * 0.12, line_cap: LineCap::Round, ..Default::default() }, Transform::identity(), None);
            }
        }
    }
}

/// logo file scaled to `width` px, premultiplied for tiny-skia
fn load_logo(path: &str, width: u32) -> Option<Pixmap> {
    let img = image::open(path).ok()?.to_rgba8();
    if img.width() == 0 || width == 0 {
        return None;
    }
    let height = ((img.height() as f32 * width as f32 / img.width() as f32).round() as u32).max(1);
    let img = image::imageops::resize(&img, width, height, image::imageops::FilterType::Triangle);
    let mut data = img.into_raw();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u16;
        px[0] = ((px[0] as u16 * a) / 255) as u8;
        px[1] = ((px[1] as u16 * a) / 255) as u8;
        px[2] = ((px[2] as u16 * a) / 255) as u8;
    }
    Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(width, height)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Scene {
        let mut o = Overlays::default();
        o.info.enabled = true;
        o.info.location = true;
        o.info.weather = true;
        o.score.enabled = true;
        o.score.score_a = 2;
        o.score.score_b = 1;
        o.score.clock = true;
        o.lower.enabled = true;
        o.ticker.enabled = true;
        o.timer.enabled = true;
        let mut ink = Ink::default();
        ink.strokes.push(InkStroke { tool: Tool::Pen, color: [255, 0, 0], width: 6.0, points: vec![[0.3, 0.4], [0.5, 0.5], [0.6, 0.45]] });
        ink.strokes.push(InkStroke { tool: Tool::Chalk, color: [255, 255, 255], width: 8.0, points: vec![[0.3, 0.6], [0.6, 0.65]] });
        ink.strokes.push(InkStroke { tool: Tool::Highlighter, color: [255, 230, 0], width: 8.0, points: vec![[0.2, 0.3], [0.7, 0.3]] });
        ink.tool = Tool::Laser;
        ink.cursor = Some([0.7, 0.5]);
        Scene { overlays: o, timer: TimerRun::default(), weather: Some(Weather { temp_c: 28.4, code: 2, humidity: 70.0, wind_kmh: 8.0 }), ink }
    }

    #[test]
    fn renders_everything_transparent_elsewhere() {
        let mut p = Painter::new(1280, 720);
        let s = sample();
        let now = 100.0;
        p.animating(&s, now - 5.0);
        let data = p.render(&s, now, local_now());
        assert_eq!(data.len(), 1280 * 720 * 4);
        // centre-right empty area stays transparent, panels are opaque-ish
        let at = |x: usize, y: usize| data[(y * 1280 + x) * 4 + 3];
        assert_eq!(at(1000, 300), 0);
        assert!(at(640, 30) > 200, "scoreboard");
        assert!(at(5, 715) > 200, "ticker");
        if std::env::var("OVERLAY_PNG").is_ok() {
            image::RgbaImage::from_raw(1280, 720, data).unwrap().save(std::env::var("OVERLAY_PNG").unwrap()).unwrap();
        }
    }

    #[test]
    fn spotlight_darkens_around() {
        let mut p = Painter::new(640, 360);
        let mut s = Scene::default();
        s.ink.tool = Tool::Spotlight;
        s.ink.cursor = Some([0.5, 0.5]);
        let data = p.render(&s, 1.0, local_now());
        let at = |x: usize, y: usize| data[(y * 640 + x) * 4 + 3];
        assert_eq!(at(320, 180), 0, "hole in the middle");
        assert!(at(10, 10) > 150, "dark corners");
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("5:00"), Some(300));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration("90"), Some(90));
        assert_eq!(parse_duration("10p"), Some(600));
        assert_eq!(fmt_clock(65.0), "01:05");
        assert_eq!(fmt_clock(3723.0), "1:02:03");
    }

    #[test]
    fn countdown() {
        let t = Timer { duration_s: 60, ..Default::default() };
        let run = TimerRun { started: None, accumulated: 55.0 };
        let (text, warn, done) = run.display(&t, 0.0);
        assert_eq!(text, "00:05");
        assert!(warn && !done);
        let run = TimerRun { started: None, accumulated: 61.0 };
        assert!(run.display(&t, 0.0).2);
    }

    #[test]
    fn eraser() {
        let mut ink = Ink::default();
        ink.strokes.push(InkStroke { tool: Tool::Pen, color: [0; 3], width: 4.0, points: vec![[0.1, 0.1], [0.2, 0.2]] });
        ink.strokes.push(InkStroke { tool: Tool::Pen, color: [0; 3], width: 4.0, points: vec![[0.8, 0.8]] });
        ink.erase_at([0.2, 0.21], 0.03, 16.0 / 9.0);
        assert_eq!(ink.strokes.len(), 1);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    #[test]
    #[ignore]
    fn render_cost_1080p() {
        let mut p = Painter::new(1920, 1080);
        let mut s = Scene::default();
        s.overlays.ticker.enabled = true;
        s.overlays.info.enabled = true;
        s.overlays.score.enabled = true;
        let t = std::time::Instant::now();
        for i in 0..30 {
            std::hint::black_box(p.render(&s, i as f64 / 30.0, local_now()));
        }
        eprintln!("render 1080p: {:.2} ms/frame", t.elapsed().as_secs_f64() * 1000.0 / 30.0);
    }
}
