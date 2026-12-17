//! "📡 Livestream": go live to YouTube / Facebook / TikTok / RTMP and feed OBS, with automatic
//! reconnection. The stream keys stay in the local settings file and are hidden on screen.

use super::live::switch;
use super::{App, Dock, ACCENT, BG, BORDER, MUTED, PGM, PVW, WARN};
use crate::gpu::FrameSlot;
use crate::stream::{self, Platform, Quality, Streamer, Target};
use eframe::egui::{self, Color32, RichText, Stroke};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct GoLive {
    streamer: Option<Streamer>,
    /// the operator wants to be live (keeps reconnecting)
    want: bool,
    retry_at: Option<Instant>,
    attempts: u32,
    error: Option<String>,
    show_keys: bool,
    /// when the current try started (to reset the attempt count once stable)
    since: Option<Instant>,
}

impl GoLive {
    pub(super) fn slot(&self) -> Option<FrameSlot> {
        self.streamer.as_ref().map(|s| s.frame_slot())
    }

    /// the operator asked to be live (connected or reconnecting)
    pub(super) fn wanted(&self) -> bool {
        self.want || self.streamer.is_some()
    }

    /// for the LAN remote: wanted, connected, elapsed seconds, elapsed text
    pub(super) fn remote_json(&self) -> serde_json::Value {
        let (on, secs) = match &self.streamer {
            Some(s) => (true, s.elapsed().as_secs()),
            None => (false, 0),
        };
        let health = self.health().map(|(l, t, _)| serde_json::json!({"level": l, "text": t}));
        serde_json::json!({"want": self.want, "on": on, "secs": secs, "text": fmt_time(Duration::from_secs(secs)), "health": health, "error": self.error})
    }

    /// for the program status bar: (0 good / 1 weak / 2 bad, short text, explanation);
    /// None when not live
    pub(super) fn health(&self) -> Option<(u8, String, String)> {
        if !self.want && self.streamer.is_none() {
            return None;
        }
        let Some(st) = &self.streamer else {
            return Some((2, "LIVE mất kết nối".into(), "Đang thử kết nối lại nơi phát".into()));
        };
        let p = st.progress();
        let level = if p.frames == 0 {
            1
        } else if p.speed < 0.9 {
            2
        } else if p.speed < 0.97 || !p.failed.is_empty() {
            1
        } else {
            0
        };
        let mbps = if p.kbps > 0.0 { format!(" · {:.1} Mb/s", p.kbps / 1000.0) } else { String::new() };
        let why = match level {
            0 => format!("Phát ổn định (tốc độ {:.2}×)", p.speed.max(0.0)),
            1 if !p.failed.is_empty() => format!("Một nơi phát bị lỗi: {}", p.failed.join(", ")),
            1 => format!("Mạng/máy hơi chậm (tốc độ {:.2}×): giảm chất lượng phát nếu kéo dài", p.speed.max(0.0)),
            _ => format!("Mạng/máy không theo kịp (tốc độ {:.2}×): giảm chất lượng phát hoặc tắt bớt nơi phát", p.speed.max(0.0)),
        };
        Some((level, format!("LIVE {}{mbps}", fmt_time(st.elapsed())), why))
    }
}

fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

impl App {
    fn start_stream(&mut self) -> Result<(), String> {
        let s = &self.state.settings;
        let st = Streamer::start(&s.stream, (s.width, s.height), s.fps, Some(self.engine.tap_master()))?;
        self.golive.streamer = Some(st);
        self.golive.since = Some(Instant::now());
        self.golive.error = None;
        Ok(())
    }

    pub(super) fn go_live(&mut self) {
        self.golive.want = true;
        self.golive.attempts = 0;
        self.golive.retry_at = None;
        match self.start_stream() {
            Ok(()) => {
                let names = self.golive.streamer.as_ref().map(|s| s.names.join(", ")).unwrap_or_default();
                self.toast(format!("Đang phát trực tiếp: {names}"));
            }
            Err(e) => {
                self.golive.want = false;
                self.golive.error = Some(e.clone());
                self.dock = Dock::Live;
                self.toast(format!("Chưa phát được: {e}"));
            }
        }
    }

    pub(super) fn stop_live(&mut self) {
        self.golive.want = false;
        self.golive.retry_at = None;
        if let Some(s) = self.golive.streamer.take() {
            // FFmpeg ends the stream cleanly; never block the window for long
            std::thread::spawn(move || s.stop());
        }
        self.toast("Đã dừng phát trực tiếp");
    }

    /// every frame: notice a dropped stream and reconnect
    pub(super) fn watch_live(&mut self) {
        if let Some(st) = self.golive.streamer.as_mut() {
            if st.is_alive() {
                if self.golive.since.is_some_and(|t| t.elapsed() > Duration::from_secs(30)) {
                    self.golive.attempts = 0;
                }
                return;
            }
            let e = st.last_error().unwrap_or_else(|| "kết nối bị ngắt".into());
            self.golive.streamer = None;
            self.golive.error = Some(e.clone());
            if self.golive.want && self.state.settings.stream.auto_reconnect {
                self.golive.attempts += 1;
                let wait = (2 * self.golive.attempts).min(30);
                self.golive.retry_at = Some(Instant::now() + Duration::from_secs(wait as u64));
                self.toast(format!("Mất kết nối livestream ({e}). Thử lại sau {wait} giây…"));
            } else {
                self.golive.want = false;
                self.toast(format!("Livestream dừng: {e}"));
            }
            return;
        }
        if self.golive.want && self.golive.retry_at.is_some_and(|t| Instant::now() >= t) {
            self.golive.retry_at = None;
            if let Err(e) = self.start_stream() {
                self.golive.attempts += 1;
                let wait = (2 * self.golive.attempts).min(30);
                self.golive.error = Some(e);
                self.golive.retry_at = Some(Instant::now() + Duration::from_secs(wait as u64));
            }
        }
    }

    /// header button next to REC
    pub(super) fn live_button(&mut self, ui: &mut egui::Ui) {
        let reconnecting = self.golive.want && self.golive.streamer.is_none();
        let (text, fill) = match &self.golive.streamer {
            Some(s) => (format!("LIVE {}", fmt_time(s.elapsed())), Some(PGM)),
            None if reconnecting => ("Đang nối lại…".to_string(), Some(WARN)),
            None => ("LIVE".to_string(), None),
        };
        let tip = if self.golive.want { "Đang phát — bấm để xem trạng thái / dừng" } else { "Phát trực tiếp lên YouTube, Facebook, TikTok, RTMP, OBS" };
        if super::icons::pill(ui, Some(super::icons::Icon::Live), &text, super::icons::Pill::status(fill)).on_hover_text(tip).clicked() {
            let ready = { stream::outputs(&self.state.settings.stream) };
            if self.golive.want || ready.0.is_empty() || !ready.1.is_empty() {
                self.dock = Dock::Live;
            } else if self.state.settings.safety.checklist {
                self.open_checklist();
            } else {
                self.go_live();
            }
        }
    }

    pub(super) fn live_dock(&mut self, ui: &mut egui::Ui) {
        let live = self.golive.want;
        let remote_overlay = self.remote_page("/overlay");
        let mut copy = None;
        let mut action = None;
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                // ---- destinations
                ui.vertical(|ui| {
                    ui.set_width(470.0);
                    ui.label(RichText::new("NƠI PHÁT").small().strong().color(MUTED));
                    let show = self.golive.show_keys;
                    let st = &mut self.state.settings.stream;
                    let mut remove = None;
                    ui.add_enabled_ui(!live, |ui| {
                        for (i, t) in st.targets.iter_mut().enumerate() {
                            egui::Frame::new().fill(BG).stroke(Stroke::new(1.0_f32, if t.enabled { ACCENT } else { BORDER })).corner_radius(8).inner_margin(6).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    switch(ui, &mut t.enabled);
                                    let before = t.platform;
                                    egui::ComboBox::from_id_salt(("plat", i)).selected_text(t.platform.label()).width(96.0).show_ui(ui, |ui| {
                                        for p in Platform::ALL {
                                            ui.selectable_value(&mut t.platform, p, p.label());
                                        }
                                    });
                                    if t.platform != before {
                                        t.server = t.platform.default_server().into();
                                    }
                                    ui.add(egui::TextEdit::singleline(&mut t.server).hint_text("Server: rtmp://…").desired_width(170.0));
                                    ui.add(egui::TextEdit::singleline(&mut t.key).password(!show).hint_text("Khoá luồng").desired_width(110.0));
                                    if ui.small_button("×").on_hover_text("Bỏ nơi phát này").clicked() {
                                        remove = Some(i);
                                    }
                                });
                                ui.label(RichText::new(t.platform.help()).small().color(MUTED));
                            });
                        }
                    });
                    if let Some(i) = remove {
                        st.targets.remove(i);
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!live, egui::Button::new("+ Thêm nơi phát")).clicked() {
                            st.targets.push(Target::of(Platform::Custom));
                        }
                        ui.checkbox(&mut self.golive.show_keys, "Hiện khoá").on_hover_text("Khoá luồng chỉ lưu trên máy này. Đừng chia sẻ màn hình khi đang hiện khoá.");
                    });
                });
                ui.separator();
                // ---- quality
                ui.vertical(|ui| {
                    ui.set_width(210.0);
                    let st = &mut self.state.settings.stream;
                    ui.label(RichText::new("CHẤT LƯỢNG").small().strong().color(MUTED));
                    ui.add_enabled_ui(!live, |ui| {
                        for q in Quality::ALL {
                            ui.radio_value(&mut st.quality, q, q.label());
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Âm thanh").small());
                            for a in [96u32, 128, 160] {
                                ui.selectable_value(&mut st.audio_kbps, a, format!("{a}k"));
                            }
                        });
                    });
                    ui.checkbox(&mut st.auto_reconnect, "Tự nối lại khi rớt mạng");
                    let n = st.targets.iter().filter(|t| t.enabled).count() as u32;
                    if n > 0 {
                        let need = (st.quality.kbps() + st.audio_kbps) as f32 * n as f32 * 1.3 / 1000.0;
                        ui.label(RichText::new(format!("Upload cần ≥ {need:.0} Mbps ({n} nơi phát). Mã hoá 1 lần dùng chung, thêm nơi phát chỉ tốn mạng.")).small().color(MUTED));
                    }
                    ui.label(RichText::new(if cfg!(target_os = "macos") { "Mã hoá bằng chip Apple (VideoToolbox), keyframe 2 s, CBR." } else { "Mã hoá x264 veryfast, keyframe 2 s, CBR." }).small().color(MUTED));
                });
                ui.separator();
                // ---- OBS
                ui.vertical(|ui| {
                    ui.set_width(250.0);
                    let st = &mut self.state.settings.stream;
                    ui.label(RichText::new("KẾT NỐI OBS").small().strong().color(MUTED));
                    ui.add_enabled_ui(!live, |ui| {
                        ui.checkbox(&mut st.obs, "Gửi Program vào OBS (UDP)");
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Máy OBS").small());
                            ui.add(egui::TextEdit::singleline(&mut st.obs_host).desired_width(100.0));
                            ui.add(egui::DragValue::new(&mut st.obs_port).range(1024..=65000));
                        });
                    });
                    let url = st.obs_url();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&url).monospace().color(PVW));
                        if ui.small_button("Copy").clicked() {
                            copy = Some(url.clone());
                        }
                    });
                    ui.label(RichText::new("OBS → Nguồn + → Media Source → bỏ \"Local File\" → Input: link trên, Input Format: mpegts. Máy OBS khác: nhập IP máy đó.").small().color(MUTED));
                    ui.label(RichText::new("Hoặc NDI: bật NDI ở ⚙ Cài đặt, OBS cài plugin DistroAV.").small().color(MUTED));
                    match &remote_overlay {
                        Some(u) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Chỉ lớp phủ (Browser Source):").small());
                                if ui.small_button("Copy link").clicked() {
                                    copy = Some(u.clone());
                                }
                            });
                        }
                        None => {
                            ui.label(RichText::new("Bật 📱 Điều khiển từ xa (Lớp phủ) để có link lớp phủ cho OBS Browser Source.").small().color(MUTED));
                        }
                    }
                });
                ui.separator();
                // ---- status
                ui.vertical(|ui| {
                    ui.set_width(230.0);
                    ui.label(RichText::new("TRẠNG THÁI").small().strong().color(MUTED));
                    let (label, fill) = if live { ("⏹  DỪNG PHÁT", PGM) } else { ("📡  BẮT ĐẦU PHÁT", ACCENT) };
                    if ui.add(egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::WHITE)).fill(fill).min_size(egui::vec2(220.0, 40.0))).clicked() {
                        action = Some(!live);
                    }
                    match &self.golive.streamer {
                        Some(s) => {
                            let p = s.progress();
                            ui.label(RichText::new(format!("● LIVE  {}", fmt_time(s.elapsed()))).strong().color(PGM));
                            ui.label(RichText::new(format!("{} · {}x{} · {} kbps", s.names.join(" + "), s.size.0, s.size.1, s.kbps)).small());
                            let speed_ok = p.speed == 0.0 || p.speed >= 0.95;
                            ui.label(RichText::new(format!("Tốc độ {:.2}x · rớt {} khung", p.speed, p.dropped)).small().color(if speed_ok { PVW } else { WARN }));
                            if !speed_ok {
                                ui.label(RichText::new("Không kịp thời gian thực: giảm chất lượng hoặc bớt nơi phát.").small().color(WARN));
                            }
                            for f in &p.failed {
                                ui.label(RichText::new(format!("⚠ Nơi phát lỗi {f}")).small().color(WARN));
                            }
                        }
                        None if live => {
                            let wait = self.golive.retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_secs()).unwrap_or(0);
                            ui.label(RichText::new(format!("Đang nối lại… ({wait} s, lần {})", self.golive.attempts)).color(WARN));
                        }
                        None => {
                            ui.label(RichText::new("Chưa phát").color(MUTED));
                        }
                    }
                    if let Some(e) = &self.golive.error {
                        ui.label(RichText::new(e).small().color(WARN));
                    }
                });
            });
        });
        if let Some(c) = copy {
            ui.ctx().copy_text(c);
            self.toast("Đã copy");
        }
        match action {
            Some(true) => self.go_live(),
            Some(false) => self.stop_live(),
            None => {}
        }
    }
}
