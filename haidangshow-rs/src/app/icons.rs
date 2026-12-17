//! Line icons drawn with the painter (crisp at any size, no font glyphs needed) and the pill
//! buttons / tabs built on them.

use super::{ACCENT, BORDER, MUTED, PANEL2, TEXT};
use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Vec2};
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Layers,
    Live,
    Record,
    Pip,
    Fx,
    Gear,
    Remote,
    Score,
    Person,
    Clock,
    Timer,
    Ticker,
    Image,
    Screen,
    Iso,
    Chat,
}

fn arc(center: Pos2, r: f32, from: f32, to: f32) -> Vec<Pos2> {
    let n = 14;
    (0..=n).map(|i| {
        let a = from + (to - from) * i as f32 / n as f32;
        center + Vec2::new(a.cos(), a.sin()) * r
    }).collect()
}

/// draw `icon` inside `r` (a square works best) in colour `c`
pub(super) fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, c: Color32) {
    let s = r.width().min(r.height());
    let ctr = r.center();
    let w = (s * 0.1).max(1.4);
    let st = Stroke::new(w, c);
    let at = |x: f32, y: f32| ctr + Vec2::new(x * s, y * s);
    let line = |a: Pos2, b: Pos2| p.line_segment([a, b], st);
    match icon {
        Icon::Live => {
            p.circle_filled(ctr, s * 0.11, c);
            for (rad, span) in [(0.25, 0.75), (0.42, 0.7)] {
                p.add(egui::Shape::line(arc(ctr, s * rad, -span, span), st));
                p.add(egui::Shape::line(arc(ctr, s * rad, PI - span, PI + span), st));
            }
        }
        Icon::Record => {
            p.circle_stroke(ctr, s * 0.4, st);
            p.circle_filled(ctr, s * 0.24, c);
        }
        Icon::Layers => {
            for dy in [0.12, -0.08] {
                let pts = vec![at(0.0, dy - 0.2), at(0.42, dy), at(0.0, dy + 0.2), at(-0.42, dy)];
                p.add(egui::Shape::closed_line(pts, st));
            }
        }
        Icon::Pip => {
            let outer = Rect::from_center_size(ctr, Vec2::new(s * 0.86, s * 0.64));
            p.rect_stroke(outer, s * 0.08, st, StrokeKind::Middle);
            let inner = Rect::from_min_max(at(0.02, 0.0), at(0.32, 0.2));
            p.rect_filled(inner, s * 0.04, c);
        }
        Icon::Fx => {
            for (y, k) in [(-0.26, 0.2), (0.0, -0.18), (0.26, 0.06)] {
                line(at(-0.4, y), at(0.4, y));
                p.circle_filled(at(k, y), s * 0.09, c);
            }
        }
        Icon::Gear => {
            for i in 0..8 {
                let a = i as f32 * PI / 4.0;
                let d = Vec2::new(a.cos(), a.sin());
                p.line_segment([ctr + d * s * 0.26, ctr + d * s * 0.44], Stroke::new(w * 1.6, c));
            }
            p.circle_stroke(ctr, s * 0.27, st);
            p.circle_stroke(ctr, s * 0.1, st);
        }
        Icon::Remote => {
            let phone = Rect::from_center_size(at(-0.12, 0.06), Vec2::new(s * 0.42, s * 0.72));
            p.rect_stroke(phone, s * 0.08, st, StrokeKind::Middle);
            p.circle_filled(at(-0.12, 0.33), s * 0.04, c);
            let o = at(0.22, -0.22);
            p.add(egui::Shape::line(arc(o, s * 0.14, -PI / 2.0, 0.0), st));
            p.add(egui::Shape::line(arc(o, s * 0.26, -PI / 2.0, 0.0), st));
        }
        Icon::Score => {
            let b = Rect::from_center_size(ctr, Vec2::new(s * 0.88, s * 0.56));
            p.rect_stroke(b, s * 0.08, st, StrokeKind::Middle);
            line(at(0.0, -0.2), at(0.0, 0.2));
            p.circle_filled(at(0.0, -0.06), s * 0.03, c);
            p.circle_filled(at(0.0, 0.06), s * 0.03, c);
            line(at(-0.26, -0.1), at(-0.26, 0.12));
            p.add(egui::Shape::line(vec![at(0.16, -0.1), at(0.32, -0.1), at(0.32, 0.01), at(0.16, 0.01), at(0.16, 0.12), at(0.32, 0.12)], st));
        }
        Icon::Person => {
            p.circle_stroke(at(0.0, -0.16), s * 0.17, st);
            p.add(egui::Shape::line(arc(at(0.0, 0.42), s * 0.34, PI + 0.15, 2.0 * PI - 0.15), st));
        }
        Icon::Clock => {
            p.circle_stroke(ctr, s * 0.4, st);
            line(ctr, at(0.0, -0.24));
            line(ctr, at(0.17, 0.1));
        }
        Icon::Timer => {
            p.circle_stroke(at(0.0, 0.06), s * 0.34, st);
            line(at(-0.1, -0.42), at(0.1, -0.42));
            line(at(0.0, 0.06), at(0.14, -0.1));
        }
        Icon::Ticker => {
            let b = Rect::from_center_size(ctr, Vec2::new(s * 0.9, s * 0.42));
            p.rect_stroke(b, s * 0.06, st, StrokeKind::Middle);
            line(at(-0.26, 0.0), at(0.12, 0.0));
            p.add(egui::Shape::line(vec![at(0.06, -0.08), at(0.2, 0.0), at(0.06, 0.08)], st));
        }
        Icon::Image => {
            let b = Rect::from_center_size(ctr, Vec2::new(s * 0.86, s * 0.68));
            p.rect_stroke(b, s * 0.08, st, StrokeKind::Middle);
            p.add(egui::Shape::line(vec![at(-0.36, 0.26), at(-0.1, -0.02), at(0.08, 0.16), at(0.2, 0.05), at(0.36, 0.22)], st));
            p.circle_filled(at(0.18, -0.14), s * 0.07, c);
        }
        Icon::Screen => {
            let b = Rect::from_min_max(at(-0.44, -0.34), at(0.44, 0.2));
            p.rect_stroke(b, s * 0.06, st, StrokeKind::Middle);
            line(at(0.0, 0.2), at(0.0, 0.36));
            line(at(-0.2, 0.38), at(0.2, 0.38));
        }
        Icon::Iso => {
            for (x, y) in [(-0.22, -0.18), (0.22, -0.18), (-0.22, 0.18), (0.22, 0.18)] {
                p.rect_stroke(Rect::from_center_size(at(x, y), Vec2::new(s * 0.36, s * 0.28)), s * 0.04, st, StrokeKind::Middle);
            }
        }
        Icon::Chat => {
            // speech bubble with a tail and three dots
            let b = Rect::from_center_size(at(0.0, -0.06), Vec2::new(s * 0.84, s * 0.58));
            p.rect_stroke(b, s * 0.14, st, StrokeKind::Middle);
            p.add(egui::Shape::line(vec![at(-0.2, 0.23), at(-0.28, 0.42), at(-0.02, 0.23)], st));
            for x in [-0.18, 0.0, 0.18] {
                p.circle_filled(at(x, -0.06), s * 0.05, c);
            }
        }
    }
}

/// look of a pill button
#[derive(Clone, Copy)]
pub(super) struct Pill {
    pub fill: Color32,
    pub text: Color32,
    pub icon: Color32,
    pub stroke: Color32,
    pub height: f32,
    pub size: f32,
}

impl Pill {
    /// a quiet tab / button that lights up when `on`
    pub fn tab(on: bool) -> Self {
        Self { fill: if on { ACCENT } else { Color32::TRANSPARENT }, text: if on { Color32::WHITE } else { TEXT }, icon: if on { Color32::WHITE } else { MUTED }, stroke: Color32::TRANSPARENT, height: 30.0, size: 13.5 }
    }

    /// header status button (REC / LIVE / ISO): `on` = solid colour
    pub fn status(on: Option<Color32>) -> Self {
        match on {
            Some(c) => Self { fill: c, text: Color32::WHITE, icon: Color32::WHITE, stroke: c, height: 28.0, size: 13.0 },
            None => Self { fill: PANEL2, text: TEXT, icon: MUTED, stroke: BORDER, height: 28.0, size: 13.0 },
        }
    }
}

/// rounded button with a drawn icon and a label
pub(super) fn pill(ui: &mut egui::Ui, icon: Option<Icon>, text: &str, look: Pill) -> Response {
    let font = egui::FontId::proportional(look.size);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, look.text);
    let icon_w = if icon.is_some() { look.height * 0.56 } else { 0.0 };
    let gap = if icon.is_some() && !text.is_empty() { 7.0 } else { 0.0 };
    let pad = 12.0;
    let size = Vec2::new(pad * 2.0 + icon_w + gap + galley.size().x, look.height);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hover = resp.hovered();
        let fill = if look.fill == Color32::TRANSPARENT && hover { PANEL2 } else if hover { look.fill.gamma_multiply(1.12) } else { look.fill };
        p.rect(rect, look.height / 2.0, fill, Stroke::new(1.0_f32, if hover && look.stroke == Color32::TRANSPARENT { BORDER } else { look.stroke }), StrokeKind::Inside);
        let mut x = rect.left() + pad;
        if let Some(i) = icon {
            let ir = Rect::from_min_size(Pos2::new(x, rect.center().y - icon_w / 2.0), Vec2::splat(icon_w));
            paint_icon(p, ir, i, look.icon);
            x += icon_w + gap;
        }
        p.galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley, look.text);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// icon in a rounded tile (list rows, section titles)
pub(super) fn icon_tile(ui: &mut egui::Ui, icon: Icon, size: f32, bg: Color32, fg: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, size * 0.28, bg);
    paint_icon(ui.painter(), rect.shrink(size * 0.22), icon, fg);
}

/// section heading: icon tile, title, a muted hint
pub(super) fn section_title(ui: &mut egui::Ui, icon: Icon, title: &str, hint: &str) {
    ui.horizontal(|ui| {
        icon_tile(ui, icon, 26.0, ACCENT.gamma_multiply(0.25), ACCENT.gamma_multiply(1.4));
        ui.label(egui::RichText::new(title).size(15.0).strong().color(Color32::WHITE));
        if !hint.is_empty() {
            ui.label(egui::RichText::new(hint).small().color(MUTED));
        }
    });
}

/// framed group with a small caps label
pub(super) fn group<R>(ui: &mut egui::Ui, label: &str, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().fill(PANEL2.gamma_multiply(0.7)).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.vertical(|ui| {
            if !label.is_empty() {
                ui.label(egui::RichText::new(label).size(11.0).strong().color(MUTED));
                ui.add_space(2.0);
            }
            body(ui)
        })
        .inner
    })
    .inner
}
