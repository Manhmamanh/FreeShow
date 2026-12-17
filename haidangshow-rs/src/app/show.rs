//! "Tương tác" desk: audience comments (Social Stream Ninja, API, typed in), poll, lucky draw,
//! "starting soon" countdown page and the emergency slate. What is on air is `Desk::show`,
//! copied into the overlay scene every frame.

use super::icons::{self, Icon};
use super::live::want;
use super::{App, ACCENT, BG, MUTED, PANEL, PANEL2, PGM, PVW, WARN};
use crate::comments::{FeedStatus, SsnFeed};
use crate::gpu::now_secs;
use crate::overlay::{platform_label, Comment, LuckyDraw, PollOption, Show, DRAW_SPIN_SECS};
use crate::remote::Command;
use eframe::egui::{self, Color32, RichText};
use std::collections::HashSet;

/// comments kept in the list
const MAX_COMMENTS: usize = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ShowTab {
    #[default]
    Comments,
    Poll,
    Draw,
    Countdown,
    Slate,
    Macros,
}

#[derive(Default)]
pub(super) struct Desk {
    pub(super) show: Show,
    pub(super) tab: ShowTab,
    /// newest first
    pub(super) comments: Vec<Comment>,
    next_id: u64,
    feed: Option<SsnFeed>,
    /// the operator wants the Social Stream Ninja feed on
    pub(super) feed_on: bool,
    /// when the comment on air goes away by itself (now_secs)
    comment_until: Option<f64>,
    manual_name: String,
    manual_text: String,
    manual_platform: String,
    show_session: bool,
    /// chat answers "1", "A"… count as votes (once per viewer)
    pub(super) poll_from_chat: bool,
    voters: HashSet<String>,
    /// winners of this session, newest last
    pub(super) winners: Vec<String>,
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

impl App {
    // ------------------------------------------------------------ per frame

    pub(super) fn sync_show(&mut self) {
        let now = now_secs();
        // Social Stream Ninja on / off / other session
        let session = crate::comments::session_from(&self.state.settings.ssn_session);
        let want_feed = self.live.desk.feed_on && !session.is_empty();
        match &self.live.desk.feed {
            Some(f) if !want_feed || f.session != session => self.live.desk.feed = None,
            None if want_feed => self.live.desk.feed = Some(SsnFeed::start(&session)),
            _ => {}
        }
        let incoming: Vec<Comment> = self.live.desk.feed.as_ref().map(|f| f.comments.try_iter().collect()).unwrap_or_default();
        for c in incoming {
            self.add_comment(c);
        }
        if self.live.desk.comment_until.is_some_and(|t| now >= t) {
            self.live.desk.comment_until = None;
            self.live.desk.show.comment = None;
        }
    }

    /// a new comment in the list (and on air when "show at once" is on); also counts chat votes
    pub(super) fn add_comment(&mut self, mut c: Comment) {
        let d = &mut self.live.desk;
        if c.id != 0 && d.comments.iter().any(|o| o.id == c.id && o.platform == c.platform) {
            return;
        }
        d.next_id += 1;
        if c.id == 0 {
            c.id = 1_000_000_000 + d.next_id;
        }
        // "1", "A", "b"… while a poll is open
        if d.poll_from_chat {
            if let Some(p) = d.show.poll.as_mut() {
                let who = format!("{}|{}", c.platform, c.name.to_lowercase());
                let t = c.text.trim();
                if t.chars().count() <= 2 && !d.voters.contains(&who) && p.vote(t) {
                    d.voters.insert(who);
                }
            }
        }
        d.comments.insert(0, c.clone());
        d.comments.truncate(MAX_COMMENTS);
        if self.state.show.comment_auto {
            self.feature_comment(c);
        }
    }

    pub(super) fn feature_comment(&mut self, c: Comment) {
        let now = now_secs();
        let secs = self.state.show.comment_secs;
        let d = &mut self.live.desk;
        d.show.comment = Some(c);
        d.show.comment_at = now;
        d.comment_until = (secs > 0.5).then_some(now + secs as f64);
    }

    fn hide_comment(&mut self) {
        self.live.desk.show.comment = None;
        self.live.desk.comment_until = None;
    }

    pub(super) fn start_countdown(&mut self, minutes: Option<f32>) {
        let mut c = self.state.show.countdown.clone();
        if let Some(m) = minutes {
            c.minutes = m;
            c.until.clear();
            self.state.show.countdown.minutes = m;
        }
        let secs = match crate::state::parse_clock(&c.until) {
            // until a clock time today (already past: zero)
            Some((h, m)) => {
                let t = crate::overlay::local_now();
                ((h as i64 * 3600 + m as i64 * 60) - (t.hour * 3600 + t.min * 60 + t.sec)).max(0) as f64
            }
            None => (c.minutes.max(0.0) * 60.0) as f64,
        };
        let end = now_secs() + secs;
        self.live.desk.show.countdown = Some((c, end));
    }

    pub(super) fn show_poll(&mut self) {
        let mut p = self.state.show.poll.clone();
        p.options.retain(|o| !o.label.trim().is_empty());
        for o in &mut p.options {
            o.votes = 0;
        }
        p.closed = false;
        self.live.desk.voters.clear();
        self.live.desk.show.poll = Some(p);
    }

    pub(super) fn draw_names(&self) -> Vec<String> {
        self.state.show.draw_names.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
    }

    /// spin the lucky draw; false when there is nobody to draw
    pub(super) fn start_draw(&mut self) -> bool {
        use rand::Rng;
        let names = self.draw_names();
        if names.is_empty() {
            self.toast("Bốc thăm: danh sách tên đang trống");
            return false;
        }
        let winner = rand::thread_rng().gen_range(0..names.len());
        let name = names[winner].clone();
        self.live.desk.show.draw = Some(LuckyDraw { title: self.state.show.draw_title.clone(), names: names.clone(), start: now_secs(), winner });
        self.live.desk.winners.push(name.clone());
        if self.state.show.draw_remove_winner {
            // the winner leaves the list (the picture keeps the list it spun on)
            let mut rest = names;
            rest.remove(winner);
            self.state.show.draw_names = rest.join("\n");
        }
        true
    }

    pub(super) fn slate_on(&self) -> bool {
        self.live.desk.show.slate.is_some()
    }

    pub(super) fn set_slate(&mut self, on: bool) {
        self.live.desk.show.slate = on.then(|| self.state.show.slate.clone());
    }

    // ------------------------------------------------------------ remote (LAN API, deck)

    /// comment / poll / draw / countdown / slate commands; false when the action is not one of them
    pub(super) fn show_remote(&mut self, c: &Command) -> bool {
        let op = c.get("op");
        match c.action.as_str() {
            // template&op=next|reload|action&id=ID  (HTML / OGraf lower third)
            "template" => {
                match op.unwrap_or("next") {
                    "next" => {
                        if let Some(p) = &self.live.titles.template {
                            p.next();
                        }
                    }
                    "reload" => {
                        if let Some(p) = self.live.titles.template.as_mut() {
                            p.reload();
                        }
                        self.live.titles.info = None;
                    }
                    "action" => {
                        if let (Some(p), Some(id)) = (&self.live.titles.template, c.get("id")) {
                            p.custom_action(id);
                        }
                    }
                    _ => return false,
                }
            }
            "comment" => match op.unwrap_or("add") {
                "add" => {
                    let text = c.get("text").unwrap_or("").trim().to_string();
                    if !text.is_empty() {
                        let com = Comment { id: 0, name: c.get("name").unwrap_or("Khán giả").trim().to_string(), text, platform: c.get("platform").unwrap_or("").trim().to_lowercase(), donation: c.get("donation").unwrap_or("").trim().to_string() };
                        let feature = c.get("show").is_some_and(|v| matches!(v, "1" | "true" | "on"));
                        self.add_comment(com.clone());
                        if feature {
                            if let Some(first) = self.live.desk.comments.first().cloned() {
                                self.feature_comment(first);
                            }
                        }
                    }
                }
                // show the newest, or the one with this id
                "show" | "latest" => {
                    let id = c.get("id").and_then(|i| i.parse::<u64>().ok());
                    let pick = match id {
                        Some(id) => self.live.desk.comments.iter().find(|x| x.id == id).cloned(),
                        None => self.live.desk.comments.first().cloned(),
                    };
                    if let Some(x) = pick {
                        self.feature_comment(x);
                    }
                }
                // the comment after the one on air (older), for a "next comment" key
                "next" => {
                    let list = &self.live.desk.comments;
                    let at = self.live.desk.show.comment.as_ref().and_then(|on| list.iter().position(|x| x.id == on.id));
                    let pick = match at {
                        Some(i) => list.get(i + 1).cloned(),
                        None => list.first().cloned(),
                    };
                    if let Some(x) = pick {
                        self.feature_comment(x);
                    }
                }
                "hide" | "off" => self.hide_comment(),
                "clear" => {
                    self.hide_comment();
                    self.live.desk.comments.clear();
                }
                _ => {}
            },
            "poll" => match op.unwrap_or("toggle") {
                "vote" => {
                    if let Some(p) = self.live.desk.show.poll.as_mut() {
                        p.vote(c.get("choice").unwrap_or(""));
                    }
                }
                "close" | "lock" => {
                    if let Some(p) = self.live.desk.show.poll.as_mut() {
                        p.closed = true;
                    }
                }
                "reset" => self.show_poll(),
                other => {
                    let on = self.live.desk.show.poll.is_some();
                    match (want(Some(other), on), on) {
                        (true, false) => self.show_poll(),
                        (false, true) => self.live.desk.show.poll = None,
                        _ => {}
                    }
                }
            },
            "draw" => match op.unwrap_or("start") {
                "start" | "spin" => {
                    self.start_draw();
                }
                "hide" | "off" => self.live.desk.show.draw = None,
                _ => {}
            },
            "countdown" => {
                let minutes = c.get("minutes").and_then(|m| m.replace(',', ".").parse::<f32>().ok());
                if let Some(u) = c.get("until") {
                    self.state.show.countdown.until = u.trim().to_string();
                }
                match op.unwrap_or("toggle") {
                    "add" => {
                        if let Some((_, end)) = self.live.desk.show.countdown.as_mut() {
                            *end = end.max(now_secs()) + (minutes.unwrap_or(1.0) * 60.0) as f64;
                        }
                    }
                    other => {
                        let on = self.live.desk.show.countdown.is_some();
                        if want(Some(other), on) {
                            self.start_countdown(minutes);
                        } else {
                            self.live.desk.show.countdown = None;
                        }
                    }
                }
            }
            "slate" => {
                let on = want(op, self.slate_on());
                self.set_slate(on);
            }
            "macro" => self.macro_remote(c),
            _ => return false,
        }
        true
    }

    /// what is on air, for /api/state (deck page, Stream Deck)
    pub(super) fn show_json(&self) -> serde_json::Value {
        let d = &self.live.desk;
        let now = now_secs();
        serde_json::json!({
            "comment": d.show.comment.as_ref().map(|c| serde_json::json!({"id": c.id, "name": c.name, "text": c.text, "platform": c.platform})),
            "comments": d.comments.len(),
            "latest": d.comments.iter().take(20).map(|c| serde_json::json!({"id": c.id, "name": c.name, "text": c.text, "platform": c.platform, "donation": c.donation})).collect::<Vec<_>>(),
            "feed": d.feed.as_ref().map(|f| f.status().label()),
            "poll": d.show.poll.as_ref().map(|p| serde_json::json!({"question": p.question, "closed": p.closed, "total": p.total(), "options": p.options.iter().map(|o| serde_json::json!({"label": o.label, "votes": o.votes})).collect::<Vec<_>>()})),
            "draw": d.show.draw.as_ref().map(|x| serde_json::json!({"spinning": x.spinning(now), "winner": x.names.get(x.winner)})),
            "draw_left": self.draw_names().len(),
            "countdown": d.show.countdown.as_ref().map(|(_, end)| (end - now).max(0.0).ceil()),
            "slate": d.show.slate.is_some(),
        })
    }

    // ------------------------------------------------------------ the desk

    pub(super) fn show_dock(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            icons::section_title(ui, Icon::Chat, "Tương tác", "bình luận khán giả, bình chọn, bốc thăm, màn hình chờ, slate khẩn cấp — hiện đè lên Program");
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let d = &self.live.desk;
            let tabs = [
                (ShowTab::Comments, "Bình luận", d.show.comment.is_some()),
                (ShowTab::Poll, "Bình chọn", d.show.poll.is_some()),
                (ShowTab::Draw, "Bốc thăm", d.show.draw.is_some()),
                (ShowTab::Countdown, "Màn hình chờ", d.show.countdown.is_some()),
                (ShowTab::Slate, "An toàn sóng", d.show.slate.is_some()),
                (ShowTab::Macros, "Macro & hẹn giờ", false),
            ];
            for (tab, label, on_air) in tabs {
                let mut look = icons::Pill::tab(self.live.desk.tab == tab);
                if on_air {
                    look.icon = PGM;
                }
                let text = if on_air { format!("{label} · đang hiện") } else { label.to_string() };
                if icons::pill(ui, None, &text, look).clicked() {
                    self.live.desk.tab = tab;
                }
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::both().id_salt("show-desk").auto_shrink([false, true]).show(ui, |ui| match self.live.desk.tab {
            ShowTab::Comments => self.desk_comments(ui),
            ShowTab::Poll => self.desk_poll(ui),
            ShowTab::Draw => self.desk_draw(ui),
            ShowTab::Countdown => self.desk_countdown(ui),
            ShowTab::Slate => self.desk_slate(ui),
            ShowTab::Macros => self.desk_macros(ui),
        });
    }

    fn desk_comments(&mut self, ui: &mut egui::Ui) {
        let mut feature: Option<Comment> = None;
        let mut hide = false;
        ui.horizontal_top(|ui| {
            icons::group(ui, "NGUỒN BÌNH LUẬN", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(400.0);
                    ui.label(RichText::new("Social Stream Ninja (YouTube, Facebook, TikTok, Twitch… chung một chỗ)").strong());
                    ui.horizontal(|ui| {
                        ui.label("Session ID");
                        let show = self.live.desk.show_session;
                        ui.add(egui::TextEdit::singleline(&mut self.state.settings.ssn_session).password(!show).desired_width(190.0).hint_text("dán ID hoặc link dock"));
                        if ui.small_button(if show { "Ẩn" } else { "Xem" }).clicked() {
                            self.live.desk.show_session = !show;
                        }
                    });
                    ui.horizontal(|ui| {
                        let on = self.live.desk.feed_on;
                        let label = if on { "Ngắt kết nối" } else { "Kết nối" };
                        if ui.add_enabled(!self.state.settings.ssn_session.trim().is_empty(), egui::Button::new(label)).clicked() {
                            self.live.desk.feed_on = !on;
                        }
                        let (txt, col) = match self.live.desk.feed.as_ref().map(|f| f.status()) {
                            Some(s @ FeedStatus::Connected) => (s.label(), PVW),
                            Some(s @ FeedStatus::Error(_)) => (s.label(), WARN),
                            Some(s) => (s.label(), MUTED),
                            None => ("Chưa kết nối".into(), MUTED),
                        };
                        ui.add(egui::Label::new(RichText::new(txt).small().color(col)).truncate());
                    });
                    ui.label(RichText::new("Trong Social Stream Ninja › Global settings › Mechanics: bật \"Enable remote API control\" và \"Send chat messages to API server\".").small().color(MUTED));
                    ui.add_space(8.0);
                    ui.label(RichText::new("Thêm tay (câu hỏi qua Zalo, điện thoại, giấy…)").strong());
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.live.desk.manual_name).desired_width(140.0).hint_text("Tên"));
                        egui::ComboBox::from_id_salt("manual-platform").width(110.0).selected_text(platform_label(&self.live.desk.manual_platform)).show_ui(ui, |ui| {
                            for p in ["", "facebook", "youtube", "tiktok", "zalo", "instagram"] {
                                ui.selectable_value(&mut self.live.desk.manual_platform, p.to_string(), platform_label(p));
                            }
                        });
                    });
                    ui.add(egui::TextEdit::multiline(&mut self.live.desk.manual_text).desired_rows(2).desired_width(390.0).hint_text("Nội dung bình luận"));
                    ui.horizontal(|ui| {
                        let ok = !self.live.desk.manual_text.trim().is_empty();
                        let add = ui.add_enabled(ok, egui::Button::new("Thêm vào danh sách")).clicked();
                        let add_show = ui.add_enabled(ok, egui::Button::new(RichText::new("Thêm + lên hình").color(Color32::WHITE)).fill(ACCENT)).clicked();
                        if add || add_show {
                            let d = &mut self.live.desk;
                            let name = if d.manual_name.trim().is_empty() { "Khán giả".to_string() } else { d.manual_name.trim().to_string() };
                            let c = Comment { id: 0, name, text: d.manual_text.trim().to_string(), platform: d.manual_platform.clone(), donation: String::new() };
                            d.manual_text.clear();
                            self.add_comment(c);
                            if add_show {
                                feature = self.live.desk.comments.first().cloned();
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new("Cách hiện").strong());
                    ui.checkbox(&mut self.state.show.comment_auto, "Tự hiện ngay khi có bình luận mới");
                    ui.horizontal(|ui| {
                        ui.label("Tự ẩn sau");
                        ui.add(egui::Slider::new(&mut self.state.show.comment_secs, 0.0..=60.0).fixed_decimals(0).suffix(" giây"));
                    });
                    ui.label(RichText::new("0 giây = giữ đến khi bấm Ẩn. API: /api/cmd?action=comment&op=add&name=…&text=…&platform=facebook").small().color(MUTED));
                });
            });
            icons::group(ui, "BÌNH LUẬN GẦN ĐÂY — bấm Lên hình để chiếu", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(560.0);
                    ui.horizontal(|ui| {
                        let on = self.live.desk.show.comment.is_some();
                        if ui.add_enabled(on, egui::Button::new("Ẩn bình luận")).clicked() {
                            hide = true;
                        }
                        ui.label(RichText::new(format!("{} bình luận", self.live.desk.comments.len())).small().color(MUTED));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Xóa danh sách").clicked() {
                                self.live.desk.comments.clear();
                            }
                        });
                    });
                    let on_id = self.live.desk.show.comment.as_ref().map(|c| c.id);
                    egui::ScrollArea::vertical().id_salt("comments").max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                        if self.live.desk.comments.is_empty() {
                            ui.label(RichText::new("Chưa có bình luận. Kết nối Social Stream Ninja hoặc thêm tay bên trái.").color(MUTED));
                        }
                        for c in &self.live.desk.comments {
                            let live = on_id == Some(c.id);
                            egui::Frame::new().fill(if live { PANEL2 } else { PANEL }).stroke(egui::Stroke::new(1.0_f32, if live { PGM } else { BG })).corner_radius(8).inner_margin(6).show(ui, |ui| {
                                ui.set_width(540.0);
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                                    ui.painter().circle_filled(r.center(), 5.0, rgb(crate::overlay::platform_color(&c.platform)));
                                    ui.label(RichText::new(&c.name).strong().color(Color32::WHITE));
                                    ui.label(RichText::new(platform_label(&c.platform)).small().color(MUTED));
                                    if !c.donation.is_empty() {
                                        ui.label(RichText::new(&c.donation).small().color(ACCENT));
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if live {
                                            if ui.button("Ẩn").clicked() {
                                                hide = true;
                                            }
                                        } else if ui.add(egui::Button::new(RichText::new("Lên hình").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                                            feature = Some(c.clone());
                                        }
                                    });
                                });
                                ui.add(egui::Label::new(RichText::new(&c.text).color(Color32::from_gray(225))).wrap());
                            });
                            ui.add_space(3.0);
                        }
                    });
                });
            });
        });
        if hide {
            self.hide_comment();
        }
        if let Some(c) = feature {
            self.feature_comment(c);
        }
    }

    fn desk_poll(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            icons::group(ui, "SOẠN CÂU HỎI", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(420.0);
                    let p = &mut self.state.show.poll;
                    ui.label("Câu hỏi");
                    ui.add(egui::TextEdit::multiline(&mut p.question).desired_rows(2).desired_width(410.0));
                    ui.label("Các lựa chọn (A, B, C…)");
                    let mut remove = None;
                    for (i, o) in p.options.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}.", (b'A' + i as u8) as char)).strong());
                            ui.add(egui::TextEdit::singleline(&mut o.label).desired_width(330.0));
                            if ui.small_button("Xóa").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        p.options.remove(i);
                    }
                    if p.options.len() < 8 && ui.button("+ Thêm lựa chọn").clicked() {
                        p.options.push(PollOption::default());
                    }
                    ui.add_space(6.0);
                    ui.checkbox(&mut self.live.desk.poll_from_chat, "Đếm phiếu từ bình luận (khán giả gõ 1, 2, 3 hoặc A, B, C — mỗi người một phiếu)");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let on = self.live.desk.show.poll.is_some();
                        if ui.add(egui::Button::new(RichText::new(if on { "Hiện lại (đặt phiếu về 0)" } else { "Hiện bình chọn" }).color(Color32::WHITE)).fill(ACCENT)).clicked() {
                            self.show_poll();
                        }
                        if ui.add_enabled(on, egui::Button::new("Ẩn")).clicked() {
                            self.live.desk.show.poll = None;
                        }
                    });
                });
            });
            icons::group(ui, "ĐANG HIỆN — kết quả trực tiếp", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(420.0);
                    let Some(p) = self.live.desk.show.poll.as_mut() else {
                        ui.label(RichText::new("Chưa hiện bình chọn nào.").color(MUTED));
                        return;
                    };
                    ui.label(RichText::new(&p.question).strong().color(Color32::WHITE));
                    let total = p.total().max(1);
                    for (i, o) in p.options.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{}. {}", (b'A' + i as u8) as char, o.label));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("+1").clicked() {
                                    o.votes += 1;
                                }
                                if ui.small_button("−1").clicked() {
                                    o.votes = o.votes.saturating_sub(1);
                                }
                                ui.label(RichText::new(format!("{} phiếu · {:.0}%", o.votes, o.votes as f32 * 100.0 / total as f32)).color(PVW));
                            });
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Tổng {} phiếu", p.total())).color(MUTED));
                        let label = if p.closed { "Mở lại" } else { "Khóa bình chọn" };
                        if ui.button(label).clicked() {
                            p.closed = !p.closed;
                        }
                    });
                    ui.label(RichText::new("API: /api/cmd?action=poll&op=vote&choice=1").small().color(MUTED));
                });
            });
        });
    }

    fn desk_draw(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            icons::group(ui, "DANH SÁCH THAM GIA", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(420.0);
                    ui.horizontal(|ui| {
                        ui.label("Tiêu đề");
                        ui.add(egui::TextEdit::singleline(&mut self.state.show.draw_title).desired_width(330.0));
                    });
                    ui.label(RichText::new(format!("Mỗi dòng một tên / số phiếu · {} người", self.draw_names().len())).small().color(MUTED));
                    ui.add(egui::TextEdit::multiline(&mut self.state.show.draw_names).desired_rows(10).desired_width(410.0).hint_text("Nguyễn Văn An\nLê Thị Bình\n…"));
                    ui.horizontal(|ui| {
                        if ui.button("Lấy tên từ bình luận").on_hover_text("Thêm mọi người đã bình luận (không trùng tên)").clicked() {
                            let mut have: Vec<String> = self.draw_names();
                            for c in self.live.desk.comments.iter().rev() {
                                let n = c.name.trim().to_string();
                                if !n.is_empty() && !have.iter().any(|h| h.eq_ignore_ascii_case(&n)) {
                                    have.push(n);
                                }
                            }
                            self.state.show.draw_names = have.join("\n");
                        }
                        if ui.button("Xóa danh sách").clicked() {
                            self.state.show.draw_names.clear();
                        }
                    });
                    ui.checkbox(&mut self.state.show.draw_remove_winner, "Bỏ người trúng khỏi danh sách sau mỗi lần quay");
                });
            });
            icons::group(ui, "QUAY SỐ", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(360.0);
                    let now = now_secs();
                    let spinning = self.live.desk.show.draw.as_ref().is_some_and(|d| d.spinning(now));
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!spinning, egui::Button::new(RichText::new("Quay ngay").size(16.0).color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(130.0, 34.0))).clicked() {
                            self.start_draw();
                        }
                        if ui.add_enabled(self.live.desk.show.draw.is_some(), egui::Button::new("Ẩn").min_size(egui::vec2(60.0, 34.0))).clicked() {
                            self.live.desk.show.draw = None;
                        }
                    });
                    ui.label(RichText::new(format!("Quay {DRAW_SPIN_SECS:.0} giây rồi dừng ở người trúng (chọn ngẫu nhiên, công bằng).")).small().color(MUTED));
                    if let Some(d) = &self.live.desk.show.draw {
                        let (txt, col) = if spinning { ("Đang quay…".to_string(), MUTED) } else { (format!("Người trúng: {}", d.names.get(d.winner).map(|s| s.as_str()).unwrap_or("")), PVW) };
                        ui.label(RichText::new(txt).size(16.0).strong().color(col));
                    }
                    if !self.live.desk.winners.is_empty() {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Đã trúng trong buổi này").strong());
                        for (i, w) in self.live.desk.winners.iter().enumerate() {
                            ui.label(format!("{}. {w}", i + 1));
                        }
                        if ui.small_button("Xóa lịch sử").clicked() {
                            self.live.desk.winners.clear();
                        }
                    }
                });
            });
        });
    }

    fn desk_countdown(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            icons::group(ui, "MÀN HÌNH CHỜ \"SẮP BẮT ĐẦU\" — che toàn bộ Program", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(460.0);
                    let c = &mut self.state.show.countdown;
                    egui::Grid::new("cd-grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                        ui.label("Tiêu đề");
                        ui.add(egui::TextEdit::singleline(&mut c.title).desired_width(340.0));
                        ui.end_row();
                        ui.label("Dòng phụ");
                        ui.add(egui::TextEdit::singleline(&mut c.subtitle).desired_width(340.0));
                        ui.end_row();
                        ui.label("Khi hết giờ");
                        ui.add(egui::TextEdit::singleline(&mut c.done_text).desired_width(340.0));
                        ui.end_row();
                        ui.label("Đếm từ");
                        ui.add_enabled(crate::state::parse_clock(&c.until).is_none(), egui::Slider::new(&mut c.minutes, 0.5..=60.0).step_by(0.5).suffix(" phút"));
                        ui.end_row();
                        ui.label("hoặc đến giờ");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut c.until).desired_width(70.0).hint_text("19:30"));
                            ui.label(RichText::new("để trống = đếm theo số phút").small().color(MUTED));
                        });
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Bắt đầu đếm").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                            self.start_countdown(None);
                        }
                        let on = self.live.desk.show.countdown.is_some();
                        if ui.add_enabled(on, egui::Button::new("+1 phút")).clicked() {
                            if let Some((_, end)) = self.live.desk.show.countdown.as_mut() {
                                *end = end.max(now_secs()) + 60.0;
                            }
                        }
                        if ui.add_enabled(on, egui::Button::new("Ẩn màn hình chờ")).clicked() {
                            self.live.desk.show.countdown = None;
                        }
                    });
                    if let Some((_, end)) = &self.live.desk.show.countdown {
                        let left = end - now_secs();
                        ui.label(RichText::new(if left > 0.0 { format!("Còn {}", crate::overlay::countdown_text(left)) } else { "Đã hết giờ".into() }).size(18.0).strong().color(PGM));
                    }
                    ui.label(RichText::new("Mẹo: bật màn hình chờ, vào Livestream, khi đến giờ bấm Ẩn rồi CUT sang camera.").small().color(MUTED));
                });
            });
        });
    }

    fn desk_slate(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            icons::group(ui, "SLATE KHẨN CẤP — che Program ngay lập tức", |ui| {
                ui.vertical(|ui| {
                    ui.set_width(460.0);
                    let s = &mut self.state.show.slate;
                    ui.label("Tiêu đề");
                    ui.add(egui::TextEdit::singleline(&mut s.title).desired_width(450.0));
                    ui.label("Nội dung");
                    ui.add(egui::TextEdit::multiline(&mut s.text).desired_rows(2).desired_width(450.0));
                    ui.add_space(8.0);
                    let on = self.slate_on();
                    let (label, fill) = if on { ("TẮT SLATE — trở lại chương trình", PVW) } else { ("BẬT SLATE KHẨN CẤP", PGM) };
                    if ui.add(egui::Button::new(RichText::new(label).size(17.0).strong().color(Color32::WHITE)).fill(fill).min_size(egui::vec2(450.0, 44.0))).clicked() {
                        self.set_slate(!on);
                    }
                    ui.label(RichText::new("Phím tắt: Cmd+Shift+S (Windows/Linux: Ctrl+Shift+S) bật / tắt. Âm thanh vẫn chạy — kéo Master xuống nếu cần tắt tiếng.").small().color(MUTED));
                });
            });
            ui.vertical(|ui| self.safety_panel(ui));
        });
    }
}
