//! The "Tên khách / tiêu đề" card: the gallery of built-in title designs (live thumbnails with the
//! guest's own name), and titles built on the user's files — a transparent PNG frame, a video with
//! an alpha channel, or an HTML template (CasparCG / SPX) — plus the layers those files play on.

use super::icons::Icon;
use super::live::{color_button, detail};
use super::{App, ACCENT, BORDER, MUTED, PANEL2, WARN};
use crate::overlay::{self, LowerThird, TitleDesign};
use crate::titlemedia::{self, Clip, Template, TemplateInfo, CLIP_ID, HTML_ID};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind};
use std::time::{Duration, Instant};

/// thumbnails are drawn on a picture this size, then cropped around the graphic
const THUMB_W: u32 = 768;
const THUMB_H: u32 = 432;

#[derive(Default)]
pub(super) struct Titles {
    clip: Option<Clip>,
    clip_error: Option<String>,
    pub(super) template: Option<Template>,
    /// the template file's own description of its fields (path it was read from)
    pub(super) info: Option<(String, TemplateInfo)>,
    thumbs: Vec<(TitleDesign, Option<egui::TextureHandle>)>,
    /// the lower third the thumbnails show, and when they were drawn
    thumbs_of: Option<LowerThird>,
    thumbs_at: Option<Instant>,
}

/// what the card asks for once it is drawn
enum Act {
    Next,
    Reload,
    Custom(String),
}

/// the lower third as the thumbnails show it (on, design-independent)
fn thumb_key(l: &LowerThird) -> LowerThird {
    LowerThird { enabled: true, design: TitleDesign::Classic, media: String::new(), fields: Vec::new(), ..l.clone() }
}

/// "Chọn…" file row for the title's own files
fn pick_row(ui: &mut egui::Ui, hint: &str, path: &mut String, what: &str, exts: &[&str]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        #[cfg(target_os = "macos")]
        if ui.button("📁 Chọn…").clicked() {
            if let Some(f) = rfd::FileDialog::new().add_filter(what, exts).pick_file() {
                *path = f.to_string_lossy().to_string();
                changed = true;
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (what, exts);
        changed |= ui.add(egui::TextEdit::singleline(path).hint_text(hint).desired_width(f32::INFINITY)).changed();
    });
    if !path.trim().is_empty() && !std::path::Path::new(path.trim()).is_file() {
        ui.label(RichText::new("Không thấy file").small().color(WARN));
    }
    changed
}

fn percent(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).small().color(MUTED));
        ui.add(egui::Slider::new(v, range).suffix(" %").fixed_decimals(0));
    });
}

impl App {
    /// the alpha video and the HTML template follow the lower third (called every frame)
    pub(super) fn sync_titles(&mut self, w: u32, h: u32) {
        let l = &self.state.overlays.lower;
        let t = &mut self.live.titles;
        let media = l.media.trim().to_string();

        // video with an alpha channel: plays from the start every time the title comes on
        let want = (l.enabled && l.design == TitleDesign::Video && !media.is_empty()).then(|| (media.clone(), l.media_loop, w, h));
        match (&t.clip, want) {
            (Some(c), Some(k)) if c.key == k => {}
            (_, Some(k)) => {
                t.clip = None;
                match Clip::start(&k.0, k.1, w, h) {
                    Ok(c) => {
                        self.shared.sources.lock().unwrap().insert(CLIP_ID, c.source.clone());
                        t.clip = Some(c);
                        t.clip_error = None;
                    }
                    Err(e) => {
                        self.shared.sources.lock().unwrap().remove(&CLIP_ID);
                        t.clip_error = Some(e);
                    }
                }
            }
            (Some(_), None) => {
                self.shared.sources.lock().unwrap().remove(&CLIP_ID);
                t.clip = None;
            }
            (None, None) => {}
        }

        // HTML template: kept loaded while chosen so it plays at once
        let want = (l.design == TitleDesign::Html && !media.is_empty() && std::path::Path::new(&media).is_file()).then(|| (media.clone(), w, h));
        match (&t.template, want) {
            (Some(p), Some(k)) if p.key == k => {}
            (_, Some(k)) => {
                let p = Template::open(&k.0, w, h);
                self.shared.sources.lock().unwrap().insert(HTML_ID, p.page.source.clone());
                t.template = Some(p);
            }
            (Some(_), None) => {
                self.shared.sources.lock().unwrap().remove(&HTML_ID);
                t.template = None;
            }
            (None, None) => {}
        }
        if let Some(p) = t.template.as_mut() {
            p.follow(l.enabled, &titlemedia::template_data(l.name.trim(), l.title.trim(), &l.fields));
        }
        if l.design == TitleDesign::Html && t.info.as_ref().is_none_or(|(p, _)| *p != media) {
            t.info = Some((media.clone(), titlemedia::template_info(&media)));
        }
    }

    /// title layers under the overlay graphics
    pub(super) fn title_layers(&self) -> Vec<u32> {
        let t = &self.live.titles;
        let mut v = Vec::new();
        if t.clip.is_some() {
            v.push(CLIP_ID);
        }
        if t.template.as_ref().is_some_and(|p| p.visible()) {
            v.push(HTML_ID);
        }
        v
    }

    /// redraw the gallery when the text or the colours changed (at most 4 times a second)
    fn refresh_thumbs(&mut self, ctx: &egui::Context) {
        let key = thumb_key(&self.state.overlays.lower);
        let t = &mut self.live.titles;
        if t.thumbs_of.as_ref() == Some(&key) || t.thumbs_at.is_some_and(|at| at.elapsed() < Duration::from_millis(250)) {
            if t.thumbs_of.as_ref() != Some(&key) {
                ctx.request_repaint_after(Duration::from_millis(260));
            }
            return;
        }
        t.thumbs = TitleDesign::BUILTIN
            .iter()
            .map(|&d| {
                let tex = overlay::title_preview(&key, d, THUMB_W, THUMB_H).map(|(w, h, rgba)| {
                    let img = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &rgba);
                    ctx.load_texture(format!("title-{}", d.id()), img, egui::TextureOptions::LINEAR)
                });
                (d, tex)
            })
            .collect();
        t.thumbs_of = Some(key);
        t.thumbs_at = Some(Instant::now());
    }

    pub(super) fn card_lower(&mut self, ui: &mut egui::Ui) {
        self.refresh_thumbs(ui.ctx());
        let mut act = None;
        let t = &self.live.titles;
        let l = &mut self.state.overlays.lower;
        let mut on = l.enabled;
        let status = match l.design {
            TitleDesign::Video => t.clip_error.clone().or_else(|| t.clip.as_ref().and_then(|c| c.note())),
            TitleDesign::Html => t.template.as_ref().and_then(|p| p.error.clone().or_else(|| Some(p.page.status().label()))).filter(|s| !s.is_empty()),
            _ => None,
        };
        let mut look = std::mem::take(&mut l.style);
        let style = (l.design != TitleDesign::Html).then_some(("lower", &mut look, true));
        let ds = &mut self.state.overlays.lower_data;
        let feed = &self.live.lower_feed;
        let mut data_act = None;
        detail(ui, Icon::Person, "Tên khách / tiêu đề", &mut on, style, 470.0, |ui| {
            ui.add(egui::TextEdit::singleline(&mut l.name).hint_text("Họ tên").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::singleline(&mut l.title).hint_text("Chức danh / đơn vị").desired_width(f32::INFINITY));
            data_act = super::data::data_section(ui, ds, feed, true);

            ui.add_space(4.0);
            ui.label(RichText::new(format!("Mẫu dựng sẵn ({}) — đang dùng: {}", TitleDesign::BUILTIN.len(), l.design.label())).small().color(MUTED));
            gallery(ui, &t.thumbs, &mut l.design);

            ui.add_space(4.0);
            ui.label(RichText::new("Hoặc dùng file mẫu của bạn").small().color(MUTED));
            ui.horizontal_wrapped(|ui| {
                for (d, icon) in [(TitleDesign::Image, "🖼 Khung PNG"), (TitleDesign::Video, "🎞 Video trong suốt"), (TitleDesign::Html, "🌐 Template HTML")] {
                    let sel = l.design == d;
                    let b = egui::Button::new(RichText::new(icon).color(if sel { Color32::WHITE } else { super::TEXT })).fill(if sel { ACCENT } else { PANEL2 });
                    if ui.add(b).clicked() && !sel {
                        if l.design.uses_media() {
                            l.media.clear();
                        }
                        l.design = d;
                    }
                }
            });
            match l.design {
                TitleDesign::Image => {
                    pick_row(ui, "Ảnh PNG nền trong suốt", &mut l.media, "Ảnh PNG", &["png", "webp"]);
                    percent(ui, "Rộng khung", &mut l.media_size, 10.0..=100.0);
                    percent(ui, "Chữ cách trái", &mut l.frame_text[0], 0.0..=90.0);
                    percent(ui, "Chữ cách trên", &mut l.frame_text[1], 0.0..=90.0);
                    gap(ui, &mut l.line_gap);
                    hint(ui, "Khung lower-third PNG (nền trong suốt) từ Canva, Envato, Freepik… Tên và chức danh viết đè lên khung.");
                }
                TitleDesign::Video => {
                    pick_row(ui, "Video có kênh alpha (.mov ProRes 4444, .webm)", &mut l.media, "Video", &titlemedia::VIDEO_EXT);
                    percent(ui, "Chữ cách trái", &mut l.video_text[0], 0.0..=95.0);
                    percent(ui, "Chữ cách trên", &mut l.video_text[1], 0.0..=95.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Chữ hiện sau").small().color(MUTED));
                        ui.add(egui::Slider::new(&mut l.text_delay, 0.0..=5.0).suffix(" s").fixed_decimals(1));
                    });
                    gap(ui, &mut l.line_gap);
                    ui.checkbox(&mut l.media_loop, "Phát lặp lại (tắt: phát 1 lần rồi giữ khung cuối)");
                    hint(ui, "Lower-third dạng video có nền trong suốt (Envato, Motion Array…): chọn bản ProRes 4444 (.mov) hoặc WebM VP9 alpha. Video mp4 H.264 KHÔNG có nền trong suốt.");
                }
                TitleDesign::Html => {
                    pick_row(ui, "File .html (CasparCG/SPX) hoặc .ograf.json", &mut l.media, "Template HTML / OGraf", &titlemedia::HTML_EXT);
                    let ograf = t.template.as_ref().and_then(|p| p.ograf.as_ref()).filter(|_| crate::ograf::is_ograf(l.media.trim()));
                    if let Some((path, info)) = &t.info {
                        if *path == l.media.trim() {
                            template_fields(ui, info, l);
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ograf.is_none_or(|m| m.has_steps()) && ui.button("⏵ Bước tiếp (next)").on_hover_text("Template nhiều bước: chuyển sang bước sau").clicked() {
                            act = Some(Act::Next);
                        }
                        if ui.button("↺ Tải lại file").on_hover_text("Sau khi sửa file template").clicked() {
                            act = Some(Act::Reload);
                        }
                        for a in ograf.map(|m| m.actions.as_slice()).unwrap_or_default() {
                            if ui.button(format!("▶ {}", a.name)).on_hover_text("Hành động riêng của graphic (customAction)").clicked() {
                                act = Some(Act::Custom(a.id.clone()));
                            }
                        }
                    });
                    if ograf.is_some() {
                        hint(ui, "Graphic OGraf (chuẩn EBU): giữ nguyên thư mục chứa file .ograf.json và file .mjs. Bật = playAction, đổi chữ = updateAction, tắt = stopAction. Ô tên/chức danh điền vào 2 trường chữ đầu tiên của graphic.");
                    } else {
                        hint(ui, "Template HTML chuẩn CasparCG / SPX (giữ nguyên thư mục của template), hoặc graphic OGraf (.ograf.json). Bật = play(), đổi chữ = update(), tắt = stop(). Tên → f0, chức danh → f1.");
                    }
                }
                _ => {}
            }
            if let Some(s) = &status {
                ui.label(RichText::new(s).small().color(WARN));
            }

            if matches!(l.design, TitleDesign::News | TitleDesign::Breaking) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Nhãn").small().color(MUTED));
                    ui.add(egui::TextEdit::singleline(&mut l.tag).hint_text(l.design.default_tag()).desired_width(120.0));
                });
            }
            if matches!(l.design, TitleDesign::Classic | TitleDesign::News | TitleDesign::Breaking | TitleDesign::Card) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if l.design == TitleDesign::Classic { "Dòng chức danh" } else { "Dòng tên" }).small().color(MUTED));
                    color_button(ui, &mut l.title_bg);
                    ui.label(RichText::new("nền").small().color(MUTED));
                    color_button(ui, &mut l.title_text);
                    ui.label(RichText::new("chữ").small().color(MUTED));
                });
            }
        });
        l.style = look;
        // switched off by hand: no row change waiting any more
        if l.enabled && !on {
            self.live.lower_swap = None;
        }
        l.enabled = on;
        if let Some(a) = data_act {
            self.data_act(true, a);
        }
        match act {
            Some(Act::Next) => {
                if let Some(p) = &self.live.titles.template {
                    p.next();
                }
            }
            Some(Act::Reload) => {
                if let Some(p) = self.live.titles.template.as_mut() {
                    p.reload();
                }
                self.live.titles.info = None;
            }
            Some(Act::Custom(id)) => {
                if let Some(p) = &self.live.titles.template {
                    p.custom_action(&id);
                }
            }
            None => {}
        }
    }
}

fn gap(ui: &mut egui::Ui, v: &mut f32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Giãn dòng").small().color(MUTED));
        ui.add(egui::Slider::new(v, -20.0..=60.0).fixed_decimals(0));
    });
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(MUTED));
}

/// fields a template declares beyond name and title (SPX DataFields)
fn template_fields(ui: &mut egui::Ui, info: &TemplateInfo, l: &mut LowerThird) {
    if !info.description.is_empty() {
        ui.label(RichText::new(&info.description).small().strong());
    }
    if let (Some(a), Some(b)) = (&info.f0, &info.f1) {
        ui.label(RichText::new(format!("Họ tên → {a} · Chức danh → {b}")).small().color(MUTED));
    }
    for f in &info.fields {
        let i = match l.fields.iter().position(|(k, _)| *k == f.id) {
            Some(i) => i,
            None => {
                l.fields.push((f.id.clone(), f.value.clone()));
                l.fields.len() - 1
            }
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(&f.title).small().color(MUTED));
            ui.add(egui::TextEdit::singleline(&mut l.fields[i].1).desired_width(f32::INFINITY));
        });
    }
    // fields of a template chosen before
    l.fields.retain(|(k, _)| info.fields.iter().any(|f| f.id == *k));
}

/// the built-in designs, three to a row, each a thumbnail of the guest's own title
fn gallery(ui: &mut egui::Ui, thumbs: &[(TitleDesign, Option<egui::TextureHandle>)], design: &mut TitleDesign) {
    let cols = 3usize;
    let gap = 6.0;
    let cw = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32).max(60.0);
    let ch = cw * 9.0 / 16.0;
    for row in thumbs.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (d, tex) in row {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(cw, ch + 16.0), Sense::click());
                let pic = egui::Rect::from_min_size(rect.min, egui::vec2(cw, ch));
                let p = ui.painter();
                p.rect_filled(pic, 4.0, Color32::from_rgb(0x2a, 0x33, 0x40));
                // a hint of a picture behind the graphic
                p.rect_filled(egui::Rect::from_min_max(pic.left_top(), egui::pos2(pic.right(), pic.center().y)), egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, Color32::from_rgb(0x3a, 0x48, 0x5a));
                if let Some(tex) = tex {
                    p.image(tex.id(), pic.shrink(2.0), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                let sel = *design == *d;
                let stroke = if sel { Stroke::new(2.0_f32, ACCENT) } else if resp.hovered() { Stroke::new(1.0_f32, MUTED) } else { Stroke::new(1.0_f32, BORDER) };
                p.rect_stroke(pic, 4.0, stroke, StrokeKind::Inside);
                p.text(egui::pos2(rect.center().x, pic.bottom() + 8.0), egui::Align2::CENTER_CENTER, d.label(), egui::FontId::proportional(10.5), if sel { ACCENT } else { MUTED });
                if resp.on_hover_text(d.label()).clicked() {
                    *design = *d;
                }
            }
        });
    }
}
