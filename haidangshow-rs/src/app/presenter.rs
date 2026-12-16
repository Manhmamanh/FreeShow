//! Presenter mode: the speaker runs the show alone from the projector screen (touch display,
//! interactive TV, or a mouse on the second screen): next / previous slide, take a source live,
//! change the layout, highlight and circle on the picture. The bar is window UI only, so it never
//! shows in the recording, the livestream or NDI; it appears when the pointer nears the bottom edge.

use super::{App, ACCENT, BORDER, MUTED, PGM, TEXT};
use crate::layout::SceneKind;
use crate::overlay::Tool;
use eframe::egui::{self, Color32, RichText, Stroke};

/// bottom band (points) that wakes the bar
const WAKE: f32 = 110.0;

fn big(ui: &mut egui::Ui, text: &str, on: bool, tip: &str) -> egui::Response {
    let b = egui::Button::new(RichText::new(text).size(17.0).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { Color32::from_rgba_unmultiplied(0x1a, 0x26, 0x3e, 235) }).corner_radius(10).min_size(egui::vec2(46.0, 44.0)).stroke(Stroke::new(1.0_f32, if on { ACCENT } else { BORDER }));
    ui.add(b).on_hover_text(tip)
}

impl App {
    /// one tap: this source goes on air with the chosen transition
    pub(super) fn take_now(&mut self, id: u32) {
        if self.state.program == Some(id) {
            return;
        }
        self.set_preview(id);
        self.take(self.state.transition);
    }

    pub(super) fn presenter_bar(&mut self, ctx: &egui::Context) {
        if !self.state.settings.presenter_bar {
            return;
        }
        let screen = ctx.screen_rect();
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let near = pointer.is_some_and(|p| p.y > screen.bottom() - WAKE && screen.contains(p));
        let id = egui::Id::new("presenter-bar");
        // stays while the pointer is on it or a menu of it is open
        let keep = ctx.memory(|m| m.data.get_temp::<bool>(id).unwrap_or(false)) || ctx.memory(|m| m.any_popup_open());
        let shown = near || (keep && pointer.is_some());
        let alpha = ctx.animate_bool_with_time(id.with("fade"), shown, 0.18);
        if alpha <= 0.01 {
            return;
        }
        let res = egui::Area::new(id).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -14.0)).show(ctx, |ui| {
            ui.set_opacity(alpha);
            egui::Frame::new().fill(Color32::from_rgba_unmultiplied(0x0b, 0x12, 0x20, 225)).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(14).inner_margin(8).show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                // wraps onto a second row on a narrow screen
                ui.set_max_width((screen.width() - 40.0).max(300.0));
                ui.horizontal_wrapped(|ui| {
                    // slides
                    if big(ui, "◀", false, "Trang / slide trước (← hoặc bút trình chiếu)").clicked() {
                        self.page_on_air(-1);
                    }
                    if big(ui, "▶", false, "Trang / slide sau (→ hoặc bút trình chiếu)").clicked() {
                        self.page_on_air(1);
                    }
                    ui.separator();
                    // sources: one tap = on air
                    let sources: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).take(8).map(|i| (i.id, i.name.clone())).collect();
                    for (id, name) in sources {
                        let on = self.state.program == Some(id);
                        let label: String = name.chars().take(14).collect();
                        let b = egui::Button::new(RichText::new(label).size(14.0).color(Color32::WHITE)).fill(if on { PGM } else { Color32::from_rgba_unmultiplied(0x1a, 0x26, 0x3e, 235) }).corner_radius(10).min_size(egui::vec2(0.0, 44.0));
                        if ui.add(b).on_hover_text("Chạm để đưa lên màn hình (có hiệu ứng chuyển cảnh)").clicked() {
                            self.take_now(id);
                        }
                    }
                    ui.separator();
                    // layout
                    let kind = self.state.scene.kind;
                    ui.menu_button(RichText::new(format!("⊞ {}", kind.label())).size(15.0).color(if kind == SceneKind::Full { TEXT } else { Color32::WHITE }), |ui| {
                        for k in SceneKind::ALL {
                            if ui.selectable_label(self.state.scene.kind == k, RichText::new(k.label()).size(15.0)).clicked() {
                                self.set_scene(k);
                                ui.close_menu();
                            }
                        }
                    });
                    ui.separator();
                    // drawing
                    for t in [Tool::Pen, Tool::Highlighter, Tool::Circle, Tool::Arrow, Tool::Laser, Tool::Eraser] {
                        let on = self.live.ink.tool == t;
                        if big(ui, t.icon(), on, &format!("{} — {}", t.label(), t.hint())).clicked() {
                            self.live.ink.tool = if on { Tool::Off } else { t };
                            if !self.live.ink.tool.shows_cursor() {
                                self.live.ink.cursor = None;
                            }
                        }
                    }
                    if big(ui, "↺", false, "Hoàn tác nét cuối").clicked() {
                        self.live.ink.strokes.pop();
                    }
                    if big(ui, "🗑", false, "Xoá hết nét vẽ").clicked() {
                        self.live.ink.strokes.clear();
                    }
                    if self.live.ink.tool != Tool::Off && big(ui, "✋", false, "Thôi vẽ (Esc)").clicked() {
                        self.live.ink.tool = Tool::Off;
                        self.live.ink.cursor = None;
                    }
                });
                ui.label(RichText::new("Thanh diễn giả · chỉ hiện trên màn chiếu, không vào bản ghi / livestream · đưa chuột xuống cạnh dưới để gọi").size(10.5).color(MUTED));
            });
        });
        let hovered = pointer.is_some_and(|p| res.response.rect.expand(16.0).contains(p));
        ctx.memory_mut(|m| m.data.insert_temp(id, hovered));
    }
}
