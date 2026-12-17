//! Data sources for the lower third and the ticker: rows from Excel / CSV / Google Sheets /
//! RSS / JSON / XML / text, ◀ ▶ by hand or Auto Next on a timer.

use super::{App, MUTED, PVW, WARN};
use crate::datasource::{self, DataSource, Feed};
use eframe::egui::{self, RichText};
use std::time::Instant;

/// seconds the lower third takes to slide out before the next row comes in
const SWAP_SECS: f64 = 0.42;

pub(super) enum DataAct {
    Go(usize),
    Step(i32),
    Reload,
}

impl App {
    /// called every frame: read the sources, write the current row / headlines, run Auto Next
    pub(super) fn sync_data(&mut self) {
        let o = &mut self.state.overlays;
        let lv = &mut self.live;
        lv.lower_feed.poll(&o.lower_data);
        lv.ticker_feed.poll(&o.ticker_data);

        // a row change while on air: wait for the slide-out, then show the new row
        if let Some((at, row)) = lv.lower_swap {
            if at.elapsed().as_secs_f64() >= SWAP_SECS {
                lv.lower_swap = None;
                o.lower_data.row = row;
                o.lower.enabled = true;
                lv.lower_feed.row_since = Some(Instant::now());
            } else {
                o.lower.enabled = false;
            }
        }

        let ds = &mut o.lower_data;
        match (&lv.lower_feed.table, ds.active()) {
            (Some(t), true) if !t.rows.is_empty() && lv.lower_swap.is_none() => {
                ds.row = ds.row.min(t.rows.len() - 1);
                let key = (ds.row, ds.col_a, ds.col_b, lv.lower_feed.version);
                if lv.lower_applied != Some(key) {
                    lv.lower_applied = Some(key);
                    o.lower.name = t.cell(ds.row, ds.col_a).to_string();
                    o.lower.title = ds.col_b.map(|c| t.cell(ds.row, c).to_string()).unwrap_or_default();
                }
            }
            (_, false) => lv.lower_applied = None,
            _ => {}
        }

        // Auto Next counts from when the row went on air
        let mut step = false;
        if o.lower.enabled {
            let since = *lv.lower_feed.row_since.get_or_insert_with(Instant::now);
            step = ds.active() && ds.auto_next > 0.0 && lv.lower_swap.is_none() && since.elapsed().as_secs_f32() >= ds.auto_next.max(1.0);
        } else if lv.lower_swap.is_none() {
            lv.lower_feed.row_since = None;
        }

        let td = &o.ticker_data;
        match (&lv.ticker_feed.table, td.active()) {
            (Some(t), true) => {
                let key = (td.col_a, td.col_b, lv.ticker_feed.version);
                if lv.ticker_applied != Some(key) {
                    lv.ticker_applied = Some(key);
                    let items: Vec<String> = t
                        .rows
                        .iter()
                        .map(|r| {
                            let a = r.get(td.col_a).map(|s| s.trim()).unwrap_or("");
                            let b = td.col_b.and_then(|c| r.get(c)).map(|s| s.trim()).unwrap_or("");
                            match (a.is_empty(), b.is_empty()) {
                                (false, false) => format!("{a} — {b}"),
                                (false, true) => a.to_string(),
                                (true, false) => b.to_string(),
                                _ => String::new(),
                            }
                        })
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !items.is_empty() {
                        o.ticker.text = items.join("   •   ");
                    }
                }
            }
            (_, false) => lv.ticker_applied = None,
            _ => {}
        }

        if step {
            self.lower_step(1);
        }
    }

    /// next (+1) / previous (-1) row of the lower third
    pub(super) fn lower_step(&mut self, dir: i32) {
        let ds = &self.state.overlays.lower_data;
        let rows = self.live.lower_feed.rows();
        let cur = self.live.lower_swap.map(|(_, r)| r).unwrap_or(ds.row);
        let next = if dir >= 0 { datasource::next_row(cur, rows, ds.looping) } else { datasource::prev_row(cur, rows, ds.looping) };
        match next {
            Some(r) => self.lower_goto(r),
            // the end without Loop: stay on the last row (Auto Next stops)
            None => self.live.lower_feed.row_since = Some(Instant::now() + std::time::Duration::from_secs(86_400)),
        }
    }

    pub(super) fn lower_goto(&mut self, row: usize) {
        let o = &mut self.state.overlays;
        if o.lower.enabled || self.live.lower_swap.is_some() {
            self.live.lower_swap = Some((Instant::now(), row));
            o.lower.enabled = false;
        } else {
            o.lower_data.row = row;
        }
    }

    pub(super) fn data_act(&mut self, lower: bool, act: DataAct) {
        match act {
            DataAct::Go(r) if lower => self.lower_goto(r),
            DataAct::Step(d) if lower => self.lower_step(d),
            // "Tải lại" also writes the data again over text typed by hand / kept in a preset,
            // even when the source itself has not changed
            DataAct::Reload if lower => {
                self.live.lower_applied = None;
                self.live.lower_feed.reload();
            }
            DataAct::Reload => {
                self.live.ticker_applied = None;
                self.live.ticker_feed.reload();
            }
            _ => {}
        }
    }

    /// a preset brings its own lower third / ticker text: when it uses a data source, the rows
    /// of that source win (also when it is the source already loaded), read again from the file
    pub(super) fn refresh_data_after_preset(&mut self) {
        let o = &self.state.overlays;
        let lv = &mut self.live;
        lv.lower_swap = None;
        lv.lower_applied = None;
        lv.ticker_applied = None;
        lv.lower_feed.row_since = None;
        // a new source starts reading in poll; the same source is read again here
        lv.lower_feed.poll(&o.lower_data);
        lv.ticker_feed.poll(&o.ticker_data);
        if o.lower_data.active() {
            lv.lower_feed.reload();
        }
        if o.ticker_data.active() {
            lv.ticker_feed.reload();
        }
    }
}

const DATA_EXT: [&str; 11] = ["xlsx", "xlsm", "xls", "ods", "csv", "tsv", "json", "xml", "rss", "txt", "atom"];

fn column_combo(ui: &mut egui::Ui, id: &str, label: &str, headers: &[String], col: &mut Option<usize>, optional: bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).small().color(MUTED));
        let name = |c: Option<usize>| match c {
            Some(i) => headers.get(i).map(|h| format!("{} · {h}", datasource::column_name(i))).unwrap_or_else(|| datasource::column_name(i)),
            None => "(không dùng)".into(),
        };
        egui::ComboBox::from_id_salt(id).selected_text(name(*col)).width(200.0).show_ui(ui, |ui| {
            if optional {
                ui.selectable_value(col, None, "(không dùng)");
            }
            for i in 0..headers.len().max(1) {
                ui.selectable_value(col, Some(i), name(Some(i)));
            }
        });
    });
}

/// the "Nguồn dữ liệu" part of the lower third / ticker editor
pub(super) fn data_section(ui: &mut egui::Ui, ds: &mut DataSource, feed: &Feed, lower: bool) -> Option<DataAct> {
    let mut act = None;
    let title = if ds.active() { format!("📊 Nguồn dữ liệu · {} dòng", feed.rows()) } else { "📊 Nguồn dữ liệu (Excel, Google Sheets, RSS…)".into() };
    egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt(if lower { "data-lower" } else { "data-ticker" }).default_open(ds.active()).show(ui, |ui| {
        ui.horizontal(|ui| {
            #[cfg(target_os = "macos")]
            if ui.button("📁 Chọn file…").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("Dữ liệu", &DATA_EXT).pick_file() {
                    ds.source = f.to_string_lossy().to_string();
                    ds.sheet.clear();
                    ds.row = 0;
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = DATA_EXT;
            let r = ui.add(egui::TextEdit::singleline(&mut ds.source).hint_text("File .xlsx/.csv/.json/.xml/.txt hoặc link Google Sheets, RSS, JSON").desired_width(f32::INFINITY));
            if r.changed() {
                ds.row = 0;
            }
        });
        if !ds.active() {
            ui.label(
                RichText::new(if lower {
                    "Mỗi dòng của bảng là một khách mời: chọn cột Tên và Chức danh, rồi bấm ⏵ để chuyển người (hoặc tự chuyển sau vài giây)."
                } else {
                    "Lấy tin cho chữ chạy từ một cột của bảng, hoặc từ RSS báo điện tử / JSON. Tự tải lại theo chu kỳ."
                })
                .small()
                .color(MUTED),
            );
            return;
        }
        // status
        if feed.busy() && feed.table.is_none() {
            ui.label(RichText::new("Đang tải…").small().color(MUTED));
        } else if let Some(e) = &feed.error {
            ui.label(RichText::new(e).small().color(WARN));
        }
        let Some(t) = &feed.table else { return };
        ui.label(RichText::new(format!("{} dòng · {} cột", t.rows.len(), t.headers.len())).small().color(PVW));
        if t.sheets.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Trang tính").small().color(MUTED));
                let cur = if ds.sheet.is_empty() { t.sheets[0].clone() } else { ds.sheet.clone() };
                egui::ComboBox::from_id_salt(if lower { "ds-sheet-l" } else { "ds-sheet-t" }).selected_text(&cur).show_ui(ui, |ui| {
                    for s in &t.sheets {
                        if ui.selectable_label(*s == cur, s).clicked() {
                            ds.sheet = s.clone();
                            ds.row = 0;
                        }
                    }
                });
            });
        }
        let mut a = Some(ds.col_a);
        if lower {
            column_combo(ui, "ds-col-a-l", "Tên lấy từ cột", &t.headers, &mut a, false);
            column_combo(ui, "ds-col-b-l", "Chức danh từ cột", &t.headers, &mut ds.col_b, true);
        } else {
            column_combo(ui, "ds-col-a-t", "Nội dung từ cột", &t.headers, &mut a, false);
            column_combo(ui, "ds-col-b-t", "Ghép thêm cột", &t.headers, &mut ds.col_b, true);
        }
        ds.col_a = a.unwrap_or(0);

        if lower && !t.rows.is_empty() {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if ui.button("⏴").on_hover_text("Người trước").clicked() {
                    act = Some(DataAct::Step(-1));
                }
                ui.label(RichText::new(format!("{}/{}", ds.row.min(t.rows.len() - 1) + 1, t.rows.len())).strong());
                if ui.button("⏵").on_hover_text("Người tiếp theo (đang lên sóng thì ẩn → đổi → hiện)").clicked() {
                    act = Some(DataAct::Step(1));
                }
            });
            egui::ScrollArea::vertical().id_salt("ds-rows").max_height(130.0).auto_shrink([false, true]).show(ui, |ui| {
                for (i, _) in t.rows.iter().enumerate() {
                    let a = t.cell(i, ds.col_a);
                    let b = ds.col_b.map(|c| t.cell(i, c)).unwrap_or("");
                    let text = if b.is_empty() { format!("{}. {a}", i + 1) } else { format!("{}. {a} — {b}", i + 1) };
                    if ui.selectable_label(i == ds.row, RichText::new(text).small()).clicked() && i != ds.row {
                        act = Some(DataAct::Go(i));
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Tự chuyển sau").small().color(MUTED));
                ui.add(egui::DragValue::new(&mut ds.auto_next).range(0.0..=600.0).speed(0.5).suffix(" s"));
                ui.label(RichText::new(if ds.auto_next > 0.0 { "" } else { "(0 = bấm tay)" }).small().color(MUTED));
                ui.checkbox(&mut ds.looping, "Lặp lại");
            });
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Tải lại mỗi").small().color(MUTED));
            ui.add(egui::DragValue::new(&mut ds.refresh).range(0.0..=3600.0).speed(1.0).suffix(" s"));
            ui.label(RichText::new(if ds.refresh > 0.0 { "" } else { "(0 = không)" }).small().color(MUTED));
            if ui.add_enabled(!feed.busy(), egui::Button::new("↺ Tải lại")).clicked() {
                act = Some(DataAct::Reload);
            }
        });
        if ds.source.contains("docs.google.com") {
            ui.label(RichText::new("Google Sheets: Chia sẻ → \"Bất kỳ ai có đường liên kết\" (Người xem). Tab đang mở theo #gid= trong link.").small().color(MUTED));
        }
    });
    act
}
