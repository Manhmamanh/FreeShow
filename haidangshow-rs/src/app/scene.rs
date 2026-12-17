//! "Bố cục": presenter beside the slides (split / wide), a column of guests, a guest grid.
//! The boxes glide from one layout to the next; the program keeps its own transitions inside
//! its box, so CUT/AUTO between slides still works while split.

use super::{App, ACCENT, BORDER, MUTED, PANEL2, TEXT};
use crate::gpu::now_secs;
use crate::layout::{scene_boxes, SceneDraw, SceneKind};
use eframe::egui::{self, Color32, RichText, Stroke};

/// most people a layout takes
pub(super) const MAX_PEOPLE: usize = 6;

fn c3(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

fn chip(ui: &mut egui::Ui, text: &str, on: bool, tip: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).size(13.0).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { PANEL2 }).corner_radius(12).min_size(egui::vec2(0.0, 28.0)).stroke(Stroke::new(1.0_f32, if on { ACCENT } else { BORDER })))
        .on_hover_text(tip)
        .clicked()
}

fn kind_tip(k: SceneKind) -> &'static str {
    match k {
        SceneKind::Full => "Chỉ hình Program, kín khung",
        SceneKind::Split => "Nội dung trình chiếu | diễn giả, mỗi bên một nửa",
        SceneKind::Wide => "Slide to 2/3, diễn giả 1/3 khung đứng",
        SceneKind::Sidebar => "Slide lớn + cột khách mời bên cạnh (tối đa 6)",
        SceneKind::Grid => "Chỉ khách mời, xếp lưới như hội thảo / talkshow",
    }
}

impl App {
    /// cameras / guests of the layout that exist and have a picture; in the side-by-side
    /// layouts the source already on Program is left out (it is the content)
    pub(super) fn scene_people(&self) -> Vec<u32> {
        let sc = &self.state.scene;
        sc.people
            .iter()
            .copied()
            .filter(|id| self.state.input(*id).is_some_and(|i| i.kind.has_picture()))
            .filter(|id| sc.kind == SceneKind::Grid || Some(*id) != self.state.program)
            .take(MAX_PEOPLE)
            .collect()
    }

    /// people shown in the layout right now (for audio-follow and the on-air marks)
    /// every source visible on Program now: the cut, both sides of a transition, PiPs, the scene layout
    pub(super) fn on_air_ids(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.state.program.into_iter().collect();
        if let Some(t) = &self.transition {
            v.extend([t.from, t.to]);
        }
        v.extend(self.state.active_pip_inputs());
        v.extend(self.scene_on_air());
        v.sort_unstable();
        v.dedup();
        v
    }

    pub(super) fn scene_on_air(&self) -> Vec<u32> {
        self.scene_anim.to.people.iter().map(|(id, _)| *id).collect()
    }

    /// move the boxes toward the chosen layout; None when the program is simply full frame
    pub(super) fn scene_plan(&mut self) -> Option<SceneDraw> {
        let people = self.scene_people();
        let sc = &self.state.scene;
        let s = &self.state.settings;
        let target = scene_boxes(sc.kind, &people, sc.people_left, (s.width, s.height));
        let now = now_secs();
        self.scene_anim.set(target, now, sc.duration.clamp(0.0, 3.0));
        if self.scene_anim.to.is_full() && !self.scene_anim.moving(now) {
            return None;
        }
        let k = s.height.max(16) as f32 / 1080.0;
        Some(SceneDraw { anim: self.scene_anim.clone(), background: c3(sc.background), border: sc.border * k, radius: sc.radius * k, border_color: c3(sc.border_color), people_shape: sc.people_shape })
    }

    /// name plates once the boxes have settled
    pub(super) fn scene_tags(&self) -> Vec<(String, [f32; 4])> {
        if !self.state.scene.names || self.scene_anim.moving(now_secs()) {
            return vec![];
        }
        self.scene_anim.to.people.iter().filter_map(|(id, r)| self.state.input(*id).map(|i| (i.name.clone(), *r))).collect()
    }

    /// switch layout; picks the first cameras / guests when nobody is chosen yet
    pub(super) fn set_scene(&mut self, kind: SceneKind) {
        self.state.scene.kind = kind;
        if kind != SceneKind::Full && self.scene_people().is_empty() {
            let program = self.state.program;
            let want = if kind == SceneKind::Split || kind == SceneKind::Wide { 1 } else { 4 };
            let picks: Vec<u32> = self
                .state
                .inputs
                .iter()
                .filter(|i| matches!(i.kind, crate::state::InputKind::Camera | crate::state::InputKind::Guest | crate::state::InputKind::Ndi | crate::state::InputKind::Stream))
                .filter(|i| kind == SceneKind::Grid || Some(i.id) != program)
                .map(|i| i.id)
                .take(want)
                .collect();
            if picks.is_empty() {
                self.toast("Chọn diễn giả / khách mời cho bố cục ở mục 🔲 PiP / Bố cục");
            }
            for id in picks {
                if !self.state.scene.people.contains(&id) {
                    self.state.scene.people.push(id);
                }
            }
        }
        if kind != SceneKind::Full {
            self.toast(format!("Bố cục: {}", kind.label()));
        }
    }

    /// the layout chips (used in the program toolbar menu and the dock)
    pub(super) fn scene_kind_chips(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for k in SceneKind::ALL {
                if chip(ui, k.label(), self.state.scene.kind == k, kind_tip(k)) {
                    self.set_scene(k);
                }
            }
        });
    }

    /// "Bố cục" section at the top of the PiP dock
    pub(super) fn scene_panel(&mut self, ui: &mut egui::Ui) {
        super::icons::section_title(ui, super::icons::Icon::Layers, "Bố cục khung hình", "diễn giả cạnh slide · khách mời · chuyển mượt");
        ui.add_space(4.0);
        super::icons::group(ui, "KIỂU BỐ CỤC", |ui| {
            ui.set_width(ui.available_width());
            self.scene_kind_chips(ui)
        });
        let candidates: Vec<(u32, String, bool)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone(), Some(i.id) == self.state.program)).collect();
        super::icons::group(ui, "NGƯỜI TRONG KHUNG (thứ tự = thứ tự bấm)", |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            if candidates.is_empty() {
                ui.label(RichText::new("chưa có camera / khách mời").color(MUTED));
            }
            for (id, name, on_program) in &candidates {
                let pos = self.state.scene.people.iter().position(|p| p == id);
                let mut on = pos.is_some();
                let label = match pos {
                    Some(n) => format!("{}. {name}", n + 1),
                    None => name.clone(),
                };
                let tip = if *on_program && self.state.scene.kind != SceneKind::Grid { "Nguồn này đang lên Program (làm nội dung) nên tạm không hiện ở ô người" } else { "Bật/tắt người này trong bố cục; thứ tự = thứ tự bấm" };
                if ui.checkbox(&mut on, label).on_hover_text(tip).changed() {
                    if on {
                        if self.state.scene.people.len() >= MAX_PEOPLE {
                            self.toast(format!("Tối đa {MAX_PEOPLE} người"));
                        } else {
                            self.state.scene.people.push(*id);
                        }
                    } else {
                        self.state.scene.people.retain(|p| p != id);
                    }
                }
            }
        });
        });
        let sc = &mut self.state.scene;
        super::icons::group(ui, "HIỂN THỊ", |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Người ở").color(MUTED));
            ui.selectable_value(&mut sc.people_left, true, "◀ Trái");
            ui.selectable_value(&mut sc.people_left, false, "Phải ▶");
            ui.separator();
            ui.label(RichText::new("Nền").color(MUTED));
            ui.color_edit_button_srgb(&mut sc.background);
            for (c, tip) in [([0x00, 0x3a, 0x70], "Xanh đậm"), ([0x0b, 0x12, 0x20], "Đen xanh"), ([0xf3, 0x70, 0x21], "Cam"), ([0xff, 0xff, 0xff], "Trắng")] {
                let b = egui::Button::new("").fill(Color32::from_rgb(c[0], c[1], c[2])).min_size(egui::vec2(18.0, 18.0)).stroke(Stroke::new(1.0_f32, BORDER));
                if ui.add(b).on_hover_text(tip).clicked() {
                    sc.background = c;
                }
            }
            ui.separator();
            ui.checkbox(&mut sc.names, "Tên dưới mỗi người");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Khung người").color(MUTED));
            shape_chips(ui, &mut sc.people_shape, false);
        });
        egui::Grid::new("scene-grid").num_columns(4).spacing(egui::vec2(8.0, 4.0)).show(ui, |ui| {
            ui.spacing_mut().slider_width = 120.0;
            ui.label(RichText::new("Bo góc").small().color(MUTED));
            ui.add(egui::Slider::new(&mut sc.radius, 0.0..=60.0).fixed_decimals(0));
            ui.label(RichText::new("Viền").small().color(MUTED));
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut sc.border, 0.0..=16.0).fixed_decimals(0));
                ui.color_edit_button_srgb(&mut sc.border_color);
            });
            ui.end_row();
            ui.label(RichText::new("Thời gian chuyển").small().color(MUTED));
            ui.add(egui::Slider::new(&mut sc.duration, 0.0..=2.0).step_by(0.1).suffix(" s"));
            ui.end_row();
        });
        });
        ui.label(RichText::new("Slide / tài liệu đang lên Program sẽ nằm trong ô nội dung; CUT/AUTO vẫn chuyển trang bình thường. Phím tắt: L đổi bố cục kế tiếp.").small().color(MUTED));
    }
}

/// quick outline buttons (PiP and people boxes); `portrait` offers the upright 9:16 box
pub(super) fn shape_chips(ui: &mut egui::Ui, shape: &mut crate::state::PipShape, portrait: bool) -> bool {
    let mut changed = false;
    for k in crate::state::PipShape::ALL {
        if k == crate::state::PipShape::Portrait && !portrait {
            continue;
        }
        let on = *shape == k;
        let b = egui::Button::new(RichText::new(format!("{} {}", k.icon(), k.label())).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { PANEL2 }).corner_radius(6);
        if ui.add(b).clicked() && !on {
            *shape = k;
            changed = true;
        }
    }
    changed
}
