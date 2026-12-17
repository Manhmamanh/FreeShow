//! Show graphics driven live by the operator (not saved with the overlays):
//! a featured audience comment, the "starting soon" countdown screen, an audience poll,
//! a lucky draw and the emergency slate. They are drawn over everything else.

use super::{paint, rgba, Painter, NAVY, ORANGE, WHITE3};
use ab_glyph::FontArc;
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, FillRule, GradientStop, LinearGradient, PathBuilder, Pixmap, Point, SpreadMode, Transform};

/// seconds the lucky draw spins before it stops on the winner
pub const DRAW_SPIN_SECS: f64 = 5.0;

/// one audience comment (Social Stream Ninja, the API or typed in by hand)
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Comment {
    pub id: u64,
    pub name: String,
    pub text: String,
    /// youtube, facebook, tiktok, twitch, zalo… ("" = typed in)
    pub platform: String,
    /// "$5", "10 hoa hồng"… (empty = none)
    pub donation: String,
}

/// brand colour of a platform (its badge and the avatar circle)
pub fn platform_color(p: &str) -> [u8; 3] {
    match p.to_ascii_lowercase().as_str() {
        "youtube" | "youtubeshorts" => [0xff, 0x00, 0x33],
        "facebook" | "fb" => [0x18, 0x77, 0xf2],
        "tiktok" => [0x11, 0x11, 0x11],
        "twitch" => [0x91, 0x46, 0xff],
        "zalo" => [0x00, 0x68, 0xff],
        "instagram" => [0xe1, 0x30, 0x6c],
        "kick" => [0x3a, 0xa8, 0x18],
        "x" | "twitter" => [0x14, 0x17, 0x1a],
        "linkedin" => [0x0a, 0x66, 0xc2],
        _ => ORANGE,
    }
}

pub fn platform_label(p: &str) -> String {
    match p.to_ascii_lowercase().as_str() {
        "" => "Bình luận".into(),
        "youtube" | "youtubeshorts" => "YouTube".into(),
        "facebook" | "fb" => "Facebook".into(),
        "tiktok" => "TikTok".into(),
        "twitch" => "Twitch".into(),
        "zalo" => "Zalo".into(),
        "instagram" => "Instagram".into(),
        "kick" => "Kick".into(),
        "x" | "twitter" => "X".into(),
        "linkedin" => "LinkedIn".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// full-screen "starting soon" page with a countdown
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Countdown {
    pub title: String,
    pub subtitle: String,
    /// shown instead of the clock once it reaches zero
    pub done_text: String,
    /// minutes the countdown starts from
    pub minutes: f32,
    /// count down to this clock time ("19:30") instead; empty = use `minutes`
    pub until: String,
}

impl Default for Countdown {
    fn default() -> Self {
        Self { title: "Chương trình sắp bắt đầu".into(), subtitle: "Cảm ơn quý vị đã chờ đợi".into(), done_text: "Bắt đầu ngay bây giờ".into(), minutes: 5.0, until: String::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PollOption {
    pub label: String,
    pub votes: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Poll {
    pub question: String,
    pub options: Vec<PollOption>,
    /// voting stopped (the result is final)
    pub closed: bool,
}

impl Default for Poll {
    fn default() -> Self {
        Self {
            question: "Bạn quan tâm nhất điều gì?".into(),
            options: ["Lãi suất", "Thủ tục nhanh", "Ưu đãi"].iter().map(|l| PollOption { label: l.to_string(), votes: 0 }).collect(),
            closed: false,
        }
    }
}

impl Poll {
    pub fn total(&self) -> u32 {
        self.options.iter().map(|o| o.votes).sum()
    }
    /// vote by option number (1-based) or by its label / first letter (A, B, C…)
    pub fn vote(&mut self, choice: &str) -> bool {
        if self.closed {
            return false;
        }
        let c = choice.trim();
        let idx = c
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .or_else(|| {
                let up = c.to_uppercase();
                if up.chars().count() == 1 {
                    let ch = up.chars().next()?;
                    ch.is_ascii_uppercase().then(|| (ch as u8 - b'A') as usize)
                } else {
                    None
                }
            })
            .or_else(|| self.options.iter().position(|o| o.label.trim().eq_ignore_ascii_case(c)));
        match idx.and_then(|i| self.options.get_mut(i)) {
            Some(o) => {
                o.votes += 1;
                true
            }
            None => false,
        }
    }
}

/// a lucky draw: names spin, then stop on the winner
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LuckyDraw {
    pub title: String,
    pub names: Vec<String>,
    /// when the spin started (now_secs)
    pub start: f64,
    pub winner: usize,
}

impl LuckyDraw {
    pub fn spinning(&self, now: f64) -> bool {
        now - self.start < DRAW_SPIN_SECS
    }
    /// the name on screen at `now`
    pub fn current(&self, now: f64) -> usize {
        let n = self.names.len().max(1);
        let t = ((now - self.start) / DRAW_SPIN_SECS).clamp(0.0, 1.0);
        let total = (n * 6 + self.winner) as f64;
        // fast at first, slowing down onto the winner
        let p = total * (1.0 - (1.0 - t).powi(3));
        (p.floor() as usize).min(total as usize) % n
    }
}

/// emergency slate: covers the program at once
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slate {
    pub title: String,
    pub text: String,
}

impl Default for Slate {
    fn default() -> Self {
        Self { title: "Chúng tôi sẽ quay lại ngay".into(), text: "Chương trình tạm gián đoạn, xin quý vị vui lòng chờ trong giây lát".into() }
    }
}

/// what the operator has on air from these graphics
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Show {
    pub comment: Option<Comment>,
    /// when the comment came on (its entry animation)
    pub comment_at: f64,
    /// countdown page and the moment it reaches zero (now_secs)
    pub countdown: Option<(Countdown, f64)>,
    pub poll: Option<Poll>,
    pub draw: Option<LuckyDraw>,
    pub slate: Option<Slate>,
}

impl Show {
    pub fn any(&self) -> bool {
        self.comment.is_some() || self.countdown.is_some() || self.poll.is_some() || self.draw.is_some() || self.slate.is_some()
    }
    pub fn animating(&self, now: f64) -> bool {
        (self.comment.is_some() && now - self.comment_at < 0.6) || self.draw.as_ref().is_some_and(|d| now - d.start < DRAW_SPIN_SECS + 0.2)
    }
    /// the text that changes with time (countdown seconds)
    pub fn tick(&self, now: f64) -> String {
        self.countdown.as_ref().map(|(_, end)| format!("cd{}", (end - now).max(0.0).ceil() as i64)).unwrap_or_default()
    }
}

/// "MM:SS" (or "H:MM:SS") left on the countdown
pub fn countdown_text(secs: f64) -> String {
    let s = secs.max(0.0).ceil() as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// HTML from a chat message as plain text (tags dropped, common entities decoded)
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                // an emote picture: keep its alt text
                if let Some(i) = tag.find("alt=\"") {
                    if let Some(end) = tag[i + 5..].find('"') {
                        out.push_str(&tag[i + 5..i + 5 + end]);
                    }
                }
                if tag.starts_with("br") {
                    out.push(' ');
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` broken into lines no wider than `max_w`; the last kept line ends with "…" when cut
pub(super) fn wrap(f: &FontArc, px: f32, text: &str, max_w: f32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if Painter::text_width(f, px, &cand) <= max_w || cur.is_empty() {
            cur = cand;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    // a single word wider than the box: cut it
    for l in lines.iter_mut() {
        if Painter::text_width(f, px, l) > max_w {
            *l = fit(f, px, l, max_w);
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            *last = fit(f, px, &format!("{last}…"), max_w);
            if !last.ends_with('…') {
                last.push('…');
            }
        }
    }
    lines
}

/// `text` shortened with "…" to fit `max_w`
pub(super) fn fit(f: &FontArc, px: f32, text: &str, max_w: f32) -> String {
    if Painter::text_width(f, px, text) <= max_w {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.trim_end_matches('…').chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let s: String = chars.iter().collect::<String>().trim_end().to_string() + "…";
        if Painter::text_width(f, px, &s) <= max_w {
            return s;
        }
    }
    "…".into()
}

fn circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Color) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
        pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

/// navy page with a soft diagonal light, for full-screen pages
fn backdrop(pm: &mut Pixmap, w: f32, h: f32) {
    let stops = vec![GradientStop::new(0.0, rgba([0x00, 0x4a, 0x8c], 1.0)), GradientStop::new(1.0, rgba([0x00, 0x1c, 0x38], 1.0))];
    if let (Some(sh), Some(r)) = (LinearGradient::new(Point::from_xy(0.0, 0.0), Point::from_xy(w, h), stops, SpreadMode::Pad, Transform::identity()), tiny_skia::Rect::from_xywh(0.0, 0.0, w, h)) {
        let p = tiny_skia::Paint { shader: sh, ..Default::default() };
        pm.fill_rect(r, &p, Transform::identity(), None);
    } else {
        pm.fill(rgba(NAVY, 1.0));
    }
}

impl Painter {
    /// the show graphics, over everything else
    pub(super) fn draw_show(&mut self, pm: &mut Pixmap, show: &Show, font: &str, now: f64, lower_on: bool) {
        if let Some((c, end)) = &show.countdown {
            self.draw_countdown(pm, c, *end, font, now);
        }
        if let Some(p) = &show.poll {
            self.draw_poll(pm, p, font);
        }
        if let Some(c) = &show.comment {
            self.draw_comment(pm, c, font, ((now - show.comment_at) / 0.45).clamp(0.0, 1.0) as f32, lower_on);
        }
        if let Some(d) = &show.draw {
            self.draw_lucky(pm, d, font, now);
        }
        if let Some(s) = &show.slate {
            self.draw_slate(pm, s, font);
        }
    }

    fn centered(pm: &mut Pixmap, f: &FontArc, px: f32, cx: f32, y: f32, text: &str, c: Color) {
        let w = Self::text_width(f, px, text);
        Self::text(pm, f, px, cx - w / 2.0, y, text, c, (0.0, f32::MAX));
    }

    fn draw_countdown(&mut self, pm: &mut Pixmap, c: &Countdown, end: f64, font: &str, now: f64) {
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let f = self.fonts(font);
        backdrop(pm, w, h);
        // a big faint ring behind the clock
        circle(pm, w / 2.0, h * 0.5, h * 0.36, Color::from_rgba8(255, 255, 255, 10));
        Self::rect(pm, w / 2.0 - 60.0 * s, h * 0.2, 120.0 * s, 8.0 * s, 4.0 * s, rgba(ORANGE, 1.0));
        let max = w * 0.86;
        let title = fit(&f.bold, 62.0 * s, c.title.trim(), max);
        Self::centered(pm, &f.bold, 62.0 * s, w / 2.0, h * 0.24, &title, rgba(WHITE3, 1.0));
        let left = end - now;
        if left > 0.0 {
            let t = countdown_text(left);
            Self::centered(pm, &f.bold, 230.0 * s, w / 2.0, h * 0.5 - 140.0 * s, &t, rgba(WHITE3, 1.0));
        } else {
            let t = fit(&f.bold, 96.0 * s, c.done_text.trim(), max);
            Self::centered(pm, &f.bold, 96.0 * s, w / 2.0, h * 0.5 - 60.0 * s, &t, rgba(ORANGE, 1.0));
        }
        let sub = fit(&f.regular, 40.0 * s, c.subtitle.trim(), max);
        Self::centered(pm, &f.regular, 40.0 * s, w / 2.0, h * 0.74, &sub, Color::from_rgba8(255, 255, 255, 200));
    }

    fn draw_slate(&mut self, pm: &mut Pixmap, sl: &Slate, font: &str) {
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let f = self.fonts(font);
        backdrop(pm, w, h);
        // pause sign
        let r = 70.0 * s;
        circle(pm, w / 2.0, h * 0.32, r, rgba(ORANGE, 1.0));
        Self::rect(pm, w / 2.0 - 26.0 * s, h * 0.32 - 32.0 * s, 18.0 * s, 64.0 * s, 4.0 * s, rgba(WHITE3, 1.0));
        Self::rect(pm, w / 2.0 + 8.0 * s, h * 0.32 - 32.0 * s, 18.0 * s, 64.0 * s, 4.0 * s, rgba(WHITE3, 1.0));
        let max = w * 0.86;
        for (i, l) in wrap(&f.bold, 72.0 * s, sl.title.trim(), max, 2).iter().enumerate() {
            Self::centered(pm, &f.bold, 72.0 * s, w / 2.0, h * 0.47 + i as f32 * 90.0 * s, l, rgba(WHITE3, 1.0));
        }
        for (i, l) in wrap(&f.regular, 38.0 * s, sl.text.trim(), max, 3).iter().enumerate() {
            Self::centered(pm, &f.regular, 38.0 * s, w / 2.0, h * 0.68 + i as f32 * 50.0 * s, l, Color::from_rgba8(255, 255, 255, 210));
        }
    }

    fn draw_comment(&mut self, pm: &mut Pixmap, c: &Comment, font: &str, t: f32, lower_on: bool) {
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let f = self.fonts(font);
        let k = 1.0 - (1.0 - t).powi(3);
        let card_w = (w - 96.0 * s).min(980.0 * s);
        let pad = 24.0 * s;
        let av = 76.0 * s;
        let text_x = pad + av + 22.0 * s;
        let text_w = card_w - text_x - pad;
        let px = 36.0 * s;
        let name_px = 30.0 * s;
        let lines = wrap(&f.regular, px, &c.text, text_w, 3);
        let body_h = name_px * 1.25 + 8.0 * s + lines.len().max(1) as f32 * px * 1.3;
        let card_h = (body_h + pad * 2.0).max(av + pad * 2.0);
        let bottom = h - 48.0 * s - if lower_on { 200.0 * s } else { 0.0 };
        let x = 48.0 * s - (1.0 - k) * (card_w + 60.0 * s);
        let y = bottom - card_h;
        let color = platform_color(&c.platform);
        // shadow, card, platform stripe
        Self::rect(pm, x + 4.0 * s, y + 6.0 * s, card_w, card_h, 18.0 * s, Color::from_rgba8(0, 0, 0, 90));
        Self::rect(pm, x, y, card_w, card_h, 18.0 * s, rgba(WHITE3, 0.97));
        Self::rect(pm, x, y, 8.0 * s, card_h, 4.0 * s, rgba(color, 1.0));
        // avatar: first letter on the platform colour
        let (cx, cy) = (x + pad + av / 2.0, y + pad + av / 2.0);
        circle(pm, cx, cy, av / 2.0, rgba(color, 1.0));
        let initial: String = c.name.trim().chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_else(|| "?".into());
        let iw = Self::text_width(&f.bold, 40.0 * s, &initial);
        Self::text(pm, &f.bold, 40.0 * s, cx - iw / 2.0, cy - 24.0 * s, &initial, rgba(WHITE3, 1.0), (0.0, f32::MAX));
        // name, then the platform badge and the donation
        let ty = y + pad;
        let clip = (x + text_x, x + card_w - pad);
        let name = fit(&f.bold, name_px, c.name.trim(), text_w * 0.6);
        Self::text(pm, &f.bold, name_px, x + text_x, ty, &name, rgba(NAVY, 1.0), clip);
        let mut bx = x + text_x + Self::text_width(&f.bold, name_px, &name) + 14.0 * s;
        let badge_px = 18.0 * s;
        let mut pill = |pm: &mut Pixmap, label: &str, bg: [u8; 3]| {
            let bw = Self::text_width(&f.bold, badge_px, label) + 20.0 * s;
            if bx + bw > clip.1 {
                return;
            }
            Self::rect(pm, bx, ty + 4.0 * s, bw, badge_px * 1.6, badge_px * 0.8, rgba(bg, 1.0));
            Self::text(pm, &f.bold, badge_px, bx + 10.0 * s, ty + 4.0 * s + badge_px * 0.2, label, rgba(WHITE3, 1.0), (0.0, f32::MAX));
            bx += bw + 8.0 * s;
        };
        pill(pm, &platform_label(&c.platform).to_uppercase(), color);
        if !c.donation.trim().is_empty() {
            pill(pm, c.donation.trim(), ORANGE);
        }
        let mut ly = ty + name_px * 1.25 + 8.0 * s;
        for l in &lines {
            Self::text(pm, &f.regular, px, x + text_x, ly, l, Color::from_rgba8(0x1c, 0x24, 0x33, 255), clip);
            ly += px * 1.3;
        }
    }

    fn draw_poll(&mut self, pm: &mut Pixmap, p: &Poll, font: &str) {
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let f = self.fonts(font);
        let card_w = (w * 0.4).clamp(420.0 * s, 680.0 * s).min(w - 96.0 * s);
        let pad = 28.0 * s;
        let q_px = 36.0 * s;
        let o_px = 28.0 * s;
        let q = wrap(&f.bold, q_px, p.question.trim(), card_w - pad * 2.0, 3);
        let row_h = o_px * 1.3 + 30.0 * s;
        let opts: Vec<&PollOption> = p.options.iter().filter(|o| !o.label.trim().is_empty()).take(8).collect();
        let card_h = pad * 2.0 + q.len() as f32 * q_px * 1.25 + 18.0 * s + opts.len() as f32 * row_h + 40.0 * s;
        let x = w - 48.0 * s - card_w;
        let y = ((h - card_h) / 2.0).max(24.0 * s);
        Self::rect(pm, x + 4.0 * s, y + 6.0 * s, card_w, card_h, 20.0 * s, Color::from_rgba8(0, 0, 0, 90));
        Self::rect(pm, x, y, card_w, card_h, 20.0 * s, rgba(NAVY, 0.96));
        Self::rect(pm, x, y, card_w, 8.0 * s, 4.0 * s, rgba(ORANGE, 1.0));
        let clip = (x + pad, x + card_w - pad);
        let mut cy = y + pad;
        for l in &q {
            Self::text(pm, &f.bold, q_px, x + pad, cy, l, rgba(WHITE3, 1.0), clip);
            cy += q_px * 1.25;
        }
        cy += 18.0 * s;
        let total = p.total();
        let best = opts.iter().map(|o| o.votes).max().unwrap_or(0);
        for (i, o) in opts.iter().enumerate() {
            let share = if total > 0 { o.votes as f32 / total as f32 } else { 0.0 };
            let pct = format!("{:.0}%", share * 100.0);
            let letter = (b'A' + i as u8) as char;
            let label = format!("{letter}. {}", o.label.trim());
            let pw = Self::text_width(&f.bold, o_px, &pct);
            let lbl = fit(&f.regular, o_px, &label, card_w - pad * 2.0 - pw - 16.0 * s);
            Self::text(pm, &f.regular, o_px, x + pad, cy, &lbl, rgba(WHITE3, 1.0), clip);
            Self::text(pm, &f.bold, o_px, x + card_w - pad - pw, cy, &pct, rgba(WHITE3, 1.0), (0.0, f32::MAX));
            let by = cy + o_px * 1.3;
            let bw = card_w - pad * 2.0;
            Self::rect(pm, x + pad, by, bw, 14.0 * s, 7.0 * s, Color::from_rgba8(255, 255, 255, 40));
            let lead = total > 0 && o.votes == best;
            Self::rect(pm, x + pad, by, bw * share, 14.0 * s, 7.0 * s, if lead { rgba(ORANGE, 1.0) } else { Color::from_rgba8(255, 255, 255, 170) });
            cy += row_h;
        }
        let foot = format!("{total} lượt bình chọn{}", if p.closed { " · đã khóa" } else { "" });
        Self::text(pm, &f.regular, 22.0 * s, x + pad, y + card_h - pad - 22.0 * s, &foot, Color::from_rgba8(255, 255, 255, 170), clip);
    }

    fn draw_lucky(&mut self, pm: &mut Pixmap, d: &LuckyDraw, font: &str, now: f64) {
        let (w, h, s) = (self.w as f32, self.h as f32, self.s());
        let f = self.fonts(font);
        // dim the program behind
        pm.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, w, h).expect("rect"), &paint(Color::from_rgba8(0, 0, 0, 120)), Transform::identity(), None);
        let card_w = (w - 96.0 * s).min(1100.0 * s);
        let card_h = 460.0 * s;
        let (x, y) = ((w - card_w) / 2.0, (h - card_h) / 2.0);
        Self::rect(pm, x + 5.0 * s, y + 8.0 * s, card_w, card_h, 26.0 * s, Color::from_rgba8(0, 0, 0, 110));
        Self::rect(pm, x, y, card_w, card_h, 26.0 * s, rgba(NAVY, 0.98));
        Self::rect(pm, x, y, card_w, 10.0 * s, 5.0 * s, rgba(ORANGE, 1.0));
        let title = fit(&f.bold, 44.0 * s, if d.title.trim().is_empty() { "Bốc thăm may mắn" } else { d.title.trim() }, card_w - 80.0 * s);
        Self::centered(pm, &f.bold, 44.0 * s, w / 2.0, y + 40.0 * s, &title.to_uppercase(), rgba(WHITE3, 1.0));
        let done = !d.spinning(now);
        // the name window
        let (nx, ny, nw, nh) = (x + 60.0 * s, y + 140.0 * s, card_w - 120.0 * s, 170.0 * s);
        Self::rect(pm, nx, ny, nw, nh, 20.0 * s, if done { rgba(ORANGE, 1.0) } else { rgba(WHITE3, 1.0) });
        if d.names.is_empty() {
            return;
        }
        let i = if done { d.winner.min(d.names.len() - 1) } else { d.current(now) };
        let name = fit(&f.bold, 88.0 * s, d.names[i].trim(), nw - 60.0 * s);
        Self::centered(pm, &f.bold, 88.0 * s, w / 2.0, ny + (nh - 88.0 * s * 1.2) / 2.0, &name, if done { rgba(WHITE3, 1.0) } else { rgba(NAVY, 1.0) });
        let foot = if done { "XIN CHÚC MỪNG!".to_string() } else { format!("Đang quay… ({} người tham gia)", d.names.len()) };
        Self::centered(pm, &f.bold, 34.0 * s, w / 2.0, y + card_h - 100.0 * s, &foot, if done { rgba(ORANGE, 1.0) } else { Color::from_rgba8(255, 255, 255, 190) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_votes_by_number_letter_or_label() {
        let mut p = Poll::default();
        assert!(p.vote("1"));
        assert!(p.vote("b"));
        assert!(p.vote("Ưu đãi"));
        assert!(p.vote("C"));
        assert!(!p.vote("9"));
        assert!(!p.vote("không có"));
        assert_eq!(p.options.iter().map(|o| o.votes).collect::<Vec<_>>(), vec![1, 1, 2]);
        p.closed = true;
        assert!(!p.vote("1"));
        assert_eq!(p.total(), 4);
    }

    #[test]
    fn draw_stops_on_the_winner() {
        let names: Vec<String> = (0..7).map(|i| format!("N{i}")).collect();
        for winner in 0..7 {
            let d = LuckyDraw { title: String::new(), names: names.clone(), start: 10.0, winner };
            assert_eq!(d.current(10.0 + DRAW_SPIN_SECS), winner);
            assert_eq!(d.current(100.0), winner);
            assert!(d.spinning(11.0) && !d.spinning(10.0 + DRAW_SPIN_SECS));
        }
    }

    #[test]
    fn chat_html_becomes_plain_text() {
        assert_eq!(plain_text("Chào <b>bạn</b> &amp; <img src=\"x\" alt=\"Kappa\"> nhé<br>!"), "Chào bạn & Kappa nhé !");
        assert_eq!(countdown_text(65.2), "01:06");
        assert_eq!(countdown_text(3725.0), "1:02:05");
    }
}
