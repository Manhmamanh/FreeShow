//! Audio mixer panel: channel strips with a real fader (rail, dB scale, cap), segmented LED
//! meters with peak hold, mute / audio-follow-video buttons.

use super::{truncate, App, ACCENT, BG, BORDER, MUTED, PANEL, PANEL2, PGM, PVW, TEXT, WARN};
use crate::audio;
use crate::gpu::now_secs;
use crate::state::{Input, InputKind};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind};

const MAX_GAIN: f32 = 1.5;
const STRIP_W: f32 = 76.0;
const MASTER_ID: u32 = u32::MAX;

/// fader position 0..1 ↔ gain 0..1.5 (square law: more room around 0 dB)
fn pos_of(gain: f32) -> f32 {
    (gain / MAX_GAIN).clamp(0.0, 1.0).sqrt()
}

fn gain_of(pos: f32) -> f32 {
    pos.clamp(0.0, 1.0).powi(2) * MAX_GAIN
}

fn db_text(gain: f32) -> String {
    if gain <= 0.0005 {
        "-∞".into()
    } else {
        let db = 20.0 * gain.log10();
        if db.abs() < 0.05 {
            "0.0 dB".into()
        } else {
            format!("{db:+.1} dB")
        }
    }
}

/// meter fraction of a dB value (-60..+6)
fn meter_frac(db: f32) -> f32 {
    ((db + 60.0) / 66.0).clamp(0.0, 1.0)
}

fn seg_color(db: f32, lit: bool) -> Color32 {
    let c = if db > -3.0 {
        PGM
    } else if db > -12.0 {
        Color32::from_rgb(0xf5, 0xc5, 0x18)
    } else {
        PVW
    };
    if lit {
        c
    } else {
        c.gamma_multiply(0.16)
    }
}

/// vertical fader; returns its response (changed when moved)
fn fader(ui: &mut egui::Ui, gain: &mut f32, height: f32) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(40.0, height), Sense::click_and_drag());
    let rail_top = rect.top() + 8.0;
    let rail_bottom = rect.bottom() - 8.0;
    let y_of = |p: f32| rail_bottom - p * (rail_bottom - rail_top);
    let rail_x = rect.right() - 12.0;
    if let Some(pos) = resp.interact_pointer_pos() {
        if resp.dragged() || resp.clicked() {
            let p = ((rail_bottom - pos.y) / (rail_bottom - rail_top)).clamp(0.0, 1.0);
            *gain = gain_of(p);
            resp.mark_changed();
        }
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            *gain = gain_of(pos_of(*gain) + scroll * 0.0015);
            resp.mark_changed();
        }
    }
    if resp.double_clicked() {
        *gain = 1.0;
        resp.mark_changed();
    }
    let p = ui.painter();
    // scale
    for (db, label) in [(3.0, "+3"), (0.0, "0"), (-6.0, "6"), (-12.0, "12"), (-20.0, "20"), (-40.0, "40")] {
        let y = y_of(pos_of(10f32.powf(db / 20.0)));
        p.line_segment([egui::pos2(rail_x - 9.0, y), egui::pos2(rail_x - 5.0, y)], Stroke::new(1.0_f32, if db == 0.0 { TEXT } else { MUTED }));
        p.text(egui::pos2(rail_x - 11.0, y), egui::Align2::RIGHT_CENTER, label, egui::FontId::proportional(9.0), if db == 0.0 { TEXT } else { MUTED });
    }
    p.text(egui::pos2(rail_x - 11.0, y_of(0.0)), egui::Align2::RIGHT_CENTER, "∞", egui::FontId::proportional(9.0), MUTED);
    // rail with the level filled up to the cap
    let rail = egui::Rect::from_min_max(egui::pos2(rail_x - 2.5, rail_top), egui::pos2(rail_x + 2.5, rail_bottom));
    p.rect_filled(rail, 2.5, BG);
    p.rect_stroke(rail, 2.5, Stroke::new(1.0_f32, BORDER), StrokeKind::Outside);
    let cy = y_of(pos_of(*gain));
    p.rect_filled(egui::Rect::from_min_max(egui::pos2(rail.left(), cy), rail.max), 2.5, ACCENT.gamma_multiply(0.85));
    // cap
    let hot = resp.hovered() || resp.dragged();
    let cap = egui::Rect::from_center_size(egui::pos2(rail_x, cy), egui::vec2(22.0, 13.0));
    p.rect_filled(cap.translate(egui::vec2(0.0, 1.5)), 3.0, Color32::from_black_alpha(120));
    p.rect_filled(cap, 3.0, if hot { Color32::WHITE } else { Color32::from_rgb(0xd5, 0xdd, 0xea) });
    p.line_segment([egui::pos2(cap.left() + 3.0, cy), egui::pos2(cap.right() - 3.0, cy)], Stroke::new(2.0_f32, if *gain > 1.0 { PGM } else { Color32::from_rgb(0x30, 0x40, 0x60) }));
    resp.on_hover_text("Kéo / lăn chuột để chỉnh, nhấp đúp = 0 dB")
}

impl App {
    /// LED meter with peak hold; `id` keys the hold value
    fn led_meter(&mut self, ui: &mut egui::Ui, id: u32, peak: f32, height: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, height), Sense::hover());
        let db = audio::to_db(peak);
        let now = now_secs();
        let hold = self.live.holds.entry(id).or_insert((-60.0, now));
        if db >= hold.0 || now - hold.1 > 1.5 {
            *hold = (db, now);
        }
        let hold_db = hold.0;
        let p = ui.painter();
        p.rect_filled(rect, 2.0, Color32::from_rgb(0x05, 0x09, 0x12));
        let inner = rect.shrink2(egui::vec2(1.5, 2.0));
        let segs = ((inner.height() / 4.0) as usize).max(8);
        let seg_h = inner.height() / segs as f32;
        let lit = meter_frac(db);
        for i in 0..segs {
            let f0 = i as f32 / segs as f32;
            let seg_db = f0 * 66.0 - 60.0;
            let y1 = inner.bottom() - i as f32 * seg_h;
            let r = egui::Rect::from_min_max(egui::pos2(inner.left(), y1 - seg_h + 1.0), egui::pos2(inner.right(), y1));
            p.rect_filled(r, 0.5, seg_color(seg_db, f0 < lit));
        }
        if hold_db > -59.0 {
            let y = inner.bottom() - meter_frac(hold_db) * inner.height();
            p.line_segment([egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)], Stroke::new(2.0_f32, seg_color(hold_db, true)));
        }
    }

    pub(super) fn audio_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("AUDIO MIXER").small().strong().color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let used = self.state.buses.iter().filter(|b| !b.device.is_empty()).count();
                let text = if used > 0 { format!("Bus A–G · {used}") } else { "Bus A–G".into() };
                let b = egui::Button::new(RichText::new(text).small().color(Color32::WHITE)).fill(if self.buses_open || used > 0 { ACCENT } else { PANEL });
                if ui.add(b).on_hover_text("7 bản trộn phụ: mix-minus cho Zoom/Teams, tai nghe, BlackHole…").clicked() {
                    self.buses_open = !self.buses_open;
                }
                ui.label(RichText::new("M tắt · A theo hình").small().color(MUTED)).on_hover_text("M: tắt tiếng · A: chỉ có tiếng khi nguồn lên sóng · FX: lọc ồn, EQ, nén, gửi bus");
            });
        });
        let inputs: Vec<Input> = self.state.inputs.iter().filter(|i| i.has_sound()).cloned().collect();
        let height = ui.available_height().max(190.0);
        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for input in &inputs {
                    self.strip(ui, input, height);
                }
                if inputs.is_empty() {
                    ui.vertical(|ui| {
                        ui.set_width(140.0);
                        ui.add_space(30.0);
                        ui.label(RichText::new("Chưa có nguồn tiếng.\nThêm micro, nhạc, video hoặc ghép micro cho camera.").small().color(MUTED));
                    });
                }
                self.master_strip(ui, height);
            });
        });
    }

    fn strip_frame(stroke: Color32) -> egui::Frame {
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0_f32, stroke)).corner_radius(8).inner_margin(egui::Margin::symmetric(4, 6))
    }

    fn strip(&mut self, ui: &mut egui::Ui, input: &Input, height: f32) {
        let id = input.id;
        let on_air = self.state.program == Some(id) || self.state.active_pip_inputs().contains(&id);
        let duplicate = input.kind == InputKind::Microphone && self.state.inputs.iter().any(|c| c.kind == InputKind::Camera && c.linked_mic.as_deref() == Some(&input.source));
        let level = self.levels.get(&id).copied().unwrap_or(0.0);
        let mut volume = input.volume;
        let mut muted = input.muted;
        let mut afv = input.audio_follow;
        let audible = !muted && (!afv || !input.kind.has_picture() || on_air);
        Self::strip_frame(if duplicate { WARN } else if on_air { PGM } else { BORDER }).show(ui, |ui| {
            ui.set_width(STRIP_W);
            ui.set_height(height - 14.0);
            ui.vertical_centered(|ui| {
                let icon = match input.kind {
                    InputKind::Microphone => "🎤",
                    InputKind::AudioFile => "🎵",
                    InputKind::Guest => "👤",
                    InputKind::Video => "🎬",
                    InputKind::Ndi | InputKind::Stream => "📡",
                    _ => "📷",
                };
                ui.label(RichText::new(icon).size(14.0));
                ui.label(RichText::new(truncate(&input.name, 10)).small().strong().color(if on_air { Color32::WHITE } else { TEXT })).on_hover_text(&input.name);
                if duplicate {
                    ui.label(RichText::new("⚠ trùng").small().color(WARN)).on_hover_text("Micro này đã ghép với một camera: tắt (M) một trong hai để không bị tiếng đôi");
                } else {
                    ui.label(RichText::new(if on_air { "● ON AIR" } else if audible { "có tiếng" } else { "không ra" }).size(9.5).color(if on_air { PGM } else if audible { PVW } else { MUTED }));
                }
                let fader_h = (height - 178.0 - if input.kind == InputKind::Camera { 26.0 } else { 0.0 }).max(48.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.add_space(2.0);
                    self.led_meter(ui, id, if audible { level } else { 0.0 }, fader_h);
                    fader(ui, &mut volume, fader_h);
                });
                ui.label(RichText::new(db_text(volume)).size(10.5).monospace().color(if volume > 1.0 { WARN } else { TEXT }));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let m = egui::Button::new(RichText::new("M").strong().color(if muted { Color32::WHITE } else { TEXT })).fill(if muted { PGM } else { PANEL }).min_size(egui::vec2(32.0, 24.0));
                    if ui.add(m).on_hover_text("Tắt tiếng (Mute)").clicked() {
                        muted = !muted;
                    }
                    if input.kind.has_picture() {
                        let a = egui::Button::new(RichText::new("A").strong().color(if afv { Color32::WHITE } else { TEXT })).fill(if afv { ACCENT } else { PANEL }).min_size(egui::vec2(32.0, 24.0));
                        if ui.add(a).on_hover_text("Audio theo hình: chỉ có tiếng khi nguồn lên sóng").clicked() {
                            afv = !afv;
                        }
                    } else {
                        ui.add_sized([32.0, 24.0], egui::Label::new(RichText::new("ON").small().color(PVW))).on_hover_text("Luôn có tiếng (không có hình)");
                    }
                });
                // processing + routing
                let fx_on = input.audio_fx.any();
                let buses = (input.route >> 1).count_ones();
                let off_master = input.route & crate::audio::ROUTE_MASTER == 0;
                let label = match (fx_on, buses) {
                    (_, 0) => "FX".to_string(),
                    (_, n) => format!("FX·{n}"),
                };
                let delayed = input.audio_delay_ms > 0;
                let fxb = egui::Button::new(RichText::new(label).small().strong().color(if fx_on || buses > 0 || delayed { Color32::WHITE } else { TEXT })).fill(if fx_on || delayed { ACCENT } else { PANEL }).stroke(Stroke::new(1.0_f32, if off_master { WARN } else { Color32::TRANSPARENT })).min_size(egui::vec2(38.0, 22.0));
                let mut tip = if off_master { "Lọc ồn, EQ, compressor, trễ tiếng, gửi bus.\n⚠ Không gửi vào Master".to_string() } else { "Lọc ồn (gate), EQ 3 dải, compressor, trễ tiếng, gửi tới bus A–G".to_string() };
                if delayed {
                    tip.push_str(&format!("\nĐang trễ {} ms", input.audio_delay_ms));
                }
                let cue = input.cue;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if ui.add(fxb).on_hover_text(tip).clicked() {
                        self.audio_fx_open = if self.audio_fx_open == Some(id) { None } else { Some(id) };
                    }
                    let pfl = egui::Button::new(RichText::new("PFL").small().strong().color(if cue { Color32::BLACK } else { TEXT })).fill(if cue { Color32::from_rgb(0xf1, 0xc4, 0x0f) } else { PANEL }).min_size(egui::vec2(26.0, 22.0));
                    if ui.add(pfl).on_hover_text("Nghe thử trên tai nghe trước khi lên sóng (không qua fader). Chọn tai nghe ở Bus A–G").clicked() {
                        if let Some(i) = self.state.input_mut(id) {
                            i.cue = !cue;
                        }
                    }
                });
                if input.kind == InputKind::Camera {
                    let current = input.linked_mic.clone().unwrap_or_else(|| "— không —".into());
                    egui::ComboBox::from_id_salt(("mic", id)).width(66.0).selected_text(RichText::new("🎤 micro").small()).show_ui(ui, |ui| {
                        ui.label(RichText::new(format!("Đang: {current}")).small());
                        if ui.selectable_label(input.linked_mic.is_none(), "— không micro —").clicked() {
                            if let Some(i) = self.state.input_mut(id) {
                                i.linked_mic = None;
                            }
                        }
                        for m in self.mics.clone() {
                            if ui.selectable_label(input.linked_mic.as_deref() == Some(&m), &m).clicked() {
                                if let Some(i) = self.state.input_mut(id) {
                                    i.linked_mic = Some(m.clone());
                                }
                            }
                        }
                    });
                }
            });
        });
        if let Some(i) = self.state.input_mut(id) {
            i.volume = volume;
            i.muted = muted;
            i.audio_follow = afv;
        }
    }

    fn master_strip(&mut self, ui: &mut egui::Ui, height: f32) {
        let mut volume = self.state.master_volume;
        let level = self.master_level;
        Self::strip_frame(ACCENT).fill(Color32::from_rgb(0x16, 0x24, 0x40)).show(ui, |ui| {
            ui.set_width(STRIP_W + 14.0);
            ui.set_height(height - 14.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("🔊").size(14.0));
                ui.label(RichText::new("MASTER").small().strong().color(Color32::WHITE));
                ui.label(RichText::new("tiếng tổng").size(9.5).color(MUTED));
                let fader_h = (height - 150.0).max(48.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    self.led_meter(ui, MASTER_ID, level, fader_h);
                    self.led_meter(ui, MASTER_ID - 1, level * 0.97, fader_h);
                    fader(ui, &mut volume, fader_h);
                });
                ui.label(RichText::new(db_text(volume)).size(10.5).monospace().color(if volume > 1.0 { WARN } else { TEXT }));
                let peak_db = audio::to_db(level);
                ui.label(RichText::new(if peak_db > -1.0 { "QUÁ TẢI" } else { " " }).size(10.0).strong().color(PGM));
            });
        });
        self.state.master_volume = volume;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_law() {
        assert!((gain_of(pos_of(1.0)) - 1.0).abs() < 1e-5);
        assert_eq!(gain_of(0.0), 0.0);
        assert_eq!(db_text(1.0), "0.0 dB");
        assert_eq!(db_text(0.0), "-∞");
        assert!(meter_frac(0.0) > 0.9);
    }
}
