//! MultiView: a second window (or a second screen) with Preview, Program and every source,
//! red / green tally borders, clock and REC / LIVE state.

use super::{fit, App, FULL_UV, MUTED, PGM, PVW};
use crate::state::TransitionKind;
use eframe::egui::{self, Color32, Sense, Stroke, StrokeKind};

/// a source in the grid: id, number, name, texture, (aspect, uv)
type Tile = (u32, usize, String, Option<egui::TextureId>, (f32, egui::Rect), Option<f32>);

const LINE: Color32 = Color32::from_rgb(0x2a, 0x36, 0x52);

impl App {
    pub(super) fn multiview_window(&mut self, ctx: &egui::Context) {
        if !self.multiview {
            return;
        }
        let pgm_tex = self.program_texture.map(|(t, _)| t);
        let out_aspect = self.state.settings.width as f32 / self.state.settings.height as f32;
        let on_air = self.on_air_ids();
        let preview = self.state.preview;
        let sources: Vec<Tile> = self
            .state
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, i)| i.kind.has_picture())
            .map(|(n, i)| (i.id, n + 1, i.name.clone(), self.textures.get(&i.id).map(|(t, _)| *t), self.picture_view(i.id), self.levels.get(&i.id).copied()))
            .collect();
        let pvw = preview.and_then(|id| sources.iter().find(|s| s.0 == id).cloned());
        let pgm_name = self.state.program.and_then(|id| self.state.input(id)).map(|i| i.name.clone()).unwrap_or_else(|| "ĐEN".into());
        let rec = self.recording.as_ref().map(|(r, _)| super::fmt_time(r.elapsed()));
        let live = self.golive.wanted();
        let clock = super::time_of_day();
        let master = self.master_level;
        let mut close = false;
        let mut pick: Option<(u32, bool)> = None;

        let builder = egui::ViewportBuilder::default().with_title("Haidangshow – MultiView").with_inner_size([1280.0, 760.0]).with_min_inner_size([640.0, 400.0]);
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("multiview"), builder, |ctx, _| {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::from_rgb(0x05, 0x08, 0x10)).inner_margin(8.0)).show(ctx, |ui| {
                let full = ui.max_rect();
                // status strip
                let strip = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), 26.0));
                let p = ui.painter();
                p.text(strip.left_center(), egui::Align2::LEFT_CENTER, "MULTIVIEW", egui::FontId::proportional(13.0), MUTED);
                p.text(strip.center(), egui::Align2::CENTER_CENTER, &clock, egui::FontId::monospace(20.0), Color32::WHITE);
                let mut x = strip.right();
                for (on, text) in [(live, "LIVE".to_string()), (rec.is_some(), rec.clone().map(|t| format!("REC {t}")).unwrap_or_else(|| "REC".into()))] {
                    let g = p.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
                    let r = egui::Rect::from_min_size(egui::pos2(x - g.size().x - 18.0, strip.top() + 2.0), egui::vec2(g.size().x + 14.0, 22.0));
                    p.rect_filled(r, 5.0, if on { PGM } else { LINE });
                    p.galley(r.min + egui::vec2(7.0, (22.0 - g.size().y) / 2.0), g, Color32::WHITE);
                    x = r.left() - 6.0;
                }

                // preview + program on top
                let gap = 8.0;
                let rest = egui::Rect::from_min_max(egui::pos2(full.left(), strip.bottom() + 6.0), full.max);
                let n = sources.len().max(1);
                let cols = if n <= 4 { n.max(2) } else if n <= 8 { 4 } else { 5 };
                let rows = n.div_ceil(cols);
                let top_h = (rest.height() * if rows > 1 { 0.56 } else { 0.66 }).min((rest.width() - gap) / 2.0 * 9.0 / 16.0 + 24.0);
                let half = (rest.width() - gap) / 2.0;
                let pv_rect = egui::Rect::from_min_size(rest.min, egui::vec2(half, top_h));
                let pg_rect = egui::Rect::from_min_size(rest.min + egui::vec2(half + gap, 0.0), egui::vec2(half, top_h));
                match &pvw {
                    Some((_, num, name, tex, view, level)) => cell(ui, pv_rect, *tex, *view, "PREVIEW", &format!("{num}. {name}"), PVW, true, *level),
                    None => cell(ui, pv_rect, None, (16.0 / 9.0, FULL_UV), "PREVIEW", "", PVW, true, None),
                };
                cell(ui, pg_rect, pgm_tex, (out_aspect, FULL_UV), "PROGRAM", &pgm_name, PGM, true, Some(master));

                // every source below
                let grid = egui::Rect::from_min_max(egui::pos2(rest.left(), pv_rect.bottom() + gap), rest.max);
                let cw = (grid.width() - gap * (cols - 1) as f32) / cols as f32;
                let ch = ((grid.height() - gap * (rows.max(1) - 1) as f32) / rows.max(1) as f32).min(cw * 9.0 / 16.0 + 24.0);
                for (k, (id, num, name, tex, view, level)) in sources.iter().enumerate() {
                    let (r, c) = (k / cols, k % cols);
                    let rect = egui::Rect::from_min_size(grid.min + egui::vec2(c as f32 * (cw + gap), r as f32 * (ch + gap)), egui::vec2(cw, ch));
                    let color = if on_air.contains(id) { PGM } else if preview == Some(*id) { PVW } else { LINE };
                    let tag = if on_air.contains(id) { "ON AIR" } else if preview == Some(*id) { "PVW" } else { "" };
                    let resp = cell(ui, rect, *tex, *view, tag, &format!("{num}. {name}"), color, false, *level);
                    if resp.double_clicked() {
                        pick = Some((*id, true));
                    } else if resp.clicked() {
                        pick = Some((*id, false));
                    }
                }
            });
            if ctx.input(|i| i.key_pressed(egui::Key::F)) {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                close = true;
            }
        });
        if let Some((id, cut)) = pick {
            self.set_preview(id);
            if cut {
                self.take(TransitionKind::Cut);
            }
        }
        if close {
            self.multiview = false;
        }
    }
}

/// one monitor: picture fitted in the box, a coloured border and a name bar
#[allow(clippy::too_many_arguments)]
fn cell(ui: &mut egui::Ui, rect: egui::Rect, tex: Option<egui::TextureId>, (aspect, uv): (f32, egui::Rect), tag: &str, name: &str, color: Color32, big: bool, level: Option<f32>) -> egui::Response {
    let resp = ui.interact(rect, ui.id().with(("mv", rect.min.x as i32, rect.min.y as i32)), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::BLACK);
    let bar_h = if big { 24.0 } else { 20.0 };
    let pic_area = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.bottom() - bar_h));
    if let Some(t) = tex {
        p.image(t, fit(pic_area, aspect), uv, Color32::WHITE);
    } else {
        p.text(pic_area.center(), egui::Align2::CENTER_CENTER, "—", egui::FontId::proportional(22.0), MUTED);
    }
    // audio meter on the right edge (sources with sound; the program shows the master)
    if let Some(peak) = level {
        meter(&p, egui::Rect::from_min_max(egui::pos2(pic_area.right() - if big { 12.0 } else { 9.0 }, pic_area.top() + 6.0), egui::pos2(pic_area.right() - 4.0, pic_area.bottom() - 6.0)), peak);
    }
    let bar = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - bar_h), rect.max);
    p.rect_filled(bar, 0.0, if color == super::PGM || color == super::PVW { color.gamma_multiply(0.85) } else { Color32::from_rgb(0x12, 0x1a, 0x2c) });
    let font = egui::FontId::proportional(if big { 14.0 } else { 12.0 });
    let mut x = bar.left() + 8.0;
    if !tag.is_empty() {
        let g = p.layout_no_wrap(tag.to_string(), egui::FontId::proportional(if big { 13.0 } else { 11.0 }), Color32::WHITE);
        let w = g.size().x;
        p.galley(egui::pos2(x, bar.center().y - g.size().y / 2.0), g, Color32::WHITE);
        x += w + 10.0;
    }
    let g = p.layout_no_wrap(name.to_string(), font, Color32::WHITE);
    p.with_clip_rect(bar.shrink(2.0)).galley(egui::pos2(x, bar.center().y - g.size().y / 2.0), g, Color32::WHITE);
    let width: f32 = if color == LINE { 1.0 } else if big { 3.0 } else { 4.0 };
    p.rect_stroke(rect, 4.0, Stroke::new(width, if resp.hovered() && color == LINE { MUTED } else { color }), StrokeKind::Inside);
    resp
}

/// vertical level meter: −60 dB at the bottom, 0 dB at the top; green, yellow above −18, red above −6
fn meter(p: &egui::Painter, r: egui::Rect, peak: f32) {
    p.rect_filled(r, 2.0, Color32::from_black_alpha(170));
    let db = crate::audio::to_db(peak).clamp(-60.0, 0.0);
    let frac = (db + 60.0) / 60.0;
    if frac <= 0.0 {
        return;
    }
    let inner = r.shrink(1.0);
    let at = |d: f32| inner.bottom() - inner.height() * ((d + 60.0) / 60.0);
    let top = inner.bottom() - inner.height() * frac;
    for (lo, hi, c) in [(-60.0, -18.0, Color32::from_rgb(0x2e, 0xcc, 0x71)), (-18.0, -6.0, Color32::from_rgb(0xf1, 0xc4, 0x0f)), (-6.0, 0.0, Color32::from_rgb(0xe7, 0x4c, 0x3c))] {
        let (y0, y1) = (at(hi).max(top), at(lo));
        if y0 < y1 {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(inner.left(), y0), egui::pos2(inner.right(), y1)), 0.0, c);
        }
    }
}
