//! Main window (egui). The window only draws the interface: the program picture is made by the
//! compositor thread on the GPU, the sound by the audio thread, recording by FFmpeg.

use crate::audio::{self, Engine, SAMPLE_RATE};
use crate::document::{self, DocStatus, Document};
use crate::ffmpeg::{self, Devices};
use crate::gpu::{self, Compositor, FrameSlot, Plan, Shared};
use crate::guest::{self, Guest, GuestConfig, GuestStatus};
use crate::linking::find_linked_mic;
use crate::macos::WindowInfo;
use crate::ndi;
use crate::output::{self, Display, NdiOutput};
use crate::recorder::{self, RecordConfig, Recorder};
use crate::source::Source;
use crate::web::{self, WebPage, WebStatus};
use crate::window::{self, WindowCapture};
use crate::state::{input_gain, InputKind, MixerState, TransitionKind, TransitionState, PIP_SLOTS};
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke, StrokeKind};

mod buses;
mod crop;
mod data;
mod golive;
mod icons;
mod live;
mod mixer;
mod multiview;
mod presenter;
mod ptz;
mod replay;
mod scene;
mod status;
mod tiles;
mod vcam;
mod titles;
mod show;
mod macros;
mod safety;
mod vertical;
use live::Live;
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
const WARN: Color32 = Color32::from_rgb(0xf5, 0xa6, 0x23);

/// camera pictures are decoded at this size (720p: light on CPU and memory)
const CAMERA_SIZE: (u32, u32) = (1280, 720);

/// result of the last NDI network scan
type NdiFound = Arc<std::sync::Mutex<Option<Result<Vec<String>, String>>>>;

/// tabs of the "add source" panel
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AddTab {
    Camera,
    Audio,
    File,
    Present,
    Guest,
    NdiScreen,
    Other,
}

impl AddTab {
    const ALL: [AddTab; 7] = [AddTab::Camera, AddTab::Audio, AddTab::File, AddTab::Present, AddTab::Guest, AddTab::NdiScreen, AddTab::Other];
    fn label(self) -> &'static str {
        match self {
            AddTab::Camera => "📷 Camera",
            AddTab::Audio => "🎤 Âm thanh",
            AddTab::File => "📁 File",
            AddTab::Present => "📊 Thuyết trình",
            AddTab::Guest => "👤 Khách mời",
            AddTab::NdiScreen => "📡 NDI / Màn hình",
            AddTab::Other => "✨ Khác",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dock {
    None,
    Record,
    Pip,
    Fx,
    Settings,
    Overlay,
    Live,
    Remote,
    Replay,
    Ptz,
    Show,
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
    doc: Option<Document>,
    web: Option<WebPage>,
    window: Option<WindowCapture>,
    ndi: Option<ndi::Receiver>,
    /// background removed by AI (quality level it runs at)
    matte: Option<(u8, crate::matte::Matte)>,
    error: Option<String>,
}

impl Running {
    fn new(key: String) -> Self {
        Self { key, picture: None, player: None, mic: None, guest: None, doc: None, web: None, window: None, ndi: None, matte: None, error: None }
    }

    /// what to show over the picture (text, colour); None when all is fine
    fn status(&self) -> Option<(String, Color32)> {
        if let Some(g) = &self.guest {
            return Some(match g.status() {
                GuestStatus::Live => ("● LIVE".into(), PVW),
                other => (other.label(), WARN),
            });
        }
        if let Some(d) = &self.doc {
            let st = d.status();
            return (st != DocStatus::Ready).then(|| (st.label(), if matches!(st, DocStatus::Error(_)) { PGM } else { WARN }));
        }
        if let Some(w) = &self.web {
            let st = w.status();
            return (st != WebStatus::Ready).then(|| (st.label(), if matches!(st, WebStatus::Error(_)) { PGM } else { WARN }));
        }
        if let Some(w) = &self.window {
            return w.problem().map(|p| (p, WARN));
        }
        if let Some(n) = &self.ndi {
            return match n.status() {
                ndi::RecvStatus::Live => None,
                ndi::RecvStatus::Error(e) => Some((e, PGM)),
                other => Some((other.label(), WARN)),
            };
        }
        None
    }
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
    logo: Option<egui::TextureHandle>,
    transition: Option<TransitionState>,
    tbar: f32,
    /// T-bar finished at the far end: like a hardware T-bar the handle stays there and the
    /// next transition runs back the other way (end → start)
    tbar_flip: bool,
    ftb_return: Option<u32>,
    recording: Option<(Recorder, FrameSlot)>,
    golive: golive::GoLive,
    status: status::ProgramStatus,
    /// boxes of the scene layout, moving between layouts
    scene_anim: crate::layout::BoxAnim,
    iso: HashMap<u32, Iso>,
    devices: Devices,
    mics: Vec<String>,
    /// processing window of this input open
    audio_fx_open: Option<u32>,
    buses_open: bool,
    /// virtual camera guide
    vcam_open: bool,
    /// instant replay: recorders, marks, player
    replay: replay::Replay,
    /// PTZ links and MIDI input
    ptz: ptz::PtzRun,
    bus_levels: [f32; crate::audio::BUSES],
    cue_level: f32,
    /// sound cards (for the buses)
    out_devices: Vec<String>,
    dock: Dock,
    /// PiP slot being edited in the PiP / layout dock
    pip_sel: usize,
    fx_input: Option<u32>,
    path_input: String,
    guest_name: String,
    url_input: String,
    message: Option<(String, Instant)>,
    projector: bool,
    /// MultiView window: preview, program and every source with tally borders
    multiview: bool,
    levels: HashMap<u32, f32>,
    master_level: f32,
    add_open: bool,
    add_tab: AddTab,
    windows: Vec<WindowInfo>,
    ndi_found: NdiFound,
    ndi_scanning: Arc<AtomicBool>,
    qr_cache: HashMap<String, (usize, Vec<bool>)>,
    last_advance: HashMap<u32, Instant>,
    ndi_out: Option<NdiOutput>,
    /// return feed to remote guests: the shared program encoder and one publisher per guest
    return_hub: Option<Arc<crate::guest_return::VideoHub>>,
    guest_returns: HashMap<u32, crate::guest_return::ReturnFeed>,
    return_error: Option<Instant>,
    /// 9:16 copy recorded / streamed beside the program
    vertical: vertical::VerticalOut,
    macros: macros::Macros,
    safety: safety::Safety,
    ndi_out_key: String,
    ndi_out_error: Option<(String, Instant)>,
    displays: Vec<Display>,
    identify_until: Option<Instant>,
    help_open: bool,
    rename: Option<(u32, String)>,
    url_edit: Option<(u32, String)>,
    /// graphics, presenter ink, remote control
    live: Live,
    /// stinger video playing: clip, start, length (s)
    stinger: Option<(crate::titlemedia::Clip, f64, f32)>,
    stinger_len: Option<(String, f32)>,
    /// preset file opened / saved last
    preset_path: Option<PathBuf>,
    stream_form: StreamForm,
}

/// form of Thêm nguồn → luồng mạng
struct StreamForm {
    srt: bool,
    listener: bool,
    host: String,
    port: u16,
    latency: u32,
    pass: String,
    url: String,
    name: String,
}

impl Default for StreamForm {
    fn default() -> Self {
        Self { srt: true, listener: true, host: String::new(), port: 9000, latency: 200, pass: String::new(), url: String::new(), name: String::new() }
    }
}

/// compositor id of the stinger video
const STINGER_ID: u32 = u32::MAX - 4;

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
        let ctx = cc.egui_ctx.clone();
        let sh = Arc::downgrade(&shared);
        *shared.on_frame.lock().unwrap() = Some(Box::new(move || {
            // the window follows the program, at most `ui_fps` times a second (input events
            // still repaint at once); the output itself keeps its full frame rate
            let fps = sh.upgrade().map(|s| s.ui_fps.load(Ordering::Relaxed)).unwrap_or(0);
            if fps == 0 {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_secs_f32(1.0 / fps as f32));
            }
        }));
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
            logo: None,
            transition: None,
            tbar: 0.0,
            tbar_flip: false,
            ftb_return: None,
            recording: None,
            golive: Default::default(),
            status: Default::default(),
            scene_anim: Default::default(),
            iso: HashMap::new(),
            devices: Devices::default(),
            mics: vec![],
            audio_fx_open: None,
            buses_open: false,
            vcam_open: false,
            replay: Default::default(),
            ptz: Default::default(),
            bus_levels: [0.0; crate::audio::BUSES],
            cue_level: 0.0,
            out_devices: vec![],
            dock: Dock::None,
            pip_sel: 0,
            fx_input: None,
            path_input: String::new(),
            guest_name: String::new(),
            url_input: String::new(),
            message: None,
            projector: false,
            multiview: false,
            levels: HashMap::new(),
            master_level: 0.0,
            add_open: false,
            add_tab: AddTab::Camera,
            windows: vec![],
            ndi_found: Arc::default(),
            ndi_scanning: Arc::default(),
            qr_cache: HashMap::new(),
            last_advance: HashMap::new(),
            ndi_out: None,
            return_hub: None,
            guest_returns: HashMap::new(),
            return_error: None,
            vertical: Default::default(),
            macros: Default::default(),
            safety: Default::default(),
            ndi_out_key: String::new(),
            ndi_out_error: None,
            displays: output::displays(),
            identify_until: None,
            help_open: false,
            rename: None,
            url_edit: None,
            live: Live::default(),
            stinger: None,
            stinger_len: None,
            preset_path: None,
            stream_form: StreamForm::default(),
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
        // monospace text (shortcuts, clocks) needs Vietnamese accents too
        fonts.families.entry(egui::FontFamily::Monospace).or_default().push("inter".into());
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
        // sliders show how far they are pushed
        v.slider_trailing_fill = true;
        v.widgets.inactive.corner_radius = egui::CornerRadius::same(6);
        v.widgets.hovered.corner_radius = egui::CornerRadius::same(6);
        v.widgets.active.corner_radius = egui::CornerRadius::same(6);
        v.widgets.open.corner_radius = egui::CornerRadius::same(6);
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
        self.windows = crate::macos::list_windows();
        self.displays = output::displays();
    }

    fn open_add(&mut self, tab: AddTab) {
        if !self.add_open {
            self.refresh_devices();
        }
        self.add_open = true;
        self.add_tab = tab;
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
            // a web page changes address in place (no new browser)
            let key = if input.kind == InputKind::Web { "Web".to_string() } else { format!("{:?}|{}|{}", input.kind, input.source, input.loop_video) };
            let restart = self.running.get(&input.id).is_none_or(|r| r.key != key);
            if restart {
                self.stop_running(input.id);
                let mut run = Running::new(key);
                // documents, web pages and windows are drawn at the program size (at most 1080p)
                let (pw, ph) = (w.min(1920), h.min(1080));
                let result = match input.kind {
                    InputKind::Image => {
                        // decoded in the background; kept sharp enough for zoom and crops
                        run.picture = Some(Arc::new(Source::image_async(std::path::Path::new(&input.source), (w * 2).clamp(1920, 3840), (h * 2).clamp(1080, 2160))));
                        Ok(())
                    }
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
                    InputKind::Document => {
                        let d = Document::open(&input.source, pw, ph, input.page as usize);
                        run.picture = Some(d.source.clone());
                        run.doc = Some(d);
                        Ok(())
                    }
                    InputKind::Web => {
                        let page = WebPage::open(&input.source, pw, ph);
                        run.picture = Some(page.source.clone());
                        run.web = Some(page);
                        Ok(())
                    }
                    InputKind::Window => {
                        let cap = WindowCapture::start(&input.source, pw, ph, fps);
                        run.picture = Some(cap.source.clone());
                        run.window = Some(cap);
                        Ok(())
                    }
                    InputKind::Replay => {
                        let (source, pusher) = Source::pushed(1280, 720);
                        let mut black = vec![16u8; crate::source::i420_size(1280, 720)];
                        black[1280 * 720..].fill(128);
                        pusher.push(black);
                        self.replay.pusher = Some(pusher);
                        run.picture = Some(Arc::new(source));
                        Ok(())
                    }
                    InputKind::Stream => Source::stream(&input.source, w.min(1920), h.min(1920), fps, self.engine.channel(input.id)).map(|s| run.picture = Some(Arc::new(s))),
                    InputKind::Ndi => {
                        let (source, pusher) = Source::pushed(pw, ph);
                        let channel = self.engine.channel(input.id);
                        run.ndi = Some(ndi::Receiver::start(&input.source, move |r| match r {
                            ndi::Received::Picture(p) => pusher.push_rgba_fit(p.width, p.height, p.rgba),
                            ndi::Received::Sound(s) => channel.push(&ndi::resample_stereo(&s.stereo, s.sample_rate, SAMPLE_RATE)),
                        }));
                        run.picture = Some(Arc::new(source));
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
                } else if matches!(input.kind, InputKind::Camera | InputKind::Image | InputKind::Video | InputKind::Stream) {
                    // the camera reconnected on its own / the picture finished loading
                    run.error = None;
                }
            }
            // background removal without a green screen: the compositor gets the cut-out picture
            let pm = &input.fx.person;
            let want = pm.enabled && run.picture.is_some() && crate::matte::available();
            match (&run.matte, want) {
                (Some((q, _)), true) if *q == pm.quality => {}
                (_, true) => {
                    use crate::vision::Quality;
                    let quality = match pm.quality {
                        0 => Quality::Fast,
                        2 => Quality::Accurate,
                        _ => Quality::Balanced,
                    };
                    let m = crate::matte::Matte::start(run.picture.clone().unwrap(), quality, crate::matte::MatteParams { cutoff: pm.cutoff, softness: pm.softness });
                    self.shared.sources.lock().unwrap().insert(input.id, m.source.clone());
                    run.matte = Some((pm.quality, m));
                }
                (Some(_), false) => {
                    run.matte = None;
                    if let Some(p) = &run.picture {
                        self.shared.sources.lock().unwrap().insert(input.id, p.clone());
                    }
                }
                (None, false) => {}
            }
            if let Some((_, m)) = &run.matte {
                m.set_params(crate::matte::MatteParams { cutoff: pm.cutoff, softness: pm.softness });
                if let Some(e) = m.error() {
                    run.error = Some(e);
                }
            }
            // document page: the state is the authority (kept across restarts)
            if let Some(d) = &run.doc {
                let total = d.page_count();
                if total > 0 && input.page as usize >= total {
                    if let Some(i) = self.state.input_mut(input.id) {
                        i.page = total as u32 - 1;
                    }
                } else if d.page() != input.page as usize {
                    d.set_page(input.page as usize);
                }
                // automatic next page while on air
                if input.auto_advance_s > 0 && self.state.program == Some(input.id) && total > 1 {
                    let last = *self.last_advance.entry(input.id).or_insert_with(Instant::now);
                    if last.elapsed() >= Duration::from_secs(input.auto_advance_s as u64) {
                        self.last_advance.insert(input.id, Instant::now());
                        if let Some(i) = self.state.input_mut(input.id) {
                            i.page = (i.page + 1) % total as u32;
                        }
                    }
                } else {
                    self.last_advance.remove(&input.id);
                }
            }
        }
    }

    /// change a document's page by `delta` (clamped)
    fn turn_page(&mut self, id: u32, delta: i32) {
        let total = self.running.get(&id).and_then(|r| r.doc.as_ref()).map(|d| d.page_count()).unwrap_or(0);
        if let Some(i) = self.state.input_mut(id) {
            let max = total.saturating_sub(1) as i32;
            i.page = (i.page as i32 + delta).clamp(0, max.max(0)) as u32;
        }
        self.last_advance.insert(id, Instant::now());
    }

    /// NDI output follows the settings (started/stopped/renamed)
    /// program + mix-minus back to every guest that has it on
    fn sync_guest_returns(&mut self) {
        use crate::guest_return::{return_id, ReturnConfig, ReturnFeed, VideoHub};
        let wanted: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind == InputKind::Guest && i.guest_return).map(|i| (i.id, i.source.clone())).collect();
        if wanted.is_empty() {
            self.guest_returns.clear();
            self.return_hub = None;
            return;
        }
        let (w, h) = (self.state.settings.width, self.state.settings.height);
        if self.return_hub.as_ref().is_some_and(|hub| (hub.width, hub.height) != (w, h)) {
            self.guest_returns.clear();
            self.return_hub = None;
        }
        if self.return_hub.is_none() {
            if self.return_error.is_some_and(|at| at.elapsed() < Duration::from_secs(10)) {
                return;
            }
            match VideoHub::start(w, h) {
                Ok(hub) => self.return_hub = Some(hub),
                Err(e) => {
                    self.return_error = Some(Instant::now());
                    self.toast(format!("Đường về cho khách: {e}"));
                    return;
                }
            }
        }
        let Some(hub) = self.return_hub.clone() else { return };
        self.guest_returns.retain(|id, _| wanted.iter().any(|(w, _)| w == id));
        for (id, stream) in wanted {
            if self.guest_returns.contains_key(&id) {
                continue;
            }
            match ReturnFeed::start(ReturnConfig::new(&return_id(&stream)), hub.clone(), self.engine.tap_minus(id)) {
                Ok(f) => {
                    self.guest_returns.insert(id, f);
                }
                Err(e) => {
                    self.return_error = Some(Instant::now());
                    self.toast(format!("Đường về cho khách: {e}"));
                    return;
                }
            }
        }
    }

    fn sync_ndi_output(&mut self) {
        let s = &self.state.settings;
        let key = format!("{}|{}x{}@{}", s.ndi_name, s.width, s.height, s.fps);
        if !s.ndi_output {
            self.ndi_out = None;
            self.ndi_out_error = None;
            return;
        }
        if self.ndi_out.is_some() && self.ndi_out_key == key {
            return;
        }
        if self.ndi_out.is_none() && self.ndi_out_error.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(5)) {
            return;
        }
        self.ndi_out = None;
        let name = if s.ndi_name.trim().is_empty() { "Haidangshow Program".to_string() } else { s.ndi_name.trim().to_string() };
        match NdiOutput::start(&name, self.engine.tap_master(), s.width, s.height, s.fps) {
            Ok(o) => {
                self.ndi_out = Some(o);
                self.ndi_out_key = key;
                self.ndi_out_error = None;
            }
            Err(e) => self.ndi_out_error = Some((e, Instant::now())),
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
            let changed = self.state.preview != Some(id);
            self.state.preview = Some(id);
            if changed {
                self.ptz_shot(id);
            }
        }
    }

    fn toggle_play(&mut self, id: u32) {
        if !self.playing.remove(&id) {
            self.playing.insert(id);
        }
    }

    fn finish_transition(&mut self) {
        self.stop_stinger();
        if let Some(t) = self.transition.take() {
            let old = self.state.program;
            self.state.program = if t.to == 0 { None } else { Some(t.to) };
            if t.to != 0 && t.from != 0 {
                self.state.preview = old;
            }
        }
        self.tbar = if self.tbar_flip { 1.0 } else { 0.0 };
    }

    /// CUT / AUTO from preview to program
    fn take(&mut self, kind: TransitionKind) {
        if self.transition.is_some() {
            return;
        }
        if self.live.locked {
            self.toast("Program đang khoá 🔒 — bấm ổ khoá dưới khung Program để mở");
            return;
        }
        let Some(to) = self.state.preview else { return };
        let from = self.state.program.unwrap_or(0);
        if kind == TransitionKind::Cut || (self.state.transition_ms == 0 && kind != TransitionKind::Stinger) || from == 0 {
            self.state.preview = self.state.program;
            self.state.program = Some(to);
            return;
        }
        let c = self.state.trans.dip_color;
        let mut opts = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 0.0];
        let mut kind = kind;
        let mut auto = Some((gpu::now_secs(), self.state.transition_ms as f32 / 1000.0));
        if kind == TransitionKind::Stinger {
            match self.start_stinger() {
                Ok(()) => {
                    opts[3] = self.state.trans.stinger_cut.clamp(0.05, 0.95);
                    // starts moving when the video's first picture is there
                    auto = None;
                }
                Err(e) => {
                    self.toast(format!("Stinger: {e} — dùng FADE"));
                    kind = TransitionKind::Fade;
                }
            }
        }
        self.transition = Some(TransitionState { from, to, kind, progress: 0.0, auto, opts });
    }

    /// start the stinger video over the program
    fn start_stinger(&mut self) -> Result<(), String> {
        let path = self.state.trans.stinger_path.clone();
        if path.trim().is_empty() {
            return Err("chưa chọn video".into());
        }
        let (w, h) = (self.state.settings.width.min(1920), self.state.settings.height.min(1920));
        let clip = crate::titlemedia::Clip::start(&path, false, w, h)?;
        self.shared.sources.lock().unwrap().insert(STINGER_ID, clip.source.clone());
        let secs = self.stinger_secs(&path);
        self.stinger = Some((clip, gpu::now_secs(), secs));
        Ok(())
    }

    /// length of the stinger video (asked once per file)
    fn stinger_secs(&mut self, path: &str) -> f32 {
        if let Some((p, s)) = &self.stinger_len {
            if p == path {
                return *s;
            }
        }
        let s = ffmpeg::media_duration(path).unwrap_or(1.5).clamp(0.2, 10.0);
        self.stinger_len = Some((path.to_string(), s));
        s
    }

    fn stop_stinger(&mut self) {
        if self.stinger.take().is_some() {
            self.shared.sources.lock().unwrap().remove(&STINGER_ID);
        }
    }

    fn stinger_options(&mut self, ui: &mut egui::Ui, w: f32) {
        let name = std::path::Path::new(&self.state.trans.stinger_path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "chưa chọn video".into());
        ui.horizontal(|ui| {
            #[cfg(target_os = "macos")]
            if ui.small_button("Chọn…").on_hover_text("Video có nền trong suốt: WebM (VP9) hoặc MOV (ProRes 4444)").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("Video", &["webm", "mov", "mp4", "mkv", "gif"]).pick_file() {
                    self.state.trans.stinger_path = f.to_string_lossy().to_string();
                }
            }
            ui.add(egui::Label::new(RichText::new(truncate(&name, 22)).small().color(if self.state.trans.stinger_path.is_empty() { WARN } else { TEXT })).truncate());
        });
        #[cfg(not(target_os = "macos"))]
        ui.add(egui::TextEdit::singleline(&mut self.state.trans.stinger_path).hint_text("đường dẫn video stinger").desired_width(w));
        ui.spacing_mut().slider_width = w - 90.0;
        let mut cut = self.state.trans.stinger_cut * 100.0;
        if ui.add(egui::Slider::new(&mut cut, 5.0..=95.0).suffix("% cắt").fixed_decimals(0)).on_hover_text("Lúc đổi hình, tính theo % độ dài video (thường lúc video che kín màn hình)").changed() {
            self.state.trans.stinger_cut = cut / 100.0;
        }
    }

    fn fade_to_black(&mut self) {
        if self.transition.is_some() {
            return;
        }
        if self.live.locked {
            self.toast("Program đang khoá 🔒");
            return;
        }
        match self.state.program {
            Some(p) => {
                self.ftb_return = Some(p);
                self.transition = Some(TransitionState { from: p, to: 0, kind: TransitionKind::Fade, progress: 0.0, auto: Some((gpu::now_secs(), self.state.transition_ms.max(300) as f32 / 1000.0)), opts: [0.0; 4] });
            }
            None => {
                if let Some(back) = self.ftb_return.take() {
                    self.transition = Some(TransitionState { from: 0, to: back, kind: TransitionKind::Fade, progress: 0.0, auto: Some((gpu::now_secs(), self.state.transition_ms.max(300) as f32 / 1000.0)), opts: [0.0; 4] });
                }
            }
        }
    }

    fn update_transition(&mut self) {
        // stinger: moves with its video, from the video's first picture
        if let (Some(t), Some((clip, started, secs))) = (self.transition.as_mut(), self.stinger.as_ref()) {
            if t.kind == TransitionKind::Stinger && t.auto.is_none() {
                let now = gpu::now_secs();
                if clip.source.frame_count() > 0 {
                    t.auto = Some((now, *secs));
                } else if now - started > 2.5 || clip.note().is_some() {
                    // the video does not start: plain cut, no video
                    t.auto = Some((now, 0.01));
                }
            }
        }
        if let Some(t) = self.transition.as_mut() {
            if let Some((start, duration)) = t.auto {
                t.progress = (((gpu::now_secs() - start) as f32) / duration.max(0.001)).clamp(0.0, 1.0);
                if t.progress >= 1.0 {
                    self.finish_transition();
                }
            }
        }
    }

    pub(super) fn on_tbar(&mut self, value: f32) {
        if self.live.locked {
            return;
        }
        if self.transition.as_ref().is_some_and(|t| t.auto.is_some()) {
            return;
        }
        self.tbar = value;
        // handle position → progress; after a finished pull the direction is reversed, so a
        // handle held at the end does nothing until it is pulled back
        let value = if self.tbar_flip { 1.0 - value } else { value };
        if value <= 0.001 {
            self.transition = None;
            return;
        }
        let Some(to) = self.state.preview else { return };
        let Some(from) = self.state.program else { return };
        let kind = match self.state.transition {
            TransitionKind::Cut | TransitionKind::Stinger => TransitionKind::Fade,
            k => k,
        };
        let c = self.state.trans.dip_color;
        self.transition = Some(TransitionState { from, to, kind, progress: value, auto: None, opts: [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 0.0] });
        if value >= 0.999 {
            self.tbar_flip = !self.tbar_flip;
            self.finish_transition();
        }
    }

    /// letting go of the handle next to an end finishes (or takes back) the pull: the last pixel
    /// of a mouse drag rarely lands exactly on the end, which left the picture at 99 %
    pub(super) fn tbar_release(&mut self) {
        let Some(t) = self.transition.as_ref().filter(|t| t.auto.is_none()) else { return };
        let end = if self.tbar_flip { 0.0 } else { 1.0 };
        if t.progress >= 0.97 {
            self.on_tbar(end);
        } else if t.progress <= 0.03 {
            self.on_tbar(1.0 - end);
        }
    }

    // ------------------------------------------------------------- recording

    fn toggle_rec(&mut self) {
        // the vertical copy follows REC when asked to
        if self.state.settings.vertical.with_rec && self.vertical_recording() == self.recording.is_some() && crate::vertical::strip_width(self.state.settings.width, self.state.settings.height).is_some() {
            self.toggle_vertical_rec();
        }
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
        let cfg = RecordConfig { path: folder.join(recorder::timestamped_name("REC")), width: s.width, height: s.height, fps: s.fps, video_bitrate_kbps: s.video_bitrate_kbps, vf: None };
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
            let cfg = RecordConfig { path: folder.join(recorder::timestamped_name(&format!("ISO_{clean}"))), width: source.width, height: source.height, fps, video_bitrate_kbps: 10_000, vf: None };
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
        let crops = self.state.inputs.iter().filter_map(|i| i.cropped().map(|c| (i.id, c))).collect();
        let scene_draw = self.scene_plan();
        let active = self.active_inputs(scene_draw.as_ref());
        // small pictures in the source list: 8 a second is plenty
        let thumb_fps = if self.state.settings.live_thumbnails { 8 } else { 0 };
        // the projector window is drawn with the interface: it keeps the full frame rate
        let ui_fps = if self.projector || self.state.settings.ui_fps >= self.state.settings.fps { 0 } else { self.state.settings.ui_fps };
        self.shared.ui_fps.store(ui_fps, Ordering::Relaxed);
        let mut plan = self.shared.plan.lock().unwrap();
        let record = plan.record.take();
        let ndi = self.ndi_out.as_ref().map(|o| o.slot.clone());
        let stream = self.golive.slot();
        let (mut overlays, zoom) = self.live_plan();
        if self.stinger.is_some() {
            overlays.push(STINGER_ID);
        }
        let blur_fill = self.state.inputs.iter().filter(|i| i.fit_blur || self.state.settings.fit_blur_all).map(|i| i.id).collect();
        let taps = self.return_hub.iter().map(|h| h.slot.clone()).chain(self.vertical_tap()).collect();
        *plan = Plan { program: self.state.program, transition: self.transition, pips, fx, width: self.state.settings.width, height: self.state.settings.height, fps: self.state.settings.fps, record, ndi, stream, overlays, zoom, scene: scene_draw, crops, active, thumb_fps, blur_fill, taps };
    }

    /// sources seen on an output or a monitor right now: these get every frame
    fn active_inputs(&self, scene: Option<&crate::layout::SceneDraw>) -> HashSet<u32> {
        let mut a: HashSet<u32> = self.state.program.into_iter().chain(self.state.preview).collect();
        if let Some(t) = &self.transition {
            a.extend([t.from, t.to]);
        }
        a.extend(self.state.active_pip_inputs());
        if let Some(sc) = scene {
            a.extend(sc.anim.from.people.iter().chain(sc.anim.to.people.iter()).map(|(id, _)| *id));
        }
        if self.dock == Dock::Fx {
            a.extend(self.fx_input);
        }
        if self.multiview {
            a.extend(self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| i.id));
        }
        a
    }

    fn update_audio(&mut self) {
        let mut pips = self.state.active_pip_inputs();
        pips.extend(self.scene_on_air());
        for input in &self.state.inputs {
            if let Some(ch) = self.engine.existing_channel(input.id) {
                ch.set_gain(input_gain(input, self.state.program, self.transition.as_ref(), &pips));
                let peak = ch.take_peak();
                let level = self.levels.entry(input.id).or_insert(0.0);
                *level = if peak > *level { peak } else { *level * 0.85 + peak * 0.15 };
            }
        }
        self.sync_buses();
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
        let (pressed, shift, space, cut, ftb, page, help) = ctx.input(|i| {
            // Alt + number runs a macro (below), not a source
            let n = if i.modifiers.alt || i.modifiers.command { None } else { keys.iter().position(|k| i.key_pressed(*k)) };
            // presentation clickers send arrows / page up-down
            let page = if i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::PageDown) || i.key_pressed(egui::Key::ArrowDown) {
                1
            } else if i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::PageUp) || i.key_pressed(egui::Key::ArrowUp) {
                -1
            } else {
                0
            };
            (n, i.modifiers.shift, i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::C), i.key_pressed(egui::Key::B), page, i.key_pressed(egui::Key::F1) || i.key_pressed(egui::Key::Questionmark))
        });
        if help {
            self.help_open = !self.help_open;
        }
        // Alt/Option + number: by the physical key (Option+2 types "™" on a Mac)
        let (macro_key, slate_key) = ctx.input(|i| {
            let m = i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } if modifiers.alt && !modifiers.command => keys.iter().position(|k| Some(*k) == *physical_key || *k == *key),
                _ => None,
            });
            (m, i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S))
        });
        if let Some(m) = macro_key {
            self.run_macro(m);
        }
        if slate_key {
            let on = !self.slate_on();
            self.set_slate(on);
            self.toast(if on { "Slate khẩn cấp: BẬT" } else { "Slate khẩn cấp: tắt" });
        }
        if !self.live.tools_open && ctx.input(|i| i.key_pressed(egui::Key::L) && !i.modifiers.command) {
            let all = crate::layout::SceneKind::ALL;
            let next = all[(all.iter().position(|k| *k == self.state.scene.kind).unwrap_or(0) + 1) % all.len()];
            self.set_scene(next);
        }
        if page != 0 && !(self.live.ink.tool == crate::overlay::Tool::Zoom) {
            self.page_on_air(page);
        }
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
        // instant replay: M marks, R plays the last mark
        if self.replay_input().is_some() && !self.live.tools_open {
            let (m, r) = ctx.input(|i| (i.key_pressed(egui::Key::M) && !i.modifiers.command, i.key_pressed(egui::Key::R) && !i.modifiers.command));
            if m {
                self.replay_mark();
                self.toast("Replay: đã đánh dấu");
            }
            if r {
                self.replay_remote(&crate::remote::Command { action: "replay".into(), params: [("op".to_string(), "play".to_string())].into_iter().collect() });
            }
        }
    }

    // ------------------------------------------------------------------ UI

    /// a monitor (title bar + picture); returns the picture's rectangle
    fn monitor(&self, ui: &mut egui::Ui, title: &str, color: Color32, texture: Option<egui::TextureId>, (aspect, uv): (f32, egui::Rect), label: &str) -> egui::Rect {
        let w = ui.available_width();
        let h = w * 9.0 / 16.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h + 22.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let bar = egui::Rect::from_min_size(rect.min, egui::vec2(w, 22.0));
        painter.rect_filled(bar, CornerRadius::same(2), color);
        let t = painter.text(bar.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(13.0), Color32::WHITE);
        let l = painter.text(bar.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, label, egui::FontId::proportional(12.0), Color32::WHITE);
        if color == PGM {
            self.program_status(ui, bar, t.max.x, l.min.x);
        }
        let screen = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 22.0), egui::vec2(w, h));
        painter.rect_filled(screen, 0.0, Color32::BLACK);
        let pic = fit(screen, aspect);
        if let Some(tex) = texture {
            painter.image(tex, pic, uv, Color32::WHITE);
        }
        painter.rect_stroke(screen, 0.0, Stroke::new(2.0_f32, color), StrokeKind::Inside);
        pic
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let logo = self
            .logo
            .get_or_insert_with(|| {
                let img = image::load_from_memory(include_bytes!("../assets/logo/icon-64.png")).map(|i| i.to_rgba8()).unwrap_or_else(|_| image::RgbaImage::new(1, 1));
                ui.ctx().load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img), egui::TextureOptions::LINEAR)
            })
            .id();
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((logo, egui::vec2(28.0, 28.0))));
            ui.label(RichText::new("HAIDANGSHOW").family(egui::FontFamily::Name("bold".into())).size(17.0).color(Color32::WHITE));
            ui.label(RichText::new("MIXER").size(13.0).color(ACCENT).strong());
            ui.separator();
            let add = ui.add(egui::Button::new(RichText::new("+  Thêm nguồn").color(Color32::WHITE).strong()).fill(ACCENT).min_size(egui::vec2(0.0, 26.0)));
            if add.on_hover_text("Camera, micro, video, PowerPoint/Excel/PDF, website, khách mời, NDI…").clicked() {
                if self.add_open {
                    self.add_open = false;
                } else {
                    let tab = self.add_tab;
                    self.open_add(tab);
                }
            }
            if ui.button("👤 Khách mời").on_hover_text("Mời khách bằng link / mã QR").clicked() {
                self.open_add(AddTab::Guest);
            }
            self.preset_menu(ui);
            if ui.button("?").on_hover_text("Phím tắt & hướng dẫn nhanh (F1)").clicked() {
                self.help_open = !self.help_open;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let now = time_of_day();
                ui.label(RichText::new(now).monospace().size(15.0).color(PVW));
                // ISO
                let iso_on = !self.iso.is_empty();
                let iso_text = match self.iso.values().next() {
                    Some(i) => format!("•  ISO {}", fmt_time(i.recorder.elapsed())),
                    None => "•  ISO".into(),
                };
                let iso_text = iso_text.trim_start_matches("•  ").to_string();
                if icons::pill(ui, Some(icons::Icon::Iso), &iso_text, icons::Pill::status(iso_on.then_some(PGM))).on_hover_text("Ghi riêng từng camera / khách mời (ISO)").clicked() {
                    if iso_on {
                        self.stop_iso()
                    } else {
                        self.start_iso()
                    }
                }
                self.live_button(ui);
                // REC + level
                let rec_on = self.recording.is_some();
                let rec_text = match &self.recording {
                    Some((r, _)) => format!("•  REC {}", fmt_time(r.elapsed())),
                    None => "•  REC".into(),
                };
                let rec_text = rec_text.trim_start_matches("•  ").to_string();
                if icons::pill(ui, Some(icons::Icon::Record), &rec_text, icons::Pill::status(rec_on.then_some(PGM))).on_hover_text("Ghi Program + tiếng tổng").clicked() {
                    self.toggle_rec();
                }
                self.slate_button(ui);
                level_bar(ui, self.master_level, 90.0);
                let out_label = match self.output_display() {
                    Some(d) => format!("Xuất: MH {}", d.number),
                    None => "Màn hình chiếu".to_string(),
                };
                if icons::pill(ui, Some(icons::Icon::Screen), &out_label, icons::Pill::status(self.projector.then_some(ACCENT))).on_hover_text("Bật/tắt xuất Program ra màn hình chiếu.\nChọn màn hình ở Cài đặt → Xuất hình (F = toàn màn hình, Esc = thoát)").clicked() {
                    self.projector = !self.projector;
                }
                let vcam = self.vcam_on();
                if icons::pill(ui, Some(icons::Icon::Person), "Camera ảo", icons::Pill::status(vcam.then_some(PVW))).on_hover_text("Dùng Program làm webcam cho Zoom, Teams, Meet (qua NDI + BlackHole)").clicked() {
                    self.vcam_open = !self.vcam_open;
                }
                if icons::pill(ui, Some(icons::Icon::Iso), "MultiView", icons::Pill::status(self.multiview.then_some(ACCENT))).on_hover_text("Cửa sổ MultiView: Preview, Program và mọi nguồn với viền tally đỏ/xanh.\nKéo sang màn hình thứ hai, F = toàn màn hình. Bấm 1 lần = Preview, bấm đúp = CUT").clicked() {
                    self.multiview = !self.multiview;
                }
                if let Some(o) = &self.ndi_out {
                    ui.label(RichText::new("● NDI").color(PVW).strong()).on_hover_text(format!("Đang phát Program qua NDI: \"{}\"", o.name));
                }
            });
        });
    }

    /// "Thêm nguồn" panel: one tab per kind of source
    fn add_window(&mut self, ctx: &egui::Context) {
        if !self.add_open {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new("Thêm nguồn").strong().size(15.0))
            .id(egui::Id::new("add-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .min_width(680.0)
            .max_width(680.0)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 60.0])
            .frame(egui::Frame::window(&ctx.style()).fill(PANEL).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(12))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for tab in AddTab::ALL {
                        let selected = self.add_tab == tab;
                        let b = egui::Button::new(RichText::new(tab.label()).color(if selected { Color32::WHITE } else { TEXT })).fill(if selected { ACCENT } else { PANEL2 }).min_size(egui::vec2(0.0, 28.0));
                        if ui.add(b).clicked() {
                            self.add_tab = tab;
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(540.0).show(ui, |ui| match self.add_tab {
                    AddTab::Camera => self.tab_camera(ui),
                    AddTab::Audio => self.tab_audio(ui),
                    AddTab::File => self.tab_file(ui),
                    AddTab::Present => self.tab_present(ui),
                    AddTab::Guest => self.tab_guest(ui),
                    AddTab::NdiScreen => self.tab_ndi_screen(ui),
                    AddTab::Other => self.tab_other(ui),
                });
            });
        if !open {
            self.add_open = false;
        }
    }

    fn section(ui: &mut egui::Ui, title: &str, hint: &str) {
        ui.add_space(4.0);
        ui.label(RichText::new(title).strong().color(Color32::WHITE));
        if !hint.is_empty() {
            ui.label(RichText::new(hint).small().color(MUTED));
        }
        ui.add_space(2.0);
    }

    /// one line "icon name … [+ Thêm]"; true when clicked
    fn add_row(ui: &mut egui::Ui, text: &str, added: bool) -> bool {
        let mut clicked = false;
        egui::Frame::new().fill(PANEL2).corner_radius(4).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if added { "+ Thêm lần nữa" } else { "+ Thêm" };
                    clicked = ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(if added { PANEL } else { ACCENT })).clicked();
                    if added {
                        ui.label(RichText::new("✔ đã có").small().color(PVW));
                    }
                });
            });
        });
        clicked
    }

    fn has_input(&self, kind: InputKind, source: &str) -> bool {
        self.state.inputs.iter().any(|i| i.kind == kind && i.source == source)
    }

    fn path_field(&mut self, ui: &mut egui::Ui, hint: &str) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.path_input).hint_text(hint).desired_width(ui.available_width() - 70.0));
            if ui.button("Thêm").clicked() && !self.path_input.trim().is_empty() {
                let p = self.path_input.trim().trim_matches('"').trim_matches('\'').to_string();
                self.add_file(p);
                self.path_input.clear();
            }
        });
    }

    #[cfg(target_os = "macos")]
    fn pick_files(&mut self, ui: &mut egui::Ui, label: &str, filter: &str, exts: &[&str]) {
        if ui.add(egui::Button::new(RichText::new(label).strong()).min_size(egui::vec2(0.0, 30.0))).clicked() {
            if let Some(files) = rfd::FileDialog::new().add_filter(filter, exts).pick_files() {
                for f in files {
                    self.add_file(f.to_string_lossy().to_string());
                }
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn pick_files(&mut self, ui: &mut egui::Ui, _label: &str, _filter: &str, _exts: &[&str]) {
        ui.label(RichText::new("Dán đường dẫn file vào ô bên dưới (hoặc kéo-thả file vào cửa sổ).").small().color(MUTED));
    }

    fn tab_camera(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            Self::section(ui, "Camera & card ghi hình", "Webcam, camera qua capture card (HDMI → USB), iPhone (Continuity Camera)…");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if ui.button("⟳ Tìm lại").on_hover_text("Cắm camera xong thì bấm để tìm lại").clicked() {
                    self.refresh_devices();
                }
            });
        });
        if self.devices.cameras.is_empty() {
            ui.label(RichText::new(if ffmpeg::ffmpeg_path().is_none() { "Chưa có FFmpeg nên chưa đọc được camera (xem Cài đặt)." } else { "Không thấy camera nào. Cắm camera rồi bấm ⟳ Tìm lại. Lần đầu macOS sẽ hỏi quyền Camera." }).color(WARN));
        }
        for d in self.devices.cameras.clone() {
            if Self::add_row(ui, &format!("📷  {}", d.name), self.has_input(InputKind::Camera, &d.id)) {
                self.add_input(d.name.clone(), InputKind::Camera, d.id.clone());
                self.toast(format!("Đã thêm camera {}", d.name));
            }
        }
    }

    fn tab_audio(&mut self, ui: &mut egui::Ui) {
        Self::section(ui, "Micro / sound card", "Micro không dây, mixer âm thanh, sound card USB… (luôn có tiếng, không theo hình)");
        if self.mics.is_empty() {
            ui.label(RichText::new("Không thấy micro nào.").color(WARN));
        }
        for m in self.mics.clone() {
            if Self::add_row(ui, &format!("🎤  {m}"), self.has_input(InputKind::Microphone, &m)) {
                self.add_input(m.clone(), InputKind::Microphone, m.clone());
                self.toast(format!("Đã thêm micro {m}"));
            }
        }
        ui.add_space(8.0);
        Self::section(ui, "Nhạc / âm thanh từ file", "MP3, WAV, M4A, AAC, FLAC, OGG — bấm ▶ trên ô nguồn để phát");
        self.pick_files(ui, "🎵  Chọn file nhạc…", "Âm thanh", &["mp3", "wav", "m4a", "aac", "flac", "ogg"]);
        self.path_field(ui, "Đường dẫn file nhạc");
    }

    fn tab_file(&mut self, ui: &mut egui::Ui) {
        Self::section(ui, "Video & ảnh", "Video MP4/MOV/MKV/WEBM (có tiếng, tự lặp), ảnh PNG/JPG");
        self.pick_files(ui, "🎬  Chọn video / ảnh…", "Video & ảnh", &["mp4", "mov", "m4v", "mkv", "webm", "avi", "png", "jpg", "jpeg", "webp", "bmp", "gif", "heic", "tif", "tiff"]);
        self.path_field(ui, "Đường dẫn file video / ảnh / tài liệu");
        ui.add_space(6.0);
        egui::Frame::new().fill(BG).corner_radius(6).inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("⬇  Kéo-thả file vào cửa sổ Mixer").strong());
                ui.label(RichText::new("Video, ảnh, nhạc, PowerPoint, Word, Excel, PDF đều được — app tự nhận loại file.").small().color(MUTED));
            });
        });
    }

    fn tab_present(&mut self, ui: &mut egui::Ui) {
        Self::section(ui, "Bài thuyết trình & tài liệu", "PowerPoint, Keynote, Word, Excel, PDF… hiện từng trang. Đổi trang: ◀ ▶ trên ô nguồn, phím ← → hoặc bút trình chiếu.");
        self.pick_files(
            ui,
            "📊  Chọn PowerPoint / Word / Excel / PDF…",
            "Tài liệu",
            &["pptx", "ppt", "key", "odp", "pps", "ppsx", "pdf", "docx", "doc", "rtf", "odt", "pages", "txt", "xlsx", "xls", "csv", "numbers", "ods"],
        );
        self.path_field(ui, "Đường dẫn file .pptx / .docx / .xlsx / .pdf");
        ui.label(RichText::new("Chuyển file bằng LibreOffice (miễn phí), hoặc Keynote/Pages/Numbers, hoặc Microsoft Office nếu máy có. PDF mở trực tiếp. Lần đầu mất vài giây, lần sau mở ngay (có bộ nhớ đệm).").small().color(MUTED));
        ui.add_space(10.0);
        Self::section(ui, "Website", "Trang web, Google Slides/Sheets đã chia sẻ, bảng điểm, dashboard Power BI công khai…");
        let browser = web::find_browser();
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.url_input).hint_text("vd: vnexpress.net hoặc https://…").desired_width(ui.available_width() - 120.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add_enabled(browser.is_some(), egui::Button::new(RichText::new("🌐 Thêm website").color(Color32::WHITE)).fill(ACCENT)).clicked() || enter) && !self.url_input.trim().is_empty() {
                let url = web::normalize_url(self.url_input.trim());
                let name = url.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("Website").to_string();
                self.add_input(name, InputKind::Web, url);
                self.url_input.clear();
                self.toast("Đã thêm website (đang mở trình duyệt nền…)");
            }
        });
        match browser {
            Some(b) => ui.label(RichText::new(format!("Dùng trình duyệt: {}", b.display())).small().color(MUTED)),
            None => ui.label(RichText::new("Cần Google Chrome, Microsoft Edge, Brave hoặc Chromium trên máy để hiện website.").color(WARN)),
        };
    }

    fn tab_guest(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.guest_name).hint_text("Tên khách (tuỳ chọn)").desired_width(180.0));
            if ui.add(egui::Button::new(RichText::new("+ Thêm khách mời").color(Color32::WHITE).strong()).fill(ACCENT).min_size(egui::vec2(0.0, 28.0))).clicked() {
                let n = self.state.inputs.iter().filter(|i| i.kind == InputKind::Guest).count() + 1;
                let name = if self.guest_name.trim().is_empty() { format!("Khách {n}") } else { self.guest_name.trim().to_string() };
                let id = guest::new_stream_id();
                self.add_input(name.clone(), InputKind::Guest, id);
                self.guest_name.clear();
                self.toast(format!("Đã tạo {name}: gửi link hoặc cho khách quét mã QR"));
            }
        });
        ui.label(RichText::new("Gửi link hoặc mã QR. Khách mở bằng trình duyệt trên điện thoại/máy tính (Chrome, Safari), cho phép camera + micro là lên hình — không cần cài app.").small().color(MUTED));
        ui.add_space(6.0);
        let guests: Vec<_> = self.state.inputs.iter().filter(|i| i.kind == InputKind::Guest).cloned().collect();
        if guests.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Chưa có khách mời nào").color(MUTED)));
        }
        let card_w = 325.0;
        let per_row = ((ui.available_width() + 8.0) / (card_w + 8.0)).floor().max(1.0) as usize;
        for row in guests.chunks(per_row) {
            ui.horizontal_top(|ui| {
                for g in row {
                    self.guest_card(ui, g, card_w);
                }
            });
        }
        ui.add_space(10.0);
        self.meeting_help(ui);
    }

    /// people from a Zoom / Teams / Meet meeting: per-person NDI, or the meeting window cropped
    fn meeting_help(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(8).inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("🎥 Đưa người từ phòng họp Zoom / Teams / Google Meet lên khung hình").strong());
            ui.label(RichText::new("App không đăng nhập vào Zoom thay bạn; máy này vẫn mở Zoom như bình thường, rồi lấy hình theo 1 trong 2 cách:").small().color(MUTED));
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                let col = (ui.available_width() - 12.0) / 2.0;
                ui.vertical(|ui| {
                    ui.set_width(col);
                    ui.label(RichText::new("① Mỗi người một nguồn NDI (đẹp nhất)").strong().color(PVW));
                    ui.label(RichText::new("Zoom Rooms: quản trị viên bật \"Allow NDI\" trong Zoom web portal (Room Management → Zoom Rooms → Account Settings → Meeting); phòng Zoom Room phải là host. Teams: quản trị viên bật NDI trong chính sách cuộc họp. Mỗi người thành một nguồn NDI riêng, có tiếng.").small().color(MUTED));
                    ui.label(RichText::new("Cần kiểm tra: tài khoản Zoom thường (không phải Zoom Rooms) có thể không có NDI — khi đó dùng cách ②.").small().color(WARN));
                    if ui.button("📡 Chọn nguồn NDI…").clicked() {
                        self.open_add(AddTab::NdiScreen);
                    }
                });
                ui.vertical(|ui| {
                    ui.set_width(col);
                    ui.label(RichText::new("② Quay cửa sổ cuộc họp + cắt từng người").strong().color(PVW));
                    ui.label(RichText::new("Để Zoom ở chế độ Gallery, ẩn khung tự xem. Thêm cửa sổ Zoom làm nguồn → chuột phải ô nguồn → ✂ Cắt khung, chọn ô người (lưới 2×2, 3×3…). Cần thêm người: ➕ Nhân bản rồi cắt ô khác.").small().color(MUTED));
                    if ui.button("🖵 Chọn cửa sổ Zoom…").clicked() {
                        self.open_add(AddTab::NdiScreen);
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new("Sau đó vào 🔲 PiP / Bố cục → tick các người này → chọn Cột khách hoặc Lưới khách để lên khung chuyên nghiệp (có tên dưới mỗi người).").small().color(MUTED));
        });
    }

    fn guest_card(&mut self, ui: &mut egui::Ui, input: &crate::state::Input, w: f32) {
        let id = input.id;
        let ret = input.guest_return.then(|| crate::guest_return::return_id(&input.source));
        let url = guest::invite_url_with_return(&input.source, &input.name, ret.as_deref());
        let ret_status = self.guest_returns.get(&id).map(|r| r.status());
        let status = self.running.get(&id).and_then(|r| r.status());
        let live = status.as_ref().is_some_and(|(_, c)| *c == PVW);
        egui::Frame::new().fill(PANEL2).stroke(Stroke::new(1.0_f32, if live { PVW } else { BORDER })).corner_radius(6).inner_margin(8).show(ui, |ui| {
            ui.set_width(w - 16.0);
            ui.horizontal_top(|ui| {
                self.qr(ui, &url, 112.0);
                ui.vertical(|ui| {
                    let mut name = input.name.clone();
                    if ui.add(egui::TextEdit::singleline(&mut name).desired_width(165.0).font(egui::TextStyle::Body)).on_hover_text("Đổi tên khách (link mới sẽ mang tên mới)").changed() {
                        if let Some(i) = self.state.input_mut(id) {
                            i.name = name;
                        }
                    }
                    let (text, color) = status.clone().unwrap_or_else(|| ("Đang chuẩn bị…".into(), WARN));
                    ui.label(RichText::new(if live { text } else { format!("● {}", text.trim_start_matches("● ")) }).color(color).small());
                    ui.label(RichText::new(truncate(&url, 34)).small().color(MUTED)).on_hover_text(&url);
                    let mut ret_on = input.guest_return;
                    if ui.checkbox(&mut ret_on, RichText::new("Khách nghe + xem chương trình").small()).on_hover_text("Gửi về cho khách hình Program và tiếng tổng TRỪ giọng của chính khách (mix-minus): khách nghe MC hỏi mà không vọng tiếng. Đổi công tắc thì link mời đổi: gửi lại link cho khách.").changed() {
                        if let Some(i) = self.state.input_mut(id) {
                            i.guest_return = ret_on;
                        }
                    }
                    if let Some(st) = &ret_status {
                        let c = match st {
                            crate::guest_return::ReturnStatus::Watching => PVW,
                            crate::guest_return::ReturnStatus::Error(_) => WARN,
                            _ => MUTED,
                        };
                        ui.label(RichText::new(st.label()).small().color(c));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Copy link").clicked() {
                            ui.ctx().copy_text(url.clone());
                            self.toast(format!("Đã copy link mời {}", input.name));
                        }
                        if ui.add(egui::Button::new("PVW").fill(if self.state.preview == Some(id) { PVW } else { PANEL })).on_hover_text("Đưa khách lên Preview").clicked() {
                            self.set_preview(id);
                        }
                        if ui.button("⟳").on_hover_text("Kết nối lại").clicked() {
                            self.stop_running(id);
                            self.toast(format!("Đang kết nối lại {}", input.name));
                        }
                        if ui.button("🗑").on_hover_text("Xoá khách mời").clicked() {
                            self.remove_input(id);
                        }
                    });
                });
            });
        });
    }

    /// QR code of `text`, `size` points wide (white quiet zone included)
    fn qr(&mut self, ui: &mut egui::Ui, text: &str, size: f32) {
        let (n, dark) = self
            .qr_cache
            .entry(text.to_string())
            .or_insert_with(|| match qrcode::QrCode::new(text.as_bytes()) {
                Ok(code) => (code.width(), code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect()),
                Err(_) => (0, vec![]),
            })
            .clone();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, Color32::WHITE);
        if n == 0 {
            return;
        }
        let quiet = 2.0;
        let m = size / (n as f32 + quiet * 2.0);
        for y in 0..n {
            for x in 0..n {
                if dark[y * n + x] {
                    let min = rect.min + egui::vec2((x as f32 + quiet) * m, (y as f32 + quiet) * m);
                    painter.rect_filled(egui::Rect::from_min_size(min, egui::vec2(m + 0.3, m + 0.3)), 0.0, Color32::BLACK);
                }
            }
        }
    }

    fn tab_ndi_screen(&mut self, ui: &mut egui::Ui) {
        Self::section(ui, "Toàn màn hình", "Quay cả màn hình (máy chiếu, màn hình phụ…)");
        if self.devices.screens.is_empty() {
            ui.label(RichText::new("Không thấy màn hình để quay (cần FFmpeg; lần đầu macOS hỏi quyền Ghi màn hình).").small().color(MUTED));
        }
        for d in self.devices.screens.clone() {
            if Self::add_row(ui, &format!("🖥  {}", d.name), self.has_input(InputKind::Screen, &d.id)) {
                self.add_input(d.name.clone(), InputKind::Screen, d.id.clone());
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            Self::section(ui, "Một cửa sổ", "Chỉ quay đúng 1 cửa sổ (PowerPoint, trình duyệt, Zoom…), cửa sổ khác che lên cũng không sao");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if ui.button("⟳ Làm mới").clicked() {
                    self.windows = crate::macos::list_windows();
                }
            });
        });
        if !cfg!(target_os = "macos") {
            ui.label(RichText::new("Quay cửa sổ có trên bản macOS.").small().color(MUTED));
        } else if self.windows.is_empty() {
            ui.label(RichText::new("Không thấy cửa sổ nào (mở app cần quay rồi bấm ⟳ Làm mới).").small().color(MUTED));
        }
        for w in self.windows.clone() {
            let spec = window::spec(&w);
            let already = self.state.inputs.iter().any(|i| i.kind == InputKind::Window && i.source.split('|').next() == spec.split('|').next());
            if Self::add_row(ui, &format!("💻  {}  ({}×{})", truncate(&w.label(), 48), w.width, w.height), already) {
                self.add_input(truncate(if w.title.is_empty() { &w.owner } else { &w.title }, 24), InputKind::Window, spec);
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            Self::section(ui, "NDI", "Nguồn NDI trong mạng LAN: máy chiếu PowerPoint qua NDI Scan Converter, OBS, vMix, camera NDI…");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                let scanning = self.ndi_scanning.load(Ordering::Relaxed);
                if ui.add_enabled(!scanning, egui::Button::new(if scanning { "Đang tìm…" } else { "🔍 Tìm nguồn NDI" })).clicked() {
                    self.ndi_scanning.store(true, Ordering::Relaxed);
                    let (found, scanning) = (self.ndi_found.clone(), self.ndi_scanning.clone());
                    std::thread::spawn(move || {
                        *found.lock().unwrap() = Some(ndi::find_sources(Duration::from_millis(2500)));
                        scanning.store(false, Ordering::Relaxed);
                    });
                }
            });
        });
        let found = self.ndi_found.lock().unwrap().clone();
        match found {
            None if !ndi::available() => {
                ui.label(RichText::new(ndi::MISSING).color(WARN));
            }
            None => {
                ui.label(RichText::new("Bấm \"Tìm nguồn NDI\" để quét mạng.").small().color(MUTED));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(WARN));
            }
            Some(Ok(list)) if list.is_empty() => {
                ui.label(RichText::new("Không thấy nguồn NDI nào (kiểm tra cùng mạng LAN / tường lửa).").small().color(MUTED));
            }
            Some(Ok(list)) => {
                for name in list {
                    if Self::add_row(ui, &format!("📡  {name}"), self.has_input(InputKind::Ndi, &name)) {
                        self.add_input(name.clone(), InputKind::Ndi, name.clone());
                    }
                }
            }
        }
        ui.add_space(8.0);
        self.stream_section(ui);
        ui.add_space(4.0);
        if ui.link("Phát Program ra NDI / chọn màn hình xuất → Cài đặt").clicked() {
            self.dock = Dock::Settings;
        }
    }

    /// Thêm nguồn → luồng mạng: SRT (chờ / gọi), RTSP, RTMP, HLS
    fn stream_section(&mut self, ui: &mut egui::Ui) {
        Self::section(ui, "Luồng mạng: SRT · RTSP · RTMP · HLS", "Camera IP / PTZ, điện thoại (Larix Broadcaster), OBS hoặc máy khác gửi hình qua mạng");
        let f = &mut self.stream_form;
        ui.horizontal(|ui| {
            for (on, label, tip) in [(true, "SRT: chờ máy gửi", "Máy này mở cổng, điện thoại / OBS / encoder gửi vào (dễ nhất)"), (false, "SRT: gọi tới máy gửi", "Máy gửi đang chờ (listener), máy này gọi tới")] {
                if ui.selectable_label(f.srt && f.listener == on, label).on_hover_text(tip).clicked() {
                    f.srt = true;
                    f.listener = on;
                }
            }
            if ui.selectable_label(!f.srt, "RTSP / RTMP / HLS / UDP").on_hover_text("Dán địa chỉ của camera IP / luồng").clicked() {
                f.srt = false;
            }
        });
        if f.srt {
            ui.horizontal(|ui| {
                if !f.listener {
                    ui.label("Máy gửi:");
                    ui.add(egui::TextEdit::singleline(&mut f.host).hint_text("192.168.1.20").desired_width(130.0));
                }
                ui.label("Cổng:");
                ui.add(egui::DragValue::new(&mut f.port).range(1024..=65535));
                ui.label("Độ trễ:");
                ui.add(egui::DragValue::new(&mut f.latency).range(20..=4000).suffix(" ms")).on_hover_text("Mạng yếu / 4G: tăng lên 300–1000 ms");
                ui.label("Mật khẩu:");
                ui.add(egui::TextEdit::singleline(&mut f.pass).hint_text("không bắt buộc, 10–79 ký tự").password(true).desired_width(150.0));
            });
            if f.listener {
                let ip = crate::remote::local_ip();
                let send = format!("srt://{ip}:{}{}", f.port, if f.pass.is_empty() { String::new() } else { format!("?passphrase={}", f.pass.replace('&', "%26")) });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Trên máy gửi (Larix / OBS / encoder) nhập:").small().color(MUTED));
                    ui.label(RichText::new(&send).monospace().small().color(PVW));
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(send.clone());
                    }
                });
            }
        } else {
            ui.add(egui::TextEdit::singleline(&mut f.url).hint_text("rtsp://admin:matkhau@192.168.1.64:554/Streaming/Channels/101  ·  https://…/index.m3u8").desired_width(ui.available_width()));
        }
        let url = if f.srt {
            let pass = f.pass.trim();
            crate::netstream::SrtUrl { listener: f.listener, host: if f.listener { "0.0.0.0".into() } else { f.host.trim().into() }, port: f.port, passphrase: (!pass.is_empty()).then(|| pass.to_string()), latency_ms: f.latency, stream_id: None }.to_url()
        } else {
            f.url.trim().to_string()
        };
        let problem = if f.srt {
            if !f.listener && f.host.trim().is_empty() {
                Some("Nhập địa chỉ máy gửi")
            } else if !f.pass.is_empty() && !(10..=79).contains(&f.pass.chars().count()) {
                Some("Mật khẩu SRT phải dài 10–79 ký tự")
            } else {
                None
            }
        } else if crate::netstream::protocol(&url).is_none() {
            Some("Địa chỉ phải bắt đầu bằng rtsp://, rtmp://, srt://, udp://, http(s)://")
        } else {
            None
        };
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.stream_form.name).hint_text("Tên nguồn (vd. Camera sân khấu)").desired_width(220.0));
            if ui.add_enabled(problem.is_none(), egui::Button::new(RichText::new("+ Thêm luồng").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                let name = if self.stream_form.name.trim().is_empty() {
                    crate::netstream::SrtUrl::parse(&url).map(|u| u.describe()).unwrap_or_else(|| format!("{} {}", crate::netstream::protocol(&url).unwrap_or(""), self.state.inputs.len() + 1))
                } else {
                    self.stream_form.name.trim().to_string()
                };
                self.add_input(name, InputKind::Stream, url.clone());
                self.stream_form.name.clear();
            }
            if let Some(p) = problem {
                ui.label(RichText::new(p).small().color(WARN));
            }
        });
    }

    fn tab_other(&mut self, ui: &mut egui::Ui) {
        Self::section(ui, "Hình mẫu", "Dùng để thử hệ thống, căn máy chiếu, hoặc làm nền");
        for (label, pattern, text) in [("Test", "testsrc2", "🌈  Hình test chuyển động"), ("Color bars", "smptehdbars", "📊  Sọc màu (color bars)"), ("Nền đen", "color", "⬛  Nền đen")] {
            if Self::add_row(ui, text, self.has_input(InputKind::TestPattern, pattern)) {
                self.add_input(label.to_string(), InputKind::TestPattern, pattern.to_string());
            }
        }
    }

    fn add_file(&mut self, path: String) {
        let ext = std::path::Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let name = crate::files::display_name(std::path::Path::new(&path));
        let kind = match ext.as_str() {
            _ if document::is_document(&path) => InputKind::Document,
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "heic" | "heif" | "tif" | "tiff" | "avif" => InputKind::Image,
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
        let w = ui.available_width();
        // button heights grow with the free height (the column is as tall as the monitors)
        let k = (ui.available_height() / 400.0).clamp(0.8, 1.6);
        let gap = 5.0 * k;
        ui.spacing_mut().item_spacing = egui::vec2(4.0, gap);
        let big = |text: String, size: f32| egui::Button::new(RichText::new(text).size(size).strong().color(Color32::WHITE)).corner_radius(8);
        if ui.add_sized([w, 40.0 * k], big("CUT".into(), 16.0).fill(PANEL2).stroke(Stroke::new(1.0_f32, BORDER))).on_hover_text("Cắt thẳng (C)").clicked() {
            self.take(TransitionKind::Cut);
        }
        let running = self.transition.is_some();
        if ui.add_sized([w, 54.0 * k], big(format!("AUTO · {}", self.state.transition.label()), 17.0).fill(if running { PGM } else { ACCENT })).on_hover_text("Chuyển cảnh (Space / Enter)").clicked() {
            self.take(self.state.transition);
        }
        // kinds: 3 per row, same width
        let kinds: Vec<TransitionKind> = TransitionKind::ALL.iter().skip(1).copied().collect();
        let bw = (w - 8.0) / 3.0;
        for row in kinds.chunks(3) {
            ui.horizontal(|ui| {
                for kind in row {
                    let on = self.state.transition == *kind;
                    let text = if *kind == TransitionKind::Stinger { "STING" } else { kind.label() };
                    let b = egui::Button::new(RichText::new(text).size(11.5).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT } else { PANEL2 }).corner_radius(6);
                    let tip = match kind {
                        TransitionKind::Dip => "Mờ qua một màu (mặc định đen)",
                        TransitionKind::Iris => "Hình mới mở ra từ giữa theo vòng tròn",
                        TransitionKind::Cube => "Hình cũ gập sang trái, hình mới xoay vào",
                        TransitionKind::Stinger => "Video có nền trong suốt chạy qua, cắt cảnh ở giữa video",
                        _ => "",
                    };
                    let r = ui.add_sized([bw, 26.0 * k], b);
                    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
                    if r.clicked() {
                        self.state.transition = *kind;
                    }
                }
            });
        }
        // options of DIP / STINGER
        match self.state.transition {
            TransitionKind::Dip => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Màu").small().color(MUTED));
                    ui.color_edit_button_srgb(&mut self.state.trans.dip_color);
                    for (c, name) in [([0u8, 0, 0], "Đen"), ([255, 255, 255], "Trắng"), ([0xF3, 0x70, 0x21], "Cam")] {
                        if ui.small_button(name).clicked() {
                            self.state.trans.dip_color = c;
                        }
                    }
                });
            }
            TransitionKind::Stinger => self.stinger_options(ui, w),
            _ => {}
        }
        // duration: presets + fine slider
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let pw = (w - 9.0) / 4.0;
            for ms in [300u32, 500, 1000, 2000] {
                let on = self.state.transition_ms == ms;
                let b = egui::Button::new(RichText::new(format!("{}s", ms as f32 / 1000.0)).size(12.0).color(if on { Color32::WHITE } else { TEXT })).fill(if on { ACCENT.gamma_multiply(0.7) } else { BG }).corner_radius(5);
                if ui.add_sized([pw, 22.0 * k], b).on_hover_text("Thời gian chuyển cảnh").clicked() {
                    self.state.transition_ms = ms;
                }
            }
        });
        ui.spacing_mut().slider_width = w - 74.0;
        ui.add(egui::Slider::new(&mut self.state.transition_ms, 0..=3000).suffix(" ms")).on_hover_text("Thời gian chuyển cảnh");
        if ui.add_sized([w, 34.0 * k], big("FTB".into(), 14.0).fill(if self.state.program.is_none() { PGM } else { PANEL2 }).stroke(Stroke::new(1.0_f32, BORDER))).on_hover_text("Fade to black (B)").clicked() {
            self.fade_to_black();
        }
        // T-bar: a wide handle, drag left/right
        ui.label(RichText::new("T-BAR").small().color(MUTED));
        let v = match &self.transition {
            Some(t) if t.auto.is_some() => if self.tbar_flip { 1.0 - t.progress } else { t.progress },
            _ => self.tbar,
        };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0 * k), Sense::click_and_drag());
        if resp.dragged() || resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let nv = ((p.x - rect.left() - 12.0) / (rect.width() - 24.0)).clamp(0.0, 1.0);
                self.on_tbar(nv);
            }
        }
        if resp.drag_stopped() {
            self.tbar_release();
        }
        let p = ui.painter();
        p.rect_filled(rect, 8.0, BG);
        p.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        let x = rect.left() + 12.0 + v * (rect.width() - 24.0);
        p.rect_filled(egui::Rect::from_min_max(rect.left_top() + egui::vec2(2.0, 2.0), egui::pos2(x, rect.bottom() - 2.0)), 6.0, ACCENT.gamma_multiply(0.45));
        p.rect_filled(egui::Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(22.0, rect.height() - 2.0)), 5.0, if resp.dragged() { ACCENT } else { Color32::from_gray(225) });
        resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal).on_hover_text("Kéo để chuyển cảnh bằng tay");
        // PiP slots, equal widths
        ui.label(RichText::new("PiP (hình trong hình)").small().color(MUTED));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let pw = (w - 12.0) / PIP_SLOTS as f32;
            for slot in 0..PIP_SLOTS {
                let on = self.state.pips[slot].as_ref().is_some_and(|p| p.enabled);
                let set = self.state.pips[slot].is_some();
                let b = egui::Button::new(RichText::new(format!("{}", slot + 1)).size(14.0).strong().color(if on || set { Color32::WHITE } else { MUTED })).fill(if on { PGM } else if set { PANEL2 } else { BG }).corner_radius(6);
                if ui.add_sized([pw, 30.0 * k], b).on_hover_text("Bật/tắt PiP (gán nguồn ở ô nguồn: nút 1-4)").clicked() {
                    if let Some(p) = self.state.pips[slot].as_mut() {
                        p.enabled = !p.enabled;
                    }
                }
            }
        });
    }

    /// right-click menu of a source tile
    fn tile_menu(&mut self, ui: &mut egui::Ui, input: &crate::state::Input) {
        let id = input.id;
        ui.set_min_width(220.0);
        ui.label(RichText::new(format!("{} · {}", input.name, input.kind.label())).strong());
        ui.separator();
        // rename
        let editing = self.rename.as_ref().is_some_and(|(i, _)| *i == id);
        if editing {
            let mut done = false;
            if let Some((_, text)) = self.rename.as_mut() {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(150.0));
                    r.request_focus();
                    done = ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                });
            }
            if done {
                if let Some((_, text)) = self.rename.take() {
                    if let Some(i) = self.state.input_mut(id) {
                        if !text.trim().is_empty() {
                            i.name = text.trim().to_string();
                        }
                    }
                }
                ui.close_menu();
            }
        } else if ui.button("✏  Đổi tên").clicked() {
            self.rename = Some((id, input.name.clone()));
        }
        if input.kind.has_picture() {
            if ui.button("👁  Đưa lên Preview").clicked() {
                self.set_preview(id);
                ui.close_menu();
            }
            if ui.button("🔴  Lên sóng ngay (CUT)").clicked() {
                self.set_preview(id);
                self.take(TransitionKind::Cut);
                ui.close_menu();
            }
            if ui.button("🎨  FX / tách nền / màu…").clicked() {
                self.fx_input = Some(id);
                self.dock = Dock::Fx;
                ui.close_menu();
            }
            self.crop_menu(ui, id);
            let mut blur = input.fit_blur;
            if ui.checkbox(&mut blur, "Fit + Blur (lấp hai bên bằng hình mờ)").on_hover_text("Khi hình không phủ kín khung (ví dụ video dọc trên khung ngang)").changed() {
                if let Some(i) = self.state.input_mut(id) {
                    i.fit_blur = blur;
                }
            }
            self.ptz_shot_menu(ui, id, input.ptz_shot);
            self.backup_menu(ui, id);
            ui.menu_button("🔲  Hình trong hình (PiP)", |ui| {
                for slot in 0..PIP_SLOTS {
                    let on = self.state.pips[slot].as_ref().is_some_and(|p| p.input_id == id && p.enabled);
                    if ui.selectable_label(on, format!("PiP {}", slot + 1)).clicked() {
                        self.state.toggle_pip_slot(slot, id);
                    }
                }
            });
        }
        match input.kind {
            InputKind::Document => {
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("⏮ Trang đầu").clicked() {
                        self.turn_page(id, -100_000);
                    }
                    if ui.button("Trang cuối ⏭").clicked() {
                        self.turn_page(id, 100_000);
                    }
                });
                ui.menu_button(format!("⏱  Tự chuyển trang: {}", if input.auto_advance_s == 0 { "tắt".to_string() } else { format!("{} giây", input.auto_advance_s) }), |ui| {
                    for s in [0, 5, 10, 15, 20, 30, 60] {
                        let label = if s == 0 { "Tắt".to_string() } else { format!("Mỗi {s} giây (khi lên sóng)") };
                        if ui.selectable_label(input.auto_advance_s == s, label).clicked() {
                            if let Some(i) = self.state.input_mut(id) {
                                i.auto_advance_s = s;
                            }
                            ui.close_menu();
                        }
                    }
                });
                ui.label(RichText::new(truncate(&input.source, 40)).small().color(MUTED)).on_hover_text(&input.source);
            }
            InputKind::Web => {
                ui.separator();
                let editing = self.url_edit.as_ref().is_some_and(|(i, _)| *i == id);
                if !editing {
                    self.url_edit = Some((id, input.source.clone()));
                }
                let mut go = false;
                if let Some((_, text)) = self.url_edit.as_mut() {
                    ui.label(RichText::new("Địa chỉ trang:").small().color(MUTED));
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(text).desired_width(190.0));
                        go = ui.button("Mở").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    });
                }
                if go {
                    if let Some((_, text)) = self.url_edit.take() {
                        let url = web::normalize_url(text.trim());
                        if let Some(page) = self.running.get(&id).and_then(|r| r.web.as_ref()) {
                            page.navigate(&url);
                        }
                        if let Some(i) = self.state.input_mut(id) {
                            i.source = url;
                        }
                    }
                    ui.close_menu();
                }
            }
            InputKind::Guest => {
                if ui.button("👤  Mã QR & link mời").clicked() {
                    self.open_add(AddTab::Guest);
                    ui.close_menu();
                }
                if ui.button("⟳  Kết nối lại").clicked() {
                    self.stop_running(id);
                    ui.close_menu();
                }
            }
            InputKind::Window | InputKind::Ndi | InputKind::Stream | InputKind::Camera | InputKind::Screen if ui.button("⟳  Mở lại nguồn").clicked() => {
                self.stop_running(id);
                ui.close_menu();
            }
            _ => {}
        }
        ui.separator();
        if ui.button(RichText::new("🗑  Xoá nguồn").color(PGM)).clicked() {
            self.remove_input(id);
            ui.close_menu();
        }
    }

    fn dock_panel(&mut self, ui: &mut egui::Ui) {
        match self.dock {
            Dock::None => {}
            Dock::Live => self.live_dock(ui),
            Dock::Remote => self.remote_dock(ui),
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
                ui.add_space(8.0);
                icons::group(ui, "BẢN DỌC 9:16 SONG SONG", |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(620.0);
                        self.vertical_panel(ui);
                    });
                });
            }
            Dock::Pip => self.pip_dock(ui),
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
                        ui.checkbox(&mut fx.person.enabled, RichText::new("Tách nền AI (không cần phông xanh)").strong())
                            .on_hover_text("Nhận diện người bằng Apple Vision và xoá nền phía sau. Hợp với camera quay 1–2 người, nền không cần màu đặc biệt.");
                        if fx.person.enabled {
                            if !crate::matte::available() {
                                ui.label(RichText::new("Cần macOS 12 trở lên").small().color(WARN));
                            }
                            ui.horizontal(|ui| {
                                ui.label("Chất lượng:");
                                for (q, name, tip) in [(0u8, "Nhanh", "Nhẹ máy, viền thô hơn"), (1, "Cân bằng", "Khuyên dùng"), (2, "Đẹp nhất", "Viền tóc mịn, tốn CPU/GPU, có thể trễ")] {
                                    ui.selectable_value(&mut fx.person.quality, q, name).on_hover_text(tip);
                                }
                            });
                            ui.add(egui::Slider::new(&mut fx.person.cutoff, 0.05..=0.9).text("Ngưỡng cắt"));
                            ui.add(egui::Slider::new(&mut fx.person.softness, 0.0..=0.6).text("Mềm viền"));
                            ui.label(RichText::new("Có thể bật cùng chroma key và chỉnh màu.").small().color(MUTED));
                        }
                        ui.add_space(6.0);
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
            Dock::Overlay => self.overlay_dock(ui),
            Dock::Replay => self.replay_dock(ui),
            Dock::Ptz => self.ptz_dock(ui),
            Dock::Show => self.show_dock(ui),
            Dock::Settings => {
                let s = &mut self.state.settings;
                ui.horizontal(|ui| {
                    ui.label("Khung hình Program:");
                    for (w, h, name, tip) in [
                        (1280, 720, "720p", "16:9 ngang, nhẹ máy"),
                        (1920, 1080, "1080p", "16:9 ngang — YouTube, Facebook, máy chiếu"),
                        (3840, 2160, "4K", "16:9 ngang 3840×2160 — cần máy mạnh"),
                        (1080, 1920, "Dọc 9:16", "1080×1920 — TikTok, Reels, Shorts"),
                        (720, 1280, "Dọc 720", "720×1280 — dọc, nhẹ máy"),
                        (1080, 1080, "Vuông 1:1", "1080×1080 — bài đăng vuông"),
                    ] {
                        if ui.selectable_label(s.width == w && s.height == h, name).on_hover_text(tip).clicked() {
                            s.width = w;
                            s.height = h;
                        }
                    }
                    ui.menu_button("Tự nhập…", |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut s.width).range(320..=7680).speed(8).suffix(" ngang"));
                            ui.label("×");
                            ui.add(egui::DragValue::new(&mut s.height).range(240..=4320).speed(8).suffix(" cao"));
                        });
                        s.width &= !1;
                        s.height &= !1;
                        ui.label(RichText::new("Số chẵn; tối đa 7680×4320").small().color(MUTED));
                    });
                    ui.separator();
                    ui.checkbox(&mut s.fit_blur_all, "Fit + Blur").on_hover_text("Khoảng trống hai bên hình (camera ngang trên khung dọc, video dọc trên khung ngang) được lấp bằng chính hình đó phóng to và làm mờ. Bật riêng từng nguồn ở menu chuột phải ô nguồn.");
                    ui.separator();
                    ui.label("FPS:");
                    for f in [25, 30, 50, 60] {
                        ui.selectable_value(&mut s.fps, f, f.to_string());
                    }
                    ui.separator();
                    ui.checkbox(&mut s.live_thumbnails, "Hình thu nhỏ trực tiếp").on_hover_text("Ô nguồn không lên sóng chỉ cập nhật 8 hình/giây để nhẹ máy");
                    ui.separator();
                    ui.label("Giao diện:").on_hover_text("Số lần vẽ lại cửa sổ điều khiển mỗi giây. Hình xuất (REC, LIVE, máy chiếu) luôn giữ đủ FPS ở trên.");
                    for (v, l) in [(15, "15"), (30, "30"), (60, "60")] {
                        ui.selectable_value(&mut s.ui_fps, v, l);
                    }
                    ui.separator();
                    ui.label("Cỡ chữ giao diện:");
                    for (v, l) in [(0.9, "Nhỏ"), (1.0, "Vừa"), (1.15, "Lớn"), (1.3, "Rất lớn")] {
                        if ui.selectable_label((s.ui_scale - v).abs() < 0.01, l).clicked() {
                            s.ui_scale = v;
                        }
                    }
                });
                ui.separator();
                self.output_settings(ui);
                match ffmpeg::ffmpeg_path() {
                    Some(p) => ui.label(RichText::new(format!("FFmpeg: {}", p.display())).small().color(MUTED)),
                    None => ui.label(RichText::new("Chưa có FFmpeg. Cài bằng Terminal: brew install ffmpeg  (hoặc mở bản Haidangshow cũ một lần để nó tải FFmpeg).").color(Color32::from_rgb(0xf5, 0xa6, 0x23))),
                };
                let st = *self.shared.stats.lock().unwrap();
                ui.label(RichText::new(format!("GPU: {:.1} ms/khung · {:.0} lần tải ảnh/giây · âm thanh ra loa: {}", st.frame_ms, st.uploads_per_sec, if self.engine.has_output() { "có" } else { "không" })).small().color(MUTED));
            }
        }
    }

    // ------------------------------------------------------------- presets

    /// folder for presets when no file dialog is available
    fn preset_folder() -> PathBuf {
        directories::UserDirs::new().and_then(|d| d.document_dir().map(|p| p.join("Haidangshow").join("Preset"))).unwrap_or_else(|| std::env::temp_dir().join("Haidangshow-Preset"))
    }

    fn preset_menu(&mut self, ui: &mut egui::Ui) {
        let current = self.preset_path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().to_string());
        let label = match &current {
            Some(n) => format!("📁 {}", truncate(n, 18)),
            None => "📁 Preset".into(),
        };
        ui.menu_button(label, |ui| {
            ui.set_min_width(260.0);
            ui.label(RichText::new("Toàn bộ thiết lập chương trình trong 1 file .hds: nguồn, đồ hoạ, bố cục, PiP, âm thanh, khung hình").small().color(MUTED));
            ui.separator();
            if let Some(p) = self.preset_path.clone() {
                if ui.button(format!("💾  Lưu ({})", current.clone().unwrap_or_default())).clicked() {
                    self.save_preset(p);
                    ui.close_menu();
                }
            }
            if ui.button("💾  Lưu thành preset mới…").clicked() {
                ui.close_menu();
                let name = recorder::timestamped_name("Preset").replace("Haidangshow_", "").replace(".mp4", ".hds");
                #[cfg(target_os = "macos")]
                let path = rfd::FileDialog::new().add_filter("Preset Haidangshow", &["hds"]).set_file_name(&name).set_directory(Self::preset_folder()).save_file();
                #[cfg(not(target_os = "macos"))]
                let path = Some(Self::preset_folder().join(&name));
                if let Some(p) = path {
                    let p = if p.extension().is_none() { p.with_extension("hds") } else { p };
                    self.save_preset(p);
                }
            }
            if ui.button("📂  Mở preset…").clicked() {
                ui.close_menu();
                #[cfg(target_os = "macos")]
                let path = rfd::FileDialog::new().add_filter("Preset Haidangshow", &["hds", "json"]).set_directory(Self::preset_folder()).pick_file();
                #[cfg(not(target_os = "macos"))]
                let path = std::fs::read_dir(Self::preset_folder()).ok().and_then(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hds")).max());
                if let Some(p) = path {
                    self.open_preset(p);
                }
            }
            if !self.state.settings.recent_presets.is_empty() {
                ui.separator();
                ui.label(RichText::new("GẦN ĐÂY").small().color(MUTED));
                for p in self.state.settings.recent_presets.clone() {
                    let path = PathBuf::from(&p);
                    let name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or(p.clone());
                    let exists = path.is_file();
                    let r = ui.add_enabled(exists, egui::Button::new(format!("   {}", truncate(&name, 34)))).on_hover_text(&p).on_disabled_hover_text("File đã bị xoá / đổi chỗ");
                    if r.clicked() {
                        self.open_preset(path);
                        ui.close_menu();
                    }
                }
            }
        });
    }

    fn save_preset(&mut self, path: PathBuf) {
        let preset = self.state.to_preset();
        let result = path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| serde_json::to_vec_pretty(&preset).map_err(std::io::Error::other)).and_then(|bytes| std::fs::write(&path, bytes));
        match result {
            Ok(()) => {
                self.state.remember_preset(&path.to_string_lossy());
                self.toast(format!("Đã lưu preset: {}", path.display()));
                self.preset_path = Some(path);
            }
            Err(e) => self.toast(format!("Không lưu được preset: {e}")),
        }
    }

    fn open_preset(&mut self, path: PathBuf) {
        if self.recording.is_some() || self.golive.wanted() {
            self.toast("Đang ghi / LIVE: dừng trước khi mở preset khác");
            return;
        }
        let Some(preset) = MixerState::load(&path) else {
            self.toast(format!("Không đọc được preset {}", path.display()));
            return;
        };
        self.stop_stinger();
        self.transition = None;
        self.playing.clear();
        self.state.apply_preset(preset);
        self.refresh_data_after_preset();
        self.state.remember_preset(&path.to_string_lossy());
        self.toast(format!("Đã mở preset: {}", path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        self.preset_path = Some(path);
    }

    /// the display chosen for the projector output, if connected
    fn output_display(&self) -> Option<&Display> {
        let n = self.state.settings.output_display?;
        self.displays.iter().find(|d| d.number as u32 == n)
    }

    /// Settings → Xuất hình: projector display, NDI output
    fn output_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("XUẤT HÌNH").strong().color(Color32::WHITE));
            if ui.button("⟳ Nhận diện lại màn hình").on_hover_text("Cắm máy chiếu / màn hình phụ xong thì bấm").clicked() {
                self.displays = output::displays();
                self.toast(format!("Tìm thấy {} màn hình", self.displays.len().max(1)));
            }
            if !self.displays.is_empty() && ui.button("🔢 Hiện số trên từng màn hình").clicked() {
                self.identify_until = Some(Instant::now() + Duration::from_secs(4));
            }
        });
        ui.horizontal_top(|ui| {
            self.display_map(ui);
            ui.vertical(|ui| {
                let current = self.state.settings.output_display;
                if ui.add(egui::Button::new("💻  Cửa sổ thường (tự kéo)").selected(current.is_none())).on_hover_text("Cửa sổ Program có khung, kéo sang màn hình nào cũng được; F = toàn màn hình").clicked() {
                    self.state.settings.output_display = None;
                }
                let state = if self.projector { ("● Đang xuất Program", PVW) } else { ("○ Chưa xuất", MUTED) };
                ui.label(RichText::new(state.0).color(state.1));
                if ui.button(if self.projector { "⏹ Tắt màn hình chiếu" } else { "⏏ Bật màn hình chiếu" }).clicked() {
                    self.projector = !self.projector;
                }
                if let Some(n) = current {
                    if self.output_display().is_none() {
                        ui.label(RichText::new(format!("⚠ Màn hình {n} chưa cắm:\nđang dùng cửa sổ thường")).color(WARN));
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            let s = &mut self.state.settings;
            ui.checkbox(&mut s.ndi_output, "Phát Program qua NDI").on_hover_text("Máy khác trong mạng LAN nhận hình + tiếng Program (OBS, vMix, NDI Monitor…)");
            ui.label("Tên:");
            ui.add(egui::TextEdit::singleline(&mut s.ndi_name).desired_width(180.0));
            if let Some(o) = &self.ndi_out {
                ui.label(RichText::new(format!("● Đang phát \"{}\"", o.name)).color(PVW));
            } else if let Some((e, _)) = &self.ndi_out_error {
                ui.label(RichText::new(e).color(WARN));
            } else if !ndi::available() {
                ui.label(RichText::new(ndi::MISSING).small().color(MUTED));
            }
        });
    }

    /// help window: shortcuts and quick start
    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.help_open;
        egui::Window::new("Phím tắt & hướng dẫn nhanh").open(&mut open).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
                for (k, v) in [
                    ("1 – 9", "Chọn nguồn vào Preview"),
                    ("Shift + 1 – 9", "Cắt thẳng nguồn lên Program"),
                    ("Space / Enter", "Chuyển cảnh (AUTO)"),
                    ("C", "Cắt (CUT)"),
                    ("B", "Fade đen / hiện lại"),
                    ("← → / PgUp PgDn", "Đổi trang tài liệu đang lên sóng (bút trình chiếu)"),
                    ("L", "Đổi bố cục kế tiếp (khi thanh bút ✏ đang đóng)"),
                    ("M / R", "Replay: đánh dấu / phát lại lần đánh dấu cuối"),
                    ("Alt (⌥) + 1 – 9", "Chạy macro 1 – 9 (tab Tương tác › Macro)"),
                    ("Cmd/Ctrl + Shift + S", "Bật / tắt slate khẩn cấp"),
                    ("T-bar", "Kéo hết cỡ là xong; lần sau kéo ngược lại để chuyển tiếp"),
                    ("Nhấp đúp ô nguồn", "Lên sóng ngay"),
                    ("Chuột phải ô nguồn", "Đổi tên, FX, PiP, tự chuyển trang, xoá…"),
                    ("Kéo-thả file", "Thêm video, ảnh, nhạc, PowerPoint, Excel, PDF"),
                    ("F (cửa sổ chiếu)", "Bật/tắt toàn màn hình"),
                    ("F1 / ?", "Mở bảng này"),
                ] {
                    ui.label(RichText::new(k).strong().monospace());
                    ui.label(v);
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Quy trình: Thêm nguồn → bấm ô nguồn (Preview, viền xanh) → Space để đưa lên Program (viền đỏ) → REC để ghi.").small().color(MUTED));
        });
        self.help_open = open;
    }

    /// displays drawn where they really are; click one to send the program there
    fn display_map(&mut self, ui: &mut egui::Ui) {
        if self.displays.is_empty() {
            ui.label(RichText::new("Không đọc được danh sách màn hình trên hệ này.\nMở cửa sổ chiếu rồi kéo sang máy chiếu, bấm F.").small().color(MUTED));
            return;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for d in &self.displays {
            x0 = x0.min(d.info.x);
            y0 = y0.min(d.info.y);
            x1 = x1.max(d.info.x + d.info.width);
            y1 = y1.max(d.info.y + d.info.height);
        }
        let area = egui::vec2(440.0, 170.0);
        let k = (area.x / (x1 - x0).max(1.0)).min(area.y / (y1 - y0).max(1.0));
        let used = egui::vec2((x1 - x0) * k, (y1 - y0) * k);
        let (rect, _) = ui.allocate_exact_size(area, Sense::hover());
        ui.painter().rect_filled(rect, 8.0, BG);
        let origin = rect.min + (area - used) / 2.0;
        let current = self.state.settings.output_display;
        for d in self.displays.clone() {
            let r = egui::Rect::from_min_size(origin + egui::vec2((d.info.x - x0) * k, (d.info.y - y0) * k), egui::vec2(d.info.width * k, d.info.height * k)).shrink(3.0);
            let resp = ui.interact(r, egui::Id::new(("display", d.number)), Sense::click());
            let chosen = current == Some(d.number as u32);
            let fill = if chosen { ACCENT } else if resp.hovered() { Color32::from_rgb(0x24, 0x34, 0x54) } else { PANEL2 };
            let p = ui.painter();
            p.rect(r, 6.0, fill, Stroke::new(if chosen { 2.5_f32 } else { 1.0 }, if chosen { Color32::WHITE } else { BORDER }), StrokeKind::Inside);
            let big = (r.height() * 0.42).clamp(16.0, 54.0);
            p.text(r.center() - egui::vec2(0.0, big * 0.25), egui::Align2::CENTER_CENTER, d.number.to_string(), egui::FontId::proportional(big), Color32::WHITE);
            p.text(r.center_bottom() - egui::vec2(0.0, 12.0), egui::Align2::CENTER_CENTER, format!("{}×{}", d.info.pixels_wide, d.info.pixels_high), egui::FontId::proportional(11.0), if chosen { Color32::WHITE } else { MUTED });
            if d.info.main {
                let g = p.layout_no_wrap("chính".into(), egui::FontId::proportional(10.0), Color32::WHITE);
                let pos = r.left_top() + egui::vec2(6.0, 5.0);
                p.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(2.5), 3.0, PVW);
                p.galley(pos, g, Color32::WHITE);
            }
            if chosen {
                p.text(r.right_top() + egui::vec2(-6.0, 6.0), egui::Align2::RIGHT_TOP, "▶ PROGRAM", egui::FontId::proportional(10.0), Color32::WHITE);
            }
            if resp.on_hover_text(format!("{}\nBấm để xuất Program toàn màn hình lên đây", d.label())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.state.settings.output_display = Some(d.number as u32);
                self.projector = true;
            }
        }
    }

    /// big number on each display for a few seconds
    fn identify_displays(&mut self, ctx: &egui::Context) {
        let Some(until) = self.identify_until else { return };
        if Instant::now() > until {
            self.identify_until = None;
            return;
        }
        let chosen = self.state.settings.output_display;
        for d in self.displays.clone() {
            let size = egui::vec2((d.info.width * 0.45).clamp(360.0, 720.0), (d.info.height * 0.45).clamp(260.0, 460.0));
            let pos = egui::pos2(d.info.x + (d.info.width - size.x) / 2.0, d.info.y + (d.info.height - size.y) / 2.0);
            let is_out = chosen == Some(d.number as u32);
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of(("identify", d.number)),
                egui::ViewportBuilder::default().with_title(format!("Màn hình {}", d.number)).with_position(pos).with_inner_size(size).with_decorations(false).with_always_on_top().with_resizable(false),
                |ctx, _| {
                    egui::CentralPanel::default().frame(egui::Frame::new().fill(if is_out { PGM } else { ACCENT })).show(ctx, |ui| {
                        let r = ui.max_rect();
                        let p = ui.painter();
                        p.rect_stroke(r.shrink(6.0), 12.0, Stroke::new(4.0_f32, Color32::WHITE), StrokeKind::Inside);
                        p.text(r.center_top() + egui::vec2(0.0, 34.0), egui::Align2::CENTER_CENTER, "MÀN HÌNH", egui::FontId::proportional(24.0), Color32::WHITE);
                        p.text(r.center() + egui::vec2(0.0, 4.0), egui::Align2::CENTER_CENTER, d.number.to_string(), egui::FontId::proportional((size.y * 0.5).min(240.0)), Color32::WHITE);
                        let sub = format!("{}×{}{}{}", d.info.pixels_wide, d.info.pixels_high, if d.info.main { " · màn hình chính" } else { "" }, if is_out { " · ĐANG XUẤT PROGRAM" } else { "" });
                        p.text(r.center_bottom() - egui::vec2(0.0, 30.0), egui::Align2::CENTER_CENTER, sub, egui::FontId::proportional(18.0), Color32::WHITE);
                    });
                },
            );
        }
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    /// files dropped on the window become sources
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let (files, hovering) = ctx.input(|i| (i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>(), !i.raw.hovered_files.is_empty()));
        for f in files {
            self.add_file(f.to_string_lossy().to_string());
        }
        if hovering {
            let rect = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(170));
            painter.rect_stroke(rect.shrink(20.0), 12.0, Stroke::new(3.0_f32, ACCENT), StrokeKind::Inside);
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Thả file vào đây để thêm nguồn", egui::FontId::proportional(26.0), Color32::WHITE);
        }
    }

    /// PiP / layout dock. Wide: layout | PiP slots | the chosen slot's settings, side by side;
    /// narrower: layout | slots over settings; narrow: everything in one column. Each column
    /// scrolls up and down on its own, so a short dock cuts nothing off and never scrolls sideways.
    fn pip_dock(&mut self, ui: &mut egui::Ui) {
        let names: Vec<(u32, String)> = self.state.inputs.iter().filter(|i| i.kind.has_picture()).map(|i| (i.id, i.name.clone())).collect();
        self.pip_sel = self.pip_sel.min(PIP_SLOTS - 1);
        let full = ui.available_rect_before_wrap();
        let shares: &[f32] = if full.width() >= 1180.0 {
            &[0.44, 0.23, 0.33]
        } else if full.width() >= 820.0 {
            &[0.5, 0.5]
        } else {
            &[1.0]
        };
        let gap = 24.0;
        let usable = full.width() - gap * (shares.len() - 1) as f32;
        let mut x = full.left();
        let mut cols = Vec::with_capacity(shares.len());
        for share in shares {
            cols.push(egui::Rect::from_min_size(egui::pos2(x, full.top()), egui::vec2(usable * share, full.height())));
            x += usable * share + gap;
        }
        for pair in cols.windows(2) {
            ui.painter().vline((pair[0].right() + pair[1].left()) / 2.0, full.y_range(), Stroke::new(1.0_f32, BORDER));
        }
        let n = cols.len();
        for (i, r) in cols.into_iter().enumerate() {
            let mut col = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)));
            egui::ScrollArea::vertical().id_salt(("pip-dock", n, i)).auto_shrink([false, false]).show(&mut col, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                match (n, i) {
                    (1, _) => {
                        self.scene_panel(ui);
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        self.pip_list(ui, &names, false);
                        ui.add_space(8.0);
                        self.pip_editor(ui, &names);
                    }
                    (_, 0) => self.scene_panel(ui),
                    (2, _) => {
                        self.pip_list(ui, &names, false);
                        ui.add_space(8.0);
                        self.pip_editor(ui, &names);
                    }
                    (_, 1) => self.pip_list(ui, &names, true),
                    _ => self.pip_editor(ui, &names),
                }
            });
        }
        ui.allocate_rect(full, Sense::hover());
    }

    /// the four picture-in-picture slots, one short row each; `beside` = the settings are in the next column
    fn pip_list(&mut self, ui: &mut egui::Ui, names: &[(u32, String)], beside: bool) {
        ui.horizontal(|ui| {
            icons::section_title(ui, icons::Icon::Pip, "Hình trong hình (PiP)", "");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.state.pips.iter().any(|p| p.is_some()) && ui.add(egui::Button::new(RichText::new("Xoá tất cả").small()).corner_radius(12)).on_hover_text("Bỏ cả 4 PiP").clicked() {
                    self.state.pips = Default::default();
                }
            });
        });
        let hint = if beside { "Tối đa 4 khung đè lên Program · bấm một dòng để chỉnh ở bên phải" } else { "Tối đa 4 khung đè lên Program · bấm một dòng để chỉnh ở dưới" };
        ui.label(RichText::new(hint).small().color(MUTED));
        ui.add_space(6.0);
        for slot in 0..PIP_SLOTS {
            self.pip_row(ui, slot, names);
            ui.add_space(4.0);
        }
    }

    /// one PiP slot: number, source, on/off, remove; a click on the row picks it for editing
    fn pip_row(&mut self, ui: &mut egui::Ui, slot: usize, names: &[(u32, String)]) {
        let set = self.state.pips[slot].is_some();
        let on = self.state.pips[slot].as_ref().is_some_and(|p| p.enabled);
        let chosen = self.pip_sel == slot;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::click());
        let fill = if chosen { PANEL2 } else if resp.hovered() { PANEL2.gamma_multiply(0.7) } else { PANEL2.gamma_multiply(0.4) };
        ui.painter().rect(rect, 8.0, fill, Stroke::new(1.0_f32, if chosen { ACCENT } else { BORDER }), StrokeKind::Inside);
        let inner = rect.shrink2(egui::vec2(8.0, 4.0));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = 8.0;
        let mut pick = resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
        let badge = egui::Button::new(RichText::new(format!("{}", slot + 1)).strong().color(Color32::WHITE)).fill(if on { ACCENT } else { BORDER }).corner_radius(6).min_size(egui::vec2(26.0, 26.0));
        pick |= row.add(badge).on_hover_text("Chỉnh PiP này").clicked();
        // the source list takes what the switch and the remove button leave (the same width on
        // every row, so the lists line up whether a slot is set or not)
        let controls = 34.0 + 26.0 + 2.0 * 8.0;
        let combo_w = (inner.width() - 26.0 - 8.0 - controls - 24.0).max(80.0);
        let current = self.state.pips[slot].as_ref().and_then(|p| names.iter().find(|(id, _)| *id == p.input_id)).map(|(_, n)| n.clone());
        let shown = match &current {
            Some(n) => RichText::new(truncate(n, 40)).color(TEXT),
            None if set => RichText::new("(nguồn đã bị xoá)").color(WARN),
            None => RichText::new("Chọn nguồn…").color(MUTED),
        };
        let combo = egui::ComboBox::from_id_salt(("pip", slot)).width(combo_w).selected_text(shown).show_ui(&mut row, |ui| {
            if names.is_empty() {
                ui.label(RichText::new("Chưa có camera, slide hay khách mời").color(MUTED));
            }
            for (id, name) in names {
                let now = self.state.pips[slot].as_ref().is_some_and(|p| p.input_id == *id);
                if ui.selectable_label(now, name).clicked() {
                    self.state.pips[slot] = Some(crate::state::Pip::preset(*id, slot));
                    pick = true;
                }
            }
        });
        pick |= combo.response.clicked();
        let mut remove = false;
        if let Some(p) = self.state.pips[slot].as_mut() {
            live::switch(&mut row, &mut p.enabled).on_hover_text("Hiện / ẩn PiP này");
            remove = row.add(egui::Button::new(RichText::new("×").color(Color32::WHITE)).fill(PGM.gamma_multiply(0.85)).corner_radius(13).min_size(egui::vec2(26.0, 26.0))).on_hover_text("Bỏ PiP này").clicked();
        }
        if remove {
            self.state.pips[slot] = None;
        }
        if pick {
            self.pip_sel = slot;
        }
    }

    /// outline, place, size and border of the chosen PiP slot
    fn pip_editor(&mut self, ui: &mut egui::Ui, names: &[(u32, String)]) {
        let slot = self.pip_sel;
        let target = (self.state.settings.width, self.state.settings.height);
        let name = self.state.pips[slot].as_ref().and_then(|p| names.iter().find(|(id, _)| *id == p.input_id)).map(|(_, n)| truncate(n, 32));
        icons::section_title(ui, icons::Icon::Gear, &format!("Chỉnh PiP {}", slot + 1), "");
        let sub = match (&name, self.state.pips[slot].is_some()) {
            (Some(n), _) => format!("{n} · khung, vị trí, cỡ, viền"),
            (None, true) => "nguồn của PiP này đã bị xoá — chọn nguồn khác".to_string(),
            (None, false) => "đang trống".to_string(),
        };
        ui.label(RichText::new(sub).small().color(MUTED));
        ui.add_space(6.0);
        let Some(p) = self.state.pips[slot].as_mut() else {
            ui.label(RichText::new(format!("Chọn camera, slide hoặc khách mời ở dòng số {} để bật PiP này.", slot + 1)).color(MUTED));
            return;
        };
        const EDIT_LABEL: f32 = 70.0;
        scene::form_row_w(ui, "Khung", EDIT_LABEL, |ui| {
            if scene::shape_chips(ui, &mut p.shape, true) {
                keep_pip_inside(p, target);
            }
        });
        scene::form_row_w(ui, "Góc nhanh", EDIT_LABEL, |ui| {
            for (label, tip, right, bottom) in [("↖", "Trên trái", false, false), ("↗", "Trên phải", true, false), ("↙", "Dưới trái", false, true), ("↘", "Dưới phải", true, true)] {
                if ui.add(egui::Button::new(label).corner_radius(6).min_size(egui::vec2(32.0, 26.0))).on_hover_text(tip).clicked() {
                    let (w, h) = crate::layout::pip_size(p, target);
                    p.x = if right { 97.0 - w * 100.0 } else { 3.0 };
                    p.y = if bottom { 96.0 - h * 100.0 } else { 4.0 };
                }
            }
        });
        // X and Y share a row; size, corners and border get a row each with a longer slider
        let pair_w = ((ui.available_width() - EDIT_LABEL - 2.0 * 18.0 - 2.0 * 56.0 - 6.0 * 6.0) / 2.0).clamp(60.0, 150.0);
        let single_w = (ui.available_width() - EDIT_LABEL - 18.0 - 56.0 - 40.0 - 4.0 * 6.0).clamp(80.0, 260.0);
        // a short fixed-width tag in front of each slider, so the sliders line up row to row
        let tag = |ui: &mut egui::Ui, t: &str| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 20.0), Sense::hover());
            ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, t, egui::FontId::proportional(11.5), MUTED);
        };
        scene::form_row_w(ui, "Vị trí", EDIT_LABEL, |ui| {
            ui.spacing_mut().slider_width = pair_w;
            tag(ui, "X");
            ui.add(egui::Slider::new(&mut p.x, 0.0..=100.0).fixed_decimals(0).suffix("%")).on_hover_text("Ngang: % từ mép trái");
            tag(ui, "Y");
            ui.add(egui::Slider::new(&mut p.y, 0.0..=100.0).fixed_decimals(0).suffix("%")).on_hover_text("Dọc: % từ mép trên");
        });
        scene::form_row_w(ui, "Cỡ", EDIT_LABEL, |ui| {
            ui.spacing_mut().slider_width = single_w;
            tag(ui, "");
            ui.add(egui::Slider::new(&mut p.w, 5.0..=100.0).fixed_decimals(0).suffix("%")).on_hover_text("Bề ngang, % khung Program");
        });
        if !matches!(p.shape, crate::state::PipShape::Circle | crate::state::PipShape::Diamond) {
            scene::form_row_w(ui, "Bo góc", EDIT_LABEL, |ui| {
                ui.spacing_mut().slider_width = single_w;
                tag(ui, "");
                ui.add(egui::Slider::new(&mut p.radius, 0.0..=60.0).fixed_decimals(0)).on_hover_text("Bo góc (px)");
            });
        }
        scene::form_row_w(ui, "Viền", EDIT_LABEL, |ui| {
            ui.spacing_mut().slider_width = single_w;
            tag(ui, "");
            ui.add(egui::Slider::new(&mut p.border, 0.0..=20.0).fixed_decimals(0)).on_hover_text("Độ dày viền (px)");
            ui.color_edit_button_rgb(&mut p.border_color).on_hover_text("Màu viền");
        });
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let remote_on = self.live_remote_on();
            for (dock, icon, label, tip) in [
                (Dock::Overlay, icons::Icon::Layers, "Lớp phủ", "Logo, giờ, lịch âm, thời tiết, tỷ số, tên khách, chữ chạy, đồng hồ"),
                (Dock::Show, icons::Icon::Chat, "Tương tác", "Bình luận khán giả, bình chọn, bốc thăm, màn hình chờ, slate khẩn cấp"),
                (Dock::Live, icons::Icon::Live, "Livestream", "Phát lên YouTube, Facebook, TikTok, RTMP và gửi vào OBS"),
                (Dock::Record, icons::Icon::Record, "Ghi hình", "Thư mục lưu, bitrate"),
                (Dock::Replay, icons::Icon::Timer, "Replay", "Phát lại chậm: đánh dấu pha bóng, phát lại 25–100 %, đổi góc máy"),
                (Dock::Ptz, icons::Icon::Screen, "PTZ / MIDI", "Điều khiển camera PTZ (VISCA), preset; bàn MIDI gán nút"),
                (Dock::Pip, icons::Icon::Pip, "PiP / Bố cục", "Chia đôi diễn giả | slide, cột khách, lưới khách; hình trong hình"),
                (Dock::Fx, icons::Icon::Fx, "FX / Key", "Tách nền xanh, chỉnh màu, LUT"),
                (Dock::Remote, icons::Icon::Remote, "Điều khiển từ xa", "Điện thoại, iPad, Stream Deck, Companion, lớp phủ OBS — mã QR và link"),
                (Dock::Settings, icons::Icon::Gear, "Cài đặt", "Độ phân giải, xuất màn hình chiếu, NDI, cỡ chữ"),
            ] {
                let on = self.dock == dock;
                let mut look = icons::Pill::tab(on);
                if dock == Dock::Live && self.golive.wanted() && !on {
                    look.icon = PGM;
                }
                if dock == Dock::Remote && remote_on && !on {
                    look.icon = PVW;
                }
                if icons::pill(ui, Some(icon), label, look).on_hover_text(tip).clicked() {
                    self.dock = if on { Dock::None } else { dock };
                }
            }
            ui.add_space(4.0);
            ui.separator();
            ui.label(RichText::new("Cỡ ô").small().color(MUTED));
            ui.spacing_mut().slider_width = 80.0;
            ui.add(egui::Slider::new(&mut self.state.settings.tile_width, 150.0..=360.0).show_value(false)).on_hover_text("Kích thước ô nguồn");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // a message takes the status line's place and is cut to the room left (full text on hover)
                match &self.message {
                    Some((msg, at)) if at.elapsed() < Duration::from_secs(6) => {
                        ui.add(egui::Label::new(RichText::new(format!(" {msg} ")).color(Color32::WHITE).background_color(ACCENT)).truncate()).on_hover_text(msg.as_str());
                    }
                    _ => {
                        ui.add(egui::Label::new(RichText::new(format!("{} nguồn · {} PiP · {} ISO · F1: phím tắt", self.state.inputs.len(), self.state.active_pip_inputs().len(), self.iso.len())).small().color(MUTED)).truncate());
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
        // on a chosen display: borderless, covering it; otherwise a normal window
        let target = self.output_display().cloned();
        let (vid, builder) = match &target {
            Some(d) => (
                egui::ViewportId::from_hash_of(("projector", d.number, d.info.x as i32, d.info.y as i32)),
                egui::ViewportBuilder::default().with_title("Haidangshow – Program").with_position([d.info.x, d.info.y]).with_inner_size([d.info.width, d.info.height]).with_decorations(false).with_fullscreen(true),
            ),
            None => (egui::ViewportId::from_hash_of("projector"), egui::ViewportBuilder::default().with_title("Haidangshow – Program").with_inner_size([960.0, 540.0])),
        };
        let inking = self.live.ink.tool != crate::overlay::Tool::Off;
        ctx.show_viewport_immediate(vid, builder, |ctx, _| {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::BLACK)).show(ctx, |ui| {
                let rect = ui.max_rect();
                let pic = fit(rect, aspect);
                if let Some(t) = tex {
                    ui.painter().image(t, pic, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                if inking {
                    let resp = ui.interact(pic, egui::Id::new("projector-ink"), Sense::click_and_drag());
                    self.ink_input(ui, &resp, pic);
                    self.ink_echo(&ui.painter_at(pic), pic);
                }
            });
            self.presenter_bar(ctx);
            if ctx.input(|i| i.key_pressed(egui::Key::F) || (!inking && i.pointer.button_double_clicked(egui::PointerButton::Primary))) {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            if !inking && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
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

const FULL_UV: egui::Rect = egui::Rect { min: egui::pos2(0.0, 0.0), max: egui::pos2(1.0, 1.0) };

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

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if (ctx.zoom_factor() - self.state.settings.ui_scale.clamp(0.7, 1.6)).abs() > 0.001 {
            ctx.set_zoom_factor(self.state.settings.ui_scale.clamp(0.7, 1.6));
        }
        self.sync_inputs();
        self.sync_safety();
        self.sync_ndi_output();
        self.sync_guest_returns();
        self.sync_vertical();
        self.sync_replay();
        self.sync_midi();
        self.update_transition();
        self.keyboard(ctx);
        self.tool_keys(ctx);
        self.sync_live();
        self.sync_macros();
        self.update_audio();
        self.push_plan();
        self.sync_textures(frame);

        self.watch_live();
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
            egui::TopBottomPanel::bottom("dock").resizable(true).default_height(330.0).min_height(180.0).frame(egui::Frame::new().fill(PANEL).inner_margin(10)).show(ctx, |ui| self.dock_panel(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(8)).show(ctx, |ui| {
            // Preview | transition | Program across the whole width; sources and the audio mixer share
            // the row below. The monitors stop growing when they would leave less than ~40 % below.
            // Short of height (a dock open, a small window) the mixer goes back to a full-height column.
            let audio_panel = |total: f32| {
                egui::SidePanel::right("audio")
                    .resizable(true)
                    .default_width(300.0)
                    .min_width(180.0)
                    .max_width((total * 0.6).max(200.0))
                    .show_separator_line(false)
                    .frame(egui::Frame::new().fill(PANEL).corner_radius(8).inner_margin(8).outer_margin(egui::Margin { left: 6, ..Default::default() }))
            };
            let compact = ui.available_height() < 600.0;
            if compact {
                let w = ui.available_width();
                audio_panel(w).show_inside(ui, |ui| self.audio_panel(ui));
            }
            let total = ui.available_width();
            let col = 186.0;
            let gap = ui.spacing().item_spacing.x;
            let by_width = ((total - col - 2.0 * gap) / 2.0).max(200.0);
            let by_height = ((ui.available_height() * 0.6 - 110.0) * 16.0 / 9.0).max(440.0);
            let mon = if compact { by_width } else { by_width.min(by_height) };
            ui.horizontal_top(|ui| {
                ui.add_space(((total - 2.0 * mon - col - 2.0 * gap) / 2.0).max(0.0));
                let pvw = self.state.preview;
                let pvw_name = pvw.and_then(|id| self.state.input(id)).map(|i| i.name.clone()).unwrap_or_default();
                let (pvw_aspect, pvw_uv) = pvw.map(|id| self.picture_view(id)).unwrap_or((16.0 / 9.0, FULL_UV));
                let pvw_tex = pvw.and_then(|id| self.textures.get(&id)).map(|(t, _)| *t);
                ui.vertical(|ui| {
                    ui.set_width(mon);
                    self.monitor(ui, "PREVIEW", PVW, pvw_tex, (pvw_aspect, pvw_uv), &pvw_name);
                });
                ui.allocate_ui_with_layout(egui::vec2(col, mon * 9.0 / 16.0 + 64.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                    ui.set_width(col);
                    ui.set_min_height(mon * 9.0 / 16.0 + 64.0);
                    self.transition_column(ui);
                });
                let pgm_name = self.state.program.and_then(|id| self.state.input(id)).map(|i| i.name.clone()).unwrap_or_else(|| "ĐEN".into());
                let aspect = self.state.settings.width as f32 / self.state.settings.height as f32;
                let pgm_tex = self.program_texture.map(|(t, _)| t);
                ui.vertical(|ui| {
                    ui.set_width(mon);
                    let title = if self.live.locked { "PROGRAM  🔒" } else { "PROGRAM" };
                    let pic = self.monitor(ui, title, PGM, pgm_tex, (aspect, FULL_UV), &pgm_name);
                    if self.live.ink.tool != crate::overlay::Tool::Off {
                        let resp = ui.interact(pic, egui::Id::new("program-ink"), Sense::click_and_drag());
                        self.ink_input(ui, &resp, pic);
                        self.ink_echo(&ui.painter_at(pic), pic);
                    }
                    self.program_toolbar(ui);
                });
            });
            ui.add_space(6.0);
            if !compact {
                audio_panel(total).show_inside(ui, |ui| self.audio_panel(ui));
            }
            self.tiles(ui);
        });
        self.add_window(ctx);
        self.help_window(ctx);
        self.projector_window(ctx);
        self.checklist_window(ctx);
        self.multiview_window(ctx);
        self.audio_fx_window(ctx);
        self.buses_window(ctx);
        self.vcam_window(ctx);
        self.identify_displays(ctx);
        self.dropped_files(ctx);
        self.update_status();
        self.save_if_changed();

        // the interface redraws with every composed frame (see on_frame); this is only a fallback
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some((rec, _)) = self.recording.take() {
            let _ = rec.stop();
        }
        self.stop_iso();
        self.stop_vertical();
        let _ = self.state.save(&self.state_path);
        self.shared.stop();
        if let Some(t) = self.compositor.take() {
            let _ = t.join();
        }
    }
}

/// after a shape change, pull the PiP back inside the picture
fn keep_pip_inside(p: &mut crate::state::Pip, target: (u32, u32)) {
    let (w, h) = crate::layout::pip_size(p, target);
    p.x = p.x.clamp(0.0, (100.0 - w * 100.0).max(0.0));
    p.y = p.y.clamp(0.0, (100.0 - h * 100.0).max(0.0));
}
