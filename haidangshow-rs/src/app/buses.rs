//! Audio buses A–G (mix-minus, headphones, a second recorder) and per-input processing
//! (noise gate, 3-band EQ, compressor) with routing.

use super::{level_bar, App, ACCENT, MUTED, PGM, WARN};
use crate::audio::{self, ROUTE_MASTER};
use crate::dsp::AudioFx;
use crate::state::AudioBus;
use eframe::egui::{self, Color32, RichText};

fn db_slider(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, enabled: bool) {
    ui.horizontal(|ui| {
        ui.add_sized([96.0, 18.0], egui::Label::new(RichText::new(label).small().color(MUTED)));
        ui.add_enabled(enabled, egui::Slider::new(v, range).suffix(" dB").fixed_decimals(0));
    });
}

impl App {
    /// keep the engine's processing, routing and buses in step with the state (every frame)
    pub(super) fn sync_buses(&mut self) {
        for input in &self.state.inputs {
            if let Some(ch) = self.engine.existing_channel(input.id) {
                ch.set_fx(&input.audio_fx);
                ch.set_route(input.route);
                ch.set_delay_ms(input.audio_delay_ms);
                ch.set_cue(input.cue);
            }
        }
        let mut errors = vec![];
        let st = &self.state.settings;
        if let Err(e) = self.engine.set_cue_device(st.cue_device.trim(), st.cue_volume) {
            errors.push(format!("Tai nghe: {e}"));
        }
        let p = self.engine.take_cue_peak();
        self.cue_level = if p > self.cue_level { p } else { self.cue_level * 0.85 + p * 0.15 };
        for (i, b) in self.state.buses.iter().enumerate() {
            if let Err(e) = self.engine.set_bus(i, if b.muted { 0.0 } else { b.volume }, b.device.trim()) {
                errors.push(format!("{}: {e}", b.label(i)));
            }
            let p = self.engine.take_bus_peak(i);
            let l = &mut self.bus_levels[i];
            *l = if p > *l { p } else { *l * 0.85 + p * 0.15 };
        }
        for e in errors {
            self.toast(e);
        }
    }

    /// processing + routing of one input
    pub(super) fn audio_fx_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.audio_fx_open else { return };
        let Some(input) = self.state.input(id) else {
            self.audio_fx_open = None;
            return;
        };
        let name = input.name.clone();
        let mut fx = input.audio_fx;
        let mut route = input.route;
        let mut delay = input.audio_delay_ms as f32;
        let mut cue = input.cue;
        let reduction = self.engine.existing_channel(id).map(|c| c.reduction()).unwrap_or(0.0);
        let labels: Vec<String> = self.state.buses.iter().enumerate().map(|(i, b)| b.label(i)).collect();
        let mut open = true;
        egui::Window::new(RichText::new(format!("Âm thanh · {name}")).strong())
            .id(egui::Id::new("audio-fx"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("GỬI TỚI").small().strong().color(MUTED));
                ui.horizontal_wrapped(|ui| {
                    let mut m = route & ROUTE_MASTER != 0;
                    if ui.checkbox(&mut m, "Master").on_hover_text("Tiếng tổng: loa, ghi hình, livestream").changed() {
                        route ^= ROUTE_MASTER;
                    }
                    for (b, label) in labels.iter().enumerate() {
                        let bit = 1u8 << (b + 1);
                        let mut on = route & bit != 0;
                        if ui.checkbox(&mut on, label).changed() {
                            route ^= bit;
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add_sized([96.0, 18.0], egui::Label::new(RichText::new("Trễ tiếng").small().color(MUTED)));
                    ui.add(egui::Slider::new(&mut delay, 0.0..=audio::MAX_DELAY_MS as f32).suffix(" ms").step_by(5.0)).on_hover_text("Micro không dây thường nhanh hơn hình camera HDMI 60–200 ms: tăng dần tới khi khẩu hình khớp tiếng");
                });
                ui.checkbox(&mut cue, "Nghe thử trên tai nghe (PFL, trước fader)");
                ui.separator();
                ui.checkbox(&mut fx.gate_on, RichText::new("Noise gate — cắt tiếng ồn nền khi không nói").strong());
                db_slider(ui, "Ngưỡng mở", &mut fx.gate_threshold, -80.0..=-20.0, fx.gate_on);
                ui.add_space(4.0);
                ui.checkbox(&mut fx.eq_on, RichText::new("EQ 3 dải").strong());
                db_slider(ui, "Trầm 120 Hz", &mut fx.low, -15.0..=15.0, fx.eq_on);
                db_slider(ui, "Trung 1 kHz", &mut fx.mid, -15.0..=15.0, fx.eq_on);
                db_slider(ui, "Cao 8 kHz", &mut fx.high, -15.0..=15.0, fx.eq_on);
                ui.add_space(4.0);
                ui.checkbox(&mut fx.comp_on, RichText::new("Compressor — giữ giọng đều, không vọt to").strong());
                db_slider(ui, "Ngưỡng nén", &mut fx.comp_threshold, -50.0..=0.0, fx.comp_on);
                ui.horizontal(|ui| {
                    ui.add_sized([96.0, 18.0], egui::Label::new(RichText::new("Tỉ lệ").small().color(MUTED)));
                    ui.add_enabled(fx.comp_on, egui::Slider::new(&mut fx.comp_ratio, 1.0..=20.0).suffix(":1").fixed_decimals(1).logarithmic(true));
                });
                db_slider(ui, "Bù âm lượng", &mut fx.comp_makeup, 0.0..=20.0, fx.comp_on);
                if fx.comp_on {
                    let gr = reduction.min(0.0);
                    ui.horizontal(|ui| {
                        ui.add_sized([96.0, 18.0], egui::Label::new(RichText::new("Đang nén").small().color(MUTED)));
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(160.0, 8.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 2.0, super::BG);
                        let w = (-gr / 20.0).clamp(0.0, 1.0) * rect.width();
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(w, 8.0)), 2.0, WARN);
                        ui.label(RichText::new(format!("{gr:.1} dB")).small().monospace());
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("🎤 Mẫu giọng nói").on_hover_text("Gate + giảm ù + rõ giọng + nén nhẹ: điểm bắt đầu tốt cho micro người nói").clicked() {
                        fx = AudioFx::voice();
                    }
                    if ui.button("Tắt xử lý").clicked() {
                        fx = AudioFx::default();
                    }
                });
            });
        if let Some(i) = self.state.input_mut(id) {
            i.audio_fx = fx;
            i.route = route;
            i.audio_delay_ms = delay.round() as u32;
            i.cue = cue;
        }
        if !open {
            self.audio_fx_open = None;
        }
    }

    /// the seven extra mixes: name, sound card, volume, which inputs go there, mix-minus
    pub(super) fn buses_window(&mut self, ctx: &egui::Context) {
        if !self.buses_open {
            return;
        }
        if self.out_devices.is_empty() {
            self.out_devices = audio::output_device_names();
        }
        let sound: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.has_sound()).map(|i| (i.id, i.name.clone())).collect();
        let mut open = true;
        let mut refresh = false;
        let mut minus: Option<(usize, u32)> = None;
        let mut routes: Vec<(u32, u8)> = self.state.inputs.iter().map(|i| (i.id, i.route)).collect();
        let levels = self.bus_levels;
        let devices = self.out_devices.clone();
        let cue_level = self.cue_level;
        let cue_on = self.engine.cue_active();
        egui::Window::new(RichText::new("Bus âm thanh A–G").strong())
            .id(egui::Id::new("buses-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(760.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Mỗi bus là một bản trộn riêng, phát ra sound card riêng. Ví dụ: Bus A = mix-minus gửi về Zoom/Teams (mọi tiếng trừ tiếng của chính khách), Bus B = tai nghe người dẫn, Bus C = BlackHole cho camera ảo.")
                        .small()
                        .color(MUTED),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tai nghe").strong().color(ACCENT));
                    let st = &mut self.state.settings;
                    let cur = if st.cue_device.is_empty() { "— tắt —".to_string() } else { st.cue_device.clone() };
                    egui::ComboBox::from_id_salt("cue-dev").width(200.0).selected_text(RichText::new(super::truncate(&cur, 28)).small()).show_ui(ui, |ui| {
                        ui.selectable_value(&mut st.cue_device, String::new(), "— tắt —");
                        for d in &devices {
                            ui.selectable_value(&mut st.cue_device, d.clone(), d);
                        }
                    });
                    ui.add(egui::Slider::new(&mut st.cue_volume, 0.0..=2.0).show_value(false));
                    level_bar(ui, cue_level, 70.0);
                    ui.label(RichText::new(if cue_on { "đang nghe kênh bật PFL" } else { "đang nghe chương trình (bật PFL ở kênh để nghe thử)" }).small().color(if cue_on { WARN } else { MUTED }));
                });
                ui.add_space(4.0);
                egui::Grid::new("buses-grid").num_columns(6).spacing([10.0, 8.0]).show(ui, |ui| {
                    for h in ["Bus", "Ra thiết bị", "Âm lượng", "", "Mức", "Nguồn gửi vào"] {
                        ui.label(RichText::new(h).small().strong().color(MUTED));
                    }
                    ui.end_row();
                    for (b, bus) in self.state.buses.iter_mut().enumerate() {
                        let bit = 1u8 << (b + 1);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(AudioBus::letter(b).to_string()).strong().color(ACCENT));
                            ui.add_sized([130.0, 20.0], egui::TextEdit::singleline(&mut bus.name).hint_text(if b == 0 { "vd: Zoom (mix-minus)".to_string() } else { format!("Bus {}", AudioBus::letter(b)) }));
                        });
                        let cur = if bus.device.is_empty() { "— không phát —".to_string() } else { bus.device.clone() };
                        egui::ComboBox::from_id_salt(("bus-dev", b)).width(170.0).selected_text(RichText::new(super::truncate(&cur, 24)).small()).show_ui(ui, |ui| {
                            ui.selectable_value(&mut bus.device, String::new(), "— không phát —");
                            for d in &devices {
                                ui.selectable_value(&mut bus.device, d.clone(), d);
                            }
                        });
                        ui.add(egui::Slider::new(&mut bus.volume, 0.0..=2.0).show_value(false));
                        let m = egui::Button::new(RichText::new("M").strong().color(if bus.muted { Color32::WHITE } else { super::TEXT })).fill(if bus.muted { PGM } else { super::PANEL });
                        if ui.add(m).on_hover_text("Tắt bus").clicked() {
                            bus.muted = !bus.muted;
                        }
                        level_bar(ui, levels[b], 70.0);
                        ui.horizontal(|ui| {
                            let n = routes.iter().filter(|(_, r)| r & bit != 0).count();
                            ui.menu_button(RichText::new(format!("{n} nguồn")).small(), |ui| {
                                for (id, name) in &sound {
                                    if let Some((_, r)) = routes.iter_mut().find(|(i, _)| i == id) {
                                        let mut on = *r & bit != 0;
                                        if ui.checkbox(&mut on, name).changed() {
                                            *r ^= bit;
                                        }
                                    }
                                }
                                if sound.is_empty() {
                                    ui.label("Chưa có nguồn tiếng");
                                }
                            });
                            ui.menu_button(RichText::new("Mix-minus…").small(), |ui| {
                                ui.label(RichText::new("Gửi mọi tiếng TRỪ tiếng của:").small().color(MUTED));
                                for (id, name) in &sound {
                                    if ui.button(name).clicked() {
                                        minus = Some((b, *id));
                                        ui.close_menu();
                                    }
                                }
                            });
                        });
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("↺ Quét lại thiết bị").clicked() {
                        refresh = true;
                    }
                    ui.label(RichText::new("Cần BlackHole / Loopback (macOS) để gửi bus vào Zoom, Teams, OBS.").small().color(MUTED));
                });
            });
        if let Some((b, except)) = minus {
            let bit = 1u8 << (b + 1);
            for (id, r) in routes.iter_mut() {
                if sound.iter().any(|(s, _)| s == id) {
                    if *id == except {
                        *r &= !bit;
                    } else {
                        *r |= bit;
                    }
                }
            }
            let who = sound.iter().find(|(i, _)| *i == except).map(|(_, n)| n.clone()).unwrap_or_default();
            self.toast(format!("{}: mix-minus cho \"{who}\"", self.state.buses[b].label(b)));
        }
        for (id, r) in routes {
            if let Some(i) = self.state.input_mut(id) {
                i.route = r;
            }
        }
        if refresh {
            self.out_devices = audio::output_device_names();
        }
        if !open {
            self.buses_open = false;
        }
    }
}
