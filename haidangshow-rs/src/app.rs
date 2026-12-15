//! Main window (egui). The window only draws the interface: the program picture is made by the
//! compositor thread on the GPU, the sound by the audio thread, recording by FFmpeg.

use crate::audio::{self, Engine};
use crate::ffmpeg::{self, Devices};
use crate::gpu::{self, Compositor, FrameSlot, Plan, Shared};
use crate::guest::{self, Guest, GuestConfig, GuestStatus};
use crate::linking::find_linked_mic;
use crate::recorder::{self, RecordConfig, Recorder};
use crate::source::Source;
use crate::state::{input_gain, InputKind, MixerState, TransitionKind, TransitionState, PIP_SLOTS};
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke, StrokeKind};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ----- colours (navy + blue brand) -----
const BG: Color32 = Color32::from_rgb(0x0b, 0x12, 0x20);
const PANEL: Color32 = Color32::from_rgb(0x12, 0x1c, 0x30);
const PANEL2: Color32 = Color32::from_rgb(0x1a, 0x26, 0x3e);
const BORDER: Color32 = Color32::from_rgb(0x2a, 0x3a, 0x5a);
const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x80, 0xed);
const PGM: Color32 = Color32::from_rgb(0xe5, 0x29, 0x3f);
const PVW: Color32 = Color32::from_rgb(0x1f, 0xae, 0x5c);
const MUTED: Color32 = Color32::from_rgb(0x8a, 0x9b, 0xb8);
const TEXT: Color32 = Color32::from_rgb(0xe8, 0xee, 0xf8);

/// camera pictures are decoded at this size (720p: light on CPU and memory)
const CAMERA_SIZE: (u32, u32) = (1280, 720);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dock {
    None,
    Record,
    Pip,
    Fx,
    Settings,
}

/// a running input: its processes/captures
struct Running {
    key: String,
    picture: Option<Arc<Source>>,
    /// music file player
    player: Option<Source>,
    /// microphone device attached to this input's audio channel
    mic: Option<String>,
    /// remote guest connection (VDO.Ninja link)
    guest: Option<Guest>,
    error: Option<String>,
}

struct Iso {
    recorder: Recorder,
    stop: Arc<AtomicBool>,
}

pub struct App {
    state: MixerState,
    saved: MixerState,
    state_path: PathBuf,
    last_save: Instant,
    shared: Arc<Shared>,
    compositor: Option<std::thread::JoinHandle<()>>,
    engine: Engine,
    running: HashMap<u32, Running>,
    playing: HashSet<u32>,
    textures: HashMap<u32, (egui::TextureId, u64)>,
    program_texture: Option<(egui::TextureId, u64)>,
    transition: Option<TransitionState>,
    tbar: f32,
    ftb_return: Option<u32>,
    recording: Option<(Recorder, FrameSlot)>,
    iso: HashMap<u32, Iso>,
    devices: Devices,
    mics: Vec<String>,
    dock: Dock,
    fx_input: Option<u32>,
    path_input: String,
    guest_name: String,
    message: Option<(String, Instant)>,
    projector: bool,
    levels: HashMap<u32, f32>,
    master_level: f32,
}

fn state_path() -> PathBuf {
    directories::ProjectDirs::from("app", "haidangshow", "Haidangshow").map(|d| d.config_dir().join("mixer-state.json")).unwrap_or_else(|| std::env::temp_dir().join("haidangshow-mixer-state.json"))
}

fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::style(&cc.egui_ctx);
        let path = state_path();
        let mut state = MixerState::load(&path).unwrap_or_default();
        // a running transition is never saved; make sure ids stay unique
        state.next_id = state.next_id.max(state.inputs.iter().map(|i| i.id + 1).max().unwrap_or(1));

        let shared = Arc::new(Shared::default());
        let compositor = cc.wgpu_render_state.as_ref().map(|rs| Compositor::spawn(rs.device.clone(), rs.queue.clone(), shared.clone()));
        let engine = Engine::start(true);

        let mut app = Self {
            saved: state.clone(),
            state,
            state_path: path,
            last_save: Instant::now(),
            shared,
            compositor,
            engine,
            running: HashMap::new(),
            playing: HashSet::new(),
            textures: HashMap::new(),
            program_texture: None,
            transition: None,
            tbar: 0.0,
            ftb_return: None,
            recording: None,
            iso: HashMap::new(),
            devices: Devices::default(),
            mics: vec![],
            dock: Dock::None,
            fx_input: None,
            path_input: String::new(),
            guest_name: String::new(),
            message: None,
            projector: false,
            levels: HashMap::new(),
            master_level: 0.0,
        };
        app.refresh_devices();
        if ffmpeg::ffmpeg_path().is_none() {
            app.toast("Chưa có FFmpeg: camera, video và ghi hình cần FFmpeg (Cài đặt → hướng dẫn)");
        }
        app
    }

    fn style(ctx: &egui::Context) {
        // Inter: clean UI font with full Vietnamese support (egui's default font has no Vietnamese accents)
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("inter".into(), Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.otf"))));
        fonts.font_data.insert("inter-semibold".into(), Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.otf"))));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "inter".into());
        let mut bold = vec!["inter-semibold".to_string()];
        bold.extend(fonts.families[&egui::FontFamily::Proportional].iter().cloned());
        fonts.families.insert(egui::FontFamily::Name("bold".into()), bold);
        ctx.set_fonts(fonts);

        let mut v = egui::Visuals::dark();
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = PANEL2;
        v.selection.bg_fill = ACCENT;
        v.widgets.inactive.bg_fill = PANEL2;
        v.widgets.inactive.weak_bg_fill = PANEL2;
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x24, 0x34, 0x54);
        v.widgets.active.weak_bg_fill = ACCENT;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        v.override_text_color = Some(TEXT);
        ctx.set_visuals(v);
        ctx.style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(6.0, 6.0);
            s.spacing.button_padding = egui::vec2(8.0, 4.0);
        });
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    fn refresh_devices(&mut self) {
        self.devices = ffmpeg::list_devices();
        self.mics = audio::input_device_names();
    }

    // ----------------------------------------------------------------- inputs

    fn add_input(&mut self, name: String, kind: InputKind, source: String) {
        let id = self.state.add_input(name.clone(), kind, source);
        if kind == InputKind::Camera {
            if let Some(mic) = find_linked_mic(&name, &self.mics) {
                // don't add a second copy of a microphone that is already an input of its own
                let used = self.state.inputs.iter().any(|i| i.kind == InputKind::Microphone && i.source == mic);
                if !used {
                    if let Some(i) = self.state.input_mut(id) {
                        i.linked_mic = Some(mic.clone());
                    }
                    self.toast(format!("Đã ghép micro \"{mic}\" với {name}"));
                }
            }
        }
    }

    fn remove_input(&mut self, id: u32) {
        if self.state.program == Some(id) && self.transition.is_none() {
            self.toast("Không xoá được nguồn đang lên sóng (Program)");
            return;
        }
        self.stop_iso_for(id);
        self.state.remove_input(id);
        self.playing.remove(&id);
        if self.fx_input == Some(id) {
            self.fx_input = None;
        }
    }

    /// start/stop captures so they match the state (cheap when nothing changed)
    fn sync_inputs(&mut self) {
        let (w, h, fps) = (self.state.settings.width, self.state.settings.height, self.state.settings.fps);
        let wanted: HashSet<u32> = self.state.inputs.iter().map(|i| i.id).collect();
        let gone: Vec<u32> = self.running.keys().filter(|id| !wanted.contains(id)).copied().collect();
        for id in gone {
            self.stop_running(id);
            self.engine.remove_channel(id);
            self.shared.sources.lock().unwrap().remove(&id);
        }

        let inputs = self.state.inputs.clone();
        for input in &inputs {
            let key = format!("{:?}|{}|{}", input.kind, input.source, input.loop_video);
            let restart = self.running.get(&input.id).is_none_or(|r| r.key != key);
            if restart {
                self.stop_running(input.id);
                let mut run = Running { key, picture: None, player: None, mic: None, guest: None, error: None };
                let result = match input.kind {
                    InputKind::Image => Source::image(std::path::Path::new(&input.source)).map(|s| run.picture = Some(Arc::new(s))),
                    InputKind::Camera | InputKind::Screen | InputKind::TestPattern => {
                        let (sw, sh) = if input.kind == InputKind::Camera { CAMERA_SIZE } else { (w, h) };
                        Source::ffmpeg(input.kind, &input.source, sw, sh, fps, None).map(|s| run.picture = Some(Arc::new(s)))
                    }
                    InputKind::Video => Source::ffmpeg(input.kind, &input.source, w.min(1920), h.min(1080), fps, Some(self.engine.channel(input.id))).map(|s| run.picture = Some(Arc::new(s))),
                    InputKind::Microphone => self.engine.attach_microphone(&input.source, self.engine.channel(input.id)).map(|_| run.mic = Some(input.source.clone())),
                    InputKind::AudioFile => {
                        self.engine.channel(input.id);
                        Ok(())
                    }
                    InputKind::Guest => {
                        let g = Guest::start(GuestConfig::new(&input.source, CAMERA_SIZE.0, CAMERA_SIZE.1, fps), self.engine.channel(input.id));
                        run.picture = Some(g.source.clone());
                        run.guest = Some(g);
                        Ok(())
                    }
                };
                if let Err(e) = result {
                    run.error = Some(e);
                }
                if let Some(p) = &run.picture {
                    self.shared.sources.lock().unwrap().insert(input.id, p.clone());
                }
                self.running.insert(input.id, run);
            }

            let Some(run) = self.running.get_mut(&input.id) else { continue };
            // camera's linked microphone
            if input.kind == InputKind::Camera && run.mic != input.linked_mic {
                let channel = self.engine.channel(input.id);
                if let Some(old) = run.mic.take() {
                    self.engine.detach_microphone(&old, &channel);
                }
                if let Some(mic) = &input.linked_mic {
                    match self.engine.attach_microphone(mic, channel) {
                        Ok(()) => run.mic = Some(mic.clone()),
                        Err(e) => run.error = Some(e),
                    }
                }
            }
            // music: play/pause
            if input.kind == InputKind::AudioFile {
                let want = self.playing.contains(&input.id);
                if want && run.player.is_none() {
                    match Source::audio_file(&input.source, input.loop_video, self.engine.channel(input.id)) {
                        Ok(p) => run.player = Some(p),
                        Err(e) => run.error = Some(e),
                    }
                } else if !want {
                    run.player = None;
                }
            }
            if let Some(p) = &run.picture {
                if let Some(e) = p.error() {
                    run.error = Some(e);
                }
            }
        }
    }

    fn stop_running(&mut self, id: u32) {
        if let Some(run) = self.running.remove(&id) {
            if let Some(mic) = run.mic {
                if let Some(ch) = self.engine.existing_channel(id) {
                    self.engine.detach_microphone(&mic, &ch);
                }
            }
        }
        self.shared.sources.lock().unwrap().remove(&id);
    }

    // ----------------------------------------------------------- transitions

    fn set_preview(&mut self, id: u32) {
        let Some(input) = self.state.input(id) else { return };
        if input.kind == InputKind::AudioFile {
            self.toggle_play(id);
            return;
        }
        if input.kind.has_picture() {
            self.state.preview = Some(id);
        }
    }

    fn toggle_play(&mut self, id: u32) {
        if !self.playing.remove(&id) {
            self.playing.insert(id);
        }
    }

    fn finish_transition(&mut self) {
        if let Some(t) = self.transition.take() {
            let old = self.state.program;
            self.state.program = if t.to == 0 { None } else { Some(t.to) };
            if t.to != 0 && t.from != 0 {
                self.state.preview = old;
            }
        }
        self.tbar = 0.0;
    }

    /// CUT / AUTO from preview to program
    fn take(&mut self, kind: TransitionKind) {
        if self.transition.is_some() {
            return;
        }
        let Some(to) = self.state.preview else { return };
        let from = self.state.program.unwrap_or(0);
        if kind == TransitionKind::Cut || self.state.transition_ms == 0 || from == 0 {
            self.state.preview = self.state.program;
            self.state.program = Some(to);
            return;
        }
        self.transition = Some(TransitionState { from, to, kind, progress: 0.0, auto: Some((gpu::now_secs(), self.state.transition_ms as f32 / 1000.0)) });
    }

    fn fade_to_black(&mut self) {
        if self.transition.is_some() {
            return;
        }
        match self.state.program {
            Some(p) => {
                self.ftb_return = Some(p);
                self.transition = Some(TransitionState { from: p, to: 0, kind: TransitionKind::Fade, progress: 0.0, auto: Some((gpu::now_secs(), self.state.transition_ms.max(300) as f32 / 1000.0)) });
            }
            None => {
                if let Some(back) = self.ftb_return.take() {
                    self.transition = Some(TransitionState { from: 0, to: back, kind: TransitionKind::Fade, progress: 0.0, auto: Some((gpu::now_secs(), self.state.transition_ms.max(300) as f32 / 1000.0)) });
                }
            }
        }
    }

    fn update_transition(&mut self) {
        if let Some(t) = self.transition.as_mut() {
            if let Some((start, duration)) = t.auto {
                t.progress = (((gpu::now_secs() - start) as f32) / duration.max(0.001)).clamp(0.0, 1.0);
                if t.progress >= 1.0 {
                    self.finish_transition();
                }
            }
        }
    }

    fn on_tbar(&mut self, value: f32) {
        self.tbar = value;
        if self.transition.as_ref().is_some_and(|t| t.auto.is_some()) {
            return;
        }
        if value <= 0.001 {
            self.transition = None;
            return;
        }
        let Some(to) = self.state.preview else { return };
        let Some(from) = self.state.program else { return };
        self.transition = Some(TransitionState { from, to, kind: if self.state.transition == TransitionKind::Cut { TransitionKind::Fade } else { self.state.transition }, progress: value, auto: None });
        if value >= 0.999 {
            self.finish_transition();
        }
    }

    // ------------------------------------------------------------- recording

    fn toggle_rec(&mut self) {
        if let Some((rec, _)) = self.recording.take() {
            self.shared.plan.lock().unwrap().record = None;
            match rec.stop() {
                Ok(path) => self.toast(format!("Đã lưu: {}", path.display())),
                Err(e) => self.toast(format!("Lỗi ghi hình: {e}")),
            }
            return;
        }
        let s = &self.state.settings;
        let folder = s.record_folder.clone().map(PathBuf::from).unwrap_or_else(recorder::default_folder);
        let cfg = RecordConfig { path: folder.join(recorder::timestamped_name("REC")), width: s.width, height: s.height, fps: s.fps, video_bitrate_kbps: s.video_bitrate_kbps };
        match Recorder::start(cfg, Some(self.engine.tap_master())) {
            Ok(rec) => {
                let slot = rec.frame_slot();
                self.shared.plan.lock().unwrap().record = Some(slot.clone());
                self.recording = Some((rec, slot));
            }
            Err(e) => self.toast(format!("Không ghi được: {e}")),
        }
    }

    fn start_iso(&mut self) {
        let folder = self.state.settings.record_folder.clone().map(PathBuf::from).unwrap_or_else(recorder::default_folder).join("ISO");
        let cams: Vec<(u32, String, bool)> = self.state.inputs.iter().filter(|i| matches!(i.kind, InputKind::Camera | InputKind::Guest))
            // a guest's sound comes with the picture; a camera has sound only with a linked microphone
            .map(|i| (i.id, i.name.clone(), i.linked_mic.is_some() || i.kind == InputKind::Guest))
            .collect();
        if cams.is_empty() {
            self.toast("Chưa có camera / khách mời để ghi ISO");
            return;
        }
        let fps = self.state.settings.fps;
        let mut started = 0;
        for (id, name, has_mic) in cams {
            if self.iso.contains_key(&id) {
                continue;
            }
            let Some(source) = self.running.get(&id).and_then(|r| r.picture.clone()) else { continue };
            let clean: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
            let cfg = RecordConfig { path: folder.join(recorder::timestamped_name(&format!("ISO_{clean}"))), width: source.width, height: source.height, fps, video_bitrate_kbps: 10_000 };
            let audio = has_mic.then(|| self.engine.channel(id).tap());
            match Recorder::start(cfg, audio) {
                Ok(recorder) => {
                    // feed the camera's frames straight from the decoder (no GPU readback)
                    let frames = source.tap();
                    let slot = recorder.frame_slot();
                    let stop = Arc::new(AtomicBool::new(false));
                    let s = stop.clone();
                    std::thread::spawn(move || {
                        while !s.load(Ordering::Relaxed) {
                            if let Ok(f) = frames.recv_timeout(Duration::from_millis(200)) {
                                *slot.lock().unwrap() = Some(f.data);
                            }
                        }
                    });
                    self.iso.insert(id, Iso { recorder, stop });
                    started += 1;
                }
                Err(e) => self.toast(format!("ISO {name}: {e}")),
            }
        }
        if started > 0 {
            self.toast(format!("ISO: đang ghi {started} nguồn (camera/khách)"));
        }
    }

    fn stop_iso_for(&mut self, id: u32) {
        if let Some(iso) = self.iso.remove(&id) {
            iso.stop.store(true, Ordering::Relaxed);
            let _ = iso.recorder.stop();
        }
    }

    fn stop_iso(&mut self) {
        let ids: Vec<u32> = self.iso.keys().copied().collect();
        let n = ids.len();
        // stop all at the same moment
        for id in &ids {
            if let Some(iso) = self.iso.get(id) {
                iso.stop.store(true, Ordering::Relaxed);
            }
        }
        for id in ids {
            self.stop_iso_for(id);
        }
        if n > 0 {
            let folder = self.state.settings.record_folder.clone().map(PathBuf::from).unwrap_or_else(recorder::default_folder).join("ISO");
            self.toast(format!("Đã lưu {n} file ISO vào {}", folder.display()));
        }
    }

    // ------------------------------------------------------------ per frame

    fn push_plan(&mut self) {
        let pips = self.state.pips.iter().flatten().filter(|p| p.enabled).cloned().collect();
        let fx = self.state.inputs.iter().filter(|i| i.fx.is_active()).map(|i| (i.id, i.fx.clone())).collect();
        let mut plan = self.shared.plan.lock().unwrap();
        let record = plan.record.take();
        *plan = Plan { program: self.state.program, transition: self.transition, pips, fx, width: self.state.settings.width, height: self.state.settings.height, fps: self.state.settings.fps, record };
    }

    fn update_audio(&mut self) {
        let pips = self.state.active_pip_inputs();
        for input in &self.state.inputs {
            if let Some(ch) = self.engine.existing_channel(input.id) {
                ch.set_gain(input_gain(input, self.state.program, self.transition.as_ref(), &pips));
                let peak = ch.take_peak();
                let level = self.levels.entry(input.id).or_insert(0.0);
                *level = if peak > *level { peak } else { *level * 0.85 + peak * 0.15 };
            }
        }
        self.engine.set_master_gain(self.state.master_volume);
        let p = self.engine.take_master_peak();
        self.master_level = if p > self.master_level { p } else { self.master_level * 0.85 + p * 0.15 };
    }

    fn sync_textures(&mut self, frame: &eframe::Frame) {
        let Some(rs) = frame.wgpu_render_state() else { return };
        let views = self.shared.views.lock().unwrap();
        let mut renderer = rs.renderer.write();
        if let Some((view, gen)) = &views.program {
            match &mut self.program_texture {
                Some((id, g)) if g == gen => {
                    let _ = id;
                }
                Some((id, g)) => {
                    renderer.update_egui_texture_from_wgpu_texture(&rs.device, view, wgpu::FilterMode::Linear, *id);
                    *g = *gen;
                }
                None => self.program_texture = Some((renderer.register_native_texture(&rs.device, view, wgpu::FilterMode::Linear), *gen)),
            }
        }
        let gone: Vec<u32> = self.textures.keys().filter(|id| !views.sources.contains_key(id)).copied().collect();
        for id in gone {
            if let Some((tex, _)) = self.textures.remove(&id) {
                renderer.free_texture(&tex);
            }
        }
        for (id, (view, gen, _)) in &views.sources {
            match self.textures.get_mut(id) {
                Some((_, g)) if g == gen => {}
                Some((tex, g)) => {
                    renderer.update_egui_texture_from_wgpu_texture(&rs.device, view, wgpu::FilterMode::Linear, *tex);
                    *g = *gen;
                }
                None => {
                    let tex = renderer.register_native_texture(&rs.device, view, wgpu::FilterMode::Linear);
                    self.textures.insert(*id, (tex, *gen));
                }
            }
        }
    }

    fn source_size(&self, id: u32) -> Option<(u32, u32)> {
        self.shared.views.lock().unwrap().sources.get(&id).map(|(_, _, s)| *s)
    }

    fn save_if_changed(&mut self) {
        if self.last_save.elapsed() < Duration::from_secs(2) || self.state == self.saved {
            return;
        }
        self.last_save = Instant::now();
        if let Err(e) = self.state.save(&self.state_path) {
            log::warn!("save: {e}");
        }
        self.saved = self.state.clone();
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9];
        let (pressed, shift, space, cut, ftb) = ctx.input(|i| {
            let n = keys.iter().position(|k| i.key_pressed(*k));
            (n, i.modifiers.shift, i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::C), i.key_pressed(egui::Key::B))
        });
        if let Some(n) = pressed {
            if let Some(input) = self.state.inputs.get(n).map(|i| i.id) {
                self.set_preview(input);
                if shift {
                    self.take(TransitionKind::Cut);
                }
            }
        }
        if space {
            self.take(self.state.transition);
        }
        if cut {
            self.take(TransitionKind::Cut);
        }
        if ftb {
            self.fade_to_black();
        }
    }

    // ------------------------------------------------------------------ UI

    fn monitor(&self, ui: &mut egui::Ui, title: &str, color: Color32, texture: Option<egui::TextureId>, aspect: f32, label: &str) {
        let w = ui.available_width();
        let h = w * 9.0 / 16.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h + 22.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let bar = egui::Rect::from_min_size(rect.min, egui::vec2(w, 22.0));
        painter.rect_filled(bar, CornerRadius::same(2), color);
        painter.text(bar.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(13.0), Color32::WHITE);
        painter.text(bar.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, label, egui::FontId::proportional(12.0), Color32::WHITE);
        let screen = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 22.0), egui::vec2(w, h));
        painter.rect_filled(screen, 0.0, Color32::BLACK);
        if let Some(tex) = texture {
            let pic = fit(screen, aspect);
            painter.image(tex, pic, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(screen, 0.0, Stroke::new(2.0_f32, color), StrokeKind::Inside);
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("HAIDANGSHOW").family(egui::FontFamily::Name("bold".into())).size(17.0).color(Color32::WHITE));
            ui.label(RichText::new("MIXER").size(13.0).color(ACCENT).strong());
            ui.separator();
            let add = ui.add(egui::Button::new(RichText::new("+  Thêm nguồn").color(Color32::WHITE)).fill(ACCENT));
            let popup = ui.make_persistent_id("add-input");
            if add.clicked() {
                self.refresh_devices();
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &add, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(300.0);
                self.add_menu(ui);
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let now = time_of_day();
                ui.label(RichText::new(now).monospace().size(15.0).color(PVW));
                // ISO
                let iso_on = !self.iso.is_empty();
                let iso_text = match self.iso.values().next() {
                    Some(i) => format!("•  ISO {}", fmt_time(i.recorder.elapsed())),
                    None => "•  ISO".into(),
                };
                if ui.add(egui::Button::new(RichText::new(iso_text).color(if iso_on { Color32::WHITE } else { MUTED })).fill(if iso_on { PGM } else { PANEL2 })).clicked() {
                    if iso_on {
                        self.stop_iso()
                    } else {
                        self.start_iso()
                    }
                }
                // REC + level
                let rec_on = self.recording.is_some();
                let rec_text = match &self.recording {
                    Some((r, _)) => format!("•  REC {}", fmt_time(r.elapsed())),
                    None => "•  REC".into(),
                };
                if ui.add(egui::Button::new(RichText::new(rec_text).color(if rec_on { Color32::WHITE } else { MUTED })).fill(if rec_on { PGM } else { PANEL2 })).clicked() {
                    self.toggle_rec();
                }
                level_bar(ui, self.master_level, 90.0);
                if ui.add(egui::Button::new("🖵 Màn hình chiếu").selected(self.projector)).on_hover_text("Mở cửa sổ Program để kéo sang máy chiếu (F = toàn màn hình)").clicked() {
                    self.projector = !self.projector;
                }
            });
        });
    }

    fn add_menu(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("CAMERA").small().color(MUTED));
        if self.devices.cameras.is_empty() {
            ui.label(RichText::new("Không thấy camera").color(MUTED));
        }
        for d in self.devices.cameras.clone() {
            if ui.button(format!("📷 {}", d.name)).clicked() {
                self.add_input(d.name.clone(), InputKind::Camera, d.id.clone());
                ui.close_menu();
            }
        }
        if !self.devices.screens.is_empty() {
            ui.label(RichText::new("MÀN HÌNH").small().color(MUTED));
            for d in self.devices.screens.clone() {
                if ui.button(format!("🖥 {}", d.name)).clicked() {
                    self.add_input(d.name.clone(), InputKind::Screen, d.id.clone());
                    ui.close_menu();
                }
            }
        }
        ui.label(RichText::new("MICRO / ÂM THANH VÀO").small().color(MUTED));
        for m in self.mics.clone() {
            if ui.button(format!("🎤 {m}")).clicked() {
                self.add_input(m.clone(), InputKind::Microphone, m.clone());
                ui.close_menu();
            }
        }
        ui.label(RichText::new("FILE").small().color(MUTED));
        #[cfg(target_os = "macos")]
        {
            if ui.button("🎬 Video / 🖼 Ảnh / 🎵 Nhạc…").clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("Media", &["mp4", "mov", "m4v", "mkv", "webm", "avi", "png", "jpg", "jpeg", "mp3", "wav", "m4a", "aac", "flac", "ogg"]).pick_files() {
                    for f in files {
                        self.add_file(f.to_string_lossy().to_string());
                    }
                }
                ui.close_menu();
            }
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.path_input).hint_text("Đường dẫn file video/ảnh/nhạc").desired_width(200.0));
            if ui.button("Thêm").clicked() && !self.path_input.trim().is_empty() {
                let p = self.path_input.trim().trim_matches('"').to_string();
                self.add_file(p);
                self.path_input.clear();
                ui.close_menu();
            }
        });
        ui.label(RichText::new("KHÁCH MỜI (gọi qua link, như VDO.Ninja)").small().color(MUTED));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.guest_name).hint_text("Tên khách (tuỳ chọn)").desired_width(150.0));
            if ui.button("🔗 Tạo link mời").on_hover_text("Tạo nguồn khách mời và copy link. Gửi link cho khách mở trên điện thoại/máy tính.").clicked() {
                let n = self.state.inputs.iter().filter(|i| i.kind == InputKind::Guest).count() + 1;
                let name = if self.guest_name.trim().is_empty() { format!("Khách {n}") } else { self.guest_name.trim().to_string() };
                let id = guest::new_stream_id();
                let url = guest::invite_url(&id, &name);
                self.add_input(name.clone(), InputKind::Guest, id);
                ui.ctx().copy_text(url.clone());
                self.toast(format!("Đã copy link mời {name}: {url}"));
                self.guest_name.clear();
                ui.close_menu();
            }
        });
        ui.label(RichText::new("KHÁC").small().color(MUTED));
        ui.horizontal(|ui| {
            for (label, pattern) in [("Test", "testsrc2"), ("Color bars", "smptehdbars")] {
                if ui.button(label).clicked() {
                    self.add_input(label.to_string(), InputKind::TestPattern, pattern.to_string());
                    ui.close_menu();
                }
            }
        });
    }

    fn add_file(&mut self, path: String) {
        let ext = std::path::Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let name = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path.clone());
        let kind = match ext.as_str() {
            "png" | "jpg" | "jpeg" => InputKind::Image,
            "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" => InputKind::AudioFile,
            _ => InputKind::Video,
        };
        if !std::path::Path::new(&path).exists() {
            self.toast(format!("Không thấy file: {path}"));
            return;
        }
        self.add_input(name, kind, path);
    }

    fn transition_column(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered_justified(|ui| {
            let big = |text: &str| egui::Button::new(RichText::new(text).strong()).min_size(egui::vec2(0.0, 30.0));
            if ui.add(big("CUT")).on_hover_text("C").clicked() {
                self.take(TransitionKind::Cut);
            }
            if ui.add(big(&format!("AUTO · {}", self.state.transition.label())).fill(ACCENT)).on_hover_text("Space / Enter").clicked() {
                self.take(self.state.transition);
            }
            ui.horizontal_wrapped(|ui| {
                for k in TransitionKind::ALL.iter().skip(1) {
                    if ui.selectable_label(self.state.transition == *k, k.label()).clicked() {
                        self.state.transition = *k;
                    }
                }
            });
            ui.add(egui::Slider::new(&mut self.state.transition_ms, 0..=3000).suffix(" ms")).on_hover_text("Thời gian chuyển cảnh");
            if ui.add(big("FTB")).on_hover_text("Fade to black (B)").clicked() {
                self.fade_to_black();
            }
            ui.add_space(4.0);
            ui.label(RichText::new("T-BAR").small().color(MUTED));
            let mut v = self.transition.as_ref().map(|t| t.progress).unwrap_or(self.tbar);
            let resp = ui.add_sized([ui.available_width(), 18.0], egui::Slider::new(&mut v, 0.0..=1.0).show_value(false));
            if resp.changed() {
                self.on_tbar(v);
            }
            ui.add_space(4.0);
            ui.label(RichText::new("PiP").small().color(MUTED));
            ui.horizontal(|ui| {
                for slot in 0..PIP_SLOTS {
                    let on = self.state.pips[slot].as_ref().is_some_and(|p| p.enabled);
                    let set = self.state.pips[slot].is_some();
                    let b = egui::Button::new(format!("{}", slot + 1)).fill(if on { PGM } else if set { PANEL2 } else { BG });
                    if ui.add(b).on_hover_text("Bật/tắt PiP (gán nguồn ở ô nguồn)").clicked() {
                        if let Some(p) = self.state.pips[slot].as_mut() {
                            p.enabled = !p.enabled;
                        }
                    }
                }
            });
        });
    }

    fn tiles(&mut self, ui: &mut egui::Ui) {
        let tile_w = 210.0;
        let per_row = ((ui.available_width() + 6.0) / (tile_w + 6.0)).floor().max(1.0) as usize;
        let inputs = self.state.inputs.clone();
        let live = self.state.settings.live_thumbnails;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for row in inputs.chunks(per_row) {
                ui.horizontal(|ui| {
                    for input in row {
                        let index = inputs.iter().position(|i| i.id == input.id).unwrap_or(0);
                        self.tile(ui, input.id, index, tile_w, live);
                    }
                });
            }
            if inputs.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("Bấm \"+ Thêm nguồn\" để thêm camera, màn hình, video, ảnh, micro…").color(MUTED)));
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
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(if is_pgm || is_pvw { 2.0_f32 } else { 1.0 }, if is_pgm { PGM } else if is_pvw { PVW } else if in_pip { ACCENT } else { BORDER })).corner_radius(4).show(ui, |ui| {
            ui.set_width(w);
            ui.vertical(|ui| {
                // title bar
                egui::Frame::new().fill(bar_color).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                    ui.set_width(w - 12.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}", index + 1)).strong().color(Color32::WHITE));
                        ui.label(RichText::new(truncate(&input.name, if input.kind == InputKind::Guest { 9 } else { 20 })).color(Color32::WHITE));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("Xoá nguồn").clicked() {
                                self.remove_input(id);
                            }
                            if input.kind == InputKind::Guest {
                                let url = guest::invite_url(&input.source, &input.name);
                                if ui.small_button("LINK").on_hover_text(format!("Copy link mời khách:\n{url}")).clicked() {
                                    ui.ctx().copy_text(url);
                                    self.toast(format!("Đã copy link mời {}", input.name));
                                }
                            }
                            if input.kind.has_picture() && ui.small_button(if input.fx.is_active() { "FX*" } else { "FX" }).clicked() {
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
                        let aspect = self.source_size(id).map(|(sw, sh)| sw as f32 / sh.max(1) as f32).unwrap_or(16.0 / 9.0);
                        painter.image(t, fit(rect, aspect), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    _ => {
                        let icon = match input.kind {
                            InputKind::Microphone => "🎤",
                            InputKind::AudioFile => if self.playing.contains(&id) { "▶ ĐANG PHÁT" } else { "⏸ DỪNG" },
                            InputKind::Camera => "📷",
                            InputKind::Screen => "🖥",
                            _ => "🎬",
                        };
                        painter.text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(22.0), MUTED);
                    }
                }
                if let Some(g) = self.running.get(&id).and_then(|r| r.guest.as_ref()) {
                    let status = g.status();
                    let (text, color) = match &status {
                        GuestStatus::Live => ("● LIVE".to_string(), PVW),
                        other => (other.label(), Color32::from_rgb(0xf5, 0xa6, 0x23)),
                    };
                    let pos = rect.left_top() + egui::vec2(5.0, 5.0);
                    let galley = painter.layout_no_wrap(truncate(&text, 34), egui::FontId::proportional(10.0), color);
                    painter.rect_filled(egui::Rect::from_min_size(pos, galley.size()).expand(3.0), 3.0, Color32::from_black_alpha(170));
                    painter.galley(pos, galley, color);
                    if status != GuestStatus::Live {
                        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "👤", egui::FontId::proportional(22.0), MUTED);
                    }
                }
                if let Some(err) = self.running.get(&id).and_then(|r| r.error.clone()) {
                    painter.text(rect.left_bottom() + egui::vec2(4.0, -4.0), egui::Align2::LEFT_BOTTOM, truncate(&err, 40), egui::FontId::proportional(10.0), Color32::from_rgb(0xf5, 0xa6, 0x23));
                }
                if resp.clicked() {
                    self.set_preview(id);
                }
                if resp.double_clicked() && input.kind.has_picture() {
                    self.set_preview(id);
                    self.take(self.state.transition);
                }
                // buttons
                ui.horizontal(|ui| {
                    if input.kind.has_picture() {
                        for slot in 0..PIP_SLOTS {
                            let state = self.state.pips[slot].as_ref().filter(|p| p.input_id == id).map(|p| p.enabled);
                            let fill = match state {
                                Some(true) => PGM,
                                Some(false) => PANEL2,
                                None => BG,
                            };
                            if ui.add(egui::Button::new(RichText::new(format!("{}", slot + 1)).small()).fill(fill)).on_hover_text(format!("PiP {}", slot + 1)).clicked() {
                                self.state.toggle_pip_slot(slot, id);
                            }
                        }
                        if ui.small_button("GO").on_hover_text("Chuyển lên Program").clicked() {
                            self.set_preview(id);
                            self.take(self.state.transition);
                        }
                        if ui.small_button("CUT").clicked() {
                            self.set_preview(id);
                            self.take(TransitionKind::Cut);
                        }
                    } else if input.kind == InputKind::AudioFile {
                        let playing = self.playing.contains(&id);
                        if ui.small_button(if playing { "⏸ PAUSE" } else { "▶ PLAY" }).clicked() {
                            self.toggle_play(id);
                        }
                    }
                    if input.kind == InputKind::Video || input.kind == InputKind::AudioFile {
                        let mut looping = input.loop_video;
                        if ui.toggle_value(&mut looping, "LOOP").changed() {
                            if let Some(i) = self.state.input_mut(id) {
                                i.loop_video = looping;
                            }
                        }
                    }
                });
            });
        });
    }

    fn audio_panel(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("AUDIO MIXER").small().strong().color(MUTED));
        let inputs: Vec<_> = self.state.inputs.iter().filter(|i| i.has_sound()).cloned().collect();
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                for input in inputs {
                    self.strip(ui, &input);
                }
                // master
                egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0_f32, ACCENT)).corner_radius(4).inner_margin(4).show(ui, |ui| {
                    ui.set_width(62.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("MASTER").small().strong());
                        ui.horizontal(|ui| {
                            vertical_meter(ui, self.master_level, 150.0);
                            ui.add(egui::Slider::new(&mut self.state.master_volume, 0.0..=1.5).vertical().show_value(false));
                        });
                        ui.label(RichText::new(format!("{:.1}", audio::to_db(self.state.master_volume))).small().color(MUTED));
                    });
                });
            });
        });
    }

    fn strip(&mut self, ui: &mut egui::Ui, input: &crate::state::Input) {
        let id = input.id;
        let on_air = self.state.program == Some(id) || self.state.active_pip_inputs().contains(&id);
        let duplicate = input.kind == InputKind::Microphone && self.state.inputs.iter().any(|c| c.kind == InputKind::Camera && c.linked_mic.as_deref() == Some(&input.source));
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0_f32, if duplicate { Color32::from_rgb(0xf5, 0xa6, 0x23) } else if on_air { PGM } else { BORDER })).corner_radius(4).inner_margin(4).show(ui, |ui| {
            ui.set_width(62.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(truncate(&input.name, 9)).small()).on_hover_text(&input.name);
                if duplicate {
                    ui.label(RichText::new("⚠ trùng").small().color(Color32::from_rgb(0xf5, 0xa6, 0x23))).on_hover_text("Micro này đã ghép với một camera: tắt (M) một trong hai để không bị tiếng đôi");
                }
                let mut volume = input.volume;
                ui.horizontal(|ui| {
                    vertical_meter(ui, self.levels.get(&id).copied().unwrap_or(0.0), 150.0);
                    if ui.add(egui::Slider::new(&mut volume, 0.0..=1.5).vertical().show_value(false)).double_clicked() {
                        volume = 1.0;
                    }
                });
                ui.label(RichText::new(format!("{:.1}", audio::to_db(volume))).small().color(MUTED));
                let mut muted = input.muted;
                let mut afv = input.audio_follow;
                ui.horizontal(|ui| {
                    ui.toggle_value(&mut muted, RichText::new("M").small()).on_hover_text("Tắt tiếng");
                    if input.kind.has_picture() {
                        ui.toggle_value(&mut afv, RichText::new("A").small()).on_hover_text("Audio theo hình: chỉ có tiếng khi lên sóng");
                    } else {
                        ui.label(RichText::new("ON").small().color(PVW)).on_hover_text("Luôn có tiếng (không có hình)");
                    }
                });
                if input.kind == InputKind::Camera {
                    let current = input.linked_mic.clone().unwrap_or_else(|| "— không —".into());
                    egui::ComboBox::from_id_salt(("mic", id)).width(56.0).selected_text("🎤").show_ui(ui, |ui| {
                        ui.label(RichText::new(format!("Đang: {current}")).small());
                        if ui.selectable_label(input.linked_mic.is_none(), "— không micro —").clicked() {
                            if let Some(i) = self.state.input_mut(id) {
                                i.linked_mic = None;
                            }
                        }
                        for m in self.mics.clone() {
                            if ui.selectable_label(input.linked_mic.as_deref() == Some(&m), &m).clicked() {
                                if let Some(i) = self.state.input_mut(id) {
                                    i.linked_mic = Some(m.clone());
                                }
                            }
                        }
                    });
                }
                if let Some(i) = self.state.input_mut(id) {
                    i.volume = volume;
                    i.muted = muted;
                    i.audio_follow = afv;
                }
            });
        });
    }

    fn dock_panel(&mut self, ui: &mut egui::Ui) {
        match self.dock {
            Dock::None => {}
            Dock::Record => {
                ui.horizontal(|ui| {
                    let folder = self.state.settings.record_folder.clone().map(PathBuf::from).unwrap_or_else(recorder::default_folder);
                    ui.label(format!("Thư mục ghi: {}", folder.display()));
                    #[cfg(target_os = "macos")]
                    if ui.button("Đổi…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            self.state.settings.record_folder = Some(d.to_string_lossy().to_string());
                        }
                    }
                    if ui.button("Mở thư mục").clicked() {
                        let _ = std::fs::create_dir_all(&folder);
                        let _ = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(&folder).spawn();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Bitrate video:");
                    ui.add(egui::Slider::new(&mut self.state.settings.video_bitrate_kbps, 2000..=30000).suffix(" kbps"));
                });
                ui.label(RichText::new("REC ghi Program + tiếng tổng (Master). ISO ghi riêng từng camera kèm micro đã ghép (🎤 ở dải âm thanh). File luôn dài đúng thời gian bấm ghi.").small().color(MUTED));
            }
            Dock::Pip => {
                for slot in 0..PIP_SLOTS {
                    let names: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone())).collect();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("PiP {}", slot + 1)).strong());
                        let current = self.state.pips[slot].as_ref().and_then(|p| names.iter().find(|(id, _)| *id == p.input_id)).map(|(_, n)| n.clone()).unwrap_or_else(|| "—".into());
                        egui::ComboBox::from_id_salt(("pip", slot)).selected_text(current).show_ui(ui, |ui| {
                            for (id, name) in &names {
                                if ui.selectable_label(false, name).clicked() {
                                    self.state.pips[slot] = Some(crate::state::Pip::preset(*id, slot));
                                }
                            }
                        });
                        let mut remove = false;
                        if let Some(p) = self.state.pips[slot].as_mut() {
                            ui.checkbox(&mut p.enabled, "Bật");
                            ui.add(egui::Slider::new(&mut p.x, 0.0..=100.0).text("X"));
                            ui.add(egui::Slider::new(&mut p.y, 0.0..=100.0).text("Y"));
                            ui.add(egui::Slider::new(&mut p.w, 5.0..=100.0).text("Rộng"));
                            ui.add(egui::Slider::new(&mut p.border, 0.0..=20.0).text("Viền"));
                            ui.add(egui::Slider::new(&mut p.radius, 0.0..=60.0).text("Bo góc"));
                            ui.color_edit_button_rgb(&mut p.border_color);
                            remove = ui.add(egui::Button::new("Xoá").fill(PGM)).clicked();
                        }
                        if remove {
                            self.state.pips[slot] = None;
                        }
                    });
                }
                if ui.button("Xoá tất cả PiP").clicked() {
                    self.state.pips = Default::default();
                }
            }
            Dock::Fx => {
                let ids: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone())).collect();
                ui.horizontal(|ui| {
                    ui.label("Nguồn:");
                    let current = self.fx_input.and_then(|id| ids.iter().find(|(i, _)| *i == id)).map(|(_, n)| n.clone()).unwrap_or_else(|| "chọn…".into());
                    egui::ComboBox::from_id_salt("fx-input").selected_text(current).show_ui(ui, |ui| {
                        for (id, name) in &ids {
                            ui.selectable_value(&mut self.fx_input, Some(*id), name);
                        }
                    });
                });
                let Some(id) = self.fx_input else { return };
                let Some(input) = self.state.input_mut(id) else { return };
                let fx = &mut input.fx;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.checkbox(&mut fx.chroma.enabled, RichText::new("Tách nền (Chroma key)").strong());
                        ui.horizontal(|ui| {
                            ui.label("Màu nền:");
                            ui.color_edit_button_rgb(&mut fx.chroma.color);
                            if ui.small_button("Xanh lá").clicked() {
                                fx.chroma.color = [0.0, 1.0, 0.0];
                            }
                            if ui.small_button("Xanh dương").clicked() {
                                fx.chroma.color = [0.0, 0.0, 1.0];
                            }
                        });
                        ui.add(egui::Slider::new(&mut fx.chroma.similarity, 0.0..=1.0).text("Độ giống"));
                        ui.add(egui::Slider::new(&mut fx.chroma.smoothness, 0.0..=0.5).text("Mềm viền"));
                        ui.add(egui::Slider::new(&mut fx.chroma.spill, 0.0..=1.0).text("Khử lem màu"));
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Chỉnh màu").strong());
                        ui.add(egui::Slider::new(&mut fx.brightness, -0.5..=0.5).text("Sáng"));
                        ui.add(egui::Slider::new(&mut fx.contrast, 0.0..=2.0).text("Tương phản"));
                        ui.add(egui::Slider::new(&mut fx.saturation, 0.0..=2.0).text("Bão hoà"));
                        ui.add(egui::Slider::new(&mut fx.gamma, 0.2..=3.0).text("Gamma"));
                        ui.add(egui::Slider::new(&mut fx.hue, -180.0..=180.0).text("Hue °"));
                        ui.add(egui::Slider::new(&mut fx.temperature, -1.0..=1.0).text("Nhiệt màu"));
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.label(RichText::new("LUT (.cube)").strong());
                        ui.label(fx.lut_path.clone().unwrap_or_else(|| "— chưa có —".into()));
                        #[cfg(target_os = "macos")]
                        if ui.button("Chọn file .cube…").clicked() {
                            if let Some(f) = rfd::FileDialog::new().add_filter("LUT", &["cube"]).pick_file() {
                                fx.lut_path = Some(f.to_string_lossy().to_string());
                            }
                        }
                        if fx.lut_path.is_some() {
                            ui.add(egui::Slider::new(&mut fx.lut_intensity, 0.0..=1.0).text("Cường độ"));
                            if ui.button("Bỏ LUT").clicked() {
                                fx.lut_path = None;
                            }
                        }
                        ui.add_space(8.0);
                        if ui.button("Đặt lại FX").clicked() {
                            *fx = Default::default();
                        }
                    });
                });
            }
            Dock::Settings => {
                let s = &mut self.state.settings;
                ui.horizontal(|ui| {
                    ui.label("Độ phân giải Program:");
                    for (w, h) in [(1280, 720), (1920, 1080)] {
                        if ui.selectable_label(s.width == w && s.height == h, format!("{h}p")).clicked() {
                            s.width = w;
                            s.height = h;
                        }
                    }
                    ui.separator();
                    ui.label("FPS:");
                    for f in [25, 30, 50, 60] {
                        ui.selectable_value(&mut s.fps, f, f.to_string());
                    }
                    ui.separator();
                    ui.checkbox(&mut s.live_thumbnails, "Hình thu nhỏ trực tiếp");
                });
                match ffmpeg::ffmpeg_path() {
                    Some(p) => ui.label(RichText::new(format!("FFmpeg: {}", p.display())).small().color(MUTED)),
                    None => ui.label(RichText::new("Chưa có FFmpeg. Cài bằng Terminal: brew install ffmpeg  (hoặc mở bản Haidangshow cũ một lần để nó tải FFmpeg).").color(Color32::from_rgb(0xf5, 0xa6, 0x23))),
                };
                let st = *self.shared.stats.lock().unwrap();
                ui.label(RichText::new(format!("GPU: {:.1} ms/khung · {:.0} lần tải ảnh/giây · âm thanh ra loa: {}", st.frame_ms, st.uploads_per_sec, if self.engine.has_output() { "có" } else { "không" })).small().color(MUTED));
            }
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (dock, label) in [(Dock::Record, "Ghi hình"), (Dock::Pip, "PiP / Layout"), (Dock::Fx, "FX / Key"), (Dock::Settings, "Cài đặt")] {
                if ui.selectable_label(self.dock == dock, label).clicked() {
                    self.dock = if self.dock == dock { Dock::None } else { dock };
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{} nguồn · {} PiP · {} ISO · phím: 1-9 chọn, Space chuyển, C cắt, B đen", self.state.inputs.len(), self.state.active_pip_inputs().len(), self.iso.len())).small().color(MUTED));
                if let Some((msg, at)) = &self.message {
                    if at.elapsed() < Duration::from_secs(6) {
                        ui.label(RichText::new(msg).color(Color32::WHITE).background_color(ACCENT));
                    }
                }
            });
        });
    }

    fn projector_window(&mut self, ctx: &egui::Context) {
        if !self.projector {
            return;
        }
        let tex = self.program_texture.map(|(t, _)| t);
        let aspect = self.state.settings.width as f32 / self.state.settings.height as f32;
        let mut close = false;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("projector"), egui::ViewportBuilder::default().with_title("Haidangshow – Program").with_inner_size([960.0, 540.0]), |ctx, _| {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::BLACK)).show(ctx, |ui| {
                let rect = ui.max_rect();
                if let Some(t) = tex {
                    ui.painter().image(t, fit(rect, aspect), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
            });
            if ctx.input(|i| i.key_pressed(egui::Key::F) || i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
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
        if close {
            self.projector = false;
        }
    }
}

fn fit(area: egui::Rect, aspect: f32) -> egui::Rect {
    let w = area.width().min(area.height() * aspect);
    let h = w / aspect;
    egui::Rect::from_center_size(area.center(), egui::vec2(w, h))
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

fn time_of_day() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r writes into tm
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

fn level_color(db: f32) -> Color32 {
    if db > -6.0 {
        PGM
    } else if db > -18.0 {
        Color32::from_rgb(0xf5, 0xd9, 0x0a)
    } else {
        PVW
    }
}

fn level_bar(ui: &mut egui::Ui, peak: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 8.0), Sense::hover());
    let db = audio::to_db(peak);
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    ui.painter().rect_filled(rect, 2.0, BG);
    ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(width * frac, 8.0)), 2.0, level_color(db));
}

fn vertical_meter(ui: &mut egui::Ui, peak: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, height), Sense::hover());
    let db = audio::to_db(peak);
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    ui.painter().rect_filled(rect, 2.0, BG);
    let fill = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - rect.height() * frac), rect.max);
    ui.painter().rect_filled(fill, 2.0, level_color(db));
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.sync_inputs();
        self.update_transition();
        self.keyboard(ctx);
        self.update_audio();
        self.push_plan();
        self.sync_textures(frame);

        // recorder died (disk full, FFmpeg error)
        if let Some((rec, _)) = self.recording.as_mut() {
            if !rec.is_alive() {
                let e = rec.last_error().unwrap_or_default();
                self.recording = None;
                self.shared.plan.lock().unwrap().record = None;
                self.toast(format!("Ghi hình bị dừng: {e}"));
            }
        }

        egui::TopBottomPanel::top("header").frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(10, 6))).show(ctx, |ui| self.header(ui));
        egui::TopBottomPanel::bottom("footer").frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(10, 4))).show(ctx, |ui| self.footer(ui));
        if self.dock != Dock::None {
            egui::TopBottomPanel::bottom("dock").resizable(true).frame(egui::Frame::new().fill(PANEL).inner_margin(10)).show(ctx, |ui| self.dock_panel(ui));
        }
        egui::SidePanel::right("audio").resizable(true).default_width(300.0).frame(egui::Frame::new().fill(PANEL).inner_margin(8)).show(ctx, |ui| self.audio_panel(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(8)).show(ctx, |ui| {
            let total = ui.available_width();
            let col = 170.0;
            let mon = ((total - col - 2.0 * ui.spacing().item_spacing.x) / 2.0).max(200.0);
            ui.horizontal_top(|ui| {
                let pvw = self.state.preview;
                let pvw_name = pvw.and_then(|id| self.state.input(id)).map(|i| i.name.clone()).unwrap_or_default();
                let pvw_aspect = pvw.and_then(|id| self.source_size(id)).map(|(w, h)| w as f32 / h.max(1) as f32).unwrap_or(16.0 / 9.0);
                let pvw_tex = pvw.and_then(|id| self.textures.get(&id)).map(|(t, _)| *t);
                ui.vertical(|ui| {
                    ui.set_width(mon);
                    self.monitor(ui, "PREVIEW", PVW, pvw_tex, pvw_aspect, &pvw_name);
                });
                ui.allocate_ui_with_layout(egui::vec2(col, mon * 9.0 / 16.0 + 22.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                    ui.set_width(col);
                    ui.spacing_mut().slider_width = col - 70.0;
                    self.transition_column(ui);
                });
                let pgm_name = self.state.program.and_then(|id| self.state.input(id)).map(|i| i.name.clone()).unwrap_or_else(|| "ĐEN".into());
                let aspect = self.state.settings.width as f32 / self.state.settings.height as f32;
                let pgm_tex = self.program_texture.map(|(t, _)| t);
                ui.vertical(|ui| {
                    ui.set_width(mon);
                    self.monitor(ui, "PROGRAM", PGM, pgm_tex, aspect, &pgm_name);
                });
            });
            ui.add_space(6.0);
            self.tiles(ui);
        });
        self.projector_window(ctx);
        self.save_if_changed();

        // the interface redraws at 30 fps (pictures come from the compositor thread)
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some((rec, _)) = self.recording.take() {
            let _ = rec.stop();
        }
        self.stop_iso();
        let _ = self.state.save(&self.state_path);
        self.shared.stop();
        if let Some(t) = self.compositor.take() {
            let _ = t.join();
        }
    }
}
