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
pub use crate::sport::{Rules, Sport};
use ab_glyph::{point, Font, FontArc, Glyph, PxScale, ScaleFont};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
mod titles;
mod show;
pub use show::{countdown_text, plain_text, platform_color, platform_label, Comment, Countdown, LuckyDraw, Poll, PollOption, Show, Slate, DRAW_SPIN_SECS};
pub use titles::{preview as title_preview, TitleDesign};

use tiny_skia::{BlendMode, Color, FillRule, GradientStop, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, SpreadMode, Stroke, Transform};

/// id of the overlay picture among the compositor's sources (never an input id)
pub const OVERLAY_ID: u32 = u32::MAX - 1;

/// seconds the lower third takes to slide out
const LEAVE_SECS: f64 = 0.35;

// ------------------------------------------------------------------ settings (saved)

/// where an element sits: 3 x 3 grid
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    TopCenter,
    BottomCenter,
    Center,
    MiddleLeft,
    MiddleRight,
}

impl Corner {
    /// in grid order (rows top to bottom)
    pub const GRID: [Corner; 9] = [Corner::TopLeft, Corner::TopCenter, Corner::TopRight, Corner::MiddleLeft, Corner::Center, Corner::MiddleRight, Corner::BottomLeft, Corner::BottomCenter, Corner::BottomRight];
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];
    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => "↖ Trên trái",
            Corner::TopRight => "↗ Trên phải",
            Corner::BottomLeft => "↙ Dưới trái",
            Corner::BottomRight => "↘ Dưới phải",
            Corner::TopCenter => "↑ Trên giữa",
            Corner::BottomCenter => "↓ Dưới giữa",
            Corner::Center => "• Chính giữa",
            Corner::MiddleLeft => "← Giữa trái",
            Corner::MiddleRight => "→ Giữa phải",
        }
    }
    pub fn arrow(self) -> &'static str {
        match self {
            Corner::TopLeft => "↖",
            Corner::TopRight => "↗",
            Corner::BottomLeft => "↙",
            Corner::BottomRight => "↘",
            Corner::TopCenter => "↑",
            Corner::BottomCenter => "↓",
            Corner::Center => "•",
            Corner::MiddleLeft => "←",
            Corner::MiddleRight => "→",
        }
    }
    /// 0 left, 0.5 centre, 1 right
    pub fn h(self) -> f32 {
        match self {
            Corner::TopLeft | Corner::BottomLeft | Corner::MiddleLeft => 0.0,
            Corner::TopCenter | Corner::BottomCenter | Corner::Center => 0.5,
            _ => 1.0,
        }
    }
    /// 0 top, 0.5 middle, 1 bottom
    pub fn v(self) -> f32 {
        match self {
            Corner::TopLeft | Corner::TopRight | Corner::TopCenter => 0.0,
            Corner::MiddleLeft | Corner::Center | Corner::MiddleRight => 0.5,
            _ => 1.0,
        }
    }
}

/// fonts shipped with the app: id, name shown
pub const FONTS: [(&str, &str); 6] = [
    ("bevietnam", "Be Vietnam Pro"),
    ("inter", "Inter"),
    ("roboto-condensed", "Roboto Condensed · thể thao"),
    ("oswald", "Oswald · tiêu đề"),
    ("montserrat", "Montserrat · hiện đại"),
    ("noto-serif", "Noto Serif · có chân"),
];

pub fn font_name(id: &str) -> String {
    FONTS.iter().find(|(f, _)| *f == id).map(|(_, n)| n.to_string()).unwrap_or_else(|| crate::files::display_name(std::path::Path::new(id)))
}

fn builtin_font(id: &str) -> Option<(&'static [u8], &'static [u8])> {
    Some(match id {
        "inter" => (include_bytes!("../assets/fonts/Inter-Regular.otf"), include_bytes!("../assets/fonts/Inter-SemiBold.otf")),
        "bevietnam" => (include_bytes!("../assets/fonts/BeVietnamPro-Regular.ttf"), include_bytes!("../assets/fonts/BeVietnamPro-Bold.ttf")),
        "roboto-condensed" => (include_bytes!("../assets/fonts/RobotoCondensed-Regular.ttf"), include_bytes!("../assets/fonts/RobotoCondensed-Bold.ttf")),
        "oswald" => (include_bytes!("../assets/fonts/Oswald-Regular.ttf"), include_bytes!("../assets/fonts/Oswald-SemiBold.ttf")),
        "montserrat" => (include_bytes!("../assets/fonts/Montserrat-Regular.ttf"), include_bytes!("../assets/fonts/Montserrat-Bold.ttf")),
        "noto-serif" => (include_bytes!("../assets/fonts/NotoSerif-Regular.ttf"), include_bytes!("../assets/fonts/NotoSerif-Bold.ttf")),
        _ => return None,
    })
}

/// look of one element: font, size, colours, background, position
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    /// id from [`FONTS`] or a .ttf/.otf file path
    pub font: String,
    /// size, 1 = normal
    pub scale: f32,
    pub text: [u8; 3],
    pub bg: [u8; 3],
    /// 0 = no background
    pub bg_opacity: f32,
    pub accent: [u8; 3],
    /// corner radius, px at 1080p
    pub radius: f32,
    pub shadow: bool,
    pub corner: Corner,
    /// nudge, % of the picture width / height
    pub dx: f32,
    pub dy: f32,
}

pub const NAVY: [u8; 3] = [0x00, 0x3a, 0x70];
pub const ORANGE: [u8; 3] = [0xf3, 0x70, 0x21];
pub const WHITE3: [u8; 3] = [0xff, 0xff, 0xff];

impl Default for Style {
    fn default() -> Self {
        Self { font: "bevietnam".into(), scale: 1.0, text: WHITE3, bg: NAVY, bg_opacity: 0.9, accent: ORANGE, radius: 10.0, shadow: true, corner: Corner::TopLeft, dx: 0.0, dy: 0.0 }
    }
}

impl Style {
    pub fn at(corner: Corner) -> Self {
        Self { corner, ..Default::default() }
    }
}

/// ready-made looks applied to every element at once
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    F88,
    Sport,
    News,
    Minimal,
    Luxury,
}

impl Theme {
    pub const ALL: [Theme; 5] = [Theme::F88, Theme::Sport, Theme::News, Theme::Minimal, Theme::Luxury];
    pub fn label(self) -> &'static str {
        match self {
            Theme::F88 => "F88 (xanh · cam)",
            Theme::Sport => "Thể thao",
            Theme::News => "Bản tin",
            Theme::Minimal => "Tối giản",
            Theme::Luxury => "Sang trọng",
        }
    }
    /// font, text, background, opacity, accent, radius
    fn look(self) -> (&'static str, [u8; 3], [u8; 3], f32, [u8; 3], f32) {
        match self {
            Theme::F88 => ("bevietnam", WHITE3, NAVY, 0.9, ORANGE, 10.0),
            Theme::Sport => ("roboto-condensed", WHITE3, [0x12, 0x12, 0x16], 0.92, [0xe1, 0x1d, 0x2b], 4.0),
            Theme::News => ("montserrat", [0x0b, 0x1f, 0x3a], [0xff, 0xff, 0xff], 0.95, [0xc8, 0x10, 0x2e], 2.0),
            Theme::Minimal => ("inter", WHITE3, [0, 0, 0], 0.5, WHITE3, 14.0),
            Theme::Luxury => ("noto-serif", [0xf5, 0xef, 0xe0], [0x1a, 0x17, 0x14], 0.9, [0xc9, 0xa2, 0x27], 6.0),
        }
    }
    pub fn apply(self, st: &mut Style) {
        let (font, text, bg, op, accent, radius) = self.look();
        st.font = font.into();
        st.text = text;
        st.bg = bg;
        st.bg_opacity = op;
        st.accent = accent;
        st.radius = radius;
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
    /// nudge, % of the picture
    pub dx: f32,
    pub dy: f32,
}

impl Default for Logo {
    fn default() -> Self {
        Self { enabled: false, path: String::new(), corner: Corner::TopRight, size: 12.0, opacity: 1.0, dx: 0.0, dy: 0.0 }
    }
}

/// clock, dates, location and weather in one panel
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub enabled: bool,
    pub time: bool,
    pub seconds: bool,
    pub date: bool,
    pub lunar: bool,
    pub location: bool,
    pub place: String,
    pub weather: bool,
    /// city used for the weather (empty = same as `place`)
    pub weather_city: String,
    pub style: Style,
}

impl Default for Info {
    fn default() -> Self {
        Self { enabled: false, time: true, seconds: true, date: true, lunar: true, location: false, place: "Hà Nội".into(), weather: false, weather_city: String::new(), style: Style::at(Corner::TopLeft) }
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
    /// very large digits
    pub big: bool,
    pub style: Style,
}

impl Default for Timer {
    fn default() -> Self {
        Self { enabled: false, mode: TimerMode::Down, duration_s: 300, label: "Thời gian".into(), big: false, style: Style::at(Corner::BottomRight) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScoreLayout {
    /// one bar: TEAM A  2 | 1  TEAM B
    #[default]
    Bar,
    /// two rows, one per team (corner of the screen)
    Stacked,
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
    /// team logo files
    pub logo_a: String,
    pub logo_b: String,
    /// competition name and logo
    pub league: String,
    pub league_logo: String,
    /// "Hiệp 1", "Set 2"…
    pub period: String,
    /// show the match clock
    pub clock: bool,
    pub clock_mode: TimerMode,
    /// length of a half / period (countdown), seconds
    pub half_s: u32,
    /// added time shown next to the clock ("+3")
    pub added: String,
    pub layout: ScoreLayout,
    pub style: Style,
    /// sport and its rules (sets, games, serve…), see sport.rs
    pub sport: Sport,
    pub rules: Rules,
    /// finished sets / games: [team A, team B] (tennis: games of each set)
    pub sets: Vec<[i32; 2]>,
    /// tennis: games of the set being played (score_a/score_b are then the points)
    pub games: [i32; 2],
    /// who serves: 0 nobody, 1 team A, 2 team B
    pub serve: u8,
    /// pickleball doubles: server 1 or 2
    pub server_no: u8,
    /// who served first in this set / game (table tennis rotation, tennis tie-break)
    pub first_serve: u8,
    /// basketball team fouls
    pub fouls: [i32; 2],
    /// football red cards
    pub red: [i32; 2],
}

impl Default for Score {
    fn default() -> Self {
        Self {
            enabled: false,
            team_a: "ĐỘI A".into(),
            team_b: "ĐỘI B".into(),
            score_a: 0,
            score_b: 0,
            color_a: [0xd6, 0x2b, 0x2b],
            color_b: [0x1e, 0x6f, 0xd9],
            logo_a: String::new(),
            logo_b: String::new(),
            league: String::new(),
            league_logo: String::new(),
            period: "Hiệp 1".into(),
            clock: false,
            clock_mode: TimerMode::Up,
            half_s: 45 * 60,
            added: String::new(),
            layout: ScoreLayout::Bar,
            style: Style::at(Corner::TopCenter),
            sport: Sport::Football,
            rules: Sport::Football.rules(),
            sets: vec![],
            games: [0, 0],
            serve: 0,
            server_no: 1,
            first_serve: 1,
            fouls: [0, 0],
            red: [0, 0],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LowerThird {
    pub enabled: bool,
    pub name: String,
    pub title: String,
    /// title line colours
    pub title_bg: [u8; 3],
    pub title_text: [u8; 3],
    pub style: Style,
    /// the look: a built-in design, or the user's PNG frame / alpha video / HTML template
    pub design: TitleDesign,
    /// short tag some designs show ("TRỰC TIẾP", "TIN NÓNG"); empty = the design's own
    pub tag: String,
    /// file for the PNG frame, the alpha video or the HTML template
    pub media: String,
    /// PNG frame width, % of the picture width
    pub media_size: f32,
    /// where the text starts on the PNG frame, % of the frame (x, y)
    pub frame_text: [f32; 2],
    /// where the text sits over the alpha video, % of the picture (x, y)
    pub video_text: [f32; 2],
    /// extra space between name and title on media designs (points at 1080p)
    pub line_gap: f32,
    /// seconds the alpha video plays before the text appears
    pub text_delay: f32,
    /// play the alpha video in a loop (else once, then hold its last picture)
    pub media_loop: bool,
    /// extra fields an HTML template asks for (f2, f3… or its own names): key, value
    pub fields: Vec<(String, String)>,
}

impl Default for LowerThird {
    fn default() -> Self {
        Self {
            enabled: false,
            name: "Nguyễn Văn A".into(),
            title: "Giám đốc chi nhánh".into(),
            title_bg: WHITE3,
            title_text: [0x0b, 0x1f, 0x3a],
            style: Style { radius: 0.0, ..Style::at(Corner::BottomLeft) },
            design: TitleDesign::Classic,
            tag: String::new(),
            media: String::new(),
            media_size: 45.0,
            frame_text: [24.0, 22.0],
            video_text: [9.0, 76.0],
            line_gap: 0.0,
            text_delay: 0.8,
            media_loop: false,
            fields: Vec::new(),
        }
    }
}

impl LowerThird {
    /// colour of the title line when it is written straight on a frame / video
    fn title_text_on_media(&self) -> [u8; 3] {
        self.style.text
    }

    /// seconds the entry animation lasts (the alpha video plays a while before the text)
    pub fn entry_secs(&self) -> f64 {
        let base = if self.design == TitleDesign::Classic { 0.45 } else { 0.75 };
        base + if self.design == TitleDesign::Video { self.text_delay.clamp(0.0, 10.0) as f64 } else { 0.0 }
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
    /// at the top of the picture (else the bottom)
    pub top: bool,
    pub style: Style,
}

impl Default for Ticker {
    fn default() -> Self {
        Self { enabled: false, label: "TIN NHANH".into(), text: "Chào mừng quý khách đến với chương trình".into(), speed: 120.0, top: false, style: Style { bg_opacity: 0.95, radius: 0.0, ..Style::at(Corner::BottomCenter) } }
    }
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlays {
    pub logo: Logo,
    pub info: Info,
    pub timer: Timer,
    pub score: Score,
    pub lower: LowerThird,
    pub ticker: Ticker,
    /// rows for the lower third (name, title) from a sheet / feed
    pub lower_data: crate::datasource::DataSource,
    /// headlines for the ticker from a sheet / RSS / JSON
    pub ticker_data: crate::datasource::DataSource,
}

impl Overlays {
    pub fn any(&self) -> bool {
        (self.logo.enabled && !self.logo.path.is_empty()) || self.info.enabled || self.timer.enabled || self.score.enabled || self.lower.enabled || self.ticker.enabled
    }
    pub fn styles_mut(&mut self) -> [&mut Style; 5] {
        [&mut self.info.style, &mut self.timer.style, &mut self.score.style, &mut self.lower.style, &mut self.ticker.style]
    }
    pub fn apply_theme(&mut self, t: Theme) {
        for st in self.styles_mut() {
            t.apply(st);
        }
        let (_, text, bg, _, _, _) = t.look();
        self.lower.title_bg = if t == Theme::News { [0x0b, 0x1f, 0x3a] } else { text };
        self.lower.title_text = if t == Theme::News { WHITE3 } else { bg };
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

impl TimerRun {
    /// match clock: minutes keep counting past 60 ("67:12"), or a countdown from the half length
    pub fn match_display(&self, sc: &Score, now: f64) -> String {
        let e = self.elapsed(now);
        let secs = match sc.clock_mode {
            TimerMode::Up => e,
            TimerMode::Down => (sc.half_s as f64 - e).max(0.0).ceil(),
        } as u64;
        format!("{:02}:{:02}", secs / 60, secs % 60)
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
    /// ring around something (drag a box)
    Circle,
    /// straight line, e.g. under a figure
    Underline,
    Arrow,
    /// frame around a part of a chart
    Rect,
    /// text callout placed with a click
    Text,
}

impl Tool {
    pub const ALL: [Tool; 13] = [Tool::Pointer, Tool::Laser, Tool::Spotlight, Tool::Zoom, Tool::Pen, Tool::Highlighter, Tool::Chalk, Tool::Circle, Tool::Underline, Tool::Arrow, Tool::Rect, Tool::Text, Tool::Eraser];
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
            Tool::Circle => "Khoanh",
            Tool::Underline => "Gạch chân",
            Tool::Arrow => "Mũi tên",
            Tool::Rect => "Khung",
            Tool::Text => "Chú thích",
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
            Tool::Circle => "○",
            Tool::Underline => "➖",
            Tool::Arrow => "➡",
            Tool::Rect => "⬜",
            Tool::Text => "💬",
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
            Tool::Circle => "Kéo chuột để khoanh tròn một vùng trên biểu đồ / slide (O)",
            Tool::Underline => "Kéo để gạch chân thẳng; giữ Shift để nằm ngang tuyệt đối (U)",
            Tool::Arrow => "Kéo từ chỗ ghi chú tới điểm cần chỉ (A)",
            Tool::Rect => "Kéo để đóng khung một vùng (R)",
            Tool::Text => "Gõ nội dung ở ô Chú thích rồi bấm lên slide để đặt (T)",
        }
    }
    pub fn draws(self) -> bool {
        matches!(self, Tool::Pen | Tool::Highlighter | Tool::Chalk)
    }
    /// two points: where the drag started and where it is now
    pub fn shape(self) -> bool {
        matches!(self, Tool::Circle | Tool::Underline | Tool::Arrow | Tool::Rect)
    }
    pub fn id(self) -> &'static str {
        match self {
            Tool::Off => "off",
            Tool::Pointer => "pointer",
            Tool::Laser => "laser",
            Tool::Spotlight => "spotlight",
            Tool::Zoom => "zoom",
            Tool::Pen => "pen",
            Tool::Highlighter => "highlighter",
            Tool::Chalk => "chalk",
            Tool::Eraser => "eraser",
            Tool::Circle => "circle",
            Tool::Underline => "underline",
            Tool::Arrow => "arrow",
            Tool::Rect => "rect",
            Tool::Text => "text",
        }
    }
    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Tool::Off),
            "line" => Some(Tool::Underline),
            "box" => Some(Tool::Rect),
            "ellipse" => Some(Tool::Circle),
            _ => [Tool::Off].into_iter().chain(Tool::ALL).find(|t| t.id() == s),
        }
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

#[derive(Clone, Debug, PartialEq, Default)]
pub struct InkStroke {
    pub tool: Tool,
    pub color: [u8; 3],
    /// px at 1080p
    pub width: f32,
    /// 0..1 of the program picture (shapes: start and end of the drag; text: its spot)
    pub points: Vec<[f32; 2]>,
    /// callout text (Tool::Text)
    pub text: String,
}

impl InkStroke {
    pub fn new(tool: Tool, color: [u8; 3], width: f32, points: Vec<[f32; 2]>) -> Self {
        Self { tool, color, width, points, text: String::new() }
    }

    /// points along what is drawn (for the eraser)
    pub fn outline(&self) -> Vec<[f32; 2]> {
        let (Some(a), Some(b)) = (self.points.first().copied(), self.points.last().copied()) else { return vec![] };
        let lerp = |p: [f32; 2], q: [f32; 2], k: f32| [p[0] + (q[0] - p[0]) * k, p[1] + (q[1] - p[1]) * k];
        match self.tool {
            Tool::Underline | Tool::Arrow => (0..=24).map(|i| lerp(a, b, i as f32 / 24.0)).collect(),
            Tool::Rect => {
                let c = [[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]], [a[0], a[1]]];
                c.windows(2).flat_map(|w| (0..12).map(move |i| lerp(w[0], w[1], i as f32 / 12.0))).collect()
            }
            Tool::Circle => {
                let (cx, cy, rx, ry) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (b[0] - a[0]).abs() / 2.0, (b[1] - a[1]).abs() / 2.0);
                (0..48).map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::TAU;
                    [cx + rx * t.cos(), cy + ry * t.sin()]
                })
                .collect()
            }
            _ => self.points.clone(),
        }
    }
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
        self.strokes.retain(|s| {
            // a callout goes when the click lands on it
            let r = if s.tool == Tool::Text { r * 2.5 } else { r };
            !s.outline().iter().any(|q| ((q[0] - p[0]) * aspect).hypot(q[1] - p[1]) < r)
        });
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Scene {
    pub overlays: Overlays,
    pub timer: TimerRun,
    pub match_clock: TimerRun,
    pub weather: Option<Weather>,
    pub ink: Ink,
    /// name plates of the people in a scene layout: name, box (0..1)
    pub tags: Vec<(String, [f32; 4])>,
    /// comment, countdown page, poll, lucky draw, slate (drawn over everything)
    pub show: Show,
}

impl Scene {
    pub fn visible(&self) -> bool {
        self.overlays.any() || self.ink.visible() || !self.tags.is_empty() || self.show.any()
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

type SceneSlot = Arc<(Mutex<(Scene, u64)>, Condvar)>;

/// keeps the overlay picture up to date on a background thread
pub struct OverlayRenderer {
    pub source: Arc<Source>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    scene: SceneSlot,
    last: Scene,
    visible: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

/// picture number, width, height, premultiplied RGBA (None = nothing shown)
type TapFrame = (u64, u32, u32, Option<Arc<Vec<u8>>>);

/// the overlay picture for pages outside the app (OBS Browser Source). It costs nothing until a
/// page asks: then each new picture is copied once per request and turned into a PNG on demand.
#[derive(Default)]
pub struct OverlayTap {
    /// a page asked within the last seconds (now_secs)
    want_until: Mutex<f64>,
    /// a page waits for a newer picture
    pending: AtomicBool,
    /// latest picture: number, size, premultiplied RGBA (None = nothing shown)
    frame: Mutex<Option<TapFrame>>,
    png: Mutex<Option<(u64, Arc<Vec<u8>>)>>,
    counter: std::sync::atomic::AtomicU64,
}

impl OverlayTap {
    fn wanted(&self) -> bool {
        now_secs() < *self.want_until.lock().unwrap()
    }

    fn needs_frame(&self) -> bool {
        self.wanted() && (self.pending.load(Ordering::Relaxed) || self.frame.lock().unwrap().is_none())
    }

    fn put(&self, w: u32, h: u32, rgba_premul: Option<Arc<Vec<u8>>>) {
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        *self.frame.lock().unwrap() = Some((n, w, h, rgba_premul));
        self.pending.store(false, Ordering::Relaxed);
    }

    /// newest picture as PNG, unless the page already has picture `have`; None = nothing new yet
    pub fn png(&self, have: u64) -> Option<(u64, Arc<Vec<u8>>)> {
        *self.want_until.lock().unwrap() = now_secs() + 5.0;
        self.pending.store(true, Ordering::Relaxed);
        let (n, w, h, data) = self.frame.lock().unwrap().clone()?;
        if n == have {
            return None;
        }
        if let Some((pn, png)) = self.png.lock().unwrap().as_ref() {
            if *pn == n {
                return Some((n, png.clone()));
            }
        }
        let mut out = Vec::new();
        let (w, h, raw) = match data {
            Some(d) => {
                let mut v = d.as_ref().clone();
                for px in v.chunks_exact_mut(4) {
                    let a = px[3] as u32;
                    if a > 0 && a < 255 {
                        for c in &mut px[..3] {
                            *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                        }
                    }
                }
                (w, h, v)
            }
            None => (1, 1, vec![0; 4]),
        };
        let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::NoFilter);
        image::ImageEncoder::write_image(enc, &raw, w, h, image::ExtendedColorType::Rgba8).ok()?;
        let png = Arc::new(out);
        *self.png.lock().unwrap() = Some((n, png.clone()));
        Some((n, png))
    }
}

impl OverlayRenderer {
    pub fn start(width: u32, height: u32, fps: u32, tap: Arc<OverlayTap>) -> Self {
        let (source, pusher) = Source::pushed(width, height);
        let scene: SceneSlot = Arc::new((Mutex::new((Scene::default(), 0)), Condvar::new()));
        let visible = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (sc, vis, st) = (scene.clone(), visible.clone(), stop.clone());
        *tap.frame.lock().unwrap() = None;
        std::thread::Builder::new().name("overlay".into()).spawn(move || run(pusher, width, height, fps, sc, vis, st, tap)).expect("overlay thread");
        Self { source: Arc::new(source), width, height, fps, scene, last: Scene::default(), visible, stop }
    }

    /// hand over the latest scene (cheap when unchanged); the thread wakes up at once
    pub fn update(&mut self, scene: &Scene) {
        if *scene == self.last {
            return;
        }
        self.last = scene.clone();
        let mut s = self.scene.0.lock().unwrap();
        s.0 = scene.clone();
        s.1 += 1;
        self.scene.1.notify_one();
    }

    /// something is drawn: the compositor should lay the overlay over the program
    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
}

impl Drop for OverlayRenderer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.scene.1.notify_one();
    }
}

#[allow(clippy::too_many_arguments)]
fn run(pusher: FramePusher, w: u32, h: u32, fps: u32, scene: SceneSlot, visible: Arc<AtomicBool>, stop: Arc<AtomicBool>, tap: Arc<OverlayTap>) {
    let mut painter = Painter::new(w, h);
    let mut last_rgba: Option<Arc<Vec<u8>>> = None;
    let mut last_key = None;
    let fps = fps.clamp(10, 60) as f64;
    while !stop.load(Ordering::Relaxed) {
        let (s, gen) = {
            let g = scene.0.lock().unwrap();
            (g.0.clone(), g.1)
        };
        let now = now_secs();
        let animating = painter.animating(&s, now);
        let clock = local_now();
        // redraw when the scene changed, when a shown text changed (clocks), every frame for motion
        let key = (gen, tick_text(&s, now, clock), if animating { (now * fps) as i64 } else { 0 });
        let changed = last_key.as_ref() != Some(&key);
        if changed {
            last_key = Some(key);
            if s.visible() || painter.leaving(now) {
                let rgba = painter.render(&s, now, clock);
                last_rgba = tap.wanted().then(|| Arc::new(rgba.clone()));
                pusher.push_rgba_premul(rgba);
                visible.store(true, Ordering::Relaxed);
            } else {
                last_rgba = None;
                visible.store(false, Ordering::Relaxed);
            }
        }
        // a page (OBS Browser Source) waits for the picture; forget it when nobody watches
        if !tap.wanted() {
            if tap.frame.lock().unwrap().take().is_some() {
                last_rgba = None;
            }
        } else if tap.needs_frame() && (changed || tap.frame.lock().unwrap().is_none()) {
            if s.visible() && last_rgba.is_none() {
                last_rgba = Some(Arc::new(painter.render(&s, now, clock)));
            }
            tap.put(w, h, if s.visible() { last_rgba.clone() } else { None });
        }
        let wait = if animating || tap.needs_frame() { Duration::from_secs_f64(1.0 / fps) } else { Duration::from_millis(100) };
        let g = scene.0.lock().unwrap();
        if g.1 == gen && !stop.load(Ordering::Relaxed) {
            let _ = scene.1.wait_timeout(g, wait);
        }
    }
}

/// every text that changes with time (clock, timers), so the picture is redrawn only when one does
fn tick_text(s: &Scene, now: f64, c: LocalTime) -> String {
    let o = &s.overlays;
    let mut t = String::new();
    if o.info.enabled {
        t += &if o.info.seconds { format!("{}:{}:{}", c.hour, c.min, c.sec) } else { format!("{}:{}|{}", c.hour, c.min, c.day) };
    }
    if o.timer.enabled {
        let (text, warn, done) = s.timer.display(&o.timer, now);
        t += &format!("|{text}{warn}{}", if done { (now * 2.0) as i64 % 2 } else { 0 });
    }
    if o.score.enabled && o.score.clock {
        t += "|";
        t += &s.match_clock.match_display(&o.score, now);
    }
    t += &s.show.tick(now);
    t
}

// ------------------------------------------------------------------ drawing

fn rgba(c: [u8; 3], a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// black or white, whichever reads better on `bg`
fn on(bg: [u8; 3]) -> [u8; 3] {
    let l = 0.299 * bg[0] as f32 + 0.587 * bg[1] as f32 + 0.114 * bg[2] as f32;
    if l > 150.0 {
        [0x10, 0x14, 0x1c]
    } else {
        WHITE3
    }
}

fn is_light(c: [u8; 3]) -> bool {
    on(c) != WHITE3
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

#[derive(Clone)]
struct Fonts {
    regular: FontArc,
    bold: FontArc,
}

impl Fonts {
    fn get(&self, bold: bool) -> &FontArc {
        if bold {
            &self.bold
        } else {
            &self.regular
        }
    }
}

/// room kept free at the top / bottom (ticker)
#[derive(Clone, Copy, Default)]
struct Reserve {
    top: f32,
    bottom: f32,
}

/// the parts that only change with the settings or once a second
#[derive(Clone, PartialEq)]
struct StaticKey {
    overlays: Overlays,
    tags: Vec<(String, [f32; 4])>,
    board: Board,
    tick: String,
    weather: Option<Weather>,
}

struct Painter {
    w: u32,
    h: u32,
    fonts: HashMap<String, Fonts>,
    /// pictures (logos), keyed by path and the box they fit in
    images: HashMap<(String, u32, u32), Option<Pixmap>>,
    /// when each element appeared (for slide/fade-in)
    shown: HashMap<&'static str, f64>,
    /// when the lower third was switched off (it slides out)
    gone: Option<f64>,
    /// how long the lower third's entry lasts
    lower_span: f64,
    /// the static layer last drawn
    cache: Option<(StaticKey, Vec<u8>)>,
}

impl Painter {
    fn new(w: u32, h: u32) -> Self {
        Self { w, h, fonts: HashMap::new(), images: HashMap::new(), shown: HashMap::new(), gone: None, lower_span: 0.45, cache: None }
    }

    /// pixels of a 1080p design unit (the short side, so a 9:16 output keeps the same sizes)
    fn s(&self) -> f32 {
        self.w.min(self.h) as f32 / 1080.0
    }

    fn fonts(&mut self, id: &str) -> Fonts {
        if let Some(f) = self.fonts.get(id) {
            return f.clone();
        }
        let load = |id: &str| -> Option<Fonts> {
            if let Some((r, b)) = builtin_font(id) {
                return Some(Fonts { regular: FontArc::try_from_slice(r).ok()?, bold: FontArc::try_from_slice(b).ok()? });
            }
            let f = FontArc::try_from_vec(std::fs::read(id).ok()?).ok()?;
            Some(Fonts { regular: f.clone(), bold: f })
        };
        let f = load(id).or_else(|| load("inter")).expect("built-in font");
        if self.fonts.len() > 16 {
            self.fonts.clear();
        }
        self.fonts.insert(id.to_string(), f.clone());
        f
    }

    /// picture `path` fitted into max_w x max_h (cached)
    fn image(&mut self, path: &str, max_w: f32, max_h: f32) -> Option<&Pixmap> {
        if path.trim().is_empty() {
            return None;
        }
        let key = (path.to_string(), max_w.round().max(1.0) as u32, max_h.round().max(1.0) as u32);
        if !self.images.contains_key(&key) {
            if self.images.len() > 24 {
                self.images.clear();
            }
            let img = load_image(path, key.1, key.2);
            self.images.insert(key.clone(), img);
        }
        self.images.get(&key).and_then(|i| i.as_ref())
    }

    fn image_size(&mut self, path: &str, max_w: f32, max_h: f32) -> Option<(f32, f32)> {
        self.image(path, max_w, max_h).map(|p| (p.width() as f32, p.height() as f32))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_image(&mut self, pm: &mut Pixmap, path: &str, x: f32, y: f32, max_w: f32, max_h: f32, opacity: f32) {
        if let Some(img) = self.image(path, max_w, max_h) {
            let p = PixmapPaint { opacity: opacity.clamp(0.05, 1.0), blend_mode: BlendMode::SourceOver, quality: tiny_skia::FilterQuality::Bilinear };
            pm.draw_pixmap(x.round() as i32, y.round() as i32, img.as_ref(), &p, Transform::identity(), None);
        }
    }

    /// true while something moves (ticker, laser trail, entry animations)
    fn animating(&mut self, s: &Scene, now: f64) -> bool {
        let o = &s.overlays;
        if o.lower.enabled {
            self.gone = None;
        } else if self.shown.contains_key("lower") {
            self.gone = Some(now);
        }
        if self.gone.is_some_and(|t| now - t > 1.0) {
            self.gone = None;
        }
        self.lower_span = o.lower.entry_secs();
        for (name, on) in [("lower", o.lower.enabled), ("score", o.score.enabled), ("info", o.info.enabled), ("timer", o.timer.enabled), ("ticker", o.ticker.enabled), ("logo", o.logo.enabled)] {
            if on {
                self.shown.entry(name).or_insert(now);
            } else {
                self.shown.remove(name);
            }
        }
        self.entering(now) || (o.ticker.enabled && !o.ticker.text.trim().is_empty()) || !s.ink.trail.is_empty() || s.show.animating(now)
    }

    fn entering(&self, now: f64) -> bool {
        self.shown.iter().any(|(n, t)| now - t < if *n == "lower" { self.lower_span + 0.15 } else { 0.6 }) || self.leaving(now)
    }

    /// the lower third is still sliding out
    fn leaving(&self, now: f64) -> bool {
        self.gone.is_some_and(|t| now - t < LEAVE_SECS + 0.05)
    }

    /// 0..1 progress of the lower third: in after `delay`, out when switched off
    fn lower_k(&self, l: &LowerThird, now: f64) -> f32 {
        if !l.enabled {
            let t = self.gone.map(|t| ((now - t) / LEAVE_SECS).clamp(0.0, 1.0)).unwrap_or(1.0) as f32;
            return 1.0 - t * t;
        }
        let delay = if l.design == TitleDesign::Video { l.text_delay.clamp(0.0, 10.0) as f64 } else { 0.0 };
        let span = l.entry_secs() - delay;
        let t = self.shown.get("lower").map(|t| ((now - t - delay) / span).clamp(0.0, 1.0)).unwrap_or(1.0) as f32;
        if l.design == TitleDesign::Classic {
            1.0 - (1.0 - t).powi(3)
        } else {
            t
        }
    }

    /// 0..1 entry progress of an element (eased)
    fn enter(&self, name: &str, now: f64) -> f32 {
        let t = self.shown.get(name).map(|t| ((now - t) / 0.45).clamp(0.0, 1.0)).unwrap_or(1.0) as f32;
        1.0 - (1.0 - t).powi(3)
    }

    fn text_width(f: &FontArc, px: f32, text: &str) -> f32 {
        let sf = f.as_scaled(PxScale::from(px));
        let mut w = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id);
            prev = Some(id);
        }
        w
    }

    /// text with its top-left at (x, y); only pixels with clip.0 <= x < clip.1 are drawn
    #[allow(clippy::too_many_arguments)]
    fn text(pm: &mut Pixmap, f: &FontArc, px: f32, x: f32, y: f32, text: &str, color: Color, clip: (f32, f32)) {
        let sf = f.as_scaled(PxScale::from(px));
        // centre the line in a box of px * 1.2 whatever the font's metrics
        let baseline = y + px * 0.6 + (sf.ascent() + sf.descent()) / 2.0;
        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let data = pm.data_mut();
        let (cr, cg, cb, ca) = (color.red(), color.green(), color.blue(), color.alpha());
        let mut caret = x;
        let mut prev = None;
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                caret += sf.kern(p, id);
            }
            let glyph: Glyph = id.with_scale_and_position(PxScale::from(px), point(caret, baseline));
            caret += sf.h_advance(id);
            prev = Some(id);
            if caret < clip.0 - px || caret - px * 2.0 > clip.1 {
                continue;
            }
            let Some(outline) = f.outline_glyph(glyph) else { continue };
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

    /// text plus a soft shadow when it sits on (almost) no background
    #[allow(clippy::too_many_arguments)]
    fn label(pm: &mut Pixmap, st: &Style, f: &FontArc, px: f32, x: f32, y: f32, text: &str, color: Color, clip: (f32, f32)) {
        if st.shadow && st.bg_opacity < 0.35 {
            let d = (px * 0.06).max(1.5);
            Self::text(pm, f, px, x + d, y + d, text, Color::from_rgba8(0, 0, 0, (color.alpha() * 170.0) as u8), clip);
        }
        Self::text(pm, f, px, x, y, text, color, clip);
    }

    fn rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
        if w < 0.5 || h < 0.5 {
            return;
        }
        if let Some(p) = rounded(x, y, w, h, r) {
            pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    }

    /// background of an element (shadow, colour, opacity, radius from its style)
    fn panel(pm: &mut Pixmap, st: &Style, s: f32, x: f32, y: f32, w: f32, h: f32) {
        if st.bg_opacity <= 0.01 {
            return;
        }
        let r = st.radius * s;
        if st.shadow {
            Self::rect(pm, x + 3.0 * s, y + 5.0 * s, w, h, r, Color::from_rgba8(0, 0, 0, (90.0 * st.bg_opacity) as u8));
        }
        Self::rect(pm, x, y, w, h, r, rgba(st.bg, st.bg_opacity));
    }

    /// top-left of a w x h element placed by its style
    fn place(&self, st: &Style, w: f32, h: f32, margin: f32, res: Reserve) -> (f32, f32) {
        let (pw, ph) = (self.w as f32, self.h as f32);
        let (top, bottom) = (margin + res.top, margin + res.bottom);
        let x = margin + (pw - 2.0 * margin - w) * st.corner.h() + st.dx / 100.0 * pw;
        let y = top + (ph - top - bottom - h) * st.corner.v() + st.dy / 100.0 * ph;
        (x, y)
    }

    /// entry animation: slide in from the nearest edge
    fn slide(corner: Corner, k: f32, w: f32, h: f32, margin: f32) -> (f32, f32) {
        let d = 1.0 - k;
        if corner.h() == 0.0 {
            (-d * (w + margin * 2.0), 0.0)
        } else if corner.h() == 1.0 {
            (d * (w + margin * 2.0), 0.0)
        } else if corner.v() == 0.0 {
            (0.0, -d * (h + margin * 2.0))
        } else if corner.v() == 1.0 {
            (0.0, d * (h + margin * 2.0))
        } else {
            (0.0, d * h * 0.4)
        }
    }

    fn render(&mut self, scene: &Scene, now: f64, clock: LocalTime) -> Vec<u8> {
        let mut pm = Pixmap::new(self.w, self.h).expect("pixmap");
        let o = &scene.overlays;
        let s = self.s();
        let margin = 48.0 * s;
        let ticker_h = if o.ticker.enabled { 58.0 * s * o.ticker.style.scale.clamp(0.5, 2.5) } else { 0.0 };
        let res = if o.ticker.top { Reserve { top: ticker_h, bottom: 0.0 } } else { Reserve { top: 0.0, bottom: ticker_h } };

        // everything but the ticker and the ink changes at most once a second: keep it
        let mut still = o.clone();
        still.ticker.text.clear();
        still.ticker.speed = 0.0;
        let key = StaticKey { overlays: still, tags: scene.tags.clone(), board: scene.ink.board, tick: tick_text(scene, now, clock), weather: scene.weather.clone() };
        let entering = self.entering(now);
        match &self.cache {
            Some((k, data)) if !entering && *k == key => pm.data_mut().copy_from_slice(data),
            _ => {
                self.draw_static(&mut pm, scene, now, clock, margin, res);
                self.cache = (!entering).then(|| (key, pm.data().to_vec()));
            }
        }
        if o.ticker.enabled {
            self.draw_ticker(&mut pm, o, now, ticker_h);
        }
        self.draw_ink(&mut pm, &scene.ink, now, &scene.overlays.lower.style.font);
        if scene.show.any() {
            self.draw_show(&mut pm, &scene.show, &o.lower.style.font, now, o.lower.enabled);
        }
        // premultiplied: the GPU un-premultiplies (PixelFormat::RgbaPremul)
        pm.take()
    }

    fn draw_static(&mut self, pm: &mut Pixmap, scene: &Scene, now: f64, clock: LocalTime, margin: f32, res: Reserve) {
        let o = &scene.overlays;
        let s = self.s();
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
        self.draw_tags(pm, scene);
        if o.logo.enabled && !o.logo.path.is_empty() {
            self.draw_logo(pm, o, margin, res);
        }
        if o.info.enabled {
            self.draw_info(pm, scene, now, clock, margin, res);
        }
        if o.score.enabled {
            match o.score.layout {
                ScoreLayout::Bar => self.draw_score_bar(pm, scene, now, margin, res),
                ScoreLayout::Stacked => self.draw_score_stacked(pm, scene, now, margin, res),
            }
        }
        if o.timer.enabled {
            self.draw_timer(pm, scene, now, margin, res);
        }
        if o.lower.enabled || self.leaving(now) {
            let k = self.lower_k(&o.lower, now);
            if o.lower.design == TitleDesign::Classic {
                self.draw_lower(pm, &o.lower, k, margin, res);
            } else {
                self.draw_title(pm, &o.lower, k, margin, res);
            }
        }
    }

    fn draw_logo(&mut self, pm: &mut Pixmap, o: &Overlays, margin: f32, res: Reserve) {
        let l = &o.logo;
        let max_w = self.w as f32 * l.size.clamp(2.0, 60.0) / 100.0;
        let Some((w, h)) = self.image_size(&l.path, max_w, self.h as f32 * 0.6) else { return };
        let st = Style { corner: l.corner, dx: l.dx, dy: l.dy, ..Default::default() };
        let (x, y) = self.place(&st, w, h, margin * 0.7, res);
        self.draw_image(pm, &l.path.clone(), x, y, max_w, self.h as f32 * 0.6, l.opacity);
    }

    fn draw_info(&mut self, pm: &mut Pixmap, scene: &Scene, now: f64, c: LocalTime, margin: f32, res: Reserve) {
        let o = &scene.overlays;
        let i = &o.info;
        let st = &i.style;
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.4, 3.0);
        let text = rgba(st.text, 1.0);
        let soft = rgba(st.text, 0.9);
        let accent = if is_light(st.bg) || st.bg_opacity < 0.35 { rgba(st.accent, 1.0) } else { rgba(st.accent, 1.0).lighten() };
        // lines: (text, bold, size, colour, icon)
        #[derive(PartialEq)]
        enum Icon {
            None,
            Pin,
            Weather(u32),
        }
        let mut lines: Vec<(String, bool, f32, Color, Icon)> = vec![];
        if i.time {
            let t = if i.seconds { format!("{:02}:{:02}:{:02}", c.hour, c.min, c.sec) } else { format!("{:02}:{:02}", c.hour, c.min) };
            lines.push((t, true, 46.0 * s, text, Icon::None));
        }
        if i.date {
            lines.push((format!("{}, {:02}/{:02}/{}", lunar::weekday_name(c.day, c.month, c.year), c.day, c.month, c.year), false, 23.0 * s, soft, Icon::None));
        }
        if i.lunar {
            lines.push((format!("Âm lịch: {}", lunar::describe(c.day, c.month, c.year, true)), false, 21.0 * s, accent, Icon::None));
        }
        if i.location && !i.place.trim().is_empty() {
            lines.push((i.place.trim().to_string(), false, 21.0 * s, soft, Icon::Pin));
        }
        if i.weather {
            match &scene.weather {
                Some(w) => lines.push((format!("{:.0}°C · {} · Ẩm {:.0}%", w.temp_c, w.describe(), w.humidity), false, 21.0 * s, soft, Icon::Weather(w.code))),
                None => lines.push(("Đang lấy thời tiết…".into(), false, 19.0 * s, rgba(st.text, 0.65), Icon::None)),
            }
        }
        if lines.is_empty() {
            return;
        }
        let pad = 18.0 * s;
        let bar = if st.bg_opacity > 0.01 { 7.0 * s } else { 0.0 };
        let icon = 26.0 * s;
        let gap = 4.0 * s;
        let text_w = lines.iter().map(|(t, b, px, _, ic)| Self::text_width(f.get(*b), *px, t) + if *ic != Icon::None { icon } else { 0.0 }).fold(0.0, f32::max);
        let box_w = text_w + pad * 2.0 + bar;
        let box_h = lines.iter().map(|l| l.2 * 1.22 + gap).sum::<f32>() + pad * 2.0 - gap;
        let k = self.enter("info", now);
        let (x0, y0) = self.place(st, box_w, box_h, margin, res);
        let (ox, oy) = Self::slide(st.corner, k, box_w, box_h, margin);
        let (x, y) = (x0 + ox, y0 + oy);
        Self::panel(pm, st, s, x, y, box_w, box_h);
        if bar > 0.0 {
            Self::rect(pm, x, y, bar, box_h, (st.radius * s).min(3.0 * s), rgba(st.accent, 1.0));
        }
        // right-anchored panels align their text to the right
        let right = st.corner.h() == 1.0 && st.bg_opacity <= 0.01;
        let mut ty = y + pad;
        for (t, b, px, col, ic) in &lines {
            let lw = Self::text_width(f.get(*b), *px, t) + if *ic != Icon::None { icon } else { 0.0 };
            let mut tx = if right { x + box_w - pad - lw } else { x + bar + pad };
            let cy = ty + px * 0.6;
            match ic {
                Icon::Pin => {
                    draw_pin(pm, tx + icon * 0.35, cy, icon * 0.32, st.accent);
                    tx += icon;
                }
                Icon::Weather(code) => {
                    draw_weather_icon(pm, tx + icon * 0.38, cy, icon * 0.42, *code);
                    tx += icon;
                }
                Icon::None => {}
            }
            Self::label(pm, st, f.get(*b), *px, tx, ty, t, *col, (0.0, f32::MAX));
            ty += px * 1.22 + gap;
        }
    }

    /// name plates in the corner of each person's box (scene layouts), in the lower third's colours
    fn draw_tags(&mut self, pm: &mut Pixmap, scene: &Scene) {
        if scene.tags.is_empty() {
            return;
        }
        let st = scene.overlays.lower.style.clone();
        let f = self.fonts(&st.font);
        let (pw, ph) = (self.w as f32, self.h as f32);
        for (name, r) in &scene.tags {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let (bw, bh) = ((r[2] - r[0]) * pw, (r[3] - r[1]) * ph);
            // size follows the box: readable in a grid of 6, not huge when alone
            let px = (bh * 0.075).clamp(16.0 * self.s(), 34.0 * self.s());
            let pad = px * 0.55;
            let tw = Self::text_width(&f.bold, px, name).min(bw - pad * 4.0);
            let (w, h) = (tw + pad * 2.0 + px * 0.25, px * 1.2 + pad);
            let (x, y) = (r[0] * pw + pad, r[3] * ph - h - pad);
            Self::rect(pm, x + 2.0, y + 3.0, w, h, px * 0.25, Color::from_rgba8(0, 0, 0, 80));
            Self::rect(pm, x, y, w, h, px * 0.25, rgba(st.bg, st.bg_opacity.max(0.75)));
            Self::rect(pm, x, y, px * 0.25, h, 0.0, rgba(st.accent, 1.0));
            Self::text(pm, &f.bold, px, x + px * 0.25 + pad, y + pad / 2.0, name, rgba(st.text, 1.0), (x, x + w - pad / 2.0));
        }
    }

    /// "Hiệp 1 · 23:15 +2" under the score (bar layout: also the finished sets)
    fn score_sub(scene: &Scene, now: f64, with_sets: bool) -> String {
        let sc = &scene.overlays.score;
        let mut parts: Vec<String> = vec![];
        let period = sc.period_label();
        if !period.is_empty() {
            parts.push(period);
        }
        if sc.clock && !sc.sport.has_sets() {
            let mut t = scene.match_clock.match_display(sc, now);
            if !sc.added.trim().is_empty() {
                t = format!("{t}  {}", sc.added.trim());
            }
            parts.push(t);
        }
        if sc.sport == Sport::Basketball && (sc.fouls[0] > 0 || sc.fouls[1] > 0) {
            parts.push(format!("Lỗi {}–{}", sc.fouls[0], sc.fouls[1]));
        }
        if let Some(call) = sc.call() {
            parts.push(call);
        }
        if with_sets && !sc.sets.is_empty() {
            parts.push(sc.sets.iter().map(|s| format!("{}-{}", s[0], s[1])).collect::<Vec<_>>().join("  "));
        }
        parts.join("  ·  ")
    }

    /// serve ball: yellow dot with a dark ring
    fn serve_dot(pm: &mut Pixmap, cx: f32, cy: f32, r: f32) {
        if let Some(c) = PathBuilder::from_circle(cx, cy, r) {
            pm.fill_path(&c, &paint(Color::from_rgba8(0x10, 0x14, 0x1c, 200)), FillRule::Winding, Transform::identity(), None);
        }
        if let Some(c) = PathBuilder::from_circle(cx, cy, r * 0.78) {
            pm.fill_path(&c, &paint(Color::from_rgba8(0xff, 0xd6, 0x00, 255)), FillRule::Winding, Transform::identity(), None);
        }
    }

    /// width of the marks next to a name (serve dot, red cards)
    fn marks_w(sc: &Score, team: usize, s: f32) -> f32 {
        let mut w = 0.0;
        if sc.sport.has_sets() {
            w += 22.0 * s;
        }
        let red = sc.red[team].clamp(0, 4) as f32;
        if red > 0.0 {
            w += red * 13.0 * s + 6.0 * s;
        }
        w
    }

    /// serve dot / red cards from x (left to right), vertically centred on cy
    fn draw_marks(pm: &mut Pixmap, sc: &Score, team: usize, x: f32, cy: f32, s: f32) {
        let mut x = x;
        if sc.sport.has_sets() {
            if sc.serve as usize == team + 1 {
                Self::serve_dot(pm, x + 10.0 * s, cy, 8.0 * s);
            }
            x += 22.0 * s;
        }
        for _ in 0..sc.red[team].clamp(0, 4) {
            Self::rect(pm, x + 3.0 * s, cy - 9.0 * s, 10.0 * s, 18.0 * s, 2.0 * s, Color::from_rgba8(0xe5, 0x29, 0x3f, 255));
            x += 13.0 * s;
        }
    }

    /// the small number next to the score in the bar: tennis games, sets won
    fn bar_small(sc: &Score) -> Option<[i32; 2]> {
        match sc.sport {
            Sport::Tennis => Some(sc.games),
            sp if sp.has_sets() => Some(sc.sets_won()),
            _ => None,
        }
    }

    fn draw_score_bar(&mut self, pm: &mut Pixmap, scene: &Scene, now: f64, margin: f32, res: Reserve) {
        let sc = scene.overlays.score.clone();
        let st = &sc.style;
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.4, 3.0);
        let h = 64.0 * s;
        let name_px = 30.0 * s;
        let score_px = 42.0 * s;
        let small_px = 30.0 * s;
        let logo_box = h * 0.74;
        let has_logo = [!sc.logo_a.trim().is_empty(), !sc.logo_b.trim().is_empty()];
        let logo_room = if has_logo[0] || has_logo[1] { logo_box + 12.0 * s } else { 0.0 };
        let marks = Self::marks_w(&sc, 0, s).max(Self::marks_w(&sc, 1, s));
        let name_w = Self::text_width(&f.bold, name_px, &sc.team_a).max(Self::text_width(&f.bold, name_px, &sc.team_b)).max(110.0 * s) + 44.0 * s + logo_room + marks;
        let labels = [sc.point_label(0), sc.point_label(1)];
        let score_w = (Self::text_width(&f.bold, score_px, &labels[0]).max(Self::text_width(&f.bold, score_px, &labels[1])).max(Self::text_width(&f.bold, score_px, "0")) + 34.0 * s).max(70.0 * s);
        let small = Self::bar_small(&sc);
        let small_w = if small.is_some() { 46.0 * s } else { 0.0 };
        let total = name_w * 2.0 + small_w * 2.0 + score_w * 2.0 + 6.0 * s;
        // competition strip on top
        let league_px = 20.0 * s;
        let has_league = !sc.league.trim().is_empty() || !sc.league_logo.trim().is_empty();
        let league_h = if has_league { 34.0 * s } else { 0.0 };
        let sub = Self::score_sub(scene, now, true);
        let sub_px = 22.0 * s;
        let sub_h = if sub.is_empty() { 0.0 } else { sub_px * 1.5 };
        let block_h = league_h + h + sub_h;
        let k = self.enter("score", now);
        let (x0, y0) = self.place(st, total, block_h, margin * 0.6, res);
        let (ox, oy) = Self::slide(st.corner, k, total, block_h, margin);
        let (x0, y0) = (x0 + ox, y0 + oy);
        if has_league {
            let lw_logo = self.image_size(&sc.league_logo, league_h * 1.6, league_h * 0.8).map(|(w, _)| w + 8.0 * s).unwrap_or(0.0);
            let lw = Self::text_width(&f.bold, league_px, sc.league.trim()) + lw_logo + 32.0 * s;
            let lx = x0 + (total - lw) / 2.0;
            Self::rect(pm, lx, y0, lw, league_h + st.radius * s, st.radius * s, rgba(st.accent, 1.0));
            let mut tx = lx + 16.0 * s;
            if lw_logo > 0.0 {
                let (iw, ih) = self.image_size(&sc.league_logo, league_h * 1.6, league_h * 0.8).unwrap_or((0.0, 0.0));
                self.draw_image(pm, &sc.league_logo, tx, y0 + (league_h - ih) / 2.0, league_h * 1.6, league_h * 0.8, 1.0);
                tx += iw + 8.0 * s;
            }
            Self::text(pm, &f.bold, league_px, tx, y0 + (league_h - league_px * 1.2) / 2.0, sc.league.trim(), rgba(on(st.accent), 1.0), (0.0, f32::MAX));
        }
        let y = y0 + league_h;
        Self::panel(pm, st, s, x0, y, total, h);
        // team colour strips
        Self::rect(pm, x0, y + h - 7.0 * s, name_w, 7.0 * s, 0.0, rgba(sc.color_a, 1.0));
        Self::rect(pm, x0 + total - name_w, y + h - 7.0 * s, name_w, 7.0 * s, 0.0, rgba(sc.color_b, 1.0));
        // logos + names + serve / cards on the inner side
        let ty = y + (h - 7.0 * s - name_px * 1.2) / 2.0;
        let mid = y + (h - 7.0 * s) / 2.0;
        let text = rgba(st.text, 1.0);
        for (n, (name, logo)) in [(&sc.team_a, &sc.logo_a), (&sc.team_b, &sc.logo_b)].into_iter().enumerate() {
            let area_x = if n == 0 { x0 } else { x0 + total - name_w };
            let mut nx0 = area_x;
            let mut nw = name_w - marks;
            if has_logo[n] {
                if let Some((iw, ih)) = self.image_size(logo, logo_box, logo_box) {
                    let lx = if n == 0 { area_x + 12.0 * s + (logo_box - iw) / 2.0 } else { area_x + name_w - 12.0 * s - logo_box + (logo_box - iw) / 2.0 };
                    self.draw_image(pm, logo, lx, y + (h - 7.0 * s - ih) / 2.0, logo_box, logo_box, 1.0);
                }
                nw -= logo_room;
                if n == 0 {
                    nx0 += logo_room;
                }
            }
            if n == 1 {
                nx0 += marks;
            }
            if marks > 0.0 {
                let mw = Self::marks_w(&sc, n, s);
                let mx = if n == 0 { area_x + name_w - mw - 4.0 * s } else { area_x + 4.0 * s };
                Self::draw_marks(pm, &sc, n, mx, mid, s);
            }
            let tw = Self::text_width(&f.bold, name_px, name);
            Self::label(pm, st, &f.bold, name_px, nx0 + (nw - tw) / 2.0, ty, name, text, (0.0, f32::MAX));
        }
        // sets won / games
        if let Some(v) = small {
            for (n, val) in v.iter().enumerate() {
                let bx = if n == 0 { x0 + name_w } else { x0 + total - name_w - small_w };
                Self::rect(pm, bx + 4.0 * s, y + 9.0 * s, small_w - 8.0 * s, h - 18.0 * s, 6.0 * s, rgba(st.text, 0.14));
                let t = val.to_string();
                let tw = Self::text_width(&f.bold, small_px, &t);
                Self::text(pm, &f.bold, small_px, bx + (small_w - tw) / 2.0, y + (h - small_px * 1.2) / 2.0, &t, text, (0.0, f32::MAX));
            }
        }
        // scores
        let sx = x0 + name_w + small_w;
        Self::rect(pm, sx, y, score_w * 2.0 + 6.0 * s, h, 0.0, rgba(st.accent, 1.0));
        Self::rect(pm, sx + score_w, y + 10.0 * s, 6.0 * s, h - 20.0 * s, 0.0, rgba(st.bg, 0.6));
        let score_col = rgba(on(st.accent), 1.0);
        for (n, t) in labels.iter().enumerate() {
            let tw = Self::text_width(&f.bold, score_px, t);
            let cx = sx + n as f32 * (score_w + 6.0 * s) + (score_w - tw) / 2.0;
            Self::text(pm, &f.bold, score_px, cx, y + (h - score_px * 1.2) / 2.0, t, score_col, (0.0, f32::MAX));
        }
        // period / clock under the middle
        if !sub.is_empty() {
            let tw = Self::text_width(&f.bold, sub_px, &sub) + 28.0 * s;
            let bx = x0 + (total - tw) / 2.0;
            Self::rect(pm, bx, y + h - 2.0 * s, tw, sub_h, 6.0 * s, rgba(st.text, 0.96));
            Self::text(pm, &f.bold, sub_px, bx + 14.0 * s, y + h - 2.0 * s + (sub_h - sub_px * 1.2) / 2.0, &sub, rgba(st.bg, 1.0), (0.0, f32::MAX));
        }
    }

    fn draw_score_stacked(&mut self, pm: &mut Pixmap, scene: &Scene, now: f64, margin: f32, res: Reserve) {
        let sc = scene.overlays.score.clone();
        let st = &sc.style;
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.4, 3.0);
        let row_h = 50.0 * s;
        let name_px = 27.0 * s;
        let score_px = 33.0 * s;
        let col_px = 26.0 * s;
        let strip = 8.0 * s;
        let logo_box = row_h * 0.72;
        let has_logo = !sc.logo_a.trim().is_empty() || !sc.logo_b.trim().is_empty();
        let logo_room = if has_logo { logo_box + 10.0 * s } else { 0.0 };
        let names_w = Self::text_width(&f.bold, name_px, &sc.team_a).max(Self::text_width(&f.bold, name_px, &sc.team_b));
        let marks = Self::marks_w(&sc, 0, s).max(Self::marks_w(&sc, 1, s));
        let labels = [sc.point_label(0), sc.point_label(1)];
        let score_w = (Self::text_width(&f.bold, score_px, &labels[0]).max(Self::text_width(&f.bold, score_px, &labels[1])).max(Self::text_width(&f.bold, score_px, "00")) + 30.0 * s).max(56.0 * s);
        let cols = sc.columns();
        let col_w = 40.0 * s;
        let cols_w = cols.len() as f32 * col_w + if cols.is_empty() { 0.0 } else { 8.0 * s };
        let fouls = sc.sport == Sport::Basketball;
        let foul_w = if fouls { 58.0 * s } else { 0.0 };
        let league_px = 19.0 * s;
        let has_league = !sc.league.trim().is_empty() || !sc.league_logo.trim().is_empty();
        let head_h = if has_league { 34.0 * s } else { 0.0 };
        let sub = Self::score_sub(scene, now, false);
        let sub_px = 20.0 * s;
        let sub_h = if sub.is_empty() { 0.0 } else { sub_px * 1.6 };
        let league_logo_w = if has_league { self.image_size(&sc.league_logo, head_h * 1.6, head_h * 0.78).map(|(w, _)| w + 8.0 * s).unwrap_or(0.0) } else { 0.0 };
        let w = (strip + 14.0 * s + logo_room + names_w + 10.0 * s + marks + 14.0 * s + foul_w + cols_w + score_w).max(Self::text_width(&f.bold, league_px, sc.league.trim()) + league_logo_w + 30.0 * s).max(Self::text_width(&f.bold, sub_px, &sub) + 30.0 * s).max(220.0 * s);
        let total_h = head_h + row_h * 2.0 + 2.0 * s + sub_h;
        let k = self.enter("score", now);
        let (x0, y0) = self.place(st, w, total_h, margin * 0.6, res);
        let (ox, oy) = Self::slide(st.corner, k, w, total_h, margin);
        let (x, y) = (x0 + ox, y0 + oy);
        Self::panel(pm, st, s, x, y, w, total_h);
        let r = st.radius * s;
        if has_league {
            Self::rect(pm, x, y, w, head_h + r, r, rgba(st.accent, 1.0));
            Self::rect(pm, x, y + head_h, w, r, 0.0, rgba(st.bg, st.bg_opacity.max(0.9)));
            let mut tx = x + 14.0 * s;
            if league_logo_w > 0.0 {
                let (iw, ih) = self.image_size(&sc.league_logo, head_h * 1.6, head_h * 0.78).unwrap_or((0.0, 0.0));
                self.draw_image(pm, &sc.league_logo, tx, y + (head_h - ih) / 2.0, head_h * 1.6, head_h * 0.78, 1.0);
                tx += iw + 8.0 * s;
            }
            Self::text(pm, &f.bold, league_px, tx, y + (head_h - league_px * 1.2) / 2.0, sc.league.trim(), rgba(on(st.accent), 1.0), (0.0, f32::MAX));
        }
        let text = rgba(st.text, 1.0);
        let finished = sc.sets.len();
        for (n, (name, color, logo)) in [(&sc.team_a, sc.color_a, &sc.logo_a), (&sc.team_b, sc.color_b, &sc.logo_b)].into_iter().enumerate() {
            let ry = y + head_h + n as f32 * (row_h + 2.0 * s);
            Self::rect(pm, x, ry, strip, row_h, 0.0, rgba(color, 1.0));
            let mut tx = x + strip + 14.0 * s;
            if has_logo {
                if let Some((iw, ih)) = self.image_size(logo, logo_box, logo_box) {
                    self.draw_image(pm, logo, tx + (logo_box - iw) / 2.0, ry + (row_h - ih) / 2.0, logo_box, logo_box, 1.0);
                }
                tx += logo_room;
            }
            Self::label(pm, st, &f.bold, name_px, tx, ry + (row_h - name_px * 1.2) / 2.0, name, text, (0.0, f32::MAX));
            if marks > 0.0 {
                Self::draw_marks(pm, &sc, n, tx + names_w + 10.0 * s, ry + row_h / 2.0, s);
            }
            // score box on the right, set columns before it
            let bx = x + w - score_w;
            let mut cx = bx - cols_w;
            if fouls {
                let t = format!("F {}", sc.fouls[n]);
                let tw = Self::text_width(&f.regular, 20.0 * s, &t);
                Self::text(pm, &f.regular, 20.0 * s, cx - foul_w + (foul_w - tw) / 2.0, ry + (row_h - 24.0 * s) / 2.0, &t, rgba(st.text, if sc.fouls[n] >= 5 { 1.0 } else { 0.7 }), (0.0, f32::MAX));
            }
            for (i, c) in cols.iter().enumerate() {
                let t = c[n].to_string();
                let won = i < finished && c[n] > c[1 - n];
                let alpha = if i >= finished || won { 1.0 } else { 0.55 };
                if i >= finished {
                    Self::rect(pm, cx + 3.0 * s, ry + 6.0 * s, col_w - 6.0 * s, row_h - 12.0 * s, 5.0 * s, rgba(st.text, 0.14));
                }
                let font = if won || i >= finished { &f.bold } else { &f.regular };
                let tw = Self::text_width(font, col_px, &t);
                Self::text(pm, font, col_px, cx + (col_w - tw) / 2.0, ry + (row_h - col_px * 1.2) / 2.0, &t, rgba(st.text, alpha), (0.0, f32::MAX));
                cx += col_w;
            }
            Self::rect(pm, bx, ry, score_w, row_h, 0.0, rgba(st.accent, 1.0));
            let t = &labels[n];
            let tw = Self::text_width(&f.bold, score_px, t);
            Self::text(pm, &f.bold, score_px, bx + (score_w - tw) / 2.0, ry + (row_h - score_px * 1.2) / 2.0, t, rgba(on(st.accent), 1.0), (0.0, f32::MAX));
        }
        if !sub.is_empty() {
            let sy = y + head_h + row_h * 2.0 + 2.0 * s;
            Self::rect(pm, x, sy, w, sub_h, r.min(sub_h / 2.0), rgba(st.text, 0.96));
            let tw = Self::text_width(&f.bold, sub_px, &sub);
            Self::text(pm, &f.bold, sub_px, x + (w - tw) / 2.0, sy + (sub_h - sub_px * 1.2) / 2.0, &sub, rgba(st.bg, 1.0), (0.0, f32::MAX));
        }
    }

    fn draw_timer(&mut self, pm: &mut Pixmap, scene: &Scene, now: f64, margin: f32, res: Reserve) {
        let o = &scene.overlays;
        let t = &o.timer;
        let st = &t.style;
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.4, 3.0);
        let (text, warn, done) = scene.timer.display(t, now);
        let flash_off = done && (now * 2.0) as i64 % 2 == 1;
        let shown = if done { "HẾT GIỜ".to_string() } else { text };
        let accent = if warn || done { [0xe5, 0x29, 0x3f] } else { st.accent };
        let digits = if warn || done {
            if is_light(st.bg) && st.bg_opacity > 0.35 {
                rgba(accent, 1.0)
            } else {
                rgba(accent, 1.0).lighten()
            }
        } else {
            rgba(st.text, 1.0)
        };
        let (px, label_px, pad) = if t.big { (190.0 * s, 40.0 * s, 60.0 * s) } else { (52.0 * s, 20.0 * s, 22.0 * s) };
        let tw = Self::text_width(&f.bold, px, &shown).max(Self::text_width(&f.bold, px, "00:00"));
        let lw = if t.label.is_empty() { 0.0 } else { Self::text_width(&f.regular, label_px, &t.label) };
        let bw = tw.max(lw) + pad * 2.0;
        let bh = px * 1.2 + if lw > 0.0 { label_px * 1.4 } else { 0.0 } + if t.big { 50.0 * s } else { 24.0 * s };
        let k = self.enter("timer", now);
        let (x0, y0) = self.place(st, bw, bh, margin, res);
        let (ox, oy) = Self::slide(st.corner, k, bw, bh, margin);
        let (x, y) = (x0 + ox, y0 + oy);
        Self::panel(pm, st, s, x, y, bw, bh);
        let line = if t.big { 10.0 * s } else { 6.0 * s };
        if st.bg_opacity > 0.01 {
            Self::rect(pm, x, y + bh - line, bw, line, 0.0, rgba(accent, 1.0));
        }
        let mut ty = y + if t.big { 22.0 * s } else { 10.0 * s };
        if lw > 0.0 {
            Self::label(pm, st, &f.regular, label_px, x + (bw - lw) / 2.0, ty, &t.label, rgba(st.text, 0.85), (0.0, f32::MAX));
            ty += label_px * 1.4;
        }
        if !flash_off {
            let w = Self::text_width(&f.bold, px, &shown);
            Self::label(pm, st, &f.bold, px, x + (bw - w) / 2.0, ty, &shown, digits, (0.0, f32::MAX));
        }
    }

    fn draw_lower(&mut self, pm: &mut Pixmap, l: &LowerThird, k: f32, margin: f32, res: Reserve) {
        if k <= 0.002 {
            return;
        }
        let st = &l.style;
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.4, 3.0);
        let name_px = 46.0 * s;
        let title_px = 27.0 * s;
        let nw = Self::text_width(&f.bold, name_px, &l.name) + 56.0 * s;
        let tw = if l.title.trim().is_empty() { 0.0 } else { Self::text_width(&f.regular, title_px, &l.title) + 56.0 * s };
        let name_h = name_px * 1.55;
        let title_h = if tw > 0.0 { title_px * 1.6 } else { 0.0 };
        let bar = 12.0 * s;
        let total_w = bar + nw.max(tw);
        let (x, y) = self.place(st, total_w, name_h + title_h, margin + 10.0 * self.s(), Reserve { top: res.top, bottom: res.bottom + margin * 0.3 });
        // the bars grow out of the accent bar
        let grow = k;
        let r = st.radius * s;
        Self::rect(pm, x, y, bar, (name_h + title_h) * grow.max(0.01), r.min(bar / 2.0), rgba(st.accent, 1.0));
        let w1 = nw * grow;
        if st.shadow && st.bg_opacity > 0.01 {
            let shade = Color::from_rgba8(0, 0, 0, (70.0 * st.bg_opacity) as u8);
            Self::rect(pm, x + bar + 3.0 * s, y + 5.0 * s, w1, name_h, r, shade);
            if tw > 0.0 {
                Self::rect(pm, x + bar + 3.0 * s, y + name_h + 5.0 * s, tw * grow, title_h, r, shade);
            }
        }
        Self::rect(pm, x + bar, y, w1, name_h, r, rgba(st.bg, st.bg_opacity.max(0.0)));
        Self::label(pm, st, &f.bold, name_px, x + bar + 28.0 * s - (1.0 - grow) * nw, y + (name_h - name_px * 1.2) / 2.0, &l.name, rgba(st.text, 1.0), (x + bar, x + bar + w1));
        if tw > 0.0 {
            let w2 = tw * grow;
            Self::rect(pm, x + bar, y + name_h, w2, title_h, r, rgba(l.title_bg, if st.bg_opacity <= 0.01 { 0.0 } else { 0.96 }));
            Self::label(pm, st, &f.regular, title_px, x + bar + 28.0 * s - (1.0 - grow) * tw, y + name_h + (title_h - title_px * 1.2) / 2.0, &l.title, rgba(l.title_text, 1.0), (x + bar, x + bar + w2));
        }
    }

    fn draw_ticker(&mut self, pm: &mut Pixmap, o: &Overlays, now: f64, h: f32) {
        let t = &o.ticker;
        let st = &t.style;
        let f = self.fonts(&st.font);
        let s = self.s() * st.scale.clamp(0.5, 2.5);
        let y = if t.top { 0.0 } else { self.h as f32 - h };
        let w = self.w as f32;
        Self::rect(pm, 0.0, y, w, h, 0.0, rgba(st.bg, st.bg_opacity.max(0.05)));
        let label_px = 26.0 * s;
        let lw = if t.label.trim().is_empty() { 0.0 } else { Self::text_width(&f.bold, label_px, &t.label) + 44.0 * s };
        let px = 28.0 * s;
        let text = t.text.trim();
        if !text.is_empty() {
            let gap = 120.0 * s;
            let item = Self::text_width(&f.regular, px, text) + gap;
            let offset = ((now * t.speed.clamp(20.0, 600.0) as f64 * self.s() as f64) % item as f64) as f32;
            let mut x = w - offset;
            // start beyond the right edge, repeat leftwards to fill
            while x > lw {
                x -= item;
            }
            while x < w {
                Self::text(pm, &f.regular, px, x, y + (h - px * 1.2) / 2.0, text, rgba(st.text, 1.0), (lw, w));
                // separator dot
                if let Some(p) = PathBuilder::from_circle(x + item - gap / 2.0, y + h / 2.0, 5.0 * s) {
                    pm.fill_path(&p, &paint(rgba(st.accent, 1.0)), FillRule::Winding, Transform::identity(), None);
                }
                x += item;
            }
        }
        if lw > 0.0 {
            Self::rect(pm, 0.0, y, lw, h, 0.0, rgba(st.accent, 1.0));
            Self::text(pm, &f.bold, label_px, 22.0 * s, y + (h - label_px * 1.2) / 2.0, &t.label, rgba(on(st.accent), 1.0), (0.0, f32::MAX));
        }
        let edge = if t.top { y + h - 3.0 * s } else { y };
        Self::rect(pm, 0.0, edge, w, 3.0 * s, 0.0, rgba(st.accent, 1.0));
    }

    fn draw_ink(&mut self, pm: &mut Pixmap, ink: &Ink, now: f64, font: &str) {
        let (w, h) = (self.w as f32, self.h as f32);
        let s = self.s();
        let at = |p: [f32; 2]| (p[0] * w, p[1] * h);
        for (n, st) in ink.strokes.iter().enumerate() {
            if st.points.is_empty() {
                continue;
            }
            match st.tool {
                Tool::Chalk => self.chalk(pm, st, n as u32),
                t if t.shape() => self.shape(pm, st),
                Tool::Text => {
                    let f = self.fonts(font);
                    self.callout(pm, st, &f);
                }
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
    /// ring / line / arrow / frame between the two points of the drag
    fn shape(&self, pm: &mut Pixmap, st: &InkStroke) {
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let (Some(a), Some(b)) = (st.points.first(), st.points.last()) else { return };
        let (ax, ay, bx, by) = (a[0] * w, a[1] * h, b[0] * w, b[1] * h);
        let width = (st.width * s).max(1.0);
        let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        let color = paint(rgba(st.color, 1.0));
        // a soft dark edge keeps a bright mark readable on a white slide and the reverse
        let shadow = Stroke { width: width + 3.0 * s, ..stroke.clone() };
        let dark = paint(Color::from_rgba8(0, 0, 0, 55));
        let mut draw = |path: tiny_skia::Path| {
            pm.stroke_path(&path, &dark, &shadow, Transform::identity(), None);
            pm.stroke_path(&path, &color, &stroke, Transform::identity(), None);
        };
        match st.tool {
            Tool::Circle => {
                let (x0, y0, x1, y1) = (ax.min(bx), ay.min(by), ax.max(bx), ay.max(by));
                if let Some(r) = Rect::from_ltrb(x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0)) {
                    if let Some(p) = PathBuilder::from_oval(r) {
                        draw(p);
                    }
                }
            }
            Tool::Rect => {
                let (x0, y0, x1, y1) = (ax.min(bx), ay.min(by), ax.max(bx), ay.max(by));
                if let Some(r) = Rect::from_ltrb(x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0)) {
                    draw(PathBuilder::from_rect(r));
                }
            }
            Tool::Underline | Tool::Arrow => {
                let mut pb = PathBuilder::new();
                pb.move_to(ax, ay);
                pb.line_to(bx + 0.01, by);
                if let Some(p) = pb.finish() {
                    draw(p);
                }
                if st.tool == Tool::Arrow {
                    let (dx, dy) = (bx - ax, by - ay);
                    let len = dx.hypot(dy).max(0.001);
                    let (ux, uy) = (dx / len, dy / len);
                    let head = (width * 3.6).max(16.0 * s).min(len * 0.8);
                    let half = head * 0.55;
                    let (bx0, by0) = (bx - ux * head, by - uy * head);
                    let mut pb = PathBuilder::new();
                    pb.move_to(bx + ux * width * 0.6, by + uy * width * 0.6);
                    pb.line_to(bx0 - uy * half, by0 + ux * half);
                    pb.line_to(bx0 + uy * half, by0 - ux * half);
                    pb.close();
                    if let Some(p) = pb.finish() {
                        pm.fill_path(&p, &color, FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            _ => {}
        }
    }

    /// text callout: a rounded label in the ink colour, text in black or white for contrast
    fn callout(&self, pm: &mut Pixmap, st: &InkStroke, f: &Fonts) {
        let text = st.text.trim();
        let Some(p) = st.points.first() else { return };
        if text.is_empty() {
            return;
        }
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let px = (22.0 + st.width * 2.2) * s;
        let pad = px * 0.42;
        let lines: Vec<&str> = text.lines().take(4).collect();
        let tw = lines.iter().map(|l| Self::text_width(&f.bold, px, l)).fold(0.0, f32::max).min(w * 0.6);
        let (bw, bh) = (tw + pad * 2.0, lines.len() as f32 * px * 1.25 + pad * 1.2);
        // the click is the top-left corner, kept inside the picture
        let x = (p[0] * w).clamp(0.0, (w - bw).max(0.0));
        let y = (p[1] * h).clamp(0.0, (h - bh).max(0.0));
        let lum = 0.2126 * st.color[0] as f32 + 0.7152 * st.color[1] as f32 + 0.0722 * st.color[2] as f32;
        let ink = if lum > 150.0 { Color::from_rgba8(20, 20, 20, 255) } else { Color::WHITE };
        Self::rect(pm, x + 2.0 * s, y + 3.0 * s, bw, bh, px * 0.3, Color::from_rgba8(0, 0, 0, 70));
        Self::rect(pm, x, y, bw, bh, px * 0.3, rgba(st.color, 0.94));
        for (i, l) in lines.iter().enumerate() {
            Self::text(pm, &f.bold, px, x + pad, y + pad * 0.6 + i as f32 * px * 1.25, l, ink, (x, x + bw - pad * 0.5));
        }
    }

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

/// picture file scaled to fit max_w x max_h, premultiplied for tiny-skia
fn load_image(path: &str, max_w: u32, max_h: u32) -> Option<Pixmap> {
    let img = image::open(path).ok()?.to_rgba8();
    if img.width() == 0 || img.height() == 0 || max_w == 0 || max_h == 0 {
        return None;
    }
    let k = (max_w as f32 / img.width() as f32).min(max_h as f32 / img.height() as f32);
    let (width, height) = (((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1));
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
        ink.strokes.push(InkStroke::new(Tool::Pen, [255, 0, 0], 6.0, vec![[0.3, 0.4], [0.5, 0.5], [0.6, 0.45]]));
        ink.strokes.push(InkStroke::new(Tool::Chalk, [255, 255, 255], 8.0, vec![[0.3, 0.6], [0.6, 0.65]]));
        ink.strokes.push(InkStroke::new(Tool::Highlighter, [255, 230, 0], 8.0, vec![[0.2, 0.3], [0.7, 0.3]]));
        ink.strokes.push(InkStroke::new(Tool::Circle, [0xf3, 0x70, 0x21], 6.0, vec![[0.62, 0.2], [0.82, 0.42]]));
        ink.strokes.push(InkStroke::new(Tool::Underline, [255, 30, 40], 6.0, vec![[0.15, 0.78], [0.5, 0.78]]));
        ink.strokes.push(InkStroke::new(Tool::Arrow, [0x1f, 0xae, 0x5c], 6.0, vec![[0.45, 0.15], [0.6, 0.28]]));
        ink.strokes.push(InkStroke::new(Tool::Rect, [0x2f, 0x80, 0xed], 5.0, vec![[0.05, 0.05], [0.25, 0.22]]));
        ink.strokes.push(InkStroke { text: "Doanh thu tăng 32%\nso với Q2".into(), ..InkStroke::new(Tool::Text, [0xff, 0xd6, 0x00], 6.0, vec![[0.66, 0.5]]) });
        ink.tool = Tool::Laser;
        ink.cursor = Some([0.7, 0.5]);
        Scene { overlays: o, timer: TimerRun::default(), match_clock: TimerRun { started: None, accumulated: 1395.0 }, weather: Some(Weather { temp_c: 28.4, code: 2, humidity: 70.0, wind_kmh: 8.0 }), ink, tags: vec![("Nguyễn Văn An".into(), [0.52, 0.2, 0.97, 0.8])], show: Show::default() }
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
    fn show_graphics_render() {
        let now = 100.0;
        let comment = Comment { id: 1, name: "Trần Minh Thư".into(), text: "Cho em hỏi thủ tục cầm đồ xe máy cần mang theo giấy tờ gì ạ? Em ở Cầu Giấy, Hà Nội, chiều nay qua được không ạ, cảm ơn chương trình rất nhiều".into(), platform: "facebook".into(), donation: "50.000đ".into() };
        let mut poll = Poll::default();
        for v in ["1", "1", "2", "3", "3", "3"] {
            poll.vote(v);
        }
        let draw = LuckyDraw { title: "Quay số trúng thưởng".into(), names: vec!["Nguyễn Văn An".into(), "Lê Thị Bình".into(), "Phạm Cường".into()], start: now - 10.0, winner: 1 };
        let cases: Vec<(&str, Show)> = vec![
            ("comment", Show { comment: Some(comment), comment_at: 0.0, ..Default::default() }),
            ("countdown", Show { countdown: Some((Countdown::default(), now + 272.0)), ..Default::default() }),
            ("poll", Show { poll: Some(poll), ..Default::default() }),
            ("draw", Show { draw: Some(draw), ..Default::default() }),
            ("slate", Show { slate: Some(Slate::default()), ..Default::default() }),
        ];
        for (name, show) in cases {
            let mut p = Painter::new(1280, 720);
            let s = Scene { show, ..Default::default() };
            assert!(s.visible());
            p.animating(&s, now);
            let data = p.render(&s, now, local_now());
            let lit = data.chunks(4).filter(|px| px[3] > 0).count();
            assert!(lit > 20_000, "{name} draws something");
            if let Ok(dir) = std::env::var("OVERLAY_DIR") {
                image::RgbaImage::from_raw(1280, 720, data).unwrap().save(format!("{dir}/show-{name}.png")).unwrap();
            }
        }
    }

    #[test]
    fn styles_layouts_and_cache() {
        let dir = std::env::temp_dir().join(format!("hds-ov-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let logo = |name: &str, c: [u8; 3]| {
            let p = dir.join(name);
            image::RgbaImage::from_fn(64, 64, |x, y| if (x as i32 - 32).pow(2) + (y as i32 - 32).pow(2) < 900 { image::Rgba([c[0], c[1], c[2], 255]) } else { image::Rgba([0, 0, 0, 0]) }).save(&p).unwrap();
            p.to_string_lossy().to_string()
        };
        let mut s = sample();
        s.ink = Ink::default();
        let sc = &mut s.overlays.score;
        sc.logo_a = logo("a.png", [255, 200, 0]);
        sc.logo_b = logo("b.png", [0, 200, 255]);
        sc.league = "V-League 2026".into();
        sc.league_logo = logo("l.png", [255, 255, 255]);
        sc.added = "+3".into();
        for theme in Theme::ALL {
            s.overlays.apply_theme(theme);
            for layout in [ScoreLayout::Bar, ScoreLayout::Stacked] {
                s.overlays.score.layout = layout;
                s.overlays.score.style.corner = if layout == ScoreLayout::Bar { Corner::TopCenter } else { Corner::TopRight };
                let mut p = Painter::new(1280, 720);
                p.animating(&s, 0.0);
                let clock = local_now();
                let a = p.render(&s, 10.0, clock);
                // second frame comes from the static cache: identical
                let b = p.render(&s, 10.0, clock);
                assert_eq!(a, b);
                assert!(p.cache.is_some());
                if let Ok(dir) = std::env::var("OVERLAY_DIR") {
                    let mut img = image::RgbaImage::from_raw(1280, 720, a).unwrap();
                    // checkerboard under the overlay to see it
                    for (x, y, px) in img.enumerate_pixels_mut() {
                        let bg = if (x / 40 + y / 40) % 2 == 0 { 90u16 } else { 140 };
                        let al = px[3] as u16;
                        for c in 0..3 {
                            px[c] = (px[c] as u16 + bg * (255 - al) / 255).min(255) as u8;
                        }
                        px[3] = 255;
                    }
                    img.save(format!("{dir}/{theme:?}-{layout:?}.png")).unwrap();
                }
            }
        }
        // a nudged element moves
        let mut p = Painter::new(640, 360);
        let st = Style { corner: Corner::Center, dx: 10.0, dy: -10.0, ..Default::default() };
        let (x, y) = p.place(&st, 100.0, 50.0, 10.0, Reserve::default());
        assert!((x - (270.0 + 64.0)).abs() < 0.5 && (y - (155.0 - 36.0)).abs() < 0.5, "{x} {y}");
        assert!(p.image("/nope.png", 10.0, 10.0).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shape_tools_ids_and_eraser() {
        for t in [Tool::Off].into_iter().chain(Tool::ALL) {
            assert_eq!(Tool::from_id(t.id()), Some(t));
        }
        assert_eq!(Tool::from_id("box"), Some(Tool::Rect));
        let mut ink = Ink::default();
        ink.strokes.push(InkStroke::new(Tool::Circle, [255, 0, 0], 6.0, vec![[0.2, 0.2], [0.6, 0.6]]));
        ink.strokes.push(InkStroke::new(Tool::Arrow, [255, 0, 0], 6.0, vec![[0.7, 0.1], [0.9, 0.3]]));
        // the middle of the ring is empty: nothing erased
        ink.erase_at([0.4, 0.4], 0.02, 1.0);
        assert_eq!(ink.strokes.len(), 2);
        // on the ring's edge / on the arrow's shaft
        ink.erase_at([0.6, 0.4], 0.02, 1.0);
        assert_eq!(ink.strokes.len(), 1);
        ink.erase_at([0.8, 0.2], 0.02, 1.0);
        assert!(ink.strokes.is_empty());
    }

    #[test]
    fn shapes_and_callouts_draw() {
        let mut r = Painter::new(640, 360);
        let mut scene = Scene::default();
        scene.ink.strokes.push(InkStroke::new(Tool::Rect, [0, 0, 255], 6.0, vec![[0.1, 0.1], [0.3, 0.3]]));
        scene.ink.strokes.push(InkStroke { text: "Chú thích".into(), ..InkStroke::new(Tool::Text, [255, 214, 0], 6.0, vec![[0.5, 0.5]]) });
        let px = r.render(&scene, 0.0, local_now());
        let at = |x: usize, y: usize| px[(y * 640 + x) * 4..(y * 640 + x) * 4 + 4].to_vec();
        // frame edge (x = 0.1 * 640 = 64) is blue, its inside clear
        assert!(at(64, 70)[2] > 200, "{:?}", at(64, 70));
        assert_eq!(at(128, 70)[3], 0);
        // callout box filled yellow
        let c = at(325, 185);
        assert!(c[0] > 200 && c[1] > 150 && c[2] < 80, "{c:?}");
    }

    #[test]
    fn every_sport_renders() {
        let mut s = sample();
        s.ink = Ink::default();
        for sport in Sport::ALL {
            for layout in [ScoreLayout::Bar, ScoreLayout::Stacked] {
                let sc = &mut s.overlays.score;
                sc.apply_sport(sport);
                sc.enabled = true;
                sc.layout = layout;
                sc.team_a = "Nguyễn A".into();
                sc.team_b = "Trần B".into();
                for c in "aababbbaabaaabbaabaaababbbabaaabbbaababa".chars() {
                    sc.rally(if c == 'a' { 0 } else { 1 });
                }
                if sport == Sport::Football {
                    sc.red = [1, 0];
                }
                if sport == Sport::Basketball {
                    sc.add(0, 12);
                    sc.fouls = [3, 5];
                }
                let mut p = Painter::new(1280, 720);
                let a = p.render(&s, 10.0, local_now());
                assert!(a.chunks(4).any(|px| px[3] > 0), "{sport:?} draws something");
                if let Ok(dir) = std::env::var("OVERLAY_DIR") {
                    let mut img = image::RgbaImage::from_raw(1280, 720, a).unwrap();
                    for (x, y, px) in img.enumerate_pixels_mut() {
                        let bg = if (x / 40 + y / 40) % 2 == 0 { 90u16 } else { 140 };
                        let al = px[3] as u16;
                        for c in 0..3 {
                            px[c] = (px[c] as u16 + bg * (255 - al) / 255).min(255) as u8;
                        }
                        px[3] = 255;
                    }
                    let img = image::imageops::crop_imm(&img, 0, 0, 1280, 260).to_image();
                    img.save(format!("{dir}/sport-{sport:?}-{layout:?}.png")).unwrap();
                }
            }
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
        ink.strokes.push(InkStroke::new(Tool::Pen, [0; 3], 4.0, vec![[0.1, 0.1], [0.2, 0.2]]));
        ink.strokes.push(InkStroke::new(Tool::Pen, [0; 3], 4.0, vec![[0.8, 0.8]]));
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
