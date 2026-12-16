//! Crop a source to a part of its picture: one person out of a Zoom / Teams / Meet gallery
//! (window capture), a region of a screen. "Nhân bản" makes another copy of the source to crop a
//! second person; each copy can then go in the scene layouts like a camera.

use super::{App, ACCENT, MUTED, FULL_UV};
use crate::state::FULL_CROP;
use eframe::egui::{self, Color32, RichText, Stroke};

impl App {
    /// aspect and texture part to show an input's picture (with its crop)
    pub(super) fn picture_view(&self, id: u32) -> (f32, egui::Rect) {
        let size = self.source_size(id);
        let crop = self.state.input(id).and_then(|i| i.cropped());
        let aspect = |w: f32, h: f32| w / h.max(1.0);
        match (size, crop) {
            (Some((w, h)), Some(c)) => (aspect((c[2] - c[0]) * w as f32, (c[3] - c[1]) * h as f32), egui::Rect::from_min_max(egui::pos2(c[0], c[1]), egui::pos2(c[2], c[3]))),
            (Some((w, h)), None) => (aspect(w as f32, h as f32), FULL_UV),
            _ => (16.0 / 9.0, FULL_UV),
        }
    }

    /// another copy of a source (same device / window / link), not cropped
    pub(super) fn duplicate_input(&mut self, id: u32) -> Option<u32> {
        let src = self.state.input(id)?.clone();
        let n = self.state.inputs.iter().filter(|i| i.kind == src.kind && i.source == src.source).count() + 1;
        let new = self.state.add_input(format!("{} #{n}", src.name.split(" #").next().unwrap_or(&src.name)), src.kind, src.source.clone());
        if let Some(i) = self.state.input_mut(new) {
            i.fx = src.fx.clone();
            i.volume = src.volume;
            // one sound is enough: the copy is muted
            i.muted = true;
            i.crop = FULL_CROP;
        }
        Some(new)
    }

    /// "✂ Cắt khung" submenu of a source tile
    pub(super) fn crop_menu(&mut self, ui: &mut egui::Ui, id: u32) {
        ui.menu_button("✂  Cắt khung / tách người (Zoom…)", |ui| {
            ui.set_min_width(300.0);
            ui.label(RichText::new("Chọn ô của người cần lấy trong lưới Gallery (Zoom, Teams, Meet), rồi chỉnh thêm nếu lệch.").small().color(MUTED));
            let current = self.state.input(id).map(|i| i.crop).unwrap_or(FULL_CROP);
            for n in [2usize, 3, 4] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Lưới {n}×{n}")).color(MUTED));
                    for r in 0..n {
                        for c in 0..n {
                            let k = 1.0 / n as f32;
                            let cell = [c as f32 * k, r as f32 * k, (c + 1) as f32 * k, (r + 1) as f32 * k];
                            let on = cell.iter().zip(current).all(|(a, b)| (a - b).abs() < 1e-3);
                            let b = egui::Button::new(RichText::new(format!("{}", r * n + c + 1)).size(11.0).color(if on { Color32::WHITE } else { MUTED })).fill(if on { ACCENT } else { Color32::TRANSPARENT }).min_size(egui::vec2(20.0, 18.0)).stroke(Stroke::new(1.0_f32, MUTED.gamma_multiply(0.4)));
                            if ui.add(b).on_hover_text(format!("Hàng {}, cột {}", r + 1, c + 1)).clicked() {
                                if let Some(i) = self.state.input_mut(id) {
                                    i.crop = cell;
                                }
                            }
                        }
                        if r + 1 < n {
                            ui.add_space(4.0);
                        }
                    }
                });
            }
            ui.separator();
            if let Some(i) = self.state.input_mut(id) {
                let c = &mut i.crop;
                let mut pct = [c[0] * 100.0, c[1] * 100.0, (1.0 - c[2]) * 100.0, (1.0 - c[3]) * 100.0];
                let mut changed = false;
                for (v, label) in pct.iter_mut().zip(["Cắt trái", "Cắt trên", "Cắt phải", "Cắt dưới"]) {
                    changed |= ui.add(egui::Slider::new(v, 0.0..=95.0).suffix(" %").text(label)).changed();
                }
                if changed {
                    *c = [pct[0] / 100.0, pct[1] / 100.0, 1.0 - pct[2] / 100.0, 1.0 - pct[3] / 100.0];
                    c[2] = c[2].max(c[0] + 0.02);
                    c[3] = c[3].max(c[1] + 0.02);
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Bỏ cắt").clicked() {
                    if let Some(i) = self.state.input_mut(id) {
                        i.crop = FULL_CROP;
                    }
                }
                if ui.button("➕ Nhân bản để tách người khác").on_hover_text("Tạo thêm một nguồn y hệt (cùng cửa sổ / thiết bị), tắt tiếng, rồi cắt ô người khác. Mỗi bản là một luồng quay riêng nên tốn thêm CPU.").clicked() {
                    if let Some(n) = self.duplicate_input(id) {
                        self.toast("Đã nhân bản — chuột phải bản mới → ✂ Cắt khung để chọn người");
                        self.set_preview(n);
                    }
                    ui.close_menu();
                }
            });
        });
    }
}
