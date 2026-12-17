//! Macros: a named list of steps (wait, then a LAN API command) run with Alt+1…9, from the deck /
//! Stream Deck (`action=macro`) or at a clock time (schedule).

use super::{App, ACCENT, MUTED, PANEL, PANEL2, PGM, PVW, WARN};
use crate::gpu::now_secs;
use crate::remote::Command;
use crate::state::{parse_clock, Macro, MacroStep, ScheduleItem};
use eframe::egui::{self, Color32, RichText};
use std::collections::VecDeque;

/// macros running at once (a macro may start another; this stops a loop)
const MAX_RUNS: usize = 8;

/// step kinds offered in the editor: action, label, default parameters, what the parameters mean
pub(super) const STEP_KINDS: &[(&str, &str, &str, &str)] = &[
    ("program", "Lên Program", "name=Camera&tr=auto", "name=tên nguồn (hoặc n=số thứ tự); tr=auto: chuyển cảnh, bỏ trống: CUT"),
    ("preview", "Đưa lên Preview", "name=Camera", "name=tên nguồn hoặc n=số thứ tự"),
    ("auto", "Chuyển cảnh AUTO", "", "chuyển Preview lên Program bằng kiểu đang chọn"),
    ("cut", "CUT", "", "chuyển ngay Preview lên Program"),
    ("transition", "Chọn kiểu chuyển cảnh", "kind=fade", "kind=cut|fade|wipe|slide|push|zoom|dip|iris|cube|sting"),
    ("show", "Hiện / ẩn lớp phủ", "item=lower&on=on", "item=logo|info|timer|score|lower|ticker|all; on=on|off|toggle"),
    ("lower", "Đổi tên khách", "name=Nguyễn Văn A&title=Khách mời", "name, title"),
    ("countdown", "Màn hình chờ", "op=on&minutes=5", "op=on|off|add; minutes=số phút hoặc until=19:30"),
    ("slate", "Slate khẩn cấp", "op=on", "op=on|off|toggle"),
    ("comment", "Bình luận", "op=next", "op=next|latest|hide|clear"),
    ("poll", "Bình chọn", "op=on", "op=on|off|close|reset"),
    ("draw", "Bốc thăm", "op=start", "op=start|hide"),
    ("rec", "Ghi hình", "op=on", "op=on|off|toggle"),
    ("live", "Livestream", "op=on", "op=on|off|toggle"),
    ("mute", "Tắt / mở tiếng nguồn", "name=Micro&op=on", "op=on: tắt tiếng, off: mở; name=tên nguồn"),
    ("timer", "Đồng hồ đếm", "op=start", "op=start|pause|reset"),
    ("layout", "Bố cục", "kind=split", "kind=off|split|sidebar|grid… (xem /api/state → layouts)"),
    ("ftb", "Màn đen (FTB)", "", "bật / tắt màn đen"),
    ("macro", "Chạy macro khác", "name=", "name=tên macro"),
];

pub(super) fn kind_label(action: &str) -> &str {
    STEP_KINDS.iter().find(|k| k.0 == action).map(|k| k.1).unwrap_or(action)
}

struct Run {
    name: String,
    steps: VecDeque<(f64, Command)>,
}

#[derive(Default)]
pub(super) struct Macros {
    runs: Vec<Run>,
    /// macro open in the editor
    pub(super) sel: usize,
    /// the minute the schedule was last looked at
    checked: Option<(i64, i64)>,
}

/// "Mở màn": a ready example
fn sample() -> Macro {
    Macro {
        name: "Mở màn".into(),
        steps: vec![
            MacroStep::new(0.0, "countdown", "op=off"),
            MacroStep::new(0.0, "program", "n=1&tr=auto"),
            MacroStep::new(1.5, "show", "item=lower&on=on"),
            MacroStep::new(6.0, "show", "item=lower&on=off"),
        ],
    }
}

impl App {
    pub(super) fn macro_running(&self, name: &str) -> bool {
        self.macros.runs.iter().any(|r| r.name == name)
    }

    /// start macro number `i` (0-based)
    pub(super) fn run_macro(&mut self, i: usize) {
        let Some(m) = self.state.macros.get(i).cloned() else { return };
        if self.macros.runs.len() >= MAX_RUNS {
            self.toast("Đang chạy quá nhiều macro cùng lúc");
            return;
        }
        let mut at = now_secs();
        let steps = m
            .steps
            .iter()
            .filter(|s| !s.action.trim().is_empty())
            .map(|s| {
                at += s.wait.max(0.0) as f64;
                (at, Command { action: s.action.trim().to_string(), params: s.param_pairs().into_iter().collect() })
            })
            .collect();
        self.macros.runs.push(Run { name: m.name.clone(), steps });
        self.toast(format!("Macro: {}", if m.name.trim().is_empty() { "(chưa đặt tên)" } else { m.name.trim() }));
    }

    pub(super) fn run_macro_named(&mut self, name: &str) -> bool {
        let n = name.trim().to_lowercase();
        match self.state.macros.iter().position(|m| m.name.trim().to_lowercase() == n) {
            Some(i) => {
                self.run_macro(i);
                true
            }
            None => {
                self.toast(format!("Không có macro \"{}\"", name.trim()));
                false
            }
        }
    }

    pub(super) fn stop_macros(&mut self) {
        self.macros.runs.clear();
    }

    /// every frame: due steps, scheduled macros
    pub(super) fn sync_macros(&mut self) {
        let now = now_secs();
        let mut due = vec![];
        for r in &mut self.macros.runs {
            while r.steps.front().is_some_and(|(t, _)| *t <= now) {
                if let Some((_, c)) = r.steps.pop_front() {
                    due.push(c);
                }
            }
        }
        self.macros.runs.retain(|r| !r.steps.is_empty());
        for c in due {
            self.apply_remote(c);
        }
        // the schedule, once a minute
        let t = crate::overlay::local_now();
        if self.macros.checked != Some((t.hour, t.min)) {
            self.macros.checked = Some((t.hour, t.min));
            let today = format!("{:04}-{:02}-{:02}", t.year, t.month, t.day);
            let mut start = vec![];
            for s in &mut self.state.schedule {
                if s.enabled && s.last_run != today && parse_clock(&s.time) == Some((t.hour as u32, t.min as u32)) {
                    s.last_run = today.clone();
                    if !s.daily {
                        s.enabled = false;
                    }
                    start.push(s.run.clone());
                }
            }
            for name in start {
                self.run_macro_named(&name);
            }
        }
    }

    /// action=macro&name=…|n=…&op=stop
    pub(super) fn macro_remote(&mut self, c: &Command) {
        if c.get("op") == Some("stop") {
            self.stop_macros();
        } else if let Some(n) = c.get("n").and_then(|n| n.parse::<usize>().ok()) {
            if let Some(i) = n.checked_sub(1) {
                self.run_macro(i);
            }
        } else if let Some(name) = c.get("name") {
            self.run_macro_named(name);
        }
    }

    pub(super) fn macros_json(&self) -> serde_json::Value {
        serde_json::json!(self.state.macros.iter().enumerate().map(|(i, m)| serde_json::json!({"n": i + 1, "name": m.name, "steps": m.steps.len(), "running": self.macro_running(&m.name)})).collect::<Vec<_>>())
    }

    // ------------------------------------------------------------ editor

    pub(super) fn desk_macros(&mut self, ui: &mut egui::Ui) {
        if self.state.macros.is_empty() {
            self.state.macros.push(sample());
        }
        self.macros.sel = self.macros.sel.min(self.state.macros.len() - 1);
        let mut run = None;
        ui.horizontal_top(|ui| {
            super::icons::group(ui, "MACRO — Alt/Option + 1…9 để chạy", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(250.0);
                    let mut remove = None;
                    for (i, m) in self.state.macros.iter().enumerate() {
                        let sel = self.macros.sel == i;
                        let running = self.macros.runs.iter().any(|r| r.name == m.name);
                        egui::Frame::new().fill(if sel { PANEL2 } else { PANEL }).stroke(egui::Stroke::new(1.0_f32, if running { PGM } else if sel { ACCENT } else { PANEL })).corner_radius(8).inner_margin(6).show(ui, |ui| {
                            ui.set_width(236.0);
                            ui.horizontal(|ui| {
                                let key = if i < 9 { format!("Alt {}", i + 1) } else { "     ".into() };
                                ui.label(RichText::new(key).small().color(MUTED));
                                let name = if m.name.trim().is_empty() { "(chưa đặt tên)" } else { m.name.trim() };
                                if ui.add(egui::Label::new(RichText::new(name).strong().color(Color32::WHITE)).truncate().sense(egui::Sense::click())).clicked() {
                                    self.macros.sel = i;
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("Xóa").clicked() {
                                        remove = Some(i);
                                    }
                                    if ui.add(egui::Button::new(RichText::new("Chạy").color(Color32::WHITE)).fill(if running { PGM } else { ACCENT }).small()).clicked() {
                                        run = Some(i);
                                    }
                                });
                            });
                            ui.label(RichText::new(format!("{} bước · {:.1} giây{}", m.steps.len(), m.length(), if running { " · đang chạy" } else { "" })).small().color(if running { PVW } else { MUTED }));
                        });
                        ui.add_space(3.0);
                    }
                    if let Some(i) = remove {
                        self.state.macros.remove(i);
                        if self.state.macros.is_empty() {
                            self.state.macros.push(Macro { name: "Macro 1".into(), steps: vec![] });
                        }
                        self.macros.sel = self.macros.sel.min(self.state.macros.len() - 1);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("+ Macro mới").clicked() {
                            let n = self.state.macros.len() + 1;
                            self.state.macros.push(Macro { name: format!("Macro {n}"), steps: vec![] });
                            self.macros.sel = self.state.macros.len() - 1;
                        }
                        if ui.button("Nhân bản").clicked() {
                            let mut m = self.state.macros[self.macros.sel].clone();
                            m.name = format!("{} (2)", m.name.trim());
                            self.state.macros.push(m);
                            self.macros.sel = self.state.macros.len() - 1;
                        }
                    });
                    if !self.macros.runs.is_empty() && ui.button("Dừng mọi macro đang chạy").clicked() {
                        self.stop_macros();
                    }
                });
            });
            super::icons::group(ui, "CÁC BƯỚC — chạy lần lượt từ trên xuống", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(640.0);
                    let names: Vec<String> = self.state.inputs.iter().map(|i| i.name.clone()).collect();
                    let m = &mut self.state.macros[self.macros.sel];
                    ui.horizontal(|ui| {
                        ui.label("Tên");
                        ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(260.0));
                    });
                    ui.add_space(4.0);
                    let mut action = None;
                    for (i, s) in m.steps.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}.", i + 1)).color(MUTED));
                            ui.label("chờ");
                            ui.add(egui::DragValue::new(&mut s.wait).range(0.0..=3600.0).speed(0.1).fixed_decimals(1).suffix(" s"));
                            egui::ComboBox::from_id_salt(("step-kind", i)).width(170.0).selected_text(kind_label(&s.action).to_string()).show_ui(ui, |ui| {
                                for (a, label, params, _) in STEP_KINDS {
                                    if ui.selectable_label(s.action == *a, *label).clicked() && s.action != *a {
                                        s.action = a.to_string();
                                        s.params = params.to_string();
                                    }
                                }
                            });
                            ui.add(egui::TextEdit::singleline(&mut s.params).desired_width(220.0).hint_text("tham số"));
                            // pick a source by name for the steps that take one
                            if matches!(s.action.as_str(), "program" | "preview" | "mute") && !names.is_empty() {
                                ui.menu_button("Nguồn", |ui| {
                                    for n in &names {
                                        if ui.button(n).clicked() {
                                            let mut kept: Vec<String> = s.params.split('&').filter(|kv| !kv.starts_with("name=") && !kv.starts_with("n=") && !kv.is_empty()).map(String::from).collect();
                                            kept.insert(0, format!("name={n}"));
                                            s.params = kept.join("&");
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            if ui.small_button("↑").clicked() {
                                action = Some((i, -1));
                            }
                            if ui.small_button("↓").clicked() {
                                action = Some((i, 1));
                            }
                            if ui.small_button("Xóa").clicked() {
                                action = Some((i, 0));
                            }
                        });
                        if let Some(k) = STEP_KINDS.iter().find(|k| k.0 == s.action) {
                            ui.label(RichText::new(format!("      {}", k.3)).small().color(MUTED));
                        }
                    }
                    match action {
                        Some((i, 0)) => {
                            m.steps.remove(i);
                        }
                        Some((i, d)) => {
                            let j = i as i32 + d;
                            if j >= 0 && (j as usize) < m.steps.len() {
                                m.steps.swap(i, j as usize);
                            }
                        }
                        None => {}
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.menu_button("+ Thêm bước", |ui| {
                            for (a, label, params, _) in STEP_KINDS {
                                if ui.button(*label).clicked() {
                                    m.steps.push(MacroStep::new(if m.steps.is_empty() { 0.0 } else { 1.0 }, a, params));
                                    ui.close_menu();
                                }
                            }
                        });
                        let n = self.macros.sel + 1;
                        ui.label(RichText::new(format!("Từ xa: /api/cmd?action=macro&n={n} (hoặc &name=…)")).small().color(MUTED));
                    });
                });
            });
        });
        if let Some(i) = run {
            self.run_macro(i);
        }
        ui.add_space(6.0);
        self.schedule_panel(ui);
    }

    fn schedule_panel(&mut self, ui: &mut egui::Ui) {
        super::icons::group(ui, "HẸN GIỜ — chạy macro đúng giờ (giờ của máy này)", |ui| {
            ui.vertical(|ui| {
                ui.set_width(900.0);
                let names: Vec<String> = self.state.macros.iter().map(|m| m.name.clone()).collect();
                let mut remove = None;
                let t = crate::overlay::local_now();
                ui.label(RichText::new(format!("Bây giờ: {:02}:{:02}", t.hour, t.min)).small().color(MUTED));
                for (i, s) in self.state.schedule.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.enabled, "");
                        ui.label("Lúc");
                        let ok = parse_clock(&s.time).is_some();
                        ui.add(egui::TextEdit::singleline(&mut s.time).desired_width(56.0).text_color(if ok { Color32::WHITE } else { WARN }));
                        ui.label("chạy");
                        egui::ComboBox::from_id_salt(("sched", i)).width(180.0).selected_text(if s.run.is_empty() { "chọn macro…".to_string() } else { s.run.clone() }).show_ui(ui, |ui| {
                            for n in &names {
                                ui.selectable_value(&mut s.run, n.clone(), n);
                            }
                        });
                        ui.checkbox(&mut s.daily, "Hằng ngày");
                        let note = if !ok {
                            "giờ chưa đúng (vd 19:30)".to_string()
                        } else if !names.contains(&s.run) {
                            "chưa chọn macro".to_string()
                        } else if !s.enabled && !s.last_run.is_empty() {
                            format!("đã chạy {}", s.last_run)
                        } else {
                            String::new()
                        };
                        ui.label(RichText::new(note).small().color(MUTED));
                        if ui.small_button("Xóa").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.state.schedule.remove(i);
                }
                if ui.button("+ Hẹn giờ").clicked() {
                    let run = names.get(self.macros.sel).cloned().unwrap_or_default();
                    self.state.schedule.push(ScheduleItem { run, ..Default::default() });
                }
                ui.label(RichText::new("App phải đang mở. Hẹn một lần sẽ tự tắt sau khi chạy; Hằng ngày chạy mỗi ngày một lần. Mẹo: macro \"Mở màn\" lúc 19:30, kèm Màn hình chờ đếm đến 19:30.").small().color(MUTED));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::state::{parse_clock, MacroStep};

    #[test]
    fn steps_and_clock_times_parse() {
        let s = MacroStep::new(1.0, "lower", "name=Nguyễn Văn A&title=Khách mời & bạn&&n");
        assert_eq!(s.param_pairs(), vec![("name".into(), "Nguyễn Văn A".into()), ("title".into(), "Khách mời".into()), ("bạn".into(), String::new()), ("n".into(), String::new())]);
        assert_eq!(parse_clock("19:30"), Some((19, 30)));
        assert_eq!(parse_clock(" 7h05 "), Some((7, 5)));
        assert_eq!(parse_clock("8"), Some((8, 0)));
        assert_eq!(parse_clock("24:00"), None);
        assert_eq!(parse_clock("abc"), None);
    }
}
