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

    /// "Bố cục" column of the PiP dock: one labelled row per setting, chips wrap inside their row
    pub(super) fn scene_panel(&mut self, ui: &mut egui::Ui) {
        super::icons::section_title(ui, super::icons::Icon::Layers, "Bố cục khung hình", "");
        ui.label(RichText::new("Diễn giả cạnh slide, cột / lưới khách mời, chuyển mượt · phím L: bố cục kế tiếp").small().color(MUTED));
        ui.add_space(6.0);
        form_row(ui, "Kiểu", |ui| {
            for k in SceneKind::ALL {
                if chip(ui, k.label(), self.state.scene.kind == k, kind_tip(k)) {
                    self.set_scene(k);
                }
            }
        });
        let candidates: Vec<(u32, String, bool)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone(), Some(i.id) == self.state.program)).collect();
        form_row(ui, "Người", |ui| {
            if candidates.is_empty() {
                ui.label(RichText::new("chưa có camera / khách mời").color(MUTED));
            }
            for (id, name, on_program) in &candidates {
                let pos = self.state.scene.people.iter().position(|p| p == id);
                let label = match pos {
                    Some(n) => format!("{}. {}", n + 1, super::truncate(name, 22)),
                    None => super::truncate(name, 22),
                };
                let tip = if *on_program && self.state.scene.kind != SceneKind::Grid {
                    format!("{name}\nĐang lên Program (làm nội dung) nên tạm không hiện ở ô người")
                } else {
                    format!("{name}\nBấm để thêm / bỏ khỏi bố cục; số = thứ tự xếp (theo thứ tự bấm)")
                };
                if chip(ui, &label, pos.is_some(), &tip) {
                    if pos.is_some() {
                        self.state.scene.people.retain(|p| p != id);
                    } else if self.state.scene.people.len() >= MAX_PEOPLE {
                        self.toast(format!("Tối đa {MAX_PEOPLE} người"));
                    } else {
                        self.state.scene.people.push(*id);
                    }
                }
            }
        });
        let sc = &mut self.state.scene;
        form_row(ui, "Người ở", |ui| {
            ui.selectable_value(&mut sc.people_left, true, "◀ Trái");
            ui.selectable_value(&mut sc.people_left, false, "Phải ▶");
            ui.add_space(10.0);
            ui.checkbox(&mut sc.names, "Tên dưới mỗi người");
        });
        form_row(ui, "Màu nền", |ui| {
            ui.color_edit_button_srgb(&mut sc.background);
            for (c, tip) in [([0x00, 0x3a, 0x70], "Xanh đậm"), ([0x0b, 0x12, 0x20], "Đen xanh"), ([0xf3, 0x70, 0x21], "Cam"), ([0xff, 0xff, 0xff], "Trắng")] {
                let picked = sc.background == c;
                let b = egui::Button::new("").fill(Color32::from_rgb(c[0], c[1], c[2])).min_size(egui::vec2(22.0, 22.0)).corner_radius(6).stroke(Stroke::new(if picked { 2.0_f32 } else { 1.0 }, if picked { ACCENT } else { BORDER }));
                if ui.add(b).on_hover_text(tip).clicked() {
                    sc.background = c;
                }
            }
        });
        form_row(ui, "Khung người", |ui| {
            shape_chips(ui, &mut sc.people_shape, false);
        });
        // two sliders with their value boxes, the "Viền" tag and the colour button share one row
        let slider_w = ((ui.available_width() - FORM_LABEL - 230.0) / 2.0).clamp(70.0, 150.0);
        form_row(ui, "Bo góc", |ui| {
            ui.spacing_mut().slider_width = slider_w;
            ui.add(egui::Slider::new(&mut sc.radius, 0.0..=60.0).fixed_decimals(0));
            ui.add_space(8.0);
            ui.label(RichText::new("Viền").small().color(MUTED));
            ui.add(egui::Slider::new(&mut sc.border, 0.0..=16.0).fixed_decimals(0));
            ui.color_edit_button_srgb(&mut sc.border_color);
        });
        form_row(ui, "Chuyển cảnh", |ui| {
            ui.spacing_mut().slider_width = slider_w;
            ui.add(egui::Slider::new(&mut sc.duration, 0.0..=2.0).step_by(0.1).suffix(" s"));
        });
        ui.add_space(2.0);
        ui.label(RichText::new("Slide / tài liệu đang lên Program nằm trong ô nội dung; CUT/AUTO vẫn chuyển trang bình thường.").small().color(MUTED));
    }
}

/// width of the label column of [`form_row`]
pub(super) const FORM_LABEL: f32 = 86.0;

/// a labelled row: muted label in a fixed column, the controls wrap inside the rest of the width
pub(super) fn form_row(ui: &mut egui::Ui, label: &str, body: impl FnOnce(&mut egui::Ui)) {
    form_row_w(ui, label, FORM_LABEL, body);
}

/// [`form_row`] with a label column `label_w` wide
pub(super) fn form_row_w(ui: &mut egui::Ui, label: &str, label_w: f32, body: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(label_w, ui.spacing().interact_size.y.max(28.0)), egui::Sense::hover());
        ui.painter().with_clip_rect(r).text(r.left_center(), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(12.5), MUTED);
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                body(ui)
            });
        });
    });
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
