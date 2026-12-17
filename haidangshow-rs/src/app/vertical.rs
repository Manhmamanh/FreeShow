//! Vertical 9:16 copy recorded / streamed next to the main program (Ghi hình tab).

use super::{App, ACCENT, MUTED, PGM, PVW, WARN};
use crate::recorder::{self, Recorder};
use crate::vertical::{self, Cropper, VerticalLive};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct VerticalOut {
    crop: Option<Cropper>,
    rec: Option<Recorder>,
    live: Option<VerticalLive>,
    error: Option<String>,
}

impl App {
    fn vertical_cropper(&mut self) -> Result<&Cropper, String> {
        let s = &self.state.settings;
        let size = (s.width, s.height);
        if self.vertical.crop.as_ref().is_some_and(|c| c.src != size) {
            self.vertical.crop = None;
        }
        if self.vertical.crop.is_none() {
            self.vertical.crop = Some(Cropper::start(s.width, s.height, s.fps, s.vertical.position)?);
        }
        Ok(self.vertical.crop.as_ref().expect("cropper"))
    }

    pub(super) fn vertical_recording(&self) -> bool {
        self.vertical.rec.is_some()
    }

    pub(super) fn vertical_live(&self) -> bool {
        self.vertical.live.is_some()
    }

    pub(super) fn toggle_vertical_rec(&mut self) {
        if let Some(rec) = self.vertical.rec.take() {
            if let Some(c) = &self.vertical.crop {
                c.remove_sink(&rec.frame_slot());
            }
            match rec.stop() {
                Ok(path) => self.toast(format!("Đã lưu bản dọc: {}", path.display())),
                Err(e) => self.toast(format!("Lỗi ghi bản dọc: {e}")),
            }
            return;
        }
        let folder = self.state.settings.record_folder.clone().map(PathBuf::from).unwrap_or_else(recorder::default_folder);
        let (fps, kbps) = (self.state.settings.fps, self.state.settings.video_bitrate_kbps.min(12_000));
        let audio = self.engine.tap_master();
        let res = self.vertical_cropper().and_then(|c| {
            let rec = vertical::start_recording(folder.join(recorder::timestamped_name("REC_doc")), c.strip, fps, kbps, Some(audio))?;
            c.add_sink(rec.frame_slot());
            Ok(rec)
        });
        match res {
            Ok(rec) => {
                self.vertical.rec = Some(rec);
                self.vertical.error = None;
            }
            Err(e) => {
                self.toast(format!("Không ghi được bản dọc: {e}"));
                self.vertical.error = Some(e);
            }
        }
    }

    pub(super) fn toggle_vertical_live(&mut self) {
        if let Some(l) = self.vertical.live.take() {
            if let Some(c) = &self.vertical.crop {
                c.remove_sink(&l.rec.frame_slot());
            }
            let _ = l.rec.stop();
            self.toast("Đã dừng phát bản dọc");
            return;
        }
        let fps = self.state.settings.fps;
        let settings = self.state.settings.vertical.clone();
        let audio = self.engine.tap_master();
        let res = self.vertical_cropper().and_then(|c| {
            let l = VerticalLive::start(&settings, c.strip, fps, Some(audio))?;
            c.add_sink(l.rec.frame_slot());
            Ok(l)
        });
        match res {
            Ok(l) => {
                self.toast(format!("Đang phát bản dọc lên {}", l.name));
                self.vertical.live = Some(l);
                self.vertical.error = None;
            }
            Err(e) => {
                self.toast(format!("Không phát được bản dọc: {e}"));
                self.vertical.error = Some(e);
            }
        }
    }

    /// every frame: crop position, encoders that died, cropper with nobody to feed
    pub(super) fn sync_vertical(&mut self) {
        let s = &self.state.settings;
        let resized = self.vertical.crop.as_ref().is_some_and(|c| c.src != (s.width, s.height));
        if resized {
            // the program changed size: the copies end (their files stay valid)
            if self.vertical.rec.is_some() {
                self.toggle_vertical_rec();
            }
            if self.vertical.live.is_some() {
                self.toggle_vertical_live();
            }
            self.vertical.crop = None;
        }
        if let Some(c) = &self.vertical.crop {
            c.set_position(self.state.settings.vertical.position);
        }
        let mut died = None;
        if let Some(l) = self.vertical.live.as_mut() {
            if !l.rec.is_alive() {
                died = Some(l.rec.last_error().unwrap_or_else(|| "FFmpeg dừng".into()));
            }
        }
        if let Some(e) = died {
            if let (Some(l), Some(c)) = (self.vertical.live.take(), &self.vertical.crop) {
                c.remove_sink(&l.rec.frame_slot());
            }
            self.toast(format!("Phát bản dọc bị ngắt: {e}"));
            self.vertical.error = Some(e);
        }
        if self.vertical.crop.as_ref().is_some_and(|c| c.idle()) {
            self.vertical.crop = None;
        }
    }

    /// program frames wanted by the vertical copy
    pub(super) fn vertical_tap(&self) -> Option<crate::gpu::FrameSlot> {
        self.vertical.crop.as_ref().map(|c| c.tap.clone())
    }

    pub(super) fn stop_vertical(&mut self) {
        if self.vertical.rec.is_some() {
            self.toggle_vertical_rec();
        }
        if self.vertical.live.is_some() {
            self.toggle_vertical_live();
        }
    }

    pub(super) fn vertical_panel(&mut self, ui: &mut egui::Ui) {
        let (sw, sh) = (self.state.settings.width, self.state.settings.height);
        let Some(cw) = vertical::strip_width(sw, sh) else {
            ui.label(RichText::new("Program đang là khung dọc / vuông: không cần bản dọc riêng.").color(MUTED));
            return;
        };
        let (ow, oh) = vertical::out_size(sh);
        ui.label(RichText::new(format!("Cắt dải 9:16 từ Program {sw}×{sh} → {ow}×{oh} cho TikTok, Reels, Shorts. Chạy song song với REC và Livestream chính; lớp phủ đi theo phần được cắt.")).small().color(MUTED));
        ui.horizontal(|ui| {
            // where the strip is, drawn over a small 16:9 box
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(192.0, 108.0), egui::Sense::click_and_drag());
            let p = ui.painter();
            p.rect_filled(rect, 4.0, Color32::from_gray(40));
            let stripw = rect.width() * cw as f32 / sw as f32;
            let x = rect.left() + (rect.width() - stripw) * self.state.settings.vertical.position;
            let strip = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(stripw, rect.height()));
            p.rect_filled(strip, 3.0, ACCENT.gamma_multiply(0.45));
            p.rect_stroke(strip, 3.0, egui::Stroke::new(2.0_f32, ACCENT), egui::StrokeKind::Inside);
            if let Some(pos) = resp.interact_pointer_pos() {
                let room = (rect.width() - stripw).max(1.0);
                self.state.settings.vertical.position = ((pos.x - rect.left() - stripw / 2.0) / room).clamp(0.0, 1.0);
            }
            ui.vertical(|ui| {
                ui.label("Vị trí khung cắt (kéo được cả khi đang ghi / phát)");
                ui.add(egui::Slider::new(&mut self.state.settings.vertical.position, 0.0..=1.0).show_value(false));
                ui.horizontal(|ui| {
                    for (label, v) in [("Trái", 0.0), ("Giữa", 0.5), ("Phải", 1.0)] {
                        if ui.small_button(label).clicked() {
                            self.state.settings.vertical.position = v;
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let rec = self.vertical_recording();
            let label = if rec { "Dừng ghi bản dọc" } else { "Ghi bản dọc" };
            if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(if rec { PGM } else { ACCENT })).clicked() {
                self.toggle_vertical_rec();
            }
            ui.checkbox(&mut self.state.settings.vertical.with_rec, "Tự ghi kèm khi bấm REC");
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Phát bản dọc").strong());
        let live = self.vertical_live();
        ui.add_enabled_ui(!live, |ui| {
            let t = &mut self.state.settings.vertical.target;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("vert-platform").selected_text(t.platform.label()).show_ui(ui, |ui| {
                    for p in crate::stream::Platform::ALL {
                        if ui.selectable_label(t.platform == p, p.label()).clicked() {
                            *t = crate::stream::Target { enabled: true, ..crate::stream::Target::of(p) };
                        }
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut t.server).desired_width(230.0).hint_text("rtmp://…"));
            });
            ui.horizontal(|ui| {
                ui.label("Khoá luồng");
                ui.add(egui::TextEdit::singleline(&mut t.key).password(true).desired_width(200.0));
                ui.label("Bitrate");
                ui.add(egui::DragValue::new(&mut self.state.settings.vertical.kbps).range(1000..=12000).suffix(" kbps").speed(50));
            });
        });
        ui.horizontal(|ui| {
            let label = if live { "Dừng phát bản dọc" } else { "Phát bản dọc" };
            if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(if live { PGM } else { ACCENT })).clicked() {
                self.toggle_vertical_live();
            }
            if let Some(l) = &self.vertical.live {
                let p = l.progress.lock().unwrap().clone();
                let secs = l.started.elapsed().as_secs();
                ui.label(RichText::new(format!("{} · {:02}:{:02} · {:.0} kbps · tốc độ {:.2}x", l.name, secs / 60, secs % 60, p.kbps, p.speed)).small().color(if p.speed > 0.0 && p.speed < 0.95 { WARN } else { PVW }));
            }
        });
        if let Some(e) = &self.vertical.error {
            ui.label(RichText::new(e).small().color(WARN));
        }
        ui.label(RichText::new("Khoá luồng chỉ lưu trên máy này, không đi theo preset. Bản dọc tốn thêm một bộ mã hoá — máy yếu nên dùng 720p.").small().color(MUTED));
    }
}
