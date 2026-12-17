//! Live graphics and presenter tools in the main window: the Program toolbar (pages, auto play,
//! lock, transition, tools, output), the presenter ink (pointer, laser, spotlight, zoom, pen,
//! highlighter, chalk), the "Lớp phủ" dock and the LAN remote.

use super::icons::{self, Icon};
use super::{App, Dock, ACCENT, BG, BORDER, MUTED, PANEL, PANEL2, PGM, PVW, TEXT, WARN};
use crate::gpu::now_secs;
use crate::overlay::{self, Board, Corner, Ink, InkStroke, OverlayRenderer, OverlayTap, Scene, ScoreLayout, Score, Sport, Style, Theme, TimerMode, TimerRun, Tool, Weather, OVERLAY_ID};
use crate::sport::ScoreSnap;
use crate::remote::{self, Command, Remote};
use crate::state::{InputKind, TransitionKind};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// a scoreboard change made from the card (applied with undo after the card is drawn)
type ScoreOp = Box<dyn FnOnce(&mut Score)>;

const INK_COLORS: [([u8; 3], &str); 8] = [
    ([0xe5, 0x29, 0x3f], "Đỏ"),
    ([0xf3, 0x70, 0x21], "Cam"),
    ([0xff, 0xd6, 0x00], "Vàng"),
    ([0x1f, 0xae, 0x5c], "Xanh lá"),
    ([0x2f, 0x80, 0xed], "Xanh dương"),
    ([0x00, 0x3a, 0x70], "Xanh đậm"),
    ([0xff, 0xff, 0xff], "Trắng"),
    ([0x10, 0x10, 0x10], "Đen"),
];

#[derive(Default)]
pub(super) struct WeatherSlot {
    city: String,
    result: Option<Result<Weather, String>>,
    at: Option<Instant>,
    busy: bool,
}

pub(super) struct Live {
    overlay: Option<OverlayRenderer>,
    /// overlay picture for OBS Browser Source (shared with the remote server)
    tap: Arc<OverlayTap>,
    pub(super) timer: TimerRun,
    /// match clock of the scoreboard
    pub(super) match_clock: TimerRun,
    weather: Arc<Mutex<WeatherSlot>>,
    pub(super) ink: Ink,
    ink_color: [u8; 3],
    ink_width: f32,
    /// callout text placed by the Text tool
    ink_text: String,
    stroking: bool,
    /// stroke being drawn from the tablet page: its id there and its index here
    remote_stroke: Option<(String, usize)>,
    /// presenter zoom: x0, y0, scale (1 = whole picture)
    zoom: Option<[f32; 3]>,
    pub(super) tools_open: bool,
    pub(super) locked: bool,
    remote: Option<Remote>,
    remote_key: String,
    remote_error: Option<(String, Instant)>,
    /// vMix tally server (port 8099) and its error
    vmix: Option<crate::vmix_tally::TallyServer>,
    vmix_error: Option<String>,
    vmix_at: Instant,
    state_json_at: Instant,
    dur_input: String,
    /// audio meters: peak hold (dB, since)
    pub(super) holds: std::collections::HashMap<u32, (f32, f64)>,
    /// source groups folded away / shown alone
    pub(super) collapsed: std::collections::HashSet<usize>,
    pub(super) group_filter: Option<usize>,
    /// scoreboard undo (newest last)
    pub(super) score_undo: Vec<ScoreSnap>,
    /// page shown by the remote QR: 0 remote, 1 scorekeeper, 2 OBS overlay, 3 tablet drawing
    qr_page: u8,
    /// layers of the title designs built on files (alpha video, HTML template)
    pub(super) titles: super::titles::Titles,
    /// overlay chosen in the "Lớp phủ" list (its settings open beside it)
    ov_tab: OvTab,
    /// data sources of the lower third and the ticker
    pub(super) lower_feed: crate::datasource::Feed,
    pub(super) ticker_feed: crate::datasource::Feed,
    /// Auto Next / ◀ ▶ while the title is on air: hide, then this row after the slide-out
    pub(super) lower_swap: Option<(Instant, usize)>,
    /// row + table version written into the lower third / ticker last
    pub(super) lower_applied: Option<(usize, usize, Option<usize>, u64)>,
    pub(super) ticker_applied: Option<(usize, Option<usize>, u64)>,
    /// comments, poll, lucky draw, countdown page, slate
    pub(super) desk: super::show::Desk,
}

/// the overlays in the "Lớp phủ" list
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OvTab {
    #[default]
    Lower,
    Score,
    Info,
    Timer,
    Ticker,
    Logo,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            overlay: None,
            tap: Arc::default(),
            timer: TimerRun::default(),
            match_clock: TimerRun::default(),
            weather: Arc::default(),
            ink: Ink::default(),
            ink_color: INK_COLORS[0].0,
            ink_width: 6.0,
            ink_text: String::new(),
            stroking: false,
            remote_stroke: None,
            zoom: None,
            tools_open: false,
            locked: false,
            remote: None,
            remote_key: String::new(),
            remote_error: None,
            state_json_at: Instant::now(),
            dur_input: String::new(),
            holds: Default::default(),
            collapsed: Default::default(),
            group_filter: None,
            score_undo: Vec::new(),
            qr_page: 0,
            vmix: None,
            vmix_error: None,
            vmix_at: Instant::now(),
            titles: Default::default(),
            ov_tab: OvTab::default(),
            lower_feed: Default::default(),
            ticker_feed: Default::default(),
            lower_swap: None,
            lower_applied: None,
            ticker_applied: None,
            desk: Default::default(),
        }
    }
}

fn set_key(o: &mut overlay::Overlays, timer: &mut TimerRun, key: &str, value: &str) -> bool {
    let v = value.to_string();
    match key {
        "lower.name" => o.lower.name = v,
        "lower.title" => o.lower.title = v,
        "ticker.text" => o.ticker.text = v,
        "ticker.label" => o.ticker.label = v,
        "score.team_a" => o.score.team_a = v,
        "score.team_b" => o.score.team_b = v,
        "score.period" => o.score.period = v,
        "score.league" => o.score.league = v,
        "score.added" => o.score.added = v,
        "score.a" => o.score.score_a = value.trim().parse().unwrap_or(o.score.score_a),
        "score.b" => o.score.score_b = value.trim().parse().unwrap_or(o.score.score_b),
        "info.place" => o.info.place = v,
        "timer.label" => o.timer.label = v,
        "timer.duration" => match overlay::parse_duration(value) {
            Some(d) => {
                o.timer.duration_s = d;
                o.timer.mode = TimerMode::Down;
                timer.reset();
            }
            None => return false,
        },
        _ => return false,
    }
    true
}

fn item_flag<'a>(o: &'a mut overlay::Overlays, item: &str) -> Option<&'a mut bool> {
    Some(match item {
        "logo" => &mut o.logo.enabled,
        "info" | "clock" => &mut o.info.enabled,
        "timer" => &mut o.timer.enabled,
        "score" => &mut o.score.enabled,
        "lower" => &mut o.lower.enabled,
        "ticker" => &mut o.ticker.enabled,
        _ => return None,
    })
}

fn tool_from(name: &str) -> Option<Tool> {
    Tool::from_id(name)
}


/// small round toggle switch; true when flipped
pub(super) fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 18.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 9.0, if *on { ACCENT } else { BG });
    p.rect_stroke(rect, 9.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 9.0..=rect.right() - 9.0, t);
    p.circle_filled(egui::pos2(x, rect.center().y), 6.5, Color32::WHITE);
    resp
}

/// 3 x 3 grid of positions
fn corner_grid(ui: &mut egui::Ui, c: &mut Corner) {
    egui::Grid::new(ui.next_auto_id()).spacing(egui::vec2(2.0, 2.0)).show(ui, |ui| {
        for (n, k) in Corner::GRID.into_iter().enumerate() {
            let sel = *c == k;
            let b = egui::Button::new(RichText::new(k.arrow()).size(13.0).color(if sel { Color32::WHITE } else { TEXT })).fill(if sel { ACCENT } else { BG }).min_size(egui::vec2(24.0, 20.0)).corner_radius(4);
            if ui.add(b).on_hover_text(k.label()).clicked() {
                *c = k;
            }
            if n % 3 == 2 {
                ui.end_row();
            }
        }
    });
}

/// fine position: nudge in % of the picture
fn nudge(ui: &mut egui::Ui, dx: &mut f32, dy: &mut f32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("↔").color(MUTED));
        ui.add(egui::DragValue::new(dx).range(-50.0..=50.0).speed(0.2).suffix("%")).on_hover_text("Lệch ngang (kéo hoặc gõ số)");
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("↕").color(MUTED));
        ui.add(egui::DragValue::new(dy).range(-50.0..=50.0).speed(0.2).suffix("%")).on_hover_text("Lệch dọc");
    });
    if (*dx != 0.0 || *dy != 0.0) && ui.small_button("⟲ Về chỗ").clicked() {
        *dx = 0.0;
        *dy = 0.0;
    }
}

/// file path with a "Chọn…" button (picture files)
fn file_row(ui: &mut egui::Ui, hint: &str, path: &mut String) {
    ui.horizontal(|ui| {
        #[cfg(target_os = "macos")]
        if ui.button("📁 Chọn…").clicked() {
            if let Some(f) = rfd::FileDialog::new().add_filter("Ảnh", &["png", "jpg", "jpeg", "webp"]).pick_file() {
                *path = f.to_string_lossy().to_string();
            }
        }
        ui.add(egui::TextEdit::singleline(path).hint_text(hint).desired_width(f32::INFINITY));
    });
    if !path.trim().is_empty() && !std::path::Path::new(path.trim()).exists() {
        ui.label(RichText::new("Không thấy file").small().color(WARN));
    }
}

/// font, size, colours, background, position of an element
/// the style settings themselves (the right-hand column of an overlay's settings)
pub(super) fn style_panel(ui: &mut egui::Ui, id: &str, st: &mut Style, positioned: bool) {
    {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Font").small().color(MUTED));
            egui::ComboBox::from_id_salt(("font", id)).width(170.0).selected_text(overlay::font_name(&st.font)).show_ui(ui, |ui| {
                for (f, name) in overlay::FONTS {
                    ui.selectable_value(&mut st.font, f.to_string(), name);
                }
                #[cfg(target_os = "macos")]
                if ui.button("📁 Font từ file (.ttf/.otf)…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("Font", &["ttf", "otf"]).pick_file() {
                        st.font = f.to_string_lossy().to_string();
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Cỡ").small().color(MUTED));
            let mut pct = st.scale * 100.0;
            if ui.add(egui::Slider::new(&mut pct, 40.0..=250.0).suffix("%").step_by(5.0)).changed() {
                st.scale = pct / 100.0;
            }
        });
        ui.horizontal(|ui| {
            color_button(ui, &mut st.text);
            ui.label(RichText::new("Chữ").small().color(MUTED));
            color_button(ui, &mut st.bg);
            ui.label(RichText::new("Nền").small().color(MUTED));
            color_button(ui, &mut st.accent);
            ui.label(RichText::new("Nhấn").small().color(MUTED));
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Nền đậm").small().color(MUTED));
            ui.add(egui::Slider::new(&mut st.bg_opacity, 0.0..=1.0).show_value(false)).on_hover_text("Kéo về 0 = chỉ có chữ (không nền)");
            ui.label(RichText::new(format!("{:.0}%", st.bg_opacity * 100.0)).small());
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Bo góc").small().color(MUTED));
            ui.add(egui::Slider::new(&mut st.radius, 0.0..=40.0).show_value(false));
            ui.checkbox(&mut st.shadow, "Đổ bóng");
        });
        if positioned {
            ui.label(RichText::new("Vị trí").small().color(MUTED));
            ui.horizontal(|ui| {
                corner_grid(ui, &mut st.corner);
                ui.vertical(|ui| nudge(ui, &mut st.dx, &mut st.dy));
            });
        }
        if ui.small_button("⟲ Kiểu mặc định").clicked() {
            *st = Style { corner: st.corner, ..Style::default() };
        }
    }
}

/// settings of one overlay, opened beside the list: title row with the on/off switch, the
/// settings on the left and, when it has one, its look (font, colours, position) on the right
pub(super) fn detail(ui: &mut egui::Ui, icon: Icon, title: &str, on: &mut bool, style: Option<(&str, &mut Style, bool)>, main_w: f32, body: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        icons::icon_tile(ui, icon, 30.0, if *on { ACCENT } else { PANEL2 }, Color32::WHITE);
        ui.label(RichText::new(title).size(16.0).strong().color(Color32::WHITE));
        switch(ui, on).on_hover_text("Hiện / ẩn trên Program");
        ui.label(RichText::new(if *on { "Đang hiện" } else { "Đang ẩn" }).small().color(if *on { PVW } else { MUTED }));
    });
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        icons::group(ui, "NỘI DUNG", |ui| {
            ui.vertical(|ui| {
                ui.set_width(main_w);
                body(ui);
            });
        });
        if let Some((id, st, positioned)) = style {
            icons::group(ui, "KIỂU · FONT, CỠ, MÀU, VỊ TRÍ", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    style_panel(ui, id, st, positioned);
                });
            });
        }
    });
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub(super) fn color_button(ui: &mut egui::Ui, c: &mut [u8; 3]) {
    let mut f = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0];
    if ui.color_edit_button_rgb(&mut f).changed() {
        *c = [(f[0] * 255.0) as u8, (f[1] * 255.0) as u8, (f[2] * 255.0) as u8];
    }
}


impl App {
    // ------------------------------------------------------------ per frame

    /// overlay renderer, weather, remote control, laser trail
    /// vMix tally: start / stop with the setting, refresh 10 times a second
    fn sync_vmix_tally(&mut self) {
        if !self.state.settings.vmix_tally {
            self.live.vmix = None;
            self.live.vmix_error = None;
            return;
        }
        if self.live.vmix.is_none() && self.live.vmix_error.is_none() {
            match crate::vmix_tally::TallyServer::start(8099) {
                Ok(s) => self.live.vmix = Some(s),
                Err(e) => self.live.vmix_error = Some(e),
            }
        }
        if self.live.vmix_at.elapsed() < Duration::from_millis(100) {
            return;
        }
        self.live.vmix_at = Instant::now();
        let Some(srv) = &self.live.vmix else { return };
        let on_air = self.on_air_ids();
        let list: Vec<crate::vmix_tally::TallyInput> = self.state.inputs.iter().map(|i| crate::vmix_tally::TallyInput { name: &i.name, kind: i.kind.label(), program: on_air.contains(&i.id), preview: self.state.preview == Some(i.id) }).collect();
        srv.update(&list);
    }

    pub(super) fn sync_live(&mut self) {
        self.sync_vmix_tally();
        let (w, h, fps) = (self.state.settings.width, self.state.settings.height, self.state.settings.fps);
        // graphics are drawn on the CPU: at most 1920 on the long side (scaled up on the GPU)
        let k = (1920.0 / w.max(h) as f32).min(1.0);
        let (w, h) = (((w as f32 * k) as u32) & !1, ((h as f32 * k) as u32) & !1);
        if self.live.overlay.as_ref().is_none_or(|o| (o.width, o.height, o.fps) != (w, h, fps)) {
            let r = OverlayRenderer::start(w, h, fps, self.live.tap.clone());
            self.shared.sources.lock().unwrap().insert(OVERLAY_ID, r.source.clone());
            self.live.overlay = Some(r);
        }
        self.sync_titles(w, h);

        // laser trail fades out
        let now = now_secs();
        self.live.ink.trail.retain(|(_, t)| now - t < 0.6);
        if self.live.ink.tool != Tool::Laser {
            self.live.ink.trail.clear();
        }

        // weather every 15 minutes (or when the city changes)
        let info = &self.state.overlays.info;
        let mut weather = None;
        if info.enabled && info.weather && !info.city().is_empty() {
            let city = info.city().to_string();
            let mut slot = self.live.weather.lock().unwrap();
            let stale = slot.city != city || slot.at.is_none_or(|at| at.elapsed() > Duration::from_secs(if matches!(slot.result, Some(Err(_))) { 60 } else { 900 }));
            if stale && !slot.busy {
                slot.busy = true;
                if slot.city != city {
                    slot.result = None;
                }
                slot.city = city.clone();
                let s = self.live.weather.clone();
                std::thread::spawn(move || {
                    let r = crate::weather::for_city(&city);
                    let mut slot = s.lock().unwrap();
                    slot.result = Some(r);
                    slot.at = Some(Instant::now());
                    slot.busy = false;
                });
            }
            weather = slot.result.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        }

        // remote control follows the settings
        let s = &mut self.state.settings;
        if s.remote_key.is_empty() {
            s.remote_key = remote::new_key();
        }
        let want = s.remote_enabled.then(|| (s.remote_port, s.remote_key.clone()));
        match (&self.live.remote, want) {
            (Some(r), Some((port, key))) if r.port == port && r.key == key => {}
            (_, Some((port, key))) => {
                self.live.remote = None;
                if self.live.remote_error.as_ref().is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(5)) {
                    match Remote::start(port, &key, self.live.tap.clone(), self.shared.program_tap.clone()) {
                        Ok(r) => {
                            self.live.remote = Some(r);
                            self.live.remote_error = None;
                        }
                        Err(e) => self.live.remote_error = Some((e, Instant::now())),
                    }
                }
                self.live.remote_key = key;
            }
            (Some(_), None) => self.live.remote = None,
            (None, None) => {}
        }
        let cmds: Vec<Command> = self.live.remote.as_ref().map(|r| r.commands.try_iter().collect()).unwrap_or_default();
        for c in cmds {
            self.apply_remote(c);
        }
        if self.live.remote.is_some() && self.live.state_json_at.elapsed() > Duration::from_millis(300) {
            self.live.state_json_at = Instant::now();
            let json = self.state_json();
            if let Some(r) = &self.live.remote {
                *r.state.lock().unwrap() = json;
            }
        }

        self.sync_data();
        self.sync_show();
        let scene = Scene { overlays: self.state.overlays.clone(), timer: self.live.timer, match_clock: self.live.match_clock, weather, ink: self.live.ink.clone(), tags: self.scene_tags(), show: self.live.desk.show.clone() };
        if let Some(o) = self.live.overlay.as_mut() {
            o.update(&scene);
        }
    }

    /// link to a page of the remote server ("/score", "/overlay"), when it runs
    pub(super) fn remote_page(&self, path: &str) -> Option<String> {
        self.live.remote.as_ref().map(|r| format!("http://{}:{}{path}?k={}", remote::local_ip(), r.port, r.key))
    }

    /// layers laid over the program, presenter zoom
    pub(super) fn live_plan(&self) -> (Vec<u32>, Option<[f32; 4]>) {
        let mut overlays = self.title_layers();
        if self.live.overlay.as_ref().is_some_and(|o| o.visible()) {
            overlays.push(OVERLAY_ID);
        }
        let zoom = self.live.zoom.map(|[x, y, s]| [x, y, x + 1.0 / s, y + 1.0 / s]);
        (overlays, zoom)
    }

    fn data_json(&self, ds: &crate::datasource::DataSource, feed: &crate::datasource::Feed) -> serde_json::Value {
        let rows = feed.rows();
        serde_json::json!({"active": ds.active() && rows > 0, "row": ds.row.min(rows.saturating_sub(1)) + 1, "rows": rows})
    }

    fn state_json(&self) -> String {
        let (timer, _, _) = self.live.timer.display(&self.state.overlays.timer, now_secs());
        let inputs: Vec<serde_json::Value> = self.state.inputs.iter().enumerate().filter(|(_, i)| i.kind.has_picture()).map(|(n, i)| serde_json::json!({"n": n + 1, "id": i.id, "name": i.name, "kind": i.kind.label()})).collect();
        let audio: Vec<serde_json::Value> = self.state.inputs.iter().enumerate().filter(|(_, i)| matches!(i.kind, InputKind::Microphone | InputKind::AudioFile | InputKind::Video | InputKind::Guest | InputKind::Ndi | InputKind::Stream) || i.linked_mic.is_some()).map(|(n, i)| serde_json::json!({"n": n + 1, "id": i.id, "name": i.name, "muted": i.muted, "kind": i.kind.label(), "audio_only": !i.kind.has_picture(), "playing": self.playing.contains(&i.id)})).collect();
        let rec = match &self.recording {
            Some((r, _)) => {
                let s = r.elapsed().as_secs();
                serde_json::json!({"on": true, "secs": s, "text": format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)})
            }
            None => serde_json::json!({"on": false, "secs": 0, "text": "00:00:00"}),
        };
        let pips: Vec<serde_json::Value> = self.state.pips.iter().enumerate().map(|(n, p)| match p {
            Some(p) => serde_json::json!({"slot": n + 1, "set": true, "on": p.enabled, "input": p.input_id, "shape": p.shape.id(), "name": self.state.input(p.input_id).map(|i| i.name.as_str()).unwrap_or("")}),
            None => serde_json::json!({"slot": n + 1, "set": false, "on": false}),
        }).collect();
        // page of the document on air (else in preview)
        let page = [self.state.program, self.state.preview].into_iter().flatten().filter_map(|id| self.state.input(id)).find(|i| i.kind == InputKind::Document).map(|i| serde_json::json!({"name": i.name, "page": i.page + 1}));
        let sc = &self.state.overlays.score;
        let board = serde_json::json!({
            "sport": sc.sport.id(),
            "sport_label": sc.sport.label(),
            "has_sets": sc.sport.has_sets(),
            "set_name": sc.sport.set_name(),
            "points": [sc.point_label(0), sc.point_label(1)],
            "period": sc.period_label(),
            "sets": sc.sets,
            "sets_won": sc.sets_won(),
            "games": sc.games,
            "serve": sc.serve,
            "call": sc.call(),
            "winner": sc.winner(),
            "undo": self.live.score_undo.len(),
        });
        serde_json::json!({
            "overlays": self.state.overlays,
            "inputs": inputs,
            "program": self.state.program,
            "preview": self.state.preview,
            // every source seen on Program now (cut, transition, PiP, scene layout): tally red
            "onair": self.on_air_ids(),
            "timer": timer,
            "timer_running": self.live.timer.running(),
            "match_clock": self.live.match_clock.match_display(&self.state.overlays.score, now_secs()),
            "match_running": self.live.match_clock.running(),
            "locked": self.live.locked,
            "board": board,
            "layout": {"kind": self.state.scene.kind.id(), "people": self.state.scene.people, "left": self.state.scene.people_left},
            // for the deck page and the Stream Deck plugin
            "audio": audio,
            "rec": rec,
            "live": self.golive.remote_json(),
            "status": self.status_json(),
            "pips": pips,
            "transition": self.state.transition.label(),
            // name lists (data sources) of the lower third and the ticker
            "data": {
                "lower": self.data_json(&self.state.overlays.lower_data, &self.live.lower_feed),
                "ticker": self.data_json(&self.state.overlays.ticker_data, &self.live.ticker_feed),
            },
            "transitions": TransitionKind::ALL.iter().map(|t| t.label()).collect::<Vec<_>>(),
            "in_transition": self.transition.is_some(),
            "ftb": self.ftb_return.is_some(),
            "ink_tool": self.live.ink.tool.id(),
            "ink_strokes": self.live.ink.strokes.len(),
            "page": page,
            "show": self.show_json(),
            "macros": self.macros_json(),
            "layouts": crate::layout::SceneKind::ALL.iter().map(|k| serde_json::json!({"id": k.id(), "label": k.label()})).collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub(super) fn apply_remote(&mut self, c: Command) {
        match c.action.as_str() {
            "score" => {
                let team = if c.get("team") == Some("b") { 1 } else { 0 };
                let set = c.get("set").and_then(|s| s.parse::<i32>().ok());
                let delta = c.get("delta").and_then(|d| d.parse().ok()).unwrap_or(1);
                self.score_do(|s| match set {
                    Some(v) => s.add(team, v - s.points()[team]),
                    None => s.add(team, delta),
                });
            }
            // team won the rally: sets, games and serve follow the sport's rules
            "point" => {
                let team = if c.get("team") == Some("b") { 1 } else { 0 };
                self.score_do(|s| s.rally(team));
            }
            "undo" => self.score_undo(),
            "next_set" => self.score_do(|s| s.next_set()),
            "serve" => {
                let t = match c.get("team") {
                    Some("a") => Some(0),
                    Some("b") => Some(1),
                    _ => None,
                };
                self.score_do(|s| s.set_serve(t));
            }
            "swap" => self.score_do(|s| s.swap_sides()),
            "foul" | "red" => {
                let team = if c.get("team") == Some("b") { 1 } else { 0 };
                let d: i32 = c.get("delta").and_then(|d| d.parse().ok()).unwrap_or(1);
                let red = c.action == "red";
                self.score_do(|s| {
                    let v = if red { &mut s.red[team] } else { &mut s.fouls[team] };
                    *v = (*v + d).clamp(0, if red { 4 } else { 99 });
                });
            }
            "sport" => match c.get("name").and_then(Sport::from_id) {
                Some(sp) => self.score_do(|s| s.apply_sport(sp)),
                None => self.toast("Điều khiển từ xa: không rõ môn thể thao"),
            },
            "rules" => {
                let r = &mut self.state.overlays.score.rules;
                let num = |k: &str| c.get(k).and_then(|v| v.parse::<i32>().ok());
                if let Some(v) = num("points") {
                    r.points = v.clamp(1, 99);
                }
                if let Some(v) = num("last") {
                    r.last_points = v.clamp(0, 99);
                }
                if let Some(v) = num("best_of") {
                    r.best_of = v.clamp(1, 9);
                }
                if let Some(v) = num("cap") {
                    r.cap = v.clamp(0, 99);
                }
                let flag = |k: &str| c.get(k).map(|v| v == "1" || v == "true");
                if let Some(v) = flag("side_out") {
                    r.side_out = v;
                }
                if let Some(v) = flag("doubles") {
                    r.doubles = v;
                }
                if let Some(v) = flag("golden") {
                    r.golden_point = v;
                }
            }
            "score_reset" => self.score_do(|s| s.reset_match()),
            // layout&kind=split|wide|sidebar|grid|full [&people=3,5] [&side=left|right]
            "layout" => {
                if let Some(p) = c.get("people") {
                    self.state.scene.people = p.split(',').filter_map(|x| x.trim().parse().ok()).take(super::scene::MAX_PEOPLE).collect();
                }
                match c.get("side") {
                    Some("left") => self.state.scene.people_left = true,
                    Some("right") => self.state.scene.people_left = false,
                    _ => {}
                }
                let kind = match c.get("kind") {
                    Some("next") => {
                        let all = crate::layout::SceneKind::ALL;
                        Some(all[(all.iter().position(|k| *k == self.state.scene.kind).unwrap_or(0) + 1) % all.len()])
                    }
                    Some(k) => crate::layout::SceneKind::from_id(k),
                    None => None,
                };
                if let Some(k) = kind {
                    self.set_scene(k);
                }
            }
            "show" => {
                let o = &mut self.state.overlays;
                let item = c.get("item").unwrap_or("");
                let on = match c.get("on").unwrap_or("toggle") {
                    "1" | "true" | "on" => Some(true),
                    "0" | "false" | "off" => Some(false),
                    _ => None,
                };
                if item == "all" {
                    const ALL: [&str; 6] = ["logo", "info", "timer", "score", "lower", "ticker"];
                    // toggle: anything showing → hide all, nothing showing → show all
                    let v = on.unwrap_or_else(|| !ALL.iter().any(|k| item_flag(o, k).is_some_and(|f| *f)));
                    for k in ALL {
                        if let Some(f) = item_flag(o, k) {
                            *f = v;
                        }
                    }
                } else if let Some(f) = item_flag(o, item) {
                    *f = on.unwrap_or(!*f);
                }
            }
            "set" => {
                let (k, v) = (c.get("key").unwrap_or(""), c.get("value").unwrap_or(""));
                set_key(&mut self.state.overlays, &mut self.live.timer, k, v);
            }
            "lower" => {
                let o = &mut self.state.overlays;
                if let Some(n) = c.get("name") {
                    o.lower.name = n.to_string();
                }
                if let Some(t) = c.get("title") {
                    o.lower.title = t.to_string();
                }
                if let Some(d) = c.get("design").and_then(overlay::TitleDesign::from_id) {
                    // a file design needs its file: keep the current look otherwise
                    if !d.uses_media() || !o.lower.media.trim().is_empty() {
                        o.lower.design = d;
                    }
                }
                o.lower.enabled = c.get("on") != Some("0");
            }
            "replay" => self.replay_remote(&c),
            // ptz&cam=1&preset=1..8 | ptz&cam=1&op=home
            "ptz" => {
                let cam = c.get("cam").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).saturating_sub(1);
                match (c.get("preset").and_then(|v| v.parse::<u8>().ok()), c.get("op")) {
                    (Some(p), _) => self.ptz_recall(cam, p.saturating_sub(1)),
                    (None, Some("home")) => self.ptz_home(cam),
                    _ => {}
                }
            }
            // data&target=lower|ticker&op=next|prev|reload|row&n=3
            "data" => {
                let lower = c.get("target") != Some("ticker");
                let act = match c.get("op").unwrap_or("next") {
                    "prev" => Some(super::data::DataAct::Step(-1)),
                    "reload" => Some(super::data::DataAct::Reload),
                    "row" => c.get("n").and_then(|n| n.parse::<usize>().ok()).and_then(|n| n.checked_sub(1)).map(super::data::DataAct::Go),
                    _ => Some(super::data::DataAct::Step(1)),
                };
                if let Some(a) = act {
                    self.data_act(lower, a);
                }
            }
            "match" => match c.get("op").unwrap_or("toggle") {
                "start" => self.live.match_clock.start(),
                "pause" | "stop" => self.live.match_clock.pause(),
                "reset" => self.live.match_clock.reset(),
                _ => self.live.match_clock.toggle(),
            },
            "theme" => {
                let n = c.get("name").unwrap_or("");
                if let Some(t) = Theme::ALL.into_iter().find(|t| format!("{t:?}").eq_ignore_ascii_case(n)) {
                    self.state.overlays.apply_theme(t);
                }
            }
            "timer" => match c.get("op").unwrap_or("toggle") {
                "start" => self.live.timer.start(),
                "pause" | "stop" => self.live.timer.pause(),
                "reset" => self.live.timer.reset(),
                _ => self.live.timer.toggle(),
            },
            "rec" => {
                let on = self.recording.is_some();
                if want(c.get("op"), on) != on {
                    self.toggle_rec();
                }
            }
            "live" => {
                let on = self.golive.wanted();
                if want(c.get("op"), on) != on {
                    if on {
                        self.stop_live();
                    } else {
                        self.go_live();
                    }
                }
            }
            // pip&slot=1..4 [&op=on|off|toggle] [&shape=circle] [&n=input number]
            "pip" => {
                let slot = c.get("slot").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).clamp(1, crate::state::PIP_SLOTS) - 1;
                let input = c.get("n").and_then(|n| n.parse::<usize>().ok()).and_then(|n| n.checked_sub(1)).and_then(|i| self.state.inputs.get(i)).map(|i| i.id);
                let target = (self.state.settings.width, self.state.settings.height);
                if self.state.pips[slot].is_none() {
                    match input.or(self.state.preview).or_else(|| self.state.inputs.iter().find(|i| i.kind.has_picture()).map(|i| i.id)) {
                        Some(id) => self.state.pips[slot] = Some(crate::state::Pip::preset(id, slot)),
                        None => {
                            self.toast("Điều khiển từ xa: chưa có nguồn hình cho PiP");
                            return;
                        }
                    }
                }
                if let Some(p) = self.state.pips[slot].as_mut() {
                    if let Some(id) = input {
                        p.input_id = id;
                    }
                    if let Some(sh) = c.get("shape").and_then(crate::state::PipShape::from_id) {
                        p.shape = sh;
                        super::keep_pip_inside(p, target);
                    }
                    if c.get("op").is_some() || (input.is_none() && c.get("shape").is_none()) {
                        p.enabled = want(c.get("op"), p.enabled);
                    }
                }
            }
            // mute&n=input number [&op=on|off|toggle]  (on = muted)
            "mute" => {
                if let Some(i) = self.input_index(&c).and_then(|i| self.state.inputs.get_mut(i)) {
                    i.muted = want(c.get("op"), i.muted);
                }
            }
            // transition&kind=cut|fade|wipe|slide|push|zoom|next
            "transition" => {
                let all = TransitionKind::ALL;
                let k = match c.get("kind").unwrap_or("next") {
                    "next" => Some(all[(all.iter().position(|k| *k == self.state.transition).unwrap_or(0) + 1) % all.len()]),
                    k => all.into_iter().find(|t| t.label().eq_ignore_ascii_case(k)),
                };
                if let Some(k) = k {
                    self.state.transition = k;
                }
            }
            "lock" => self.live.locked = want(c.get("op"), self.live.locked),
            "cut" => self.take(TransitionKind::Cut),
            "auto" => self.take(self.state.transition),
            "ftb" => self.fade_to_black(),
            "preview" | "program" => {
                if let Some(id) = self.input_index(&c).and_then(|i| self.state.inputs.get(i)).map(|i| i.id) {
                    self.set_preview(id);
                    if c.action == "program" {
                        // tr=auto: with the chosen transition (presenter page), else a cut
                        self.take(if c.get("tr") == Some("auto") { self.state.transition } else { TransitionKind::Cut });
                    }
                }
            }
            "page" => {
                let d = c.get("delta").and_then(|d| d.parse().ok()).unwrap_or(1);
                self.page_on_air(d);
            }
            // drawing from the tablet page: id=stroke id, tool, color=rrggbb, w, pts="x,y;x,y" in 0..10000, text, done=1
            "ink_stroke" => {
                let tool = c.get("tool").and_then(tool_from).unwrap_or(Tool::Pen);
                let color = c.get("color").and_then(|h| u32::from_str_radix(h.trim_start_matches('#'), 16).ok()).map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]).unwrap_or(self.live.ink_color);
                let width = c.get("w").and_then(|w| w.parse::<f32>().ok()).unwrap_or(self.live.ink_width).clamp(1.0, 40.0);
                let points: Vec<[f32; 2]> = c.get("pts").unwrap_or("").split(';').filter_map(|p| {
                    let (x, y) = p.split_once(',')?;
                    Some([(x.trim().parse::<f32>().ok()? / 10000.0).clamp(0.0, 1.0), (y.trim().parse::<f32>().ok()? / 10000.0).clamp(0.0, 1.0)])
                }).take(4000).collect();
                let id = c.get("id").unwrap_or("").to_string();
                let done = c.get("done") == Some("1");
                if tool == Tool::Eraser {
                    for p in &points {
                        self.live.ink.erase_at(*p, 0.03, 16.0 / 9.0);
                    }
                    self.live.remote_stroke = None;
                } else if !points.is_empty() {
                    let stroke = InkStroke { text: c.get("text").unwrap_or("").chars().take(200).collect(), ..InkStroke::new(tool, color, width, points) };
                    // the page resends the whole stroke while drawing: replace the draft
                    let n = self.live.ink.strokes.len();
                    match &self.live.remote_stroke {
                        Some((sid, i)) if *sid == id && *i < n => self.live.ink.strokes[*i] = stroke,
                        _ => {
                            self.live.ink.strokes.push(stroke);
                            self.live.remote_stroke = Some((id, n));
                        }
                    }
                }
                if done {
                    self.live.remote_stroke = None;
                }
            }
            "ink" => {
                if let Some(t) = c.get("tool").and_then(tool_from) {
                    self.live.ink.tool = t;
                    if t.shows_cursor() && self.live.ink.cursor.is_none() {
                        self.live.ink.cursor = Some([0.5, 0.5]);
                    }
                }
                match c.get("op") {
                    Some("clear") => {
                        self.live.ink.strokes.clear();
                        self.live.remote_stroke = None;
                    }
                    Some("undo") => {
                        self.live.ink.strokes.pop();
                        self.live.remote_stroke = None;
                    }
                    _ => {}
                }
            }
            other => {
                if !self.show_remote(&c) {
                    self.toast(format!("Điều khiển từ xa: lệnh lạ \"{other}\""));
                }
            }
        }
    }

}

/// op=on|off|toggle (also 1/0, start/stop) applied to the current value
pub(super) fn want(op: Option<&str>, now: bool) -> bool {
    match op {
        Some("on" | "1" | "true" | "start") => true,
        Some("off" | "0" | "false" | "stop") => false,
        _ => !now,
    }
}

impl App {
    /// the input a command means: n=position (1-based) or name=its name (any case)
    pub(super) fn input_index(&self, c: &Command) -> Option<usize> {
        if let Some(n) = c.get("n").and_then(|n| n.trim().parse::<usize>().ok()) {
            return n.checked_sub(1).filter(|i| *i < self.state.inputs.len());
        }
        let name = c.get("name")?.trim().to_lowercase();
        let names: Vec<String> = self.state.inputs.iter().map(|i| i.name.trim().to_lowercase()).collect();
        names.iter().position(|n| *n == name).or_else(|| names.iter().position(|n| n.starts_with(&name)))
    }

    /// change the page of the document on air (else the one in preview)
    pub(super) fn page_on_air(&mut self, delta: i32) {
        let is_doc = |id: Option<u32>| id.filter(|id| self.state.input(*id).is_some_and(|i| i.kind == InputKind::Document));
        if let Some(id) = is_doc(self.state.program).or_else(|| is_doc(self.state.preview)) {
            self.turn_page(id, delta);
        }
    }

    // ------------------------------------------------------------ ink

    /// tool shortcuts (only while the tool bar is open, so a stray key never hits the program)
    pub(super) fn tool_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (undo, esc, picked) = ctx.input(|i| {
            let picked = if !self.live.tools_open {
                None
            } else {
                [(egui::Key::P, Tool::Pointer), (egui::Key::L, Tool::Laser), (egui::Key::S, Tool::Spotlight), (egui::Key::Z, Tool::Zoom), (egui::Key::D, Tool::Pen), (egui::Key::H, Tool::Highlighter), (egui::Key::K, Tool::Chalk), (egui::Key::E, Tool::Eraser), (egui::Key::O, Tool::Circle), (egui::Key::U, Tool::Underline), (egui::Key::A, Tool::Arrow), (egui::Key::R, Tool::Rect), (egui::Key::T, Tool::Text)]
                    .into_iter()
                    .find(|(k, _)| i.key_pressed(*k) && !i.modifiers.command)
                    .map(|(_, t)| t)
            };
            (i.modifiers.command && i.key_pressed(egui::Key::Z), i.key_pressed(egui::Key::Escape), picked)
        });
        if undo {
            self.live.ink.strokes.pop();
        }
        if let Some(t) = picked {
            self.live.ink.tool = if self.live.ink.tool == t { Tool::Off } else { t };
        }
        if esc && self.live.ink.tool != Tool::Off {
            self.live.ink.tool = Tool::Off;
            self.live.ink.cursor = None;
        }
    }

    /// pointer over the program picture (main monitor or projector) drives the active tool
    pub(super) fn ink_input(&mut self, ui: &egui::Ui, resp: &egui::Response, pic: egui::Rect) {
        let tool = self.live.ink.tool;
        if tool == Tool::Off {
            return;
        }
        let aspect = pic.width() / pic.height().max(1.0);
        let norm = |p: egui::Pos2| [((p.x - pic.left()) / pic.width()).clamp(0.0, 1.0), ((p.y - pic.top()) / pic.height()).clamp(0.0, 1.0)];
        let hover = resp.hover_pos().filter(|p| pic.contains(*p));
        let pointer = resp.interact_pointer_pos().or(hover);
        ui.ctx().set_cursor_icon(match tool {
            Tool::Zoom => egui::CursorIcon::ZoomIn,
            t if t.shows_cursor() => egui::CursorIcon::None,
            _ => egui::CursorIcon::Crosshair,
        });
        if tool.shows_cursor() {
            if let Some(p) = hover.or(pointer) {
                let n = norm(p);
                if tool == Tool::Laser && self.live.ink.trail.last().is_none_or(|(q, _)| *q != n) {
                    self.live.ink.trail.push((n, now_secs()));
                }
                self.live.ink.cursor = Some(n);
            }
        }
        let scroll = if resp.hovered() { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        match tool {
            Tool::Spotlight if scroll != 0.0 => {
                self.live.ink.spot_radius = (self.live.ink.spot_radius * (scroll * 0.003).exp()).clamp(0.04, 0.5);
            }
            Tool::Zoom => {
                let [mut x0, mut y0, mut s] = self.live.zoom.unwrap_or([0.0, 0.0, 1.0]);
                if let (Some(p), true) = (hover, scroll != 0.0) {
                    let n = norm(p);
                    // keep the point under the mouse where it is
                    let (cx, cy) = (x0 + n[0] / s, y0 + n[1] / s);
                    s = (s * (scroll * 0.004).exp()).clamp(1.0, 6.0);
                    x0 = cx - n[0] / s;
                    y0 = cy - n[1] / s;
                }
                if resp.dragged() {
                    let d = resp.drag_delta();
                    x0 -= d.x / pic.width() / s;
                    y0 -= d.y / pic.height() / s;
                }
                if resp.double_clicked() {
                    s = 1.0;
                }
                let max = 1.0 - 1.0 / s;
                self.live.zoom = (s > 1.001).then_some([x0.clamp(0.0, max), y0.clamp(0.0, max), s]);
            }
            Tool::Pen | Tool::Highlighter | Tool::Chalk => {
                if resp.drag_started() || (resp.clicked() && !self.live.stroking) {
                    if let Some(p) = pointer {
                        let (color, width) = (self.live.ink_color, self.live.ink_width);
                        let color = if tool == Tool::Highlighter && color == INK_COLORS[0].0 { [0xff, 0xd6, 0x00] } else { color };
                        self.live.ink.strokes.push(InkStroke::new(tool, color, width, vec![norm(p)]));
                        self.live.stroking = !resp.clicked();
                    }
                } else if self.live.stroking && resp.dragged() {
                    if let (Some(p), Some(st)) = (pointer, self.live.ink.strokes.last_mut()) {
                        let n = norm(p);
                        if st.points.last().is_none_or(|q| ((q[0] - n[0]) * aspect).hypot(q[1] - n[1]) > 0.0015) {
                            st.points.push(n);
                        }
                    }
                }
                if resp.drag_stopped() {
                    self.live.stroking = false;
                }
            }
            t if t.shape() => {
                if resp.drag_started() {
                    if let Some(p) = pointer {
                        let n = norm(p);
                        self.live.ink.strokes.push(InkStroke::new(t, self.live.ink_color, self.live.ink_width, vec![n, n]));
                        self.live.stroking = true;
                    }
                } else if self.live.stroking && resp.dragged() {
                    let level = t == Tool::Underline && ui.input(|i| i.modifiers.shift);
                    if let (Some(p), Some(st)) = (pointer, self.live.ink.strokes.last_mut()) {
                        let mut n = norm(p);
                        if level {
                            n[1] = st.points[0][1];
                        }
                        if st.points.len() == 2 {
                            st.points[1] = n;
                        }
                    }
                }
                if resp.drag_stopped() {
                    self.live.stroking = false;
                    // a click without a real drag leaves nothing behind
                    if let Some(st) = self.live.ink.strokes.last() {
                        let (a, b) = (st.points[0], st.points[st.points.len() - 1]);
                        if ((b[0] - a[0]) * aspect).hypot(b[1] - a[1]) < 0.01 {
                            self.live.ink.strokes.pop();
                        }
                    }
                }
            }
            Tool::Text => {
                if resp.clicked() {
                    if let Some(p) = pointer {
                        let text = self.live.ink_text.trim().to_string();
                        if text.is_empty() {
                            self.toast("Gõ nội dung vào ô Chú thích trên thanh công cụ trước");
                        } else {
                            self.live.ink.strokes.push(InkStroke { text, ..InkStroke::new(Tool::Text, self.live.ink_color, self.live.ink_width, vec![norm(p)]) });
                        }
                    }
                }
            }
            Tool::Eraser => {
                if resp.dragged() || resp.clicked() {
                    if let Some(p) = pointer {
                        self.live.ink.erase_at(norm(p), 0.03, aspect);
                    }
                }
                if let Some(p) = hover {
                    ui.painter().circle_stroke(p, pic.height() * 0.03, Stroke::new(1.5_f32, Color32::WHITE));
                }
            }
            _ => {}
        }
        // the cursor leaves the picture: nothing to show
        if tool.shows_cursor() && hover.is_none() && !resp.dragged() && !resp.hovered() {
            self.live.ink.cursor = None;
        }
    }

    /// the stroke being drawn, painted at once over the picture (the program copy arrives a frame later)
    pub(super) fn ink_echo(&self, painter: &egui::Painter, pic: egui::Rect) {
        if !self.live.stroking {
            return;
        }
        let Some(st) = self.live.ink.strokes.last() else { return };
        let k = pic.height() / 1080.0;
        let (alpha, width) = match st.tool {
            Tool::Highlighter => (0.38, st.width * 3.2),
            Tool::Chalk => (0.75, st.width * 0.75),
            _ => (1.0, st.width),
        };
        let color = Color32::from_rgba_unmultiplied(st.color[0], st.color[1], st.color[2], (alpha * 255.0) as u8);
        let at = |p: [f32; 2]| pic.min + egui::vec2(p[0] * pic.width(), p[1] * pic.height());
        if st.tool.shape() {
            let w = (st.width * k).max(1.0);
            let stroke = Stroke::new(w, color);
            let (a, b) = (at(st.points[0]), at(st.points[st.points.len() - 1]));
            let r = egui::Rect::from_two_pos(a, b);
            match st.tool {
                Tool::Rect => {
                    painter.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Middle);
                }
                Tool::Circle => {
                    let pts: Vec<egui::Pos2> = st.outline().into_iter().map(at).collect();
                    painter.add(egui::Shape::closed_line(pts, stroke));
                }
                _ => {
                    painter.line_segment([a, b], stroke);
                    if st.tool == Tool::Arrow && a.distance(b) > 1.0 {
                        let u = (b - a).normalized();
                        let head = (w * 3.6).max(10.0).min(a.distance(b) * 0.8);
                        let base = b - u * head;
                        let n = egui::vec2(-u.y, u.x) * head * 0.55;
                        painter.add(egui::Shape::convex_polygon(vec![b, base + n, base - n], color, Stroke::NONE));
                    }
                }
            }
            return;
        }
        let pts: Vec<egui::Pos2> = st.points.iter().map(|p| at(*p)).collect();
        let w = (width * k).max(1.0);
        if st.tool != Tool::Highlighter && w > 2.5 {
            // round joints
            for p in &pts {
                painter.circle_filled(*p, w / 2.0, color);
            }
        }
        painter.add(egui::Shape::line(pts, Stroke::new(w, color)));
    }

    // ------------------------------------------------------------ program toolbar

    fn icon_button(ui: &mut egui::Ui, text: &str, active: bool, enabled: bool, tip: &str) -> egui::Response {
        let b = egui::Button::new(RichText::new(text).size(16.0).color(if active { Color32::WHITE } else if enabled { ACCENT.gamma_multiply(1.3) } else { MUTED })).fill(if active { ACCENT } else { Color32::TRANSPARENT }).min_size(egui::vec2(34.0, 30.0)).corner_radius(6);
        ui.add_enabled(enabled, b).on_hover_text(tip).on_disabled_hover_text(tip)
    }

    /// bar under the Program monitor: ◀ ▶ ⏵ 🔒 🎬 | ✏ ⚙ ⏏
    pub(super) fn program_toolbar(&mut self, ui: &mut egui::Ui) {
        let doc = self.state.program.filter(|id| self.state.input(*id).is_some_and(|i| i.kind == InputKind::Document)).or_else(|| self.state.preview.filter(|id| self.state.input(*id).is_some_and(|i| i.kind == InputKind::Document)));
        let program_doc = self.state.program.and_then(|id| self.state.input(id)).filter(|i| i.kind == InputKind::Document).map(|i| (i.id, i.auto_advance_s));
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(10).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if Self::icon_button(ui, "◀", false, doc.is_some(), "Trang trước (←)").clicked() {
                    self.page_on_air(-1);
                }
                if Self::icon_button(ui, "▶", false, doc.is_some(), "Trang sau (→)").clicked() {
                    self.page_on_air(1);
                }
                let playing = program_doc.is_some_and(|(_, s)| s > 0);
                if Self::icon_button(ui, if playing { "⏸" } else { "⏵" }, playing, program_doc.is_some(), "Tự chuyển trang tài liệu đang lên sóng (10 giây/trang; đổi ở chuột phải ô nguồn)").clicked() {
                    if let Some((id, s)) = program_doc {
                        if let Some(i) = self.state.input_mut(id) {
                            i.auto_advance_s = if s > 0 { 0 } else { 10 };
                        }
                    }
                }
                let locked = self.live.locked;
                if Self::icon_button(ui, if locked { "🔒" } else { "🔓" }, locked, true, "Khoá Program: chặn CUT/AUTO/FTB và phím tắt để không lỡ tay đổi hình đang chiếu").clicked() {
                    self.live.locked = !locked;
                    self.toast(if self.live.locked { "Đã khoá Program" } else { "Đã mở khoá Program" });
                }
                let tr = self.state.transition;
                ui.menu_button(RichText::new(format!("🎬 {}", tr.label())).size(13.0).color(ACCENT.gamma_multiply(1.3)), |ui| {
                    ui.label(RichText::new("Kiểu chuyển cảnh").small().color(MUTED));
                    for k in TransitionKind::ALL.iter().skip(1) {
                        if ui.selectable_label(self.state.transition == *k, k.label()).clicked() {
                            self.state.transition = *k;
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Thời gian").small().color(MUTED));
                    ui.horizontal_wrapped(|ui| {
                        for ms in [300, 500, 800, 1200, 2000] {
                            if ui.selectable_label(self.state.transition_ms == ms, format!("{:.1}s", ms as f32 / 1000.0)).clicked() {
                                self.state.transition_ms = ms;
                            }
                        }
                    });
                })
                .response
                .on_hover_text("Kiểu và thời gian chuyển cảnh");
                let sk = self.state.scene.kind;
                let col = if sk == crate::layout::SceneKind::Full { ACCENT.gamma_multiply(1.3) } else { Color32::WHITE };
                let r = ui.menu_button(RichText::new(format!("⊞ {}", sk.label())).size(13.0).color(col), |ui| {
                    ui.set_min_width(470.0);
                    ui.label(RichText::new("Bố cục khung hình (phím L)").small().color(MUTED));
                    self.scene_kind_chips(ui);
                    ui.separator();
                    if ui.button("⚙  Chọn người, nền, bo góc…").clicked() {
                        self.dock = Dock::Pip;
                        ui.close_menu();
                    }
                });
                r.response.on_hover_text("Chia đôi diễn giả | slide, cột khách, lưới khách — chuyển mượt");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let out = self.projector;
                    ui.menu_button(RichText::new("▼").size(14.0).color(ACCENT.gamma_multiply(1.3)), |ui| {
                        ui.label(RichText::new("Xuất Program ra").small().color(MUTED));
                        let current = self.state.settings.output_display;
                        if ui.selectable_label(current.is_none(), "💻  Cửa sổ thường (tự kéo)").clicked() {
                            self.state.settings.output_display = None;
                            self.projector = true;
                            ui.close_menu();
                        }
                        for d in self.displays.clone() {
                            if ui.selectable_label(current == Some(d.number as u32), format!("🖵  {}", d.label())).clicked() {
                                self.state.settings.output_display = Some(d.number as u32);
                                self.projector = true;
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui.button("🔢  Hiện số trên từng màn hình").clicked() {
                            self.displays = crate::output::displays();
                            self.identify_until = Some(Instant::now() + Duration::from_secs(4));
                            ui.close_menu();
                        }
                        ui.checkbox(&mut self.state.settings.ndi_output, "📡  Phát qua NDI");
                        ui.checkbox(&mut self.state.settings.presenter_bar, "🎤  Thanh diễn giả trên màn chiếu").on_hover_text("Diễn giả tự chuyển slide, chuyển nguồn, đổi bố cục, vẽ highlight ngay trên màn chiếu (màn cảm ứng / chuột). Thanh chỉ hiện khi đưa chuột xuống cạnh dưới và không vào bản ghi, livestream.");
                        if out && ui.button(RichText::new("⏹  Tắt màn hình chiếu").color(PGM)).clicked() {
                            self.projector = false;
                            ui.close_menu();
                        }
                    });
                    if Self::icon_button(ui, "⏏", out, true, "Xuất Program ra màn hình ngoài / máy chiếu (▼ để chọn màn hình)").clicked() {
                        self.projector = !out;
                    }
                    if Self::icon_button(ui, "⚙", self.dock == Dock::Settings, true, "Cài đặt xuất hình").clicked() {
                        self.dock = if self.dock == Dock::Settings { Dock::None } else { Dock::Settings };
                    }
                    let tools_on = self.live.tools_open || self.live.ink.tool != Tool::Off;
                    if Self::icon_button(ui, "✏", tools_on, true, "Công cụ trình chiếu: con trỏ, laser, tiêu điểm, zoom, bút, phấn").clicked() {
                        self.live.tools_open = !self.live.tools_open;
                        if !self.live.tools_open {
                            self.live.ink.tool = Tool::Off;
                            self.live.ink.cursor = None;
                        }
                    }
                    if Self::icon_button(ui, "✨", self.dock == Dock::Overlay, true, "Lớp phủ: logo, giờ, lịch âm, thời tiết, tỷ số, tên khách, chữ chạy, đồng hồ").clicked() {
                        self.dock = if self.dock == Dock::Overlay { Dock::None } else { Dock::Overlay };
                    }
                });
            });
        });
        if self.live.tools_open {
            self.tool_strip(ui);
        }
    }

    fn tool_strip(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(10).inner_margin(6).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                for t in Tool::ALL {
                    let on = self.live.ink.tool == t;
                    let b = egui::Button::new(RichText::new(format!("{} {}", t.icon(), t.label())).size(12.5).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { PANEL2 }).corner_radius(6);
                    if ui.add(b).on_hover_text(t.hint()).clicked() {
                        self.live.ink.tool = if on { Tool::Off } else { t };
                        if self.live.ink.tool == Tool::Off {
                            self.live.ink.cursor = None;
                        }
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
                for (c, name) in INK_COLORS {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::click());
                    let sel = self.live.ink_color == c;
                    ui.painter().circle_filled(rect.center(), 8.0, rgb(c));
                    ui.painter().circle_stroke(rect.center(), if sel { 9.5 } else { 8.0 }, Stroke::new(if sel { 2.0_f32 } else { 1.0 }, if sel { Color32::WHITE } else { BORDER }));
                    if resp.on_hover_text(name).clicked() {
                        self.live.ink_color = c;
                    }
                }
                ui.add_space(4.0);
                ui.spacing_mut().slider_width = 70.0;
                ui.add(egui::Slider::new(&mut self.live.ink_width, 2.0..=24.0).show_value(false)).on_hover_text("Độ dày nét");
                ui.separator();
                let board = self.live.ink.board;
                for (b, label) in [(Board::None, "Không bảng"), (Board::Black, "Bảng đen"), (Board::White, "Bảng trắng")] {
                    if ui.selectable_label(board == b, label).on_hover_text("Bảng che Program để giảng bài (vẽ phấn / bút lên)").clicked() {
                        self.live.ink.board = b;
                    }
                }
                ui.separator();
                if ui.button("⟲").on_hover_text("Hoàn tác nét cuối (Ctrl/⌘+Z)").clicked() {
                    self.live.ink.strokes.pop();
                }
                if ui.button("🗑 Xoá nét").on_hover_text("Xoá hết nét vẽ").clicked() {
                    self.live.ink.strokes.clear();
                }
                if self.live.zoom.is_some() && ui.button("100%").on_hover_text("Bỏ zoom").clicked() {
                    self.live.zoom = None;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("💬 Chú thích:").color(MUTED));
                let r = ui.add(egui::TextEdit::singleline(&mut self.live.ink_text).hint_text("vd: Doanh thu tăng 32% — gõ rồi bấm lên slide").desired_width(ui.available_width().min(360.0)));
                if r.gained_focus() || r.changed() {
                    self.live.ink.tool = Tool::Text;
                }
                if let Some(url) = self.remote_page("/draw") {
                    ui.hyperlink_to("📱 Vẽ bằng iPad", url).on_hover_text("Mở trang này trên iPad / máy tính bảng cùng mạng Wi-Fi: vẽ bằng bút hoặc ngón tay lên hình Program");
                } else {
                    ui.label(RichText::new("📱 iPad: bật Điều khiển từ xa ở Lớp phủ").small().color(MUTED));
                }
            });
            ui.label(RichText::new("Vẽ / trỏ trực tiếp trên khung PROGRAM hoặc màn hình chiếu. Phím: P L S Z D H K · O khoanh · U gạch chân · A mũi tên · R khung · T chữ · E tẩy · Esc tắt.").small().color(MUTED));
        });
    }

    // ------------------------------------------------------------ overlay dock

    pub(super) fn overlay_dock(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("LỚP PHỦ").strong().color(Color32::WHITE));
            ui.label(RichText::new("hiện đè lên Program, máy chiếu, bản ghi và NDI · chọn một mục bên trái để chỉnh nội dung và kiểu").small().color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Ẩn tất cả").clicked() {
                    let o = &mut self.state.overlays;
                    for k in ["logo", "info", "timer", "score", "lower", "ticker"] {
                        if let Some(f) = item_flag(o, k) {
                            *f = false;
                        }
                    }
                }
                ui.menu_button("🎨 Mẫu nhanh ⏷", |ui| {
                    ui.label(RichText::new("Áp màu + font cho tất cả lớp phủ").small().color(MUTED));
                    for t in Theme::ALL {
                        if ui.button(t.label()).clicked() {
                            self.state.overlays.apply_theme(t);
                            ui.close_menu();
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        let h = ui.available_height().max(360.0);
        ui.horizontal_top(|ui| {
            egui::Frame::new().fill(BG).corner_radius(10).inner_margin(6).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(250.0);
                    ui.set_min_height(h - 12.0);
                    egui::ScrollArea::vertical().id_salt("ov-list").max_height(h - 12.0).auto_shrink([false, true]).show(ui, |ui| self.overlay_list(ui));
                });
            });
            ui.vertical(|ui| {
                egui::ScrollArea::both().id_salt("ov-detail").max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                    ui.vertical(|ui| match self.live.ov_tab {
                        OvTab::Lower => self.card_lower(ui),
                        OvTab::Score => self.card_score(ui),
                        OvTab::Info => self.card_info(ui),
                        OvTab::Timer => self.card_timer(ui),
                        OvTab::Ticker => self.card_ticker(ui),
                        OvTab::Logo => self.card_logo(ui),
                    });
                });
            });
        });
    }

    /// one row per overlay: icon, name, what it shows now, on/off switch
    fn overlay_list(&mut self, ui: &mut egui::Ui) {
        let now = now_secs();
        let o = &self.state.overlays;
        let sc = &o.score;
        let (timer, _, _) = self.live.timer.display(&o.timer, now);
        let rows = [
            (OvTab::Lower, Icon::Person, "Tên khách / tiêu đề", format!("{} · {}", o.lower.name.trim(), o.lower.design.label())),
            (OvTab::Score, Icon::Score, "Tỷ số trận đấu", format!("{} {} – {} {}", sc.team_a.trim(), sc.score_a, sc.score_b, sc.team_b.trim())),
            (OvTab::Info, Icon::Clock, "Giờ · Ngày · Âm lịch", if o.info.place.trim().is_empty() { "giờ, ngày, âm lịch, thời tiết".into() } else { o.info.place.trim().to_string() }),
            (OvTab::Timer, Icon::Timer, "Đồng hồ đếm", format!("{timer}{}", if self.live.timer.running() { " · đang chạy" } else { "" })),
            (OvTab::Ticker, Icon::Ticker, "Chữ chạy", o.ticker.text.trim().to_string()),
            (OvTab::Logo, Icon::Image, "Logo", std::path::Path::new(o.logo.path.trim()).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "chưa chọn ảnh".into())),
        ];
        for (tab, icon, name, sub) in rows {
            let key = match tab {
                OvTab::Lower => "lower",
                OvTab::Score => "score",
                OvTab::Info => "info",
                OvTab::Timer => "timer",
                OvTab::Ticker => "ticker",
                OvTab::Logo => "logo",
            };
            let sel = self.live.ov_tab == tab;
            let Some(flag) = item_flag(&mut self.state.overlays, key) else { continue };
            let mut on = *flag;
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 52.0), Sense::click());
            let hover = resp.hovered();
            let p = ui.painter();
            p.rect(rect, 8.0, if sel { PANEL2 } else if hover { PANEL } else { Color32::TRANSPARENT }, Stroke::new(1.0_f32, if sel { ACCENT } else { Color32::TRANSPARENT }), StrokeKind::Inside);
            if sel {
                p.rect_filled(egui::Rect::from_min_size(rect.left_top() + egui::vec2(0.0, 10.0), egui::vec2(3.0, rect.height() - 20.0)), 2.0, ACCENT);
            }
            let tile = egui::Rect::from_min_size(rect.left_top() + egui::vec2(10.0, 11.0), egui::vec2(30.0, 30.0));
            p.rect_filled(tile, 8.0, if on { ACCENT } else { BORDER });
            icons::paint_icon(p, tile.shrink(7.0), icon, Color32::WHITE);
            let tx = tile.right() + 10.0;
            let room = rect.right() - 52.0 - tx;
            let clip = egui::Rect::from_min_max(egui::pos2(tx, rect.top()), egui::pos2(tx + room, rect.bottom()));
            let pc = p.with_clip_rect(clip);
            pc.text(egui::pos2(tx, rect.top() + 17.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.5), Color32::WHITE);
            pc.text(egui::pos2(tx, rect.top() + 35.0), egui::Align2::LEFT_CENTER, if sub.is_empty() { "—" } else { sub.as_str() }, egui::FontId::proportional(11.0), if on { PVW } else { MUTED });
            // the switch on the right of the row
            let sw = egui::Rect::from_min_size(egui::pos2(rect.right() - 46.0, rect.center().y - 9.0), egui::vec2(34.0, 18.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sw));
            if switch(&mut child, &mut on).on_hover_text("Hiện / ẩn trên Program").clicked() {
                if let Some(f) = item_flag(&mut self.state.overlays, key) {
                    *f = on;
                }
            } else if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.live.ov_tab = tab;
            }
            ui.add_space(2.0);
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Bấm một mục để chỉnh chi tiết bên phải; công tắc = hiện / ẩn ngay.").small().color(MUTED));
    }

    /// LAN remote, phone / iPad pages, Stream Deck and OBS links (own footer tab)
    pub(super) fn remote_dock(&mut self, ui: &mut egui::Ui) {
        self.card_remote(ui);
    }

    /// the LAN remote is running
    pub(super) fn live_remote_on(&self) -> bool {
        self.live.remote.is_some()
    }

    fn card_info(&mut self, ui: &mut egui::Ui) {
        let weather = {
            let slot = self.live.weather.lock().unwrap();
            match &slot.result {
                Some(Ok(w)) => Some((format!("{:.0}°C · {} · ẩm {:.0}% · gió {:.0} km/h", w.temp_c, w.describe(), w.humidity, w.wind_kmh), PVW)),
                Some(Err(e)) => Some((e.clone(), WARN)),
                None if slot.busy => Some(("Đang lấy thời tiết…".into(), MUTED)),
                None => None,
            }
        };
        let i = &mut self.state.overlays.info;
        let mut on = i.enabled;
        let style = Some(("info", &mut i.style, true));
        detail(ui, Icon::Clock, "Giờ · Ngày · Âm lịch", &mut on, style, 380.0, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut i.time, "Giờ");
                ui.checkbox(&mut i.seconds, "Giây");
                ui.checkbox(&mut i.date, "Ngày");
                ui.checkbox(&mut i.lunar, "Âm lịch");
            });
            let t = overlay::local_now();
            ui.label(RichText::new(format!("Hôm nay: {} · âm lịch {}", crate::lunar::weekday_name(t.day, t.month, t.year), crate::lunar::describe(t.day, t.month, t.year, true))).small().color(MUTED));
            ui.horizontal(|ui| {
                ui.checkbox(&mut i.location, "Vị trí");
                ui.add(egui::TextEdit::singleline(&mut i.place).hint_text("vd: PGD Cầu Giấy, Hà Nội").desired_width(f32::INFINITY));
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut i.weather, "Thời tiết");
                ui.add(egui::TextEdit::singleline(&mut i.weather_city).hint_text("thành phố (mặc định = vị trí)").desired_width(f32::INFINITY));
            });
            if i.weather {
                if let Some((t, c)) = &weather {
                    ui.label(RichText::new(t).small().color(*c));
                }
            }
        });
        i.enabled = on;
    }

    /// change the score with undo
    pub(super) fn score_do(&mut self, f: impl FnOnce(&mut Score)) {
        let s = &mut self.state.overlays.score;
        let before = s.snapshot();
        f(s);
        if s.snapshot() != before {
            self.live.score_undo.push(before);
            if self.live.score_undo.len() > 200 {
                self.live.score_undo.remove(0);
            }
        }
    }

    pub(super) fn score_undo(&mut self) {
        if let Some(snap) = self.live.score_undo.pop() {
            self.state.overlays.score.restore(snap);
        }
    }

    fn card_score(&mut self, ui: &mut egui::Ui) {
        let now = now_secs();
        let clock_text = self.live.match_clock.match_display(&self.state.overlays.score, now);
        let clock_running = self.live.match_clock.running();
        let can_undo = !self.live.score_undo.is_empty();
        let mut clock_op = None;
        // scoring actions run after the card (with undo)
        let mut ops: Vec<ScoreOp> = vec![];
        let mut undo = false;
        let s = &mut self.state.overlays.score;
        let mut on = s.enabled;
        let sport = s.sport;
        // the look is edited beside the settings, which use the whole score
        let mut look = std::mem::take(&mut s.style);
        let mut picked = None;
        let style = Some(("score", &mut look, true));
        detail(ui, Icon::Score, "Tỷ số trận đấu", &mut on, style, 400.0, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Môn").small().color(MUTED));
                egui::ComboBox::from_id_salt("sport").selected_text(sport.label()).width(120.0).show_ui(ui, |ui| {
                    for sp in Sport::ALL {
                        if ui.selectable_label(sp == sport, sp.label()).clicked() && sp != sport {
                            ops.push(Box::new(move |s: &mut Score| s.apply_sport(sp)));
                        }
                    }
                });
                if ui.add_enabled(can_undo, egui::Button::new("↺ Hoàn tác")).on_hover_text("Bỏ thao tác tính điểm vừa rồi").clicked() {
                    undo = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Giải").small().color(MUTED));
                ui.add(egui::TextEdit::singleline(&mut s.league).hint_text("vd: V-League 2026 · Vòng 5").desired_width(f32::INFINITY));
            });
            let labels = [s.point_label(0), s.point_label(1)];
            let serve = s.serve;
            for (n, label) in labels.iter().enumerate() {
                let (name, color) = if n == 0 { (&mut s.team_a, &mut s.color_a) } else { (&mut s.team_b, &mut s.color_b) };
                ui.horizontal(|ui| {
                    color_button(ui, color);
                    if sport.has_sets() {
                        let serving = serve as usize == n + 1;
                        if ui.add(egui::Button::new(RichText::new("●").color(if serving { Color32::from_rgb(0xff, 0xd6, 0x00) } else { MUTED })).frame(false)).on_hover_text("Bên giao bóng").clicked() {
                            ops.push(Box::new(move |s: &mut Score| s.set_serve(Some(n))));
                        }
                    }
                    ui.add(egui::TextEdit::singleline(name).desired_width(if sport.has_sets() { 82.0 } else { 96.0 }));
                    if ui.add(egui::Button::new(RichText::new("−").strong()).min_size(egui::vec2(26.0, 26.0))).on_hover_text("Trừ 1 (sửa sai)").clicked() {
                        ops.push(Box::new(move |s: &mut Score| s.add(n, -1)));
                    }
                    ui.label(RichText::new(label).size(22.0).strong().color(Color32::WHITE));
                    let tip = if sport.has_sets() { "Thắng pha bóng (tự tính set, giao bóng)" } else { "Cộng 1" };
                    if ui.add(egui::Button::new(RichText::new("+").size(16.0).strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(36.0, 26.0))).on_hover_text(tip).clicked() {
                        ops.push(Box::new(move |s: &mut Score| s.rally(n)));
                    }
                });
            }
            match sport {
                Sport::Basketball => {
                    ui.horizontal_wrapped(|ui| {
                        for (n, t) in ["A", "B"].iter().enumerate() {
                            for d in [2, 3] {
                                if ui.button(format!("{t} +{d}")).clicked() {
                                    ops.push(Box::new(move |s: &mut Score| s.add(n, d)));
                                }
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Lỗi đồng đội  {} – {}", s.fouls[0], s.fouls[1])).small().color(MUTED));
                        for (n, t) in ["A", "B"].iter().enumerate() {
                            if ui.small_button(format!("+ {t}")).clicked() {
                                ops.push(Box::new(move |s: &mut Score| s.fouls[n] += 1));
                            }
                        }
                        if ui.small_button("0").on_hover_text("Hết hiệp: lỗi về 0").clicked() {
                            ops.push(Box::new(|s: &mut Score| s.fouls = [0, 0]));
                        }
                    });
                }
                Sport::Football => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Thẻ đỏ  {} – {}", s.red[0], s.red[1])).small().color(MUTED));
                        for (n, t) in ["A", "B"].iter().enumerate() {
                            if ui.small_button(format!("+ {t}")).clicked() {
                                ops.push(Box::new(move |s: &mut Score| s.red[n] = (s.red[n] + 1).min(4)));
                            }
                        }
                        if ui.small_button("0").clicked() {
                            ops.push(Box::new(|s: &mut Score| s.red = [0, 0]));
                        }
                    });
                }
                _ => {}
            }
            if sport.has_sets() {
                let mut info = s.period_label();
                if sport == Sport::Tennis {
                    info += &format!("  ·  game {}-{}", s.games[0], s.games[1]);
                }
                if let Some(c) = s.call() {
                    info += &format!("  ·  gọi {c}");
                }
                ui.label(RichText::new(info).strong().color(ACCENT));
                if !s.sets.is_empty() {
                    let w = s.sets_won();
                    ui.label(RichText::new(format!("{} set: {}   ({}-{})", sport.set_name(), s.sets.iter().map(|x| format!("{}-{}", x[0], x[1])).collect::<Vec<_>>().join("  "), w[0], w[1])).small().color(MUTED));
                }
                ui.horizontal(|ui| {
                    if ui.button(format!("{} kế ▶", sport.set_name())).on_hover_text("Kết thúc set / ván ngay với tỷ số hiện tại").clicked() {
                        ops.push(Box::new(|s: &mut Score| s.next_set()));
                    }
                    if ui.button("↔ Đổi giao").clicked() {
                        ops.push(Box::new(|s: &mut Score| s.set_serve(None)));
                    }
                });
                egui::CollapsingHeader::new(RichText::new("⚙ Luật tính điểm").small()).id_salt("score-rules").show(ui, |ui| {
                    let r = &mut s.rules;
                    egui::Grid::new("rules").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                        ui.label(RichText::new(if sport == Sport::Tennis { "Game / set" } else { "Điểm / set" }).small());
                        ui.add(egui::DragValue::new(&mut r.points).range(1..=99));
                        ui.end_row();
                        ui.label(RichText::new(if sport == Sport::Tennis { "Super tie-break set cuối (0 = không)" } else { "Điểm set quyết định" }).small());
                        ui.add(egui::DragValue::new(&mut r.last_points).range(0..=99));
                        ui.end_row();
                        ui.label(RichText::new("Số set (best of)").small());
                        ui.horizontal(|ui| {
                            for b in [1, 3, 5, 7] {
                                ui.selectable_value(&mut r.best_of, b, b.to_string());
                            }
                        });
                        ui.end_row();
                        if sport != Sport::Tennis {
                            ui.label(RichText::new("Cách biệt / điểm trần").small());
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut r.win_by).range(1..=5));
                                ui.add(egui::DragValue::new(&mut r.cap).range(0..=99)).on_hover_text("0 = không giới hạn (cầu lông: 30)");
                            });
                            ui.end_row();
                        }
                    });
                    if sport == Sport::Pickleball {
                        ui.checkbox(&mut r.side_out, "Chỉ bên giao được điểm (side-out)");
                        ui.checkbox(&mut r.doubles, "Đánh đôi (người giao 1, 2)");
                    }
                    if sport == Sport::Tennis {
                        ui.checkbox(&mut r.golden_point, "Golden point (không AD)");
                    }
                });
            }
            ui.horizontal(|ui| {
                if !sport.has_sets() || !s.period.is_empty() {
                    ui.add(egui::TextEdit::singleline(&mut s.period).hint_text(if sport.has_sets() { "Tự động" } else { "Hiệp 1" }).desired_width(70.0));
                }
                if ui.button("Trận mới").on_hover_text("Về 0, xoá các set").clicked() {
                    ops.push(Box::new(|s: &mut Score| s.reset_match()));
                }
                if ui.button("↔ Đổi bên").clicked() {
                    ops.push(Box::new(|s: &mut Score| s.swap_sides()));
                }
            });
            if !sport.has_sets() {
                ui.separator();
                // match clock
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.clock, "Đồng hồ trận");
                    ui.label(RichText::new(&clock_text).size(18.0).strong().color(if clock_running { PVW } else { Color32::WHITE }));
                });
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new(if clock_running { "⏸ Dừng" } else { "▶ Chạy" }).color(Color32::WHITE)).fill(if clock_running { PGM } else { ACCENT })).clicked() {
                        clock_op = Some("toggle");
                        s.clock = true;
                    }
                    if ui.button("⟲ Về 0").clicked() {
                        clock_op = Some("reset");
                    }
                    ui.selectable_value(&mut s.clock_mode, TimerMode::Up, "Đếm lên");
                    ui.selectable_value(&mut s.clock_mode, TimerMode::Down, "Đếm ngược");
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Hiệp").small().color(MUTED));
                    let presets: &[u32] = if sport == Sport::Basketball { &[10, 12, 8] } else { &[45, 20, 12, 10] };
                    for &m in presets {
                        if ui.selectable_label(s.half_s == m * 60, format!("{m}p")).on_hover_text("Độ dài 1 hiệp (dùng khi đếm ngược)").clicked() {
                            s.half_s = m * 60;
                        }
                    }
                    ui.label(RichText::new("Bù giờ").small().color(MUTED));
                    ui.add(egui::TextEdit::singleline(&mut s.added).hint_text("+3").desired_width(34.0));
                });
            }
            egui::CollapsingHeader::new(RichText::new("🖼 Logo đội & giải").small()).id_salt("score-logos").show(ui, |ui| {
                file_row(ui, "Logo đội A", &mut s.logo_a);
                file_row(ui, "Logo đội B", &mut s.logo_b);
                file_row(ui, "Logo giải", &mut s.league_logo);
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Kiểu bảng").small().color(MUTED));
                if ui.selectable_label(s.layout == ScoreLayout::Bar, "➖ 1 thanh").clicked() {
                    s.layout = ScoreLayout::Bar;
                    picked = Some(ScoreLayout::Bar);
                }
                if ui.selectable_label(s.layout == ScoreLayout::Stacked, "☰ 2 dòng").on_hover_text("Hợp với môn tính set: hiện cột từng set").clicked() {
                    s.layout = ScoreLayout::Stacked;
                    picked = Some(ScoreLayout::Stacked);
                }
            });
        });
        s.style = look;
        match picked {
            Some(ScoreLayout::Bar) if s.style.corner != Corner::TopCenter && s.style.corner.v() == 0.0 => s.style.corner = Corner::TopCenter,
            Some(ScoreLayout::Stacked) if s.style.corner == Corner::TopCenter => s.style.corner = Corner::TopLeft,
            _ => {}
        }
        s.enabled = on;
        for op in ops {
            self.score_do(op);
        }
        if undo {
            self.score_undo();
        }
        match clock_op {
            Some("toggle") => self.live.match_clock.toggle(),
            Some("reset") => self.live.match_clock.reset(),
            _ => {}
        }
    }

    fn card_timer(&mut self, ui: &mut egui::Ui) {
        let now = now_secs();
        let (text, warn, done) = self.live.timer.display(&self.state.overlays.timer, now);
        let running = self.live.timer.running();
        let t = &mut self.state.overlays.timer;
        let mut on = t.enabled;
        let mut action = None;
        let dur = &mut self.live.dur_input;
        let mut big_on = false;
        let style = Some(("timer", &mut t.style, true));
        detail(ui, Icon::Timer, "Đồng hồ đếm", &mut on, style, 380.0, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut t.mode, TimerMode::Down, "Đếm ngược");
                ui.selectable_value(&mut t.mode, TimerMode::Up, "Bấm giờ");
            });
            ui.label(RichText::new(if done { "HẾT GIỜ".to_string() } else { text }).size(28.0).strong().color(if warn || done { PGM } else { Color32::WHITE }));
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(if running { "⏸ Dừng" } else { "▶ Chạy" }).color(Color32::WHITE)).fill(if running { PGM } else { ACCENT })).clicked() {
                    action = Some("toggle");
                }
                if ui.button("⟲ Về đầu").clicked() {
                    action = Some("reset");
                }
            });
            if t.mode == TimerMode::Down {
                ui.horizontal_wrapped(|ui| {
                    for m in [1u32, 3, 5, 10, 15, 30] {
                        if ui.selectable_label(t.duration_s == m * 60, format!("{m}p")).clicked() {
                            t.duration_s = m * 60;
                            action = Some("reset");
                        }
                    }
                    let r = ui.add(egui::TextEdit::singleline(dur).hint_text("mm:ss").desired_width(52.0));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        if let Some(d) = overlay::parse_duration(dur) {
                            t.duration_s = d;
                            action = Some("reset");
                        }
                    }
                });
            }
            ui.add(egui::TextEdit::singleline(&mut t.label).hint_text("Nhãn, vd: Thời gian phát biểu").desired_width(f32::INFINITY));
            big_on = ui.checkbox(&mut t.big, "Số thật to").changed() && t.big;
        });
        if big_on {
            t.style.corner = Corner::Center;
        }
        t.enabled = on;
        match action {
            Some("toggle") => self.live.timer.toggle(),
            Some("reset") => self.live.timer.reset(),
            _ => {}
        }
    }

    fn card_ticker(&mut self, ui: &mut egui::Ui) {
        let t = &mut self.state.overlays.ticker;
        let ds = &mut self.state.overlays.ticker_data;
        let feed = &self.live.ticker_feed;
        let mut act = None;
        let mut on = t.enabled;
        let style = Some(("ticker", &mut t.style, false));
        detail(ui, Icon::Ticker, "Chữ chạy", &mut on, style, 420.0, |ui| {
            ui.add(egui::TextEdit::singleline(&mut t.label).hint_text("Nhãn, vd: TIN NHANH").desired_width(f32::INFINITY));
            ui.add_enabled(!ds.active(), egui::TextEdit::multiline(&mut t.text).hint_text("Nội dung chạy chân màn hình").desired_rows(3).desired_width(f32::INFINITY));
            act = super::data::data_section(ui, ds, feed, false);
            ui.horizontal(|ui| {
                ui.label("Tốc độ");
                ui.add(egui::Slider::new(&mut t.speed, 40.0..=400.0).show_value(false));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Vị trí").small().color(MUTED));
                ui.selectable_value(&mut t.top, false, "↓ Chân màn hình");
                ui.selectable_value(&mut t.top, true, "↑ Đỉnh màn hình");
            });
        });
        t.enabled = on;
        if let Some(a) = act {
            self.data_act(false, a);
        }
    }

    fn card_logo(&mut self, ui: &mut egui::Ui) {
        let l = &mut self.state.overlays.logo;
        let mut on = l.enabled;
        detail(ui, Icon::Image, "Logo", &mut on, None, 380.0, |ui| {
            file_row(ui, "File logo (PNG trong suốt)", &mut l.path);
            ui.label(RichText::new("Vị trí").small().color(MUTED));
            ui.horizontal(|ui| {
                corner_grid(ui, &mut l.corner);
                ui.vertical(|ui| {
                    nudge(ui, &mut l.dx, &mut l.dy);
                });
            });
            ui.add(egui::Slider::new(&mut l.size, 4.0..=40.0).text("Cỡ %"));
            ui.add(egui::Slider::new(&mut l.opacity, 0.1..=1.0).text("Độ đậm"));
        });
        l.enabled = on;
    }

    fn card_remote(&mut self, ui: &mut egui::Ui) {
        const PAGES: [(&str, &str, &str, Icon); 6] = [
            ("/", "Bảng điều khiển", "CUT/AUTO, nguồn, tên khách, tỷ số…", Icon::Remote),
            ("/score", "Chấm điểm", "Trọng tài / người chấm chạm bên thắng pha bóng", Icon::Score),
            ("/overlay", "Lớp phủ OBS", "Browser Source 1920×1080, nền trong suốt", Icon::Layers),
            ("/draw", "Vẽ iPad", "Khoanh, gạch chân, mũi tên lên slide", Icon::Pip),
            ("/deck", "Stream Deck", "Nút 5×3 trên điện thoại + plugin", Icon::Iso),
            ("/tally", "Đèn Tally", "Điện thoại cạnh camera: đỏ lên sóng, xanh preview", Icon::Live),
        ];
        let sel = self.live.qr_page.min(5) as usize;
        let base = self.remote_page("/");
        let url = self.remote_page(PAGES[sel].0);
        let error = self.live.remote_error.as_ref().map(|(e, _)| e.clone());
        let mut on = self.state.settings.remote_enabled;
        let mut copy = None;
        let mut new_key = false;
        let mut qr_page = self.live.qr_page;
        // title line: on/off, port, new key
        ui.horizontal(|ui| {
            icons::icon_tile(ui, Icon::Remote, 26.0, ACCENT.gamma_multiply(0.25), ACCENT.gamma_multiply(1.4));
            ui.label(RichText::new("Điều khiển từ xa").size(15.0).strong().color(Color32::WHITE));
            ui.add_space(14.0);
            switch(ui, &mut on).on_hover_text("Bật / tắt điều khiển qua mạng");
            ui.label(RichText::new(if on { "Đang bật" } else { "Đang tắt" }).strong().color(if on { PVW } else { MUTED }));
            ui.add_space(14.0);
            ui.label(RichText::new("Cổng").small().color(MUTED));
            ui.add(egui::DragValue::new(&mut self.state.settings.remote_port).range(1024..=65000));
            if ui.button("Đổi mã").on_hover_text("Tạo mã truy cập mới (link cũ hết hiệu lực)").clicked() {
                new_key = true;
            }
            ui.add_space(10.0);
            ui.add(egui::Label::new(RichText::new("điện thoại, iPad, Stream Deck, Companion, OBS — cùng mạng Wi-Fi / LAN").small().color(MUTED)).truncate());
        });
        ui.add_space(8.0);
        // below: the QR as big as the dock allows on the left; pages, link and help on the right,
        // scrolling up and down when the dock is short
        let body = ui.available_rect_before_wrap();
        let side = (body.height() - 2.0).clamp(110.0, 200.0);
        let qr_rect = egui::Rect::from_min_size(body.min, egui::vec2(side, side));
        match &url {
            Some(u) => {
                let mut q = ui.new_child(egui::UiBuilder::new().max_rect(qr_rect));
                self.qr(&mut q, u, side);
            }
            None => {
                let p = ui.painter();
                p.rect(qr_rect, 8.0, BG, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
                p.text(qr_rect.center(), egui::Align2::CENTER_CENTER, "QR", egui::FontId::proportional(28.0), BORDER);
            }
        }
        let right = egui::Rect::from_min_max(egui::pos2(qr_rect.right() + 16.0, body.top()), body.max);
        let mut side_ui = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min)));
        egui::ScrollArea::vertical().id_salt("remote-body").auto_shrink([false, false]).show(&mut side_ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (i, (_, name, tip, icon)) in PAGES.iter().enumerate() {
                    let chosen = qr_page as usize == i;
                    let look = icons::Pill { fill: if chosen { ACCENT } else { PANEL2 }, stroke: if chosen { ACCENT } else { BORDER }, height: 28.0, size: 13.0, ..icons::Pill::tab(chosen) };
                    if icons::pill(ui, Some(*icon), name, look).on_hover_text(*tip).clicked() {
                        qr_page = i as u8;
                    }
                }
            });
            ui.add_space(8.0);
            match (&url, &error) {
                (Some(u), _) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        egui::Frame::new().fill(BG).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
                            ui.label(RichText::new(u).monospace().size(12.5).color(PVW));
                        });
                        if ui.add(egui::Button::new(RichText::new("Copy link").color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(0.0, 26.0))).clicked() {
                            copy = Some(u.clone());
                        }
                        if qr_page == 4 && ui.add(egui::Button::new(RichText::new("Copy link cho plugin").color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(0.0, 26.0))).on_hover_text("Dán vào ô \"Link\" của plugin Haidangshow trong app Stream Deck").clicked() {
                            copy = base.clone();
                        }
                        if ui.add(egui::Button::new("Copy API mẫu").min_size(egui::vec2(0.0, 26.0))).on_hover_text("Lệnh đội A thắng 1 pha bóng, dán vào Companion (Generic HTTP → GET)").clicked() {
                            let root = base.as_deref().unwrap_or(u).split('?').next().unwrap_or(u).trim_end_matches('/');
                            copy = Some(format!("{root}/api/cmd?k={}&action=point&team=a", self.state.settings.remote_key));
                        }
                    });
                    ui.add_space(6.0);
                    let how = match qr_page {
                        1 => "Quét bằng điện thoại của người chấm (cùng Wi-Fi): chạm bên thắng pha bóng, có hoàn tác.",
                        2 => "OBS → Nguồn + → Browser → dán link, Rộng 1920, Cao 1080. Nền trong suốt, chỉ có đồ hoạ (tỷ số, tên, giờ…).",
                        3 => "Quét bằng iPad (cùng Wi-Fi) → vẽ bằng Apple Pencil hoặc ngón tay lên hình Program. Bật \"Chỉ bút\" để tay chạm không vẽ nhầm.",
                        5 => "Mỗi người quay mở link trên điện thoại, chọn camera của mình: cả màn hình ĐỎ khi camera đang lên sóng (cả PiP, bố cục), XANH khi ở Preview, rung khi lên sóng. Thêm &n=2 vào link để mở thẳng camera số 2.",
                        4 => "Điện thoại: 3 trang nút 5×3 (Điều khiển, Trình chiếu, Thể thao), bấm \"Sửa nút\" để đổi. Plugin Stream Deck / Stream Deck Mobile: bấm \"Copy link cho plugin\" rồi dán vào ô Link.",
                        _ => "Quét bằng điện thoại (cùng Wi-Fi): CUT/AUTO, chọn nguồn, tên khách, chữ chạy, đồng hồ, tỷ số, laser.",
                    };
                    ui.label(RichText::new(how).color(MUTED));
                    if qr_page == 5 {
                        ui.add_space(4.0);
                        ui.checkbox(&mut self.state.settings.vmix_tally, "Giả lập tally vMix (cổng 8099)").on_hover_text("Cho Tally Arbiter, đèn tally Wi-Fi và phần mềm viết cho vMix: thêm nguồn kiểu vMix, IP máy này. Chỉ gửi trạng thái, không nhận lệnh điều khiển.");
                        match (&self.live.vmix, &self.live.vmix_error) {
                            (_, Some(e)) => {
                                ui.label(RichText::new(e).small().color(WARN));
                            }
                            (Some(_), _) => {
                                ui.label(RichText::new(format!("Đang chạy: {}:8099 · số nguồn = thứ tự ô nguồn", remote::local_ip())).small().color(PVW));
                            }
                            _ => {}
                        }
                    }
                }
                (None, Some(e)) => {
                    ui.label(RichText::new(e).color(WARN));
                }
                _ => {
                    ui.label(RichText::new("Đang tắt — bật công tắc ở trên để điện thoại, iPad, Stream Deck điều khiển được và có link, mã QR.").color(MUTED));
                }
            }
        });
        ui.allocate_rect(body, Sense::hover());
        self.live.qr_page = qr_page;
        self.state.settings.remote_enabled = on;
        if new_key {
            self.state.settings.remote_key = remote::new_key();
        }
        if let Some(c) = copy {
            ui.ctx().copy_text(c);
            self.toast("Đã copy");
        }
    }
}
