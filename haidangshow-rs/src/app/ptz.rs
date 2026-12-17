//! "PTZ / MIDI" dock: drive PTZ cameras (VISCA) with a pad, zoom, presets; learn MIDI controls.

use super::icons;
use super::{App, ACCENT, MUTED, PANEL, PGM, PVW, TEXT, WARN};
use crate::midi::{self, Binding, Control, Listener};
use crate::ptz::{visca, Link, Move, Protocol, PtzCamera};
use crate::remote::Command;
use eframe::egui::{self, Color32, RichText, Sense};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct PtzRun {
    links: HashMap<String, Link>,
    sel: usize,
    moving: Option<Move>,
    zooming: bool,
    pub(super) speed: f32,
    save_mode: bool,
    midi: Option<Listener>,
    midi_error: Option<String>,
    midi_ports: Vec<String>,
    /// command waiting for a control to be touched
    learn: Option<String>,
    last_event: Option<midi::Event>,
    /// last value per control (buttons fire on press only)
    held: HashMap<(Control, u8, u8), u8>,
}

fn command(s: &str) -> Command {
    let mut parts = s.split('&');
    let action = parts.next().unwrap_or("").to_string();
    let params = parts.filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    Command { action, params }
}

impl App {
    fn ptz_link(&mut self, i: usize) -> Option<&Link> {
        let cam = self.state.settings.ptz.get(i)?;
        if cam.host.trim().is_empty() {
            return None;
        }
        let key = Link::key_of(cam);
        if !self.ptz.links.contains_key(&key) {
            let link = Link::open(cam);
            self.ptz.links.insert(key.clone(), link);
        }
        self.ptz.links.get(&key)
    }

    fn ptz_send(&mut self, i: usize, cmd: Vec<u8>) {
        if let Some(l) = self.ptz_link(i) {
            l.send(cmd);
        }
    }

    /// recall preset `p` (0-based) of camera `i`; its source goes to Preview
    pub(super) fn ptz_recall(&mut self, i: usize, p: u8) {
        self.ptz_send(i, visca::recall(p));
        if let Some(id) = self.state.settings.ptz.get(i).and_then(|c| c.input) {
            // straight to Preview: set_preview would also run that source's own PTZ shot
            if self.state.program != Some(id) && self.state.input(id).is_some_and(|i| i.kind.has_picture()) {
                self.state.preview = Some(id);
            }
        }
    }

    /// a source with a PTZ shot went to Preview: move its camera there, unless that camera is
    /// on air now through another source (the move would be seen live)
    pub(super) fn ptz_shot(&mut self, id: u32) {
        let Some((cam, preset)) = self.state.input(id).and_then(|i| i.ptz_shot) else { return };
        let Some(c) = self.state.settings.ptz.get(cam) else { return };
        let on_air = self.on_air_ids();
        let busy = on_air.iter().filter(|&&o| o != id).any(|&o| c.input == Some(o) || self.state.input(o).is_some_and(|i| i.ptz_shot.is_some_and(|(k, _)| k == cam)));
        if busy {
            let name = c.name.clone();
            self.toast(format!("{name} đang lên sóng — không xoay camera (chọn lại khi camera rảnh)"));
            return;
        }
        self.ptz_send(cam, visca::recall(preset));
    }

    /// menu on a source tile: tie it to a PTZ camera preset
    pub(super) fn ptz_shot_menu(&mut self, ui: &mut egui::Ui, id: u32, current: Option<(usize, u8)>) {
        if self.state.settings.ptz.is_empty() {
            return;
        }
        let label = match current.and_then(|(c, p)| self.state.settings.ptz.get(c).map(|cam| (cam, p))) {
            Some((cam, p)) => format!("📷  Góc PTZ: {} · {}", cam.name, preset_name(cam, p)),
            None => "📷  Góc PTZ khi chọn nguồn: tắt".to_string(),
        };
        ui.menu_button(label, |ui| {
            ui.label(RichText::new("Chọn nguồn này (Preview) là camera tự xoay tới góc đã lưu").small().color(MUTED));
            let mut pick: Option<Option<(usize, u8)>> = None;
            if ui.selectable_label(current.is_none(), "Tắt").clicked() {
                pick = Some(None);
            }
            for (c, cam) in self.state.settings.ptz.iter().enumerate() {
                ui.menu_button(&cam.name, |ui| {
                    for p in 0..8u8 {
                        if ui.selectable_label(current == Some((c, p)), format!("{}. {}", p + 1, preset_name(cam, p))).clicked() {
                            pick = Some(Some((c, p)));
                        }
                    }
                });
            }
            if let Some(v) = pick {
                if let Some(i) = self.state.input_mut(id) {
                    i.ptz_shot = v;
                }
                ui.close_menu();
            }
        });
    }

    pub(super) fn ptz_home(&mut self, i: usize) {
        self.ptz_send(i, visca::home());
    }

    /// MIDI: open the chosen device, run the bound commands (every frame)
    pub(super) fn sync_midi(&mut self) {
        let want = self.state.settings.midi_device.trim().to_string();
        match &self.ptz.midi {
            Some(l) if l.name == want => {}
            _ if want.is_empty() => self.ptz.midi = None,
            _ if self.ptz.midi_error.is_some() && self.ptz.midi.is_none() => {}
            _ => match Listener::open(&want) {
                Ok(l) => {
                    self.ptz.midi = Some(l);
                    self.ptz.midi_error = None;
                }
                Err(e) => {
                    self.ptz.midi = None;
                    self.ptz.midi_error = Some(e);
                }
            },
        }
        let events: Vec<midi::Event> = self.ptz.midi.as_ref().map(|l| l.events.try_iter().collect()).unwrap_or_default();
        for e in events {
            self.ptz.last_event = Some(e);
            if let Some(cmd) = self.ptz.learn.take() {
                if e.control == Control::Note && e.value == 0 {
                    // a note-off of the press that was learnt: wait for a real press
                    self.ptz.learn = Some(cmd);
                    continue;
                }
                let b = &mut self.state.settings.midi_bindings;
                b.retain(|x| !x.matches(&e));
                b.push(Binding { control: e.control, channel: e.channel, number: e.number, command: cmd });
                self.ptz.held.insert((e.control, e.channel, e.number), e.value);
                continue;
            }
            let Some(cmd) = self.state.settings.midi_bindings.iter().find(|b| b.matches(&e)).map(|b| b.command.clone()) else { continue };
            let key = (e.control, e.channel, e.number);
            let before = self.ptz.held.insert(key, e.value).unwrap_or(0);
            let v = e.value as f32 / 127.0;
            let c = command(&cmd);
            match c.action.as_str() {
                // continuous: knobs and faders
                "master" => self.state.master_volume = v * 1.25,
                "volume" => {
                    let n: usize = c.get("n").and_then(|n| n.parse().ok()).unwrap_or(0);
                    if let Some(i) = n.checked_sub(1).and_then(|i| self.state.inputs.get_mut(i)) {
                        i.volume = v * 1.25;
                    }
                }
                "tbar" => self.on_tbar(v),
                // buttons: on press (note on, or a CC crossing the middle)
                _ => {
                    if e.value >= 64 && before < 64 {
                        self.apply_remote(c);
                    }
                }
            }
        }
    }

    pub(super) fn ptz_dock(&mut self, ui: &mut egui::Ui) {
        if self.ptz.speed <= 0.0 {
            self.ptz.speed = 0.5;
        }
        let n = self.state.settings.ptz.len();
        self.ptz.sel = self.ptz.sel.min(n.saturating_sub(1));
        let sel = self.ptz.sel;
        let pictures: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone())).collect();
        let link_error = self.state.settings.ptz.get(sel).and_then(|c| self.ptz.links.get(&Link::key_of(c))).and_then(|l| l.error.lock().unwrap().clone());
        let mut send: Vec<Vec<u8>> = vec![];
        let mut recall: Option<u8> = None;
        ui.horizontal_top(|ui| {
            // cameras
            icons::group(ui, "CAMERA PTZ", |ui| {
                ui.set_width(270.0);
                ui.horizontal_wrapped(|ui| {
                    for (i, c) in self.state.settings.ptz.iter().enumerate() {
                        let on = i == sel;
                        if ui.add(egui::Button::new(RichText::new(&c.name).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { PANEL })).clicked() {
                            self.ptz.sel = i;
                        }
                    }
                    if ui.button("+ Thêm").clicked() {
                        let k = self.state.settings.ptz.len() + 1;
                        self.state.settings.ptz.push(PtzCamera { name: format!("PTZ {k}"), ..Default::default() });
                        self.ptz.sel = k - 1;
                    }
                });
                let Some(cam) = self.state.settings.ptz.get_mut(sel) else {
                    ui.label(RichText::new("Thêm camera PTZ (Sony, PTZOptics, Avonic, Minrray, AVer… có VISCA qua mạng) rồi nhập IP của camera.").small().color(MUTED));
                    return;
                };
                egui::Grid::new("ptz-cfg").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label(RichText::new("Tên").small().color(MUTED));
                    ui.add(egui::TextEdit::singleline(&mut cam.name).desired_width(170.0));
                    ui.end_row();
                    ui.label(RichText::new("IP").small().color(MUTED));
                    ui.add(egui::TextEdit::singleline(&mut cam.host).hint_text("192.168.1.88").desired_width(170.0));
                    ui.end_row();
                    ui.label(RichText::new("Giao thức").small().color(MUTED));
                    let before = cam.protocol;
                    egui::ComboBox::from_id_salt("ptz-proto").selected_text(RichText::new(cam.protocol.label()).small()).width(170.0).show_ui(ui, |ui| {
                        for p in Protocol::ALL {
                            ui.selectable_value(&mut cam.protocol, p, p.label());
                        }
                    });
                    if cam.protocol != before && cam.port == before.default_port() {
                        cam.port = cam.protocol.default_port();
                    }
                    ui.end_row();
                    ui.label(RichText::new("Cổng").small().color(MUTED));
                    ui.add(egui::DragValue::new(&mut cam.port).range(1..=65535));
                    ui.end_row();
                    ui.label(RichText::new("Nguồn hình").small().color(MUTED));
                    let name = cam.input.and_then(|id| pictures.iter().find(|(p, _)| *p == id)).map(|(_, n)| n.clone()).unwrap_or_else(|| "— không —".into());
                    egui::ComboBox::from_id_salt("ptz-input").selected_text(RichText::new(super::truncate(&name, 20)).small()).width(170.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut cam.input, None, "— không —");
                        for (id, n) in &pictures {
                            ui.selectable_value(&mut cam.input, Some(*id), n);
                        }
                    });
                    ui.end_row();
                });
                if let Some(e) = &link_error {
                    ui.label(RichText::new(e).small().color(WARN));
                }
                if ui.small_button("Xoá camera này").clicked() {
                    self.state.settings.ptz.remove(sel);
                }
            });
            if sel >= self.state.settings.ptz.len() {
                return;
            }
            // pad
            icons::group(ui, "ĐIỀU KHIỂN", |ui| {
                ui.set_width(250.0);
                let mut held: Option<Move> = None;
                let mut zoom_held: Option<f32> = None;
                ui.horizontal_top(|ui| {
                    egui::Grid::new("ptz-pad").spacing([4.0, 4.0]).show(ui, |ui| {
                        let pad = [[Move::UpLeft, Move::Up, Move::UpRight], [Move::Left, Move::Stop, Move::Right], [Move::DownLeft, Move::Down, Move::DownRight]];
                        let arrows = [["\u{2196}", "\u{2191}", "\u{2197}"], ["\u{2190}", "\u{2302}", "\u{2192}"], ["\u{2199}", "\u{2193}", "\u{2198}"]];
                        for (r, row) in pad.iter().enumerate() {
                            for (c, m) in row.iter().enumerate() {
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(42.0, 38.0), Sense::click_and_drag());
                                let down = resp.is_pointer_button_down_on();
                                let fill = if down { ACCENT } else if resp.hovered() { super::PANEL2 } else { PANEL };
                                ui.painter().rect_filled(rect, 6.0, fill);
                                let center = *m == Move::Stop;
                                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, if center { "HOME" } else { arrows[r][c] }, egui::FontId::proportional(if center { 10.0 } else { 18.0 }), Color32::WHITE);
                                if center {
                                    if resp.clicked() {
                                        send.push(visca::home());
                                    }
                                } else if down {
                                    held = Some(*m);
                                }
                            }
                            ui.end_row();
                        }
                    });
                    ui.vertical(|ui| {
                        for (label, z) in [("ZOOM +", 1.0f32), ("ZOOM −", -1.0)] {
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(70.0, 38.0), Sense::click_and_drag());
                            let down = resp.is_pointer_button_down_on();
                            ui.painter().rect_filled(rect, 6.0, if down { ACCENT } else { PANEL });
                            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(12.0), Color32::WHITE);
                            if down {
                                zoom_held = Some(z);
                            }
                        }
                        if ui.add(egui::Button::new(RichText::new("Lấy nét tự động").small()).min_size(egui::vec2(70.0, 24.0))).clicked() {
                            send.push(visca::auto_focus(true));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tốc độ").small().color(MUTED));
                    ui.add(egui::Slider::new(&mut self.ptz.speed, 0.05..=1.0).show_value(false));
                });
                // press = move, release = stop
                if held != self.ptz.moving {
                    send.push(visca::pan_tilt(held.unwrap_or(Move::Stop), self.ptz.speed));
                    self.ptz.moving = held;
                }
                if zoom_held.is_some() != self.ptz.zooming {
                    send.push(visca::zoom(zoom_held.map(|z| z * self.ptz.speed.max(0.3)).unwrap_or(0.0)));
                    self.ptz.zooming = zoom_held.is_some();
                }
            });
            // presets
            icons::group(ui, "PRESET", |ui| {
                ui.set_width(250.0);
                let save = self.ptz.save_mode;
                let cam = &mut self.state.settings.ptz[sel];
                cam.presets.resize(8, String::new());
                egui::Grid::new("ptz-presets").spacing([4.0, 4.0]).show(ui, |ui| {
                    for p in 0..8u8 {
                        let name = &cam.presets[p as usize];
                        let text = if name.is_empty() { format!("{}", p + 1) } else { format!("{} {}", p + 1, super::truncate(name, 8)) };
                        let b = egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(if save { PGM } else { PANEL }).min_size(egui::vec2(56.0, 34.0));
                        if ui.add(b).on_hover_text(if save { "Lưu vị trí hiện tại vào preset này" } else { "Gọi preset (đưa nguồn vào Preview)" }).clicked() {
                            if save {
                                send.push(visca::save(p));
                            } else {
                                recall = Some(p);
                            }
                        }
                        if p % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.ptz.save_mode, "Chế độ lưu");
                    if save {
                        ui.label(RichText::new("bấm số để lưu").small().color(PGM));
                    }
                });
            });
            self.midi_group(ui);
        });
        for cmd in send {
            self.ptz_send(sel, cmd);
        }
        if let Some(p) = recall {
            self.ptz_recall(sel, p);
        }
    }

    fn midi_group(&mut self, ui: &mut egui::Ui) {
        icons::group(ui, "MIDI", |ui| {
            ui.set_width(330.0);
            if self.ptz.midi_ports.is_empty() {
                self.ptz.midi_ports = midi::ports();
            }
            ui.horizontal(|ui| {
                let s = &mut self.state.settings;
                let cur = if s.midi_device.is_empty() { "— tắt —".to_string() } else { s.midi_device.clone() };
                let before = s.midi_device.clone();
                egui::ComboBox::from_id_salt("midi-dev").selected_text(RichText::new(super::truncate(&cur, 26)).small()).width(220.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.midi_device, String::new(), "— tắt —");
                    for p in &self.ptz.midi_ports {
                        ui.selectable_value(&mut s.midi_device, p.clone(), p);
                    }
                });
                if s.midi_device != before {
                    self.ptz.midi_error = None;
                }
                if ui.small_button("↺").on_hover_text("Quét lại thiết bị MIDI").clicked() {
                    self.ptz.midi_ports = midi::ports();
                    self.ptz.midi_error = None;
                }
            });
            match (&self.ptz.midi, &self.ptz.midi_error) {
                (Some(_), _) => {
                    let last = self.ptz.last_event.map(|e| Binding { control: e.control, channel: e.channel, number: e.number, command: String::new() }.label()).unwrap_or_else(|| "chưa nhận".into());
                    ui.label(RichText::new(format!("● Đang nghe · vừa nhận: {last}")).small().color(PVW));
                }
                (None, Some(e)) => {
                    ui.label(RichText::new(e).small().color(WARN));
                }
                _ => {
                    ui.label(RichText::new("Cắm bàn MIDI (APC mini, nanoKONTROL, X-Touch…) rồi chọn ở trên.").small().color(MUTED));
                }
            }
            let inputs: Vec<(usize, String)> = self.state.inputs.iter().enumerate().map(|(i, x)| (i + 1, x.name.clone())).collect();
            let cmds = midi::commands(&inputs);
            ui.horizontal(|ui| {
                let label = |c: &str| cmds.iter().find(|(k, _)| k == c).map(|(_, l)| l.clone()).unwrap_or_else(|| c.to_string());
                match self.ptz.learn.clone() {
                    Some(c) => {
                        ui.label(RichText::new(format!("Chạm nút/núm cho: {}", label(&c))).small().strong().color(PGM));
                        if ui.small_button("Huỷ").clicked() {
                            self.ptz.learn = None;
                        }
                    }
                    None => {
                        ui.menu_button(RichText::new("+ Gán nút (học)").small(), |ui| {
                            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                                for (c, l) in &cmds {
                                    if ui.button(l).clicked() {
                                        self.ptz.learn = Some(c.clone());
                                        ui.close_menu();
                                    }
                                }
                            });
                        });
                    }
                }
            });
            let mut remove = None;
            egui::ScrollArea::vertical().id_salt("midi-binds").max_height(110.0).show(ui, |ui| {
                for (i, b) in self.state.settings.midi_bindings.iter().enumerate() {
                    let l = cmds.iter().find(|(k, _)| *k == b.command).map(|(_, l)| l.as_str()).unwrap_or(&b.command);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(b.label()).small().monospace());
                        ui.label(RichText::new(format!("→ {l}")).small());
                        if ui.small_button("xoá").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = remove {
                self.state.settings.midi_bindings.remove(i);
            }
        });
    }
}

fn preset_name(cam: &PtzCamera, p: u8) -> String {
    cam.presets.get(p as usize).map(|s| s.trim()).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| format!("Preset {}", p + 1))
}
