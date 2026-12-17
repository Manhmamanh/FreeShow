//! Status strip on the PROGRAM title bar: real frame rate, time the current picture has been on
//! air, whether there is sound, and one signal light (green / yellow / red) for the whole chain:
//! picture source → composer → livestream.

use super::{App, MUTED, PVW, WARN};
use crate::state::InputKind;
use eframe::egui::{self, Color32, CornerRadius, FontId, Sense};
use std::time::{Duration, Instant};

const GOOD: Color32 = Color32::from_rgb(0x1f, 0xd1, 0x6b);
const BAD: Color32 = Color32::from_rgb(0xff, 0x4d, 0x5e);

pub(super) struct ProgramStatus {
    /// measured composer frame rate
    fps: f32,
    measured_at: Instant,
    ticks: u64,
    /// the picture on air and since when
    program: Option<u32>,
    on_air: Instant,
    /// last time the program source delivered a new frame
    frames: u64,
    fresh_at: Instant,
    /// last time there was sound on the master
    sound_at: Option<Instant>,
}

impl Default for ProgramStatus {
    fn default() -> Self {
        let now = Instant::now();
        Self { fps: 0.0, measured_at: now, ticks: 0, program: None, on_air: now, frames: 0, fresh_at: now, sound_at: None }
    }
}

/// sources that should keep sending frames (a still image or a slide does not)
pub(super) fn moving(kind: InputKind) -> bool {
    matches!(kind, InputKind::Camera | InputKind::Screen | InputKind::TestPattern | InputKind::Video | InputKind::Guest | InputKind::Ndi | InputKind::Stream)
}

fn mmss(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

struct Chip {
    text: String,
    color: Color32,
}

impl App {
    /// once per window frame
    pub(super) fn update_status(&mut self) {
        let now = Instant::now();
        let st = &mut self.status;
        let ticks = self.shared.stats.lock().unwrap().ticks;
        let dt = now.duration_since(st.measured_at).as_secs_f32();
        if dt >= 0.5 {
            let fps = ticks.saturating_sub(st.ticks) as f32 / dt;
            st.fps = if st.fps == 0.0 { fps } else { st.fps * 0.5 + fps * 0.5 };
            st.ticks = ticks;
            st.measured_at = now;
        }
        if st.program != self.state.program {
            st.program = self.state.program;
            st.on_air = now;
            st.fresh_at = now;
            st.frames = 0;
        }
        if let Some(src) = self.state.program.and_then(|id| self.shared.sources.lock().unwrap().get(&id).cloned()) {
            let n = src.frame_count();
            if n != st.frames {
                st.frames = n;
                st.fresh_at = now;
            }
        }
        if self.master_level > 0.003 {
            st.sound_at = Some(now);
        }
    }

    /// for the LAN remote / Stream Deck: fps, signal light, time on air, sound
    pub(super) fn status_json(&self) -> serde_json::Value {
        let st = &self.status;
        let (level, why) = self.signal();
        let sound = st.sound_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        let db = if self.master_level > 0.0 { 20.0 * self.master_level.log10() } else { -90.0 };
        serde_json::json!({
            "fps": (st.fps as f64 * 10.0).round() / 10.0,
            "target_fps": self.state.settings.fps,
            "signal": level,
            "why": why.join(" "),
            "on_air": if self.state.program.is_some() { st.on_air.elapsed().as_secs() } else { 0 },
            "on_air_text": if self.state.program.is_some() { mmss(st.on_air.elapsed()) } else { "--:--".to_string() },
            "sound": sound,
            "db": (db.max(-90.0) * 10.0).round() / 10.0,
        })
    }

    /// overall signal: 0 good, 1 weak, 2 bad, with the reasons
    fn signal(&self) -> (u8, Vec<String>) {
        let st = &self.status;
        let mut level = 0u8;
        let mut why = vec![];
        let target = self.state.settings.fps as f32;
        let ratio = st.fps / target.max(1.0);
        if st.fps > 0.0 && ratio < 0.8 {
            level = 2;
            why.push(format!("Máy không dựng kịp: {:.0}/{} hình/giây. Giảm độ phân giải/FPS hoặc tắt bớt nguồn.", st.fps, target));
        } else if st.fps > 0.0 && ratio < 0.95 {
            level = level.max(1);
            why.push(format!("Hơi chậm: {:.0}/{} hình/giây.", st.fps, target));
        }
        if let Some(input) = self.state.program.and_then(|id| self.state.input(id)) {
            let stale = st.fresh_at.elapsed();
            if moving(input.kind) && stale > Duration::from_millis(1500) {
                level = 2;
                why.push(format!("“{}” không gửi hình {} giây (mất tín hiệu / bị rút / đang kết nối lại).", input.name, stale.as_secs()));
            } else if moving(input.kind) && stale > Duration::from_millis(400) {
                level = level.max(1);
                why.push(format!("“{}” gửi hình chập chờn.", input.name));
            }
        }
        if let Some((l, _, w)) = self.golive.health() {
            level = level.max(l);
            if l > 0 {
                why.push(w);
            }
        }
        if why.is_empty() {
            why.push("Mọi thứ ổn: hình đủ khung, nguồn ổn định.".into());
        }
        (level, why)
    }

    /// draw the chips after the title on the PROGRAM bar (`from`: x after the title, `to`: x where
    /// the source name starts); hover shows the details
    pub(super) fn program_status(&self, ui: &egui::Ui, bar: egui::Rect, from: f32, to: f32) {
        let st = &self.status;
        let target = self.state.settings.fps;
        let fps_color = if st.fps == 0.0 {
            MUTED
        } else if st.fps >= target as f32 * 0.95 {
            GOOD
        } else if st.fps >= target as f32 * 0.8 {
            WARN
        } else {
            BAD
        };
        let (level, why) = self.signal();
        let (sig_color, sig_text) = match level {
            0 => (GOOD, "Tín hiệu tốt"),
            1 => (WARN, "Tín hiệu yếu"),
            _ => (BAD, "Tín hiệu kém"),
        };
        let silent = st.sound_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3));
        let sound = if silent {
            Chip { text: "🔇 Không tiếng".into(), color: WARN }
        } else {
            Chip { text: format!("🔊 {:.0} dB", crate::audio::to_db(self.master_level).max(-60.0)), color: PVW }
        };
        let mut chips = vec![
            Chip { text: format!("● {sig_text}"), color: sig_color },
            Chip { text: format!("{:.0} fps", st.fps.round()), color: fps_color },
            Chip { text: format!("⏱ {}", mmss(st.on_air.elapsed())), color: Color32::WHITE },
            sound,
        ];
        let live = self.golive.health();
        if let Some((l, text, _)) = &live {
            chips.push(Chip { text: text.clone(), color: [GOOD, WARN, BAD][(*l).min(2) as usize] });
        }

        let painter = ui.painter_at(bar);
        let font = FontId::proportional(11.5);
        let mut x = from + 10.0;
        let h = (bar.height() - 5.0).max(12.0);
        for chip in &chips {
            let galley = painter.layout_no_wrap(chip.text.clone(), font.clone(), chip.color);
            let w = galley.size().x + 12.0;
            if x + w > to - 8.0 {
                break;
            }
            let r = egui::Rect::from_min_size(egui::pos2(x, bar.center().y - h * 0.5), egui::vec2(w, h));
            painter.rect_filled(r, CornerRadius::same(7), Color32::from_black_alpha(110));
            painter.galley(egui::pos2(r.min.x + 6.0, r.center().y - galley.size().y * 0.5), galley, chip.color);
            x += w + 4.0;
        }
        let tip = {
            let mut t = format!("Tín hiệu: {}\n", why.join("\n"));
            t += &format!("\nHình dựng: {:.1}/{} hình/giây", st.fps, target);
            t += &format!("\nĐang lên sóng: {}", mmss(st.on_air.elapsed()));
            t += if silent { "\nÂm thanh: không có tiếng (kiểm tra micro / nguồn có tiếng)" } else { "\nÂm thanh: có tiếng" };
            if let Some((_, text, w)) = &live {
                t += &format!("\n{text}: {w}");
            }
            t
        };
        ui.interact(egui::Rect::from_min_max(egui::pos2(from, bar.min.y), egui::pos2(x.max(from + 1.0), bar.max.y)), egui::Id::new("program-status"), Sense::hover()).on_hover_text(tip);
    }
}
