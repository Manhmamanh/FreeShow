//! Instant replay in the app: which cameras are kept, marks, playing a mark at 25…100 %
//! from any angle, putting it on air and coming back to the camera when it ends.

use super::icons;
use super::{App, ACCENT, MUTED, PANEL, PGM, PVW, TEXT, WARN};
use crate::replay::{Player, Recorder};
use crate::source::FramePusher;
use crate::state::{InputKind, TransitionKind};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(super) struct Mark {
    at: Instant,
    clock: String,
    /// camera on air when marked (the default angle)
    angle: Option<u32>,
}

#[derive(Default)]
pub(super) struct Replay {
    /// input id → (picture it records, recorder)
    recorders: HashMap<u32, (usize, Recorder)>,
    marks: Vec<Mark>,
    player: Option<Player>,
    pub(super) pusher: Option<FramePusher>,
    /// angle chosen for the next replay (None = the camera on air when marked)
    angle: Option<u32>,
    /// program before the replay went on air
    return_to: Option<u32>,
    /// the operator's preview before the replay went on air, given back afterwards
    preview_before: Option<u32>,
    on_air: bool,
    /// mark being played, its angle
    playing: Option<(usize, u32)>,
}

/// a button's effect, run after the dock is drawn
type Action = Box<dyn FnOnce(&mut App)>;

const SPEEDS: [(f32, &str); 4] = [(0.25, "25 %"), (0.5, "50 %"), (0.75, "75 %"), (1.0, "100 %")];

impl App {
    pub(super) fn replay_input(&self) -> Option<u32> {
        self.state.inputs.iter().find(|i| i.kind == InputKind::Replay).map(|i| i.id)
    }

    /// keep one recorder per chosen camera; come back from the replay when it ends (every frame)
    pub(super) fn sync_replay(&mut self) {
        let rs = &self.state.settings.replay;
        let active = self.replay_input().is_some();
        let fps = self.state.settings.fps.min(30);
        let wanted: Vec<u32> = if active { rs.inputs.iter().copied().filter(|id| self.state.input(*id).is_some_and(|i| i.kind.has_picture() && i.kind != InputKind::Replay)).collect() } else { vec![] };
        self.replay.recorders.retain(|id, _| wanted.contains(id));
        for id in wanted {
            let Some(pic) = self.running.get(&id).and_then(|r| r.picture.clone()) else { continue };
            let key = std::sync::Arc::as_ptr(&pic) as usize;
            if self.replay.recorders.get(&id).is_none_or(|(k, _)| *k != key) {
                self.replay.recorders.insert(id, (key, Recorder::start(pic.tap(), rs.keep_secs, fps)));
            }
        }
        // the replay ended: back to the camera
        let ended = self.replay.player.as_ref().is_some_and(|p| p.done());
        if ended && self.replay.on_air {
            self.replay.on_air = false;
            self.replay.playing = None;
            let me = self.replay_input();
            if self.state.settings.replay.auto_cut && self.transition.is_none() && self.state.program == me && me.is_some() {
                if let Some(back) = self.replay.return_to.take().filter(|id| self.state.input(*id).is_some()) {
                    self.state.preview = Some(back);
                    let kind = if self.state.transition == TransitionKind::Cut { TransitionKind::Fade } else { self.state.transition };
                    self.take(kind);
                }
            }
        }
        if ended && !self.replay.on_air {
            self.replay.playing = None;
        }
        // back from the replay: the operator's own preview again instead of the replay source,
        // unless another source was picked meanwhile
        if !self.replay.on_air && self.transition.is_none() && self.replay.preview_before.is_some() {
            let me = self.replay_input();
            if me.is_none() || self.state.program != me {
                if let Some(prev) = self.replay.preview_before.take() {
                    if self.state.preview == me && self.state.input(prev).is_some() && self.state.program != Some(prev) {
                        self.state.preview = Some(prev);
                    }
                }
            }
        }
    }

    /// add the "Replay" source (once) and keep the cameras by default
    fn replay_enable(&mut self) {
        if self.replay_input().is_none() {
            self.state.add_input("Replay", InputKind::Replay, "replay");
        }
        if self.state.settings.replay.inputs.is_empty() {
            self.state.settings.replay.inputs = self.state.inputs.iter().filter(|i| matches!(i.kind, InputKind::Camera | InputKind::Ndi | InputKind::Stream | InputKind::Guest | InputKind::TestPattern)).map(|i| i.id).collect();
        }
    }

    pub(super) fn replay_mark(&mut self) {
        let angle = self.state.program.filter(|id| self.replay.recorders.contains_key(id));
        self.replay.marks.push(Mark { at: Instant::now(), clock: super::time_of_day(), angle });
        if self.replay.marks.len() > 50 {
            self.replay.marks.remove(0);
        }
    }

    /// play mark `idx` (None = the last seconds right now)
    pub(super) fn replay_play(&mut self, idx: Option<usize>) {
        let Some(me) = self.replay_input() else {
            self.toast("Chưa bật Replay (tab Replay → Bật)");
            return;
        };
        let (at, mark_angle) = match idx.and_then(|i| self.replay.marks.get(i)) {
            Some(m) => (m.at, m.angle),
            None => (Instant::now(), self.state.program.filter(|id| self.replay.recorders.contains_key(id))),
        };
        let mut ids: Vec<u32> = self.replay.recorders.keys().copied().collect();
        ids.sort_unstable();
        let angle = self.replay.angle.filter(|a| self.replay.recorders.contains_key(a)).or(mark_angle).or(ids.first().copied());
        let Some(angle) = angle else {
            self.toast("Replay: chưa có camera nào được ghi nhớ");
            return;
        };
        let rs = self.state.settings.replay.clone();
        let from = at.checked_sub(Duration::from_secs_f32(rs.before.max(0.5))).unwrap_or(at);
        let to = at + Duration::from_secs_f32(rs.after.max(0.0));
        let clip = self.replay.recorders[&angle].1.buffer.clip(from, to);
        if clip.len() < 3 {
            self.toast("Replay: chưa đủ hình trong bộ nhớ (đợi vài giây)");
            return;
        }
        let Some(pusher) = self.replay.pusher.clone() else { return };
        self.replay.player = Some(Player::play(clip, rs.speed, pusher));
        self.replay.playing = Some((idx.unwrap_or(usize::MAX), angle));
        if rs.auto_cut && self.state.program != Some(me) && self.transition.is_none() {
            self.replay.return_to = self.state.program;
            self.replay.preview_before = self.state.preview.filter(|p| *p != me);
            self.state.preview = Some(me);
            let kind = if self.state.transition == TransitionKind::Cut { TransitionKind::Fade } else { self.state.transition };
            self.take(kind);
        }
        self.replay.on_air = rs.auto_cut;
    }

    pub(super) fn replay_stop(&mut self) {
        // dropping the player ends the clip
        self.replay.player = None;
        let me = self.replay_input();
        if self.replay.on_air && self.state.program == me && me.is_some() && self.transition.is_none() {
            if let Some(back) = self.replay.return_to.take().filter(|id| self.state.input(*id).is_some()) {
                self.state.preview = Some(back);
                self.take(TransitionKind::Cut);
            }
        }
        self.replay.on_air = false;
        self.replay.playing = None;
    }

    /// remote: replay&op=mark|play|now|stop [&speed=25..100] [&angle=input number] [&i=mark number]
    pub(super) fn replay_remote(&mut self, c: &crate::remote::Command) {
        if let Some(sp) = c.get("speed").and_then(|v| v.parse::<f32>().ok()) {
            self.state.settings.replay.speed = (if sp > 1.0 { sp / 100.0 } else { sp }).clamp(0.25, 1.0);
        }
        if let Some(n) = c.get("angle").and_then(|v| v.parse::<usize>().ok()).and_then(|n| n.checked_sub(1)) {
            self.replay.angle = self.state.inputs.get(n).map(|i| i.id);
        }
        match c.get("op").unwrap_or("now") {
            "mark" => self.replay_mark(),
            "stop" => self.replay_stop(),
            "play" => {
                let i = c.get("i").and_then(|v| v.parse::<usize>().ok()).and_then(|n| n.checked_sub(1)).or(self.replay.marks.len().checked_sub(1));
                self.replay_play(i);
            }
            _ => self.replay_play(None),
        }
    }

    pub(super) fn replay_dock(&mut self, ui: &mut egui::Ui) {
        let Some(me) = self.replay_input() else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Replay: phát lại chậm pha bóng, bàn thắng, khoảnh khắc đẹp. App giữ trong RAM vài chục giây gần nhất của từng camera (~60 MB/camera), bấm Đánh dấu, rồi phát lại 25–100 % từ góc máy bất kỳ.").color(MUTED));
            });
            ui.add_space(6.0);
            if ui.add(egui::Button::new(RichText::new("Bật Replay").strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(140.0, 32.0))).clicked() {
                self.replay_enable();
            }
            return;
        };
        let mut act: Option<Action> = None;
        let pictures: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture() && i.kind != InputKind::Replay).map(|i| (i.id, i.name.clone())).collect();
        let progress = self.replay.player.as_ref().filter(|p| !p.done()).map(|p| p.progress());
        let playing = self.replay.playing;
        let on_air = self.state.program == Some(me);
        ui.horizontal_top(|ui| {
            // cameras kept
            icons::group(ui, "CAMERA GHI NHỚ", |ui| {
                ui.set_width(250.0);
                let rs = &mut self.state.settings.replay;
                for (id, name) in &pictures {
                    let mut on = rs.inputs.contains(id);
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, super::truncate(name, 18)).changed() {
                            if on {
                                rs.inputs.push(*id);
                            } else {
                                rs.inputs.retain(|x| x != id);
                            }
                        }
                        if let Some((_, r)) = self.replay.recorders.get(id) {
                            let (secs, bytes) = r.buffer.stats();
                            let err = r.error.lock().unwrap().clone();
                            match err {
                                Some(e) => ui.label(RichText::new("lỗi").small().color(WARN)).on_hover_text(e),
                                None => ui.label(RichText::new(format!("{secs:.0}s · {} MB", bytes / 1_000_000)).small().color(if secs > 1.0 { PVW } else { MUTED })),
                            };
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Giữ").small().color(MUTED));
                    ui.add(egui::DragValue::new(&mut rs.keep_secs).range(5.0..=60.0).speed(1.0).suffix(" giây"));
                })
                .response
                .on_hover_text("Đổi số giây áp dụng khi bật lại camera ghi nhớ");
            });
            // play
            icons::group(ui, "PHÁT LẠI", |ui| {
                ui.set_width(330.0);
                ui.horizontal(|ui| {
                    let mark = egui::Button::new(RichText::new("ĐÁNH DẤU").strong().color(Color32::WHITE)).fill(PGM).min_size(egui::vec2(110.0, 40.0));
                    if ui.add(mark).on_hover_text("Ghi lại thời điểm này (phím M, hoặc lệnh replay&op=mark)").clicked() {
                        act = Some(Box::new(|a: &mut App| a.replay_mark()));
                    }
                    let now = egui::Button::new(RichText::new("PHÁT LẠI NGAY").strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(130.0, 40.0));
                    if ui.add(now).on_hover_text("Phát lại vài giây vừa qua").clicked() {
                        act = Some(Box::new(|a: &mut App| a.replay_play(None)));
                    }
                    if ui.add_enabled(progress.is_some() || on_air, egui::Button::new("Dừng").min_size(egui::vec2(50.0, 40.0))).clicked() {
                        act = Some(Box::new(|a: &mut App| a.replay_stop()));
                    }
                });
                if let Some(p) = progress {
                    ui.add(egui::ProgressBar::new(p).desired_width(310.0).fill(PGM).text(RichText::new("đang phát lại").small()));
                }
                let rs = &mut self.state.settings.replay;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tốc độ").small().color(MUTED));
                    for (v, label) in SPEEDS {
                        let sel = (rs.speed - v).abs() < 0.01;
                        let b = egui::Button::new(RichText::new(label).small().color(if sel { Color32::WHITE } else { TEXT })).fill(if sel { ACCENT } else { PANEL });
                        if ui.add(b).clicked() {
                            rs.speed = v;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Góc máy").small().color(MUTED));
                    let name = |id: Option<u32>| id.and_then(|i| pictures.iter().find(|(p, _)| *p == i)).map(|(_, n)| n.clone()).unwrap_or_else(|| "Camera lúc đánh dấu".into());
                    egui::ComboBox::from_id_salt("replay-angle").selected_text(super::truncate(&name(self.replay.angle), 20)).width(170.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.replay.angle, None, "Camera lúc đánh dấu");
                        for id in rs.inputs.iter().filter(|id| self.replay.recorders.contains_key(id)) {
                            ui.selectable_value(&mut self.replay.angle, Some(*id), name(Some(*id)));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Trước").small().color(MUTED));
                    ui.add(egui::DragValue::new(&mut rs.before).range(1.0..=30.0).speed(0.2).suffix(" s"));
                    ui.label(RichText::new("Sau").small().color(MUTED));
                    ui.add(egui::DragValue::new(&mut rs.after).range(0.0..=10.0).speed(0.2).suffix(" s"));
                    ui.checkbox(&mut rs.auto_cut, "Tự lên sóng & quay về").on_hover_text("Đưa Replay lên Program, hết đoạn thì chuyển về camera trước đó");
                });
            });
            // marks
            icons::group(ui, "ĐIỂM ĐÃ ĐÁNH DẤU", |ui| {
                ui.set_width(300.0);
                if self.replay.marks.is_empty() {
                    ui.label(RichText::new("Chưa có. Bấm ĐÁNH DẤU (hoặc phím M) ngay khi có pha hay.").small().color(MUTED));
                }
                let mut remove = None;
                egui::ScrollArea::vertical().id_salt("replay-marks").max_height(150.0).show(ui, |ui| {
                    for (i, m) in self.replay.marks.iter().enumerate().rev() {
                        let age = m.at.elapsed().as_secs();
                        let kept = age as f32 <= self.state.settings.replay.keep_secs;
                        let cam = m.angle.and_then(|a| pictures.iter().find(|(p, _)| *p == a)).map(|(_, n)| n.as_str()).unwrap_or("");
                        ui.horizontal(|ui| {
                            let now_playing = playing.is_some_and(|(p, _)| p == i);
                            let b = egui::Button::new(RichText::new(format!("{}  {}", i + 1, m.clock)).color(if now_playing { Color32::WHITE } else { TEXT })).fill(if now_playing { PGM } else { PANEL });
                            if ui.add_enabled(kept, b).on_hover_text(if kept { "Phát lại điểm này" } else { "Đã quá thời gian giữ trong bộ nhớ" }).clicked() {
                                act = Some(Box::new(move |a: &mut App| a.replay_play(Some(i))));
                            }
                            ui.label(RichText::new(format!("{} · {age}s trước", super::truncate(cam, 12))).small().color(MUTED));
                            if ui.small_button("xoá").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                });
                if let Some(i) = remove {
                    self.replay.marks.remove(i);
                }
            });
        });
        if let Some(f) = act {
            f(self);
        }
    }
}
