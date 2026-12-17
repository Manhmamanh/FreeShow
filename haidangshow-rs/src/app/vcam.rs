//! "Camera ảo": Program as a webcam for Zoom / Teams / Meet / Chrome.
//! The picture goes out over NDI (NDI Virtual Input or OBS Virtual Camera turn it into a webcam);
//! the sound goes to a bus played on BlackHole / Loopback, picked as the microphone.

use super::{App, ACCENT, MUTED, PVW, WARN};
use crate::audio::{self, ROUTE_MASTER};
use crate::ndi;
use eframe::egui::{self, Color32, RichText};

fn step(ui: &mut egui::Ui, n: usize, text: &str) {
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 10.0, ACCENT);
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, n.to_string(), egui::FontId::proportional(12.0), Color32::WHITE);
        ui.add(egui::Label::new(RichText::new(text).small()).wrap());
    });
}

impl App {
    /// the virtual camera is on when Program goes out over NDI
    pub(super) fn vcam_on(&self) -> bool {
        self.state.settings.ndi_output && self.ndi_out.is_some()
    }

    pub(super) fn vcam_window(&mut self, ctx: &egui::Context) {
        if !self.vcam_open {
            return;
        }
        if self.out_devices.is_empty() {
            self.out_devices = audio::output_device_names();
        }
        let loopback = self.out_devices.iter().find(|d| {
            let l = d.to_lowercase();
            l.contains("blackhole") || l.contains("loopback") || l.contains("vb-cable") || l.contains("cable input") || l.contains("soundflower")
        });
        let loopback = loopback.cloned();
        let bus = self.state.settings.vcam_bus.min(audio::BUSES as u8 - 1) as usize;
        let bus_label = self.state.buses[bus].label(bus);
        let bus_device = self.state.buses[bus].device.clone();
        let name = if self.state.settings.ndi_name.trim().is_empty() { "Haidangshow Program".to_string() } else { self.state.settings.ndi_name.trim().to_string() };
        let mut on = self.state.settings.ndi_output;
        let mut open = true;
        let mut set_sound = false;
        let mut new_bus = bus;
        egui::Window::new(RichText::new("Camera ảo — dùng Program làm webcam").strong())
            .id(egui::Id::new("vcam-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    super::live::switch(ui, &mut on);
                    let (text, color) = match (&self.ndi_out, &self.ndi_out_error) {
                        (Some(o), _) => (format!("Đang phát hình qua NDI: \"{}\"", o.name), PVW),
                        (None, Some((e, _))) if on => (e.clone(), WARN),
                        _ if !ndi::available() => ("Chưa có NDI Runtime trên máy".to_string(), WARN),
                        _ => ("Tắt".to_string(), MUTED),
                    };
                    ui.label(RichText::new(text).color(color));
                });
                if !ndi::available() {
                    ui.label(RichText::new(ndi::MISSING).small().color(MUTED));
                }
                ui.add_space(6.0);
                ui.label(RichText::new("HÌNH — cho Zoom, Teams, Google Meet, Chrome").small().strong().color(MUTED));
                step(ui, 1, "Cài NDI Tools (miễn phí, ndi.video/tools) — có sẵn NDI Runtime và \"NDI Virtual Input\".");
                step(ui, 2, &format!("Bật công tắc ở trên. Mở NDI Virtual Input trên thanh menu → chọn nguồn \"{name}\"."));
                step(ui, 3, "Trong Zoom / Teams / Meet: Camera → chọn \"NDI Video\". Tắt \"Mirror my video\" để chữ không bị ngược.");
                ui.label(RichText::new("Cách khác: OBS (có plugin DistroAV/NDI) → thêm nguồn NDI → Start Virtual Camera → chọn \"OBS Virtual Camera\".").small().color(MUTED));
                ui.add_space(8.0);
                ui.label(RichText::new("TIẾNG — làm micro ảo").small().strong().color(MUTED));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Dùng bus").small());
                    egui::ComboBox::from_id_salt("vcam-bus").selected_text(&bus_label).width(150.0).show_ui(ui, |ui| {
                        for (i, b) in self.state.buses.iter().enumerate() {
                            ui.selectable_value(&mut new_bus, i, b.label(i));
                        }
                    });
                    ui.label(RichText::new(if bus_device.is_empty() { "→ chưa phát ra đâu".to_string() } else { format!("→ {bus_device}") }).small().color(if bus_device.is_empty() { WARN } else { PVW }));
                });
                match &loopback {
                    Some(dev) => {
                        if ui.button(format!("Gửi tiếng Master vào {bus_label} → {dev}")).on_hover_text("Mọi nguồn đang vào Master cũng gửi vào bus này, bus phát ra thiết bị ảo").clicked() {
                            set_sound = true;
                        }
                        step(ui, 4, &format!("Trong Zoom / Teams / Meet: Micro → chọn \"{dev}\". Loa của Zoom để loa / tai nghe thật."));
                    }
                    None => {
                        ui.label(RichText::new("Chưa thấy thiết bị âm thanh ảo. Cài BlackHole 2ch (miễn phí, existential.audio/blackhole) rồi mở lại cửa sổ này.").small().color(WARN));
                        if ui.button("↺ Quét lại thiết bị").clicked() {
                            self.out_devices = audio::output_device_names();
                        }
                    }
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Có khách gọi vào từ Zoom? Đừng gửi tiếng của chính khách đó ngược lại (vọng tiếng): Bus A–G → Mix-minus… → chọn nguồn của khách.")
                        .small()
                        .color(MUTED),
                );
            });
        if on && !self.state.settings.ndi_output && self.state.settings.ndi_name.trim().is_empty() {
            self.state.settings.ndi_name = "Haidangshow Program".into();
        }
        self.state.settings.ndi_output = on;
        self.state.settings.vcam_bus = new_bus as u8;
        if set_sound {
            if let Some(dev) = loopback {
                let bit = 1u8 << (new_bus + 1);
                for i in &mut self.state.inputs {
                    if i.route & ROUTE_MASTER != 0 && i.has_sound() {
                        i.route |= bit;
                    }
                }
                let b = &mut self.state.buses[new_bus];
                b.device = dev.clone();
                b.muted = false;
                if b.name.trim().is_empty() {
                    b.name = "Camera ảo".into();
                }
                self.toast(format!("Tiếng Master → {} → {dev}", self.state.buses[new_bus].label(new_bus)));
            }
        }
        if !open {
            self.vcam_open = false;
        }
    }
}
