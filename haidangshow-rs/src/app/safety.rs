//! Live safety: a backup source taken automatically when the picture on air stops, the
//! emergency slate button, and a checklist before going live.

use super::icons;
use super::status::moving;
use super::{App, ACCENT, MUTED, PGM, PVW, WARN};
use crate::state::InputKind;
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Safety {
    /// per input: frames seen and when the count last moved
    fresh: HashMap<u32, (u64, Instant)>,
    last_failover: Option<Instant>,
    /// the checklist window is open
    pub(super) checklist: bool,
    ticked: Vec<bool>,
    dont_ask: bool,
}

/// free space where recordings go, bytes
pub(super) fn free_space(folder: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        // the folder may not exist yet: ask its nearest existing parent
        let mut p = folder.to_path_buf();
        while !p.exists() {
            p = p.parent()?.to_path_buf();
        }
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: statvfs only writes into st
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        Some(st.f_bavail as u64 * st.f_frsize as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        None
    }
}

impl App {
    /// seconds since input `id` last sent a new frame (0 for pictures that do not move)
    pub(super) fn stale_secs(&self, id: u32) -> f32 {
        let Some(input) = self.state.input(id) else { return f32::MAX };
        if !moving(input.kind) {
            return 0.0;
        }
        self.safety.fresh.get(&id).map(|(_, t)| t.elapsed().as_secs_f32()).unwrap_or(f32::MAX)
    }

    /// every frame: frame counters, and the backup source when the program picture stops
    pub(super) fn sync_safety(&mut self) {
        let now = Instant::now();
        let sources = self.shared.sources.lock().unwrap().clone();
        for input in &self.state.inputs {
            if let Some(src) = sources.get(&input.id) {
                let n = src.frame_count();
                let e = self.safety.fresh.entry(input.id).or_insert((n, now));
                if e.0 != n {
                    *e = (n, now);
                }
            }
        }
        self.safety.fresh.retain(|id, _| self.state.input(*id).is_some());

        let f = self.state.settings.safety.clone();
        if !f.failover || self.transition.is_some() || self.safety.last_failover.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        let Some(p) = self.state.program else { return };
        let Some(input) = self.state.input(p) else { return };
        // a guest that is still connecting has no frame yet: wait for the first one
        if !self.safety.fresh.contains_key(&p) || self.stale_secs(p) < f.failover_secs.max(1.0) {
            return;
        }
        let name = input.name.clone();
        let pick = [input.backup, f.fallback].into_iter().flatten().find(|id| *id != p && self.state.input(*id).is_some() && self.stale_secs(*id) < 1.0);
        self.safety.last_failover = Some(now);
        match pick {
            Some(b) => {
                // straight to air, even when Program is locked: this is the safety net
                self.state.preview = Some(p);
                self.state.program = Some(b);
                let to = self.state.input(b).map(|i| i.name.clone()).unwrap_or_default();
                self.toast(format!("“{name}” mất hình — đã tự chuyển sang “{to}”"));
            }
            None if f.slate_if_none && !self.slate_on() => {
                self.set_slate(true);
                self.toast(format!("“{name}” mất hình, không có nguồn dự phòng — đã bật slate"));
            }
            None => {}
        }
    }

    /// right-click menu of a source: its backup
    pub(super) fn backup_menu(&mut self, ui: &mut egui::Ui, id: u32) {
        let current = self.state.input(id).and_then(|i| i.backup);
        let others: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.id != id && i.kind.has_picture()).map(|i| (i.id, i.name.clone())).collect();
        let label = match current.and_then(|b| self.state.input(b)) {
            Some(b) => format!("Dự phòng khi mất hình: {}", b.name),
            None => "Nguồn dự phòng khi mất hình…".to_string(),
        };
        ui.menu_button(label, |ui| {
            ui.label(RichText::new("Khi nguồn này đang lên sóng mà mất hình, tự chuyển sang:").small().color(MUTED));
            if ui.selectable_label(current.is_none(), "Không (dùng nguồn dự phòng chung)").clicked() {
                if let Some(i) = self.state.input_mut(id) {
                    i.backup = None;
                }
                ui.close_menu();
            }
            for (b, name) in others {
                if ui.selectable_label(current == Some(b), name).clicked() {
                    if let Some(i) = self.state.input_mut(id) {
                        i.backup = Some(b);
                    }
                    if !self.state.settings.safety.failover {
                        self.state.settings.safety.failover = true;
                        self.toast("Đã bật tự chuyển nguồn dự phòng");
                    }
                    ui.close_menu();
                }
            }
        });
    }

    /// header: one click covers the program
    pub(super) fn slate_button(&mut self, ui: &mut egui::Ui) {
        let on = self.slate_on();
        let text = if on { "SLATE ĐANG BẬT" } else { "SLATE" };
        if icons::pill(ui, None, text, icons::Pill::status(on.then_some(PGM))).on_hover_text("Slate khẩn cấp: che Program ngay (Cmd/Ctrl+Shift+S)").clicked() {
            self.set_slate(!on);
        }
    }

    pub(super) fn safety_panel(&mut self, ui: &mut egui::Ui) {
        icons::group(ui, "TỰ CHUYỂN NGUỒN DỰ PHÒNG — khi hình đang lên sóng bị mất", |ui| {
            ui.vertical(|ui| {
                ui.set_width(460.0);
                let names: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone())).collect();
                let s = &mut self.state.settings.safety;
                ui.checkbox(&mut s.failover, "Bật tự chuyển");
                ui.add_enabled_ui(s.failover, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Mất hình quá");
                        ui.add(egui::Slider::new(&mut s.failover_secs, 1.0..=15.0).fixed_decimals(0).suffix(" giây"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Nguồn dự phòng chung");
                        let cur = s.fallback.and_then(|b| names.iter().find(|(i, _)| *i == b)).map(|(_, n)| n.clone()).unwrap_or_else(|| "không".into());
                        egui::ComboBox::from_id_salt("fallback").width(200.0).selected_text(cur).show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.fallback, None, "không");
                            for (id, n) in &names {
                                ui.selectable_value(&mut s.fallback, Some(*id), n);
                            }
                        });
                    });
                    ui.checkbox(&mut s.slate_if_none, "Không có nguồn dự phòng thì bật slate");
                });
                ui.label(RichText::new("Gán dự phòng riêng cho từng nguồn: chuột phải ô nguồn › Nguồn dự phòng. Chỉ áp dụng cho camera, khách mời, NDI, luồng, video (ảnh và slide đứng yên là bình thường).").small().color(MUTED));
            });
        });
        ui.add_space(6.0);
        icons::group(ui, "CHECKLIST TRƯỚC KHI LÊN SÓNG — hiện khi bấm LIVE", |ui| {
            ui.vertical(|ui| {
                ui.set_width(460.0);
                let s = &mut self.state.settings.safety;
                ui.checkbox(&mut s.checklist, "Hỏi checklist trước khi phát");
                ui.label(RichText::new("App tự kiểm: nguồn trên sóng, tín hiệu, âm thanh, nơi phát, ghi dự phòng, dung lượng ổ, chữ mẫu. Thêm việc cần tự đánh dấu:").small().color(MUTED));
                let mut remove = None;
                for (i, item) in s.items.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(item).desired_width(380.0));
                        if ui.small_button("Xóa").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    s.items.remove(i);
                }
                if ui.button("+ Thêm việc").clicked() {
                    s.items.push(String::new());
                }
            });
        });
    }

    /// the automatic checks: (0 ok / 1 warning / 2 problem, text)
    fn prelive_checks(&self) -> Vec<(u8, String)> {
        let mut out = vec![];
        match self.state.program.and_then(|id| self.state.input(id)) {
            Some(i) => {
                let stale = self.stale_secs(i.id);
                if stale > 1.5 && stale < f32::MAX {
                    out.push((2, format!("Program: “{}” đang không có hình", i.name)));
                } else {
                    out.push((0, format!("Program: “{}”", i.name)));
                }
            }
            None => out.push((2, "Chưa có nguồn nào trên Program".into())),
        }
        let sound = self.status_json().get("sound").and_then(|v| v.as_bool()).unwrap_or(false);
        let mic = self.state.inputs.iter().any(|i| i.kind == InputKind::Microphone && !i.muted);
        out.push(if sound { (0, "Có tiếng trên Master".into()) } else { (1, if mic { "Chưa nghe tiếng — nói thử vào micro, kiểm tra fader".into() } else { "Chưa có micro nào đang mở".into() }) });
        let (outs, errs) = crate::stream::outputs(&self.state.settings.stream);
        if let Some(e) = errs.first() {
            out.push((2, e.clone()));
        } else if outs.is_empty() {
            out.push((2, "Chưa chọn nơi phát (YouTube / Facebook / TikTok / RTMP / OBS)".into()));
        } else {
            out.push((0, format!("Phát lên: {}", outs.iter().map(|o| o.name.as_str()).collect::<Vec<_>>().join(", "))));
        }
        out.push(if self.recording.is_some() { (0, "Đang ghi bản dự phòng (REC)".into()) } else { (1, "REC đang tắt — nên ghi một bản dự phòng".into()) });
        let folder = self.state.settings.record_folder.clone().map(PathBuf::from).unwrap_or_else(crate::recorder::default_folder);
        if let Some(free) = free_space(&folder) {
            let gb = free as f64 / 1e9;
            out.push(match gb {
                g if g < 2.0 => (2, format!("Ổ ghi chỉ còn {g:.1} GB")),
                g if g < 10.0 => (1, format!("Ổ ghi còn {g:.1} GB (≈ {:.0} phút 1080p)", g * 1000.0 * 8.0 / self.state.settings.video_bitrate_kbps.max(1) as f64 / 60.0)),
                g => (0, format!("Ổ ghi còn {g:.0} GB")),
            });
        }
        let o = &self.state.overlays;
        if o.lower.enabled && o.lower.name.trim() == crate::overlay::LowerThird::default().name {
            out.push((1, "Tên khách còn chữ mẫu “Nguyễn Văn A”".into()));
        }
        let fps = self.status_json().get("fps").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if fps > 0.0 && fps < self.state.settings.fps as f64 * 0.8 {
            out.push((1, format!("Máy dựng hình chậm: {fps:.0}/{} hình/giây", self.state.settings.fps)));
        }
        if self.live.desk.show.countdown.is_some() {
            out.push((0, "Màn hình chờ đang bật (người xem thấy đếm ngược)".into()));
        }
        if self.slate_on() {
            out.push((1, "Slate khẩn cấp đang che Program".into()));
        }
        out.push(if self.state.settings.safety.failover { (0, "Tự chuyển nguồn dự phòng: bật".into()) } else { (1, "Tự chuyển nguồn dự phòng: tắt".into()) });
        out
    }

    /// LIVE pressed with the checklist on
    pub(super) fn open_checklist(&mut self) {
        self.safety.checklist = true;
        self.safety.ticked = vec![false; self.state.settings.safety.items.len()];
        self.safety.dont_ask = false;
    }

    pub(super) fn checklist_window(&mut self, ctx: &egui::Context) {
        if !self.safety.checklist {
            return;
        }
        let checks = self.prelive_checks();
        let items: Vec<String> = self.state.settings.safety.items.iter().filter(|s| !s.trim().is_empty()).cloned().collect();
        self.safety.ticked.resize(items.len(), false);
        let mut open = true;
        let mut go = false;
        let mut start_rec = false;
        egui::Window::new("Checklist trước khi lên sóng").open(&mut open).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.set_width(520.0);
            for (level, text) in &checks {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    let c = [PVW, WARN, PGM][(*level).min(2) as usize];
                    ui.painter().circle_filled(r.center(), 6.0, c);
                    ui.label(RichText::new(text).color(if *level == 0 { Color32::from_gray(220) } else { c }));
                    if text.starts_with("REC đang tắt") && ui.small_button("Bật REC").clicked() {
                        start_rec = true;
                    }
                });
            }
            if !items.is_empty() {
                ui.separator();
                ui.label(RichText::new("Tự kiểm tra").strong());
                for (i, item) in items.iter().enumerate() {
                    ui.checkbox(&mut self.safety.ticked[i], item);
                }
            }
            ui.separator();
            let bad = checks.iter().any(|(l, _)| *l == 2);
            let all_ticked = self.safety.ticked.iter().all(|t| *t);
            let ok = !bad && all_ticked;
            ui.horizontal(|ui| {
                let label = if ok { "Lên sóng" } else { "Vẫn lên sóng" };
                if ui.add(egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::WHITE)).fill(if ok { PGM } else { ACCENT }).min_size(egui::vec2(150.0, 34.0))).clicked() {
                    go = true;
                }
                if ui.add(egui::Button::new("Hủy").min_size(egui::vec2(80.0, 34.0))).clicked() {
                    self.safety.checklist = false;
                }
                ui.checkbox(&mut self.safety.dont_ask, "Không hỏi lại");
            });
            if !ok {
                ui.label(RichText::new(if bad { "Còn mục đỏ: kiểm tra lại trước khi phát." } else { "Còn việc chưa đánh dấu." }).small().color(WARN));
            }
        });
        if start_rec && self.recording.is_none() {
            self.toggle_rec();
        }
        if !open {
            self.safety.checklist = false;
        }
        if go {
            self.safety.checklist = false;
            if self.safety.dont_ask {
                self.state.settings.safety.checklist = false;
            }
            let ready = crate::stream::outputs(&self.state.settings.stream);
            if ready.0.is_empty() || !ready.1.is_empty() {
                self.dock = super::Dock::Live;
                self.toast(ready.1.first().cloned().unwrap_or_else(|| "Chưa chọn nơi phát".into()));
            } else {
                self.go_live();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn free_space_of_a_missing_folder_uses_its_parent() {
        let p = std::env::temp_dir().join("hds-not-there").join("deeper");
        let free = super::free_space(&p);
        if cfg!(unix) {
            assert!(free.unwrap() > 0);
        }
    }
}
