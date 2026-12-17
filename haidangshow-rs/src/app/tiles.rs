//! Source tiles, grouped by kind (camera & screens, presentation, video & pictures, guests,
//! sound). Every tile has the same height: page / loop / scroll controls sit on the picture.

use super::{fit, truncate, AddTab, App, Dock, ACCENT, BG, BORDER, MUTED, PANEL, PANEL2, PGM, PVW, TEXT, WARN};
use crate::state::{Input, InputKind, TransitionKind, PIP_SLOTS};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Group {
    Camera,
    Present,
    Media,
    Guest,
    Sound,
}

impl Group {
    pub(super) const ALL: [Group; 5] = [Group::Camera, Group::Present, Group::Media, Group::Guest, Group::Sound];

    pub(super) fn of(kind: InputKind) -> Group {
        match kind {
            InputKind::Camera | InputKind::Screen | InputKind::Window | InputKind::Ndi | InputKind::Stream => Group::Camera,
            InputKind::Document | InputKind::Web => Group::Present,
            InputKind::Video | InputKind::Image | InputKind::TestPattern | InputKind::Replay => Group::Media,
            InputKind::Guest => Group::Guest,
            InputKind::Microphone | InputKind::AudioFile => Group::Sound,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Group::Camera => "📷 Camera & màn hình",
            Group::Present => "📊 Trình chiếu",
            Group::Media => "🎬 Video & ảnh",
            Group::Guest => "👤 Khách mời",
            Group::Sound => "🎤 Âm thanh",
        }
    }

    fn add_tab(self) -> AddTab {
        match self {
            Group::Camera => AddTab::Camera,
            Group::Present => AddTab::Present,
            Group::Media => AddTab::File,
            Group::Guest => AddTab::Guest,
            Group::Sound => AddTab::Audio,
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// small round button drawn on the picture
fn on_picture(ui: &mut egui::Ui, rect: egui::Rect, text: &str, active: bool, tip: &str) -> bool {
    let b = egui::Button::new(RichText::new(text).size(12.0).color(Color32::WHITE)).fill(if active { ACCENT } else { Color32::from_black_alpha(170) }).corner_radius(5).stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(40)));
    ui.put(rect, b).on_hover_text(tip).clicked()
}

impl App {
    pub(super) fn tiles(&mut self, ui: &mut egui::Ui) {
        let tile_w = self.state.settings.tile_width.clamp(150.0, 420.0);
        let inputs = self.state.inputs.clone();
        let live = self.state.settings.live_thumbnails;
        if inputs.is_empty() {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.welcome(ui));
            return;
        }
        // filter chips + view switch
        let count = |g: Group| inputs.iter().filter(|i| Group::of(i.kind) == g).count();
        let one_row = self.state.settings.tiles_one_row;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if chip(ui, "⊞ Theo nhóm", !one_row) {
                self.state.settings.tiles_one_row = false;
            }
            if chip(ui, "➖ 1 hàng", one_row) {
                self.state.settings.tiles_one_row = true;
            }
            ui.add(egui::Separator::default().vertical().spacing(8.0));
            let all = self.live.group_filter.is_none();
            if chip(ui, &format!("Tất cả  {}", inputs.len()), all) {
                self.live.group_filter = None;
            }
            for g in Group::ALL {
                let n = count(g);
                if n == 0 {
                    continue;
                }
                let on = self.live.group_filter == Some(g.index());
                if chip(ui, &format!("{}  {}", g.label(), n), on) {
                    self.live.group_filter = if on { None } else { Some(g.index()) };
                }
            }
        });
        ui.add_space(2.0);
        if one_row {
            // every source on one strip, as big as the free height allows
            let shown: Vec<(usize, u32)> = inputs.iter().enumerate().filter(|(_, i)| self.live.group_filter.is_none_or(|f| f == Group::of(i.kind).index())).map(|(n, i)| (n, i.id)).collect();
            let room = ui.available_height() - 64.0;
            let w = (room * 16.0 / 9.0).clamp(150.0, tile_w.max(150.0) * 1.6);
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    for (index, id) in shown {
                        self.tile(ui, id, index, w, live);
                    }
                });
            });
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let per_row = ((ui.available_width() + 6.0) / (tile_w + 6.0)).floor().max(1.0) as usize;
            for g in Group::ALL {
                if self.live.group_filter.is_some_and(|f| f != g.index()) {
                    continue;
                }
                let members: Vec<&Input> = inputs.iter().filter(|i| Group::of(i.kind) == g).collect();
                if members.is_empty() {
                    continue;
                }
                let collapsed = self.live.collapsed.contains(&g.index());
                // group header: ▼ name (count) ───── + Thêm
                ui.horizontal(|ui| {
                    let head = ui.add(egui::Label::new(RichText::new(format!("{}  {}", if collapsed { "▶" } else { "▼" }, g.label())).strong().color(TEXT)).sense(Sense::click()));
                    ui.label(RichText::new(format!("{}", members.len())).small().color(Color32::WHITE).background_color(PANEL2));
                    let on_air = members.iter().any(|i| self.state.program == Some(i.id));
                    if on_air {
                        ui.label(RichText::new("● ON AIR").small().color(PGM));
                    }
                    if head.on_hover_text("Bấm để thu gọn / mở nhóm").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        if collapsed {
                            self.live.collapsed.remove(&g.index());
                        } else {
                            self.live.collapsed.insert(g.index());
                        }
                    }
                    let rest = ui.available_rect_before_wrap();
                    ui.painter().hline(rest.left() + 4.0..=rest.right() - 70.0, rest.center().y, Stroke::new(1.0_f32, BORDER));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+ Thêm").on_hover_text("Thêm nguồn vào nhóm này").clicked() {
                            self.open_add(g.add_tab());
                        }
                    });
                });
                if collapsed {
                    // a compact strip: number + name, click = preview
                    ui.horizontal_wrapped(|ui| {
                        for input in &members {
                            let index = inputs.iter().position(|i| i.id == input.id).unwrap_or(0);
                            let (fill, fg) = if self.state.program == Some(input.id) { (PGM, Color32::WHITE) } else if self.state.preview == Some(input.id) { (PVW, Color32::WHITE) } else { (PANEL2, TEXT) };
                            if ui.add(egui::Button::new(RichText::new(format!("{}  {}", index + 1, truncate(&input.name, 16))).color(fg)).fill(fill)).clicked() {
                                self.set_preview(input.id);
                            }
                        }
                    });
                } else {
                    for row in members.chunks(per_row) {
                        ui.horizontal_top(|ui| {
                            for input in row {
                                let index = inputs.iter().position(|i| i.id == input.id).unwrap_or(0);
                                self.tile(ui, input.id, index, tile_w, live);
                            }
                        });
                    }
                }
                ui.add_space(6.0);
            }
        });
    }

    fn tile(&mut self, ui: &mut egui::Ui, id: u32, index: usize, w: f32, live: bool) {
        let Some(input) = self.state.input(id).cloned() else { return };
        let is_pgm = self.state.program == Some(id);
        let is_pvw = self.state.preview == Some(id);
        let in_pip = self.state.active_pip_inputs().contains(&id);
        let bar_color = if is_pgm { PGM } else if is_pvw { PVW } else { PANEL2 };
        let h = w * 9.0 / 16.0;
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(if is_pgm || is_pvw { 2.0_f32 } else { 1.0 }, if is_pgm { PGM } else if is_pvw { PVW } else if in_pip { ACCENT } else { BORDER })).corner_radius(6).show(ui, |ui| {
            ui.set_width(w);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                // title bar
                egui::Frame::new().fill(bar_color).corner_radius(egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                    ui.set_width(w - 12.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}", index + 1)).strong().color(Color32::WHITE).background_color(if is_pgm || is_pvw { Color32::from_black_alpha(60) } else { BG }));
                        let room = ((w - 110.0) / 7.2).max(6.0) as usize;
                        ui.label(RichText::new(truncate(&input.name, room)).color(Color32::WHITE)).on_hover_text(format!("{} · {}\nChuột phải để đổi tên, FX, PiP, xoá…", input.name, input.kind.label()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if ui.small_button("×").on_hover_text("Xoá nguồn").clicked() {
                                self.remove_input(id);
                            }
                            if input.kind == InputKind::Guest && ui.small_button("QR").on_hover_text("Mã QR & link mời khách").clicked() {
                                self.open_add(AddTab::Guest);
                            }
                            if input.kind.has_picture() && ui.small_button(if input.fx.is_active() || input.fx.person.enabled { "FX*" } else { "FX" }).on_hover_text("Tách nền, chỉnh màu, LUT").clicked() {
                                self.fx_input = Some(id);
                                self.dock = Dock::Fx;
                            }
                            if self.iso.contains_key(&id) {
                                ui.label(RichText::new("REC").small().color(Color32::WHITE).background_color(PGM));
                            }
                        });
                    });
                });
                // picture
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, Color32::BLACK);
                let tex = if live { self.textures.get(&id).map(|(t, _)| *t) } else { None };
                match (tex, input.kind.has_picture()) {
                    (Some(t), true) => {
                        let (aspect, uv) = self.picture_view(id);
                        painter.image(t, fit(rect, aspect), uv, Color32::WHITE);
                    }
                    _ => {
                        let (icon, text) = match input.kind {
                            InputKind::Microphone => ("🎤", "Micro · luôn có tiếng".to_string()),
                            InputKind::AudioFile => (if self.playing.contains(&id) { "🔊" } else { "🎵" }, if self.playing.contains(&id) { "Đang phát".to_string() } else { "Đã dừng".to_string() }),
                            InputKind::Camera => ("📷", String::new()),
                            InputKind::Screen => ("🖥", String::new()),
                            InputKind::Document => ("📊", String::new()),
                            InputKind::Web => ("🌐", String::new()),
                            InputKind::Window => ("💻", String::new()),
                            InputKind::Ndi => ("📡", String::new()),
                            InputKind::Stream => ("📡", crate::netstream::protocol(&input.source).unwrap_or("").to_string()),
                            InputKind::Guest => ("👤", String::new()),
                            _ => ("🎬", String::new()),
                        };
                        painter.text(rect.center() - egui::vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(26.0), MUTED);
                        if !text.is_empty() {
                            painter.text(rect.center() + egui::vec2(0.0, 18.0), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(11.0), MUTED);
                        }
                        // sound level under the icon
                        if !input.kind.has_picture() {
                            let lv = crate::audio::to_db(self.levels.get(&id).copied().unwrap_or(0.0));
                            let frac = ((lv + 60.0) / 60.0).clamp(0.0, 1.0);
                            let bar = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0, rect.bottom() - 12.0), egui::vec2(w - 24.0, 4.0));
                            painter.rect_filled(bar, 2.0, BG);
                            painter.rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * frac, 4.0)), 2.0, if lv > -6.0 { PGM } else { PVW });
                        }
                    }
                }
                if let Some((text, color)) = self.running.get(&id).and_then(|r| r.status()) {
                    let pos = rect.left_top() + egui::vec2(5.0, 5.0);
                    let galley = painter.layout(text.clone(), egui::FontId::proportional(10.0), color, w - 14.0);
                    painter.rect_filled(egui::Rect::from_min_size(pos, galley.size()).expand(3.0), 3.0, Color32::from_black_alpha(190));
                    painter.galley(pos, galley, color);
                    if input.kind == InputKind::Guest && color != PVW {
                        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "👤", egui::FontId::proportional(22.0), MUTED);
                    }
                }
                if let Some(err) = self.running.get(&id).and_then(|r| r.error.clone()) {
                    // whole message, wrapped, on a dark band at the bottom of the picture
                    let galley = painter.layout(err.clone(), egui::FontId::proportional(10.5), WARN, w - 12.0);
                    let band = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - galley.size().y - 8.0), rect.right_bottom());
                    painter.rect_filled(band, 0.0, Color32::from_black_alpha(200));
                    painter.galley(band.min + egui::vec2(6.0, 4.0), galley, WARN);
                    if input.kind == InputKind::Camera && err.contains("Cài đặt hệ thống") && cfg!(target_os = "macos") {
                        let r = egui::Rect::from_min_size(rect.left_top() + egui::vec2(6.0, 6.0), egui::vec2(132.0, 22.0));
                        if on_picture(ui, r, "🔓 Mở quyền Camera", true, "Mở Cài đặt hệ thống → Quyền riêng tư → Camera, bật Haidangshow Mixer") {
                            crate::macos::open_camera_privacy();
                        }
                    }
                }
                if is_pgm || is_pvw {
                    let tag = if is_pgm { ("PGM", PGM) } else { ("PVW", PVW) };
                    let g = painter.layout_no_wrap(tag.0.into(), egui::FontId::proportional(10.0), Color32::WHITE);
                    let pos = rect.right_top() + egui::vec2(-g.size().x - 8.0, 5.0);
                    painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(2.5), 3.0, tag.1);
                    painter.galley(pos, g, Color32::WHITE);
                }
                if resp.clicked() {
                    self.set_preview(id);
                }
                if resp.double_clicked() && input.kind.has_picture() {
                    self.set_preview(id);
                    self.take(self.state.transition);
                }
                resp.context_menu(|ui| self.tile_menu(ui, &input));

                // controls laid on the picture (keep every tile the same height)
                let b = egui::vec2(24.0, 20.0);
                let bl = rect.left_bottom() + egui::vec2(5.0, -5.0 - b.y);
                if input.kind == InputKind::Document {
                    if on_picture(ui, egui::Rect::from_min_size(bl, b), "◀", false, "Trang trước (←)") {
                        self.turn_page(id, -1);
                    }
                    if on_picture(ui, egui::Rect::from_min_size(bl + egui::vec2(b.x + 3.0, 0.0), b), "▶", false, "Trang sau (→)") {
                        self.turn_page(id, 1);
                    }
                    if let Some(d) = self.running.get(&id).and_then(|r| r.doc.as_ref()) {
                        if d.page_count() > 0 {
                            let t = format!("{}/{}", input.page.min(d.page_count() as u32 - 1) + 1, d.page_count());
                            let galley = painter.layout_no_wrap(t, egui::FontId::proportional(11.0), Color32::WHITE);
                            let pos = rect.right_bottom() - galley.size() - egui::vec2(7.0, 8.0);
                            painter.rect_filled(egui::Rect::from_min_size(pos, galley.size()).expand(3.0), 3.0, Color32::from_black_alpha(190));
                            painter.galley(pos, galley, Color32::WHITE);
                        }
                    }
                }
                if let Some(page) = self.running.get(&id).and_then(|r| r.web.as_ref()) {
                    let x = rect.right() - 5.0 - 3.0 * (b.x + 3.0);
                    let y = rect.bottom() - 5.0 - b.y;
                    if on_picture(ui, egui::Rect::from_min_size(egui::pos2(x, y), b), "⟳", false, "Tải lại trang") {
                        page.reload();
                    }
                    if on_picture(ui, egui::Rect::from_min_size(egui::pos2(x + b.x + 3.0, y), b), "▲", false, "Cuộn lên") {
                        page.scroll(-400.0);
                    }
                    if on_picture(ui, egui::Rect::from_min_size(egui::pos2(x + 2.0 * (b.x + 3.0), y), b), "▼", false, "Cuộn xuống") {
                        page.scroll(400.0);
                    }
                }
                if matches!(input.kind, InputKind::Video | InputKind::AudioFile) {
                    let lw = egui::vec2(44.0, 20.0);
                    if on_picture(ui, egui::Rect::from_min_size(bl, lw), "🔁 Lặp", input.loop_video, "Phát lặp lại") {
                        if let Some(i) = self.state.input_mut(id) {
                            i.loop_video = !i.loop_video;
                        }
                    }
                }

                // one row of buttons, same height for every tile
                ui.allocate_ui_with_layout(egui::vec2(w, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_height(26.0);
                    ui.add_space(4.0);
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if input.kind.has_picture() {
                        if w >= 190.0 {
                            for slot in 0..PIP_SLOTS {
                                let state = self.state.pips[slot].as_ref().filter(|p| p.input_id == id).map(|p| p.enabled);
                                let fill = match state {
                                    Some(true) => PGM,
                                    Some(false) => PANEL2,
                                    None => BG,
                                };
                                if ui.add(egui::Button::new(RichText::new(format!("{}", slot + 1)).small()).fill(fill).min_size(egui::vec2(18.0, 18.0))).on_hover_text(format!("Hình trong hình (PiP) {}", slot + 1)).clicked() {
                                    self.state.toggle_pip_slot(slot, id);
                                }
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(4.0);
                            if ui.add(egui::Button::new(RichText::new("CUT").small().strong()).min_size(egui::vec2(0.0, 18.0))).on_hover_text("Cắt thẳng lên Program").clicked() {
                                self.set_preview(id);
                                self.take(TransitionKind::Cut);
                            }
                            if ui.add(egui::Button::new(RichText::new("GO").small().strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(0.0, 18.0))).on_hover_text("Chuyển cảnh lên Program").clicked() {
                                self.set_preview(id);
                                self.take(self.state.transition);
                            }
                        });
                    } else if input.kind == InputKind::AudioFile {
                        let playing = self.playing.contains(&id);
                        if ui.add(egui::Button::new(RichText::new(if playing { "⏸ Dừng" } else { "▶ Phát" }).small().strong().color(Color32::WHITE)).fill(if playing { PGM } else { ACCENT }).min_size(egui::vec2(0.0, 18.0))).clicked() {
                            self.toggle_play(id);
                        }
                    } else {
                        let muted = input.muted;
                        if ui.add(egui::Button::new(RichText::new(if muted { "🔇 Đang tắt" } else { "🔈 Bật" }).small()).fill(if muted { PGM } else { PANEL2 }).min_size(egui::vec2(0.0, 18.0))).on_hover_text("Bật / tắt tiếng").clicked() {
                            if let Some(i) = self.state.input_mut(id) {
                                i.muted = !muted;
                            }
                        }
                    }
                });
            });
        });
    }

    /// first start: big buttons for each kind of source
    pub(super) fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Bắt đầu: thêm nguồn hình / tiếng").size(18.0).strong().color(Color32::WHITE));
            ui.label(RichText::new("Hoặc kéo-thả file (video, ảnh, nhạc, PowerPoint, Excel, PDF…) vào cửa sổ này").color(MUTED));
            ui.add_space(10.0);
        });
        let items = [
            (AddTab::Camera, "📷", "Camera", "Webcam, capture card"),
            (AddTab::Present, "📊", "Thuyết trình", "PowerPoint, PDF, web"),
            (AddTab::Guest, "👤", "Khách mời", "Link / mã QR"),
            (AddTab::File, "🎬", "Video / ảnh", "MP4, MOV, PNG…"),
            (AddTab::Audio, "🎤", "Âm thanh", "Micro, nhạc"),
            (AddTab::NdiScreen, "📡", "NDI / màn hình", "Cửa sổ, NDI"),
        ];
        let card = egui::vec2(150.0, 96.0);
        let per_row = ((ui.available_width() + 8.0) / (card.x + 8.0)).floor().clamp(1.0, 6.0) as usize;
        let total_w = per_row as f32 * (card.x + 8.0) - 8.0;
        for row in items.chunks(per_row) {
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - total_w) / 2.0).max(0.0));
                for (tab, icon, title, hint) in row {
                    let (rect, resp) = ui.allocate_exact_size(card, Sense::click());
                    let hovered = resp.hovered();
                    let painter = ui.painter_at(rect);
                    painter.rect(rect, 8.0, if hovered { PANEL2 } else { PANEL }, Stroke::new(1.0_f32, if hovered { ACCENT } else { BORDER }), StrokeKind::Inside);
                    painter.text(rect.center_top() + egui::vec2(0.0, 28.0), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(26.0), Color32::WHITE);
                    painter.text(rect.center_top() + egui::vec2(0.0, 60.0), egui::Align2::CENTER_CENTER, *title, egui::FontId::proportional(14.0), Color32::WHITE);
                    painter.text(rect.center_top() + egui::vec2(0.0, 79.0), egui::Align2::CENTER_CENTER, *hint, egui::FontId::proportional(11.0), MUTED);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.open_add(*tab);
                    }
                }
            });
            ui.add_space(8.0);
        }
    }

}

/// filter chip; true when clicked
fn chip(ui: &mut egui::Ui, text: &str, on: bool) -> bool {
    ui.add(egui::Button::new(RichText::new(text).size(12.5).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { PANEL2 }).corner_radius(12).stroke(Stroke::new(1.0_f32, if on { ACCENT } else { BORDER })))
        .clicked()
}
