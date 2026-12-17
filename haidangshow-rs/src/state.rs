//! Mixer state: inputs, preview/program, transitions, PiP, FX. Saved as JSON between sessions.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputKind {
    /// camera / capture card (ffmpeg avfoundation / v4l2 device)
    Camera,
    /// whole screen capture (macOS avfoundation "Capture screen N")
    Screen,
    /// video file (loops)
    Video,
    /// still image
    Image,
    /// test pattern (also used by the tests)
    TestPattern,
    /// microphone / audio interface (no picture)
    Microphone,
    /// music / sound file (no picture)
    AudioFile,
    /// remote guest over WebRTC (VDO.Ninja invite link); `source` is the stream id
    Guest,
    /// PowerPoint / Keynote / Word / Excel / PDF… shown page by page; `source` is the file path
    Document,
    /// web page (headless Chrome/Edge); `source` is the address
    Web,
    /// one app window (macOS); `source` is "id|app|title"
    Window,
    /// NDI source on the network; `source` is its NDI name
    Ndi,
    /// network stream (SRT, RTSP, RTMP, HLS…); `source` is the address
    Stream,
    /// instant replay player (slow motion of the last seconds of a camera)
    Replay,
}

impl InputKind {
    pub fn has_picture(self) -> bool {
        !matches!(self, InputKind::Microphone | InputKind::AudioFile)
    }
    pub fn label(self) -> &'static str {
        match self {
            InputKind::Camera => "Camera",
            InputKind::Screen => "Màn hình",
            InputKind::Video => "Video",
            InputKind::Image => "Ảnh",
            InputKind::TestPattern => "Test",
            InputKind::Microphone => "Micro",
            InputKind::AudioFile => "Nhạc",
            InputKind::Guest => "Khách mời",
            InputKind::Document => "Tài liệu",
            InputKind::Web => "Website",
            InputKind::Window => "Cửa sổ",
            InputKind::Ndi => "NDI",
            InputKind::Stream => "Luồng mạng",
            InputKind::Replay => "Replay",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chroma {
    pub enabled: bool,
    /// key colour, 0-1 RGB
    pub color: [f32; 3],
    pub similarity: f32,
    pub smoothness: f32,
    pub spill: f32,
}

impl Default for Chroma {
    fn default() -> Self {
        Self { enabled: false, color: [0.0, 1.0, 0.0], similarity: 0.4, smoothness: 0.08, spill: 0.1 }
    }
}

/// background removal without a green screen (AI person segmentation, macOS)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonMatte {
    pub enabled: bool,
    /// 0 fast, 1 balanced, 2 accurate
    pub quality: u8,
    /// mask level under which a pixel is background (0-1)
    pub cutoff: f32,
    /// soft edge width (0-1)
    pub softness: f32,
}

impl Default for PersonMatte {
    fn default() -> Self {
        Self { enabled: false, quality: 1, cutoff: 0.35, softness: 0.3 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fx {
    pub chroma: Chroma,
    #[serde(default)]
    pub person: PersonMatte,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    /// degrees
    pub hue: f32,
    /// -1 (cool) .. 1 (warm)
    pub temperature: f32,
    /// .cube file
    pub lut_path: Option<String>,
    pub lut_intensity: f32,
}

impl Default for Fx {
    fn default() -> Self {
        Self { chroma: Chroma::default(), person: PersonMatte::default(), brightness: 0.0, contrast: 1.0, saturation: 1.0, gamma: 1.0, hue: 0.0, temperature: 0.0, lut_path: None, lut_intensity: 1.0 }
    }
}

impl Fx {
    pub fn is_active(&self) -> bool {
        let d = Fx::default();
        self.chroma.enabled
            || (self.brightness - d.brightness).abs() > 1e-3
            || (self.contrast - d.contrast).abs() > 1e-3
            || (self.saturation - d.saturation).abs() > 1e-3
            || (self.gamma - d.gamma).abs() > 1e-3
            || self.hue.abs() > 1e-3
            || self.temperature.abs() > 1e-3
            || self.lut_path.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Input {
    pub id: u32,
    pub name: String,
    pub kind: InputKind,
    /// device id/name, file path or test pattern name
    pub source: String,
    pub volume: f32,
    pub muted: bool,
    /// audio follow video: only audible while on air (ignored for inputs without picture)
    pub audio_follow: bool,
    /// microphone linked to a camera (device name), recorded in ISO and mixed when on air
    pub linked_mic: Option<String>,
    pub fx: Fx,
    pub loop_video: bool,
    /// document: page shown (0-based)
    #[serde(default)]
    pub page: u32,
    /// document: go to the next page every N seconds while on air (0 = off)
    #[serde(default)]
    pub auto_advance_s: u32,
    /// part of the picture used (0..1: x0, y0, x1, y1), e.g. one person of a Zoom gallery
    #[serde(default = "full_crop")]
    pub crop: [f32; 4],
    /// "Fit + Blur": fill the space beside the picture with a blurred copy
    #[serde(default)]
    pub fit_blur: bool,
    /// sound processing: noise gate, 3-band EQ, compressor
    #[serde(default)]
    pub audio_fx: crate::dsp::AudioFx,
    /// mixes the sound goes to: bit 0 master, bits 1..=7 buses A–G
    #[serde(default = "master_route")]
    pub route: u8,
    /// PTZ shot: picking this source recalls preset `.1` (0-based) of PTZ camera `.0`
    #[serde(default)]
    pub ptz_shot: Option<(usize, u8)>,
    /// sound delay in ms (wireless mic ahead of an HDMI camera)
    #[serde(default)]
    pub audio_delay_ms: u32,
    /// heard on the headphone (cue / PFL) output
    #[serde(default)]
    pub cue: bool,
    /// remote guest: send them the program picture and a mix-minus (their link views it)
    #[serde(default = "yes")]
    pub guest_return: bool,
    /// taken automatically when this source is on air and its picture stops
    #[serde(default)]
    pub backup: Option<u32>,
}

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

fn master_route() -> u8 {
    crate::audio::ROUTE_MASTER
}

/// instant replay settings
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplaySettings {
    /// inputs kept in the replay memory
    pub inputs: Vec<u32>,
    /// seconds kept per camera
    pub keep_secs: f32,
    /// seconds before / after a mark that are played
    pub before: f32,
    pub after: f32,
    /// 0.25 … 1.0
    pub speed: f32,
    /// put the replay on air and come back to the camera when it ends
    pub auto_cut: bool,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        Self { inputs: vec![], keep_secs: 20.0, before: 6.0, after: 2.0, speed: 0.5, auto_cut: true }
    }
}

/// an extra audio mix (bus A–G): its own volume and sound card
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioBus {
    /// "" = "Bus A"…
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    /// output device ("" = not played anywhere)
    pub device: String,
}

impl Default for AudioBus {
    fn default() -> Self {
        Self { name: String::new(), volume: 1.0, muted: false, device: String::new() }
    }
}

impl AudioBus {
    pub fn letter(i: usize) -> char {
        (b'A' + i as u8) as char
    }
    pub fn label(&self, i: usize) -> String {
        if self.name.trim().is_empty() {
            format!("Bus {}", Self::letter(i))
        } else {
            self.name.trim().to_string()
        }
    }
}

pub const FULL_CROP: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

fn full_crop() -> [f32; 4] {
    FULL_CROP
}

impl Input {
    pub fn new(id: u32, name: impl Into<String>, kind: InputKind, source: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            source: source.into(),
            volume: 1.0,
            muted: false,
            audio_follow: kind.has_picture(),
            linked_mic: None,
            fx: Fx::default(),
            loop_video: true,
            page: 0,
            auto_advance_s: 0,
            crop: FULL_CROP,
            fit_blur: false,
            audio_fx: Default::default(),
            route: crate::audio::ROUTE_MASTER,
            ptz_shot: None,
            audio_delay_ms: 0,
            cue: false,
            guest_return: true,
            backup: None,
        }
    }
    /// the crop, when it is not the whole picture (kept valid: at least 2 % each way)
    pub fn cropped(&self) -> Option<[f32; 4]> {
        let c = self.crop;
        let c = [c[0].clamp(0.0, 0.98), c[1].clamp(0.0, 0.98), c[2].clamp(0.02, 1.0), c[3].clamp(0.02, 1.0)];
        let c = [c[0], c[1], c[2].max(c[0] + 0.02), c[3].max(c[1] + 0.02)];
        (c.iter().zip(FULL_CROP).any(|(a, b)| (a - b).abs() > 1e-4)).then_some(c)
    }
    pub fn has_sound(&self) -> bool {
        matches!(self.kind, InputKind::Video | InputKind::Microphone | InputKind::AudioFile | InputKind::Guest | InputKind::Ndi | InputKind::Stream) || self.linked_mic.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionKind {
    Cut,
    Fade,
    Wipe,
    Slide,
    Push,
    Zoom,
    /// fade through a colour (black by default)
    Dip,
    /// circle opening from the middle
    Iris,
    /// the old picture folds away while the new one turns in (flat cube)
    Cube,
    /// a video with transparency plays over the cut
    Stinger,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 10] = [
        TransitionKind::Cut,
        TransitionKind::Fade,
        TransitionKind::Wipe,
        TransitionKind::Slide,
        TransitionKind::Push,
        TransitionKind::Zoom,
        TransitionKind::Dip,
        TransitionKind::Iris,
        TransitionKind::Cube,
        TransitionKind::Stinger,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TransitionKind::Cut => "CUT",
            TransitionKind::Fade => "FADE",
            TransitionKind::Wipe => "WIPE",
            TransitionKind::Slide => "SLIDE",
            TransitionKind::Push => "PUSH",
            TransitionKind::Zoom => "ZOOM",
            TransitionKind::Dip => "DIP",
            TransitionKind::Iris => "IRIS",
            TransitionKind::Cube => "CUBE",
            TransitionKind::Stinger => "STINGER",
        }
    }
    pub fn shader_id(self) -> u32 {
        self as u32
    }
    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(s.trim()))
    }
}

/// options of the transitions that need more than a duration
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransitionOptions {
    /// DIP: colour passed through
    pub dip_color: [u8; 3],
    /// STINGER: video file (WebM VP9 / MOV ProRes 4444 / PNG sequence…) with transparency
    pub stinger_path: String,
    /// STINGER: moment of the cut, 0..1 of the video
    pub stinger_cut: f32,
}

impl Default for TransitionOptions {
    fn default() -> Self {
        Self { dip_color: [0, 0, 0], stinger_path: String::new(), stinger_cut: 0.5 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pip {
    pub input_id: u32,
    pub enabled: bool,
    /// position/size in percent of the program (0-100)
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// border width in px and colour
    pub border: f32,
    pub border_color: [f32; 3],
    /// corner radius in px
    pub radius: f32,
    #[serde(default)]
    pub shape: PipShape,
}

/// outline of a picture-in-picture box
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PipShape {
    /// 16:9 rectangle (corners from `radius`)
    #[default]
    Rect,
    Square,
    Circle,
    Diamond,
    /// 9:16, phone camera held upright
    Portrait,
}

impl PipShape {
    pub const ALL: [PipShape; 5] = [PipShape::Rect, PipShape::Square, PipShape::Circle, PipShape::Diamond, PipShape::Portrait];

    pub fn label(self) -> &'static str {
        match self {
            PipShape::Rect => "Chữ nhật",
            PipShape::Square => "Vuông",
            PipShape::Circle => "Tròn",
            PipShape::Diamond => "Thoi",
            PipShape::Portrait => "Dọc",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            PipShape::Rect => "▭",
            PipShape::Square => "■",
            PipShape::Circle => "●",
            PipShape::Diamond => "◆",
            PipShape::Portrait => "▯",
        }
    }

    /// width / height of the box
    pub fn aspect(self) -> f32 {
        match self {
            PipShape::Rect => 16.0 / 9.0,
            PipShape::Portrait => 9.0 / 16.0,
            _ => 1.0,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            PipShape::Rect => "rect",
            PipShape::Square => "square",
            PipShape::Circle => "circle",
            PipShape::Diamond => "diamond",
            PipShape::Portrait => "portrait",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == s)
    }
}

impl Pip {
    pub fn preset(input_id: u32, slot: usize) -> Self {
        // four corners, 28% wide (16:9)
        let (x, y) = match slot % 4 {
            0 => (69.0, 66.0),
            1 => (3.0, 66.0),
            2 => (69.0, 4.0),
            _ => (3.0, 4.0),
        };
        Self { input_id, enabled: true, x, y, w: 28.0, h: 28.0, border: 4.0, border_color: [1.0, 1.0, 1.0], radius: 12.0, shape: PipShape::Rect }
    }
}

pub const PIP_SLOTS: usize = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate_kbps: u32,
    pub record_folder: Option<String>,
    pub live_thumbnails: bool,
    /// full-screen program output on this display number (1 = main); None = window only
    pub output_display: Option<u32>,
    /// send the program as an NDI source
    pub ndi_output: bool,
    pub ndi_name: String,
    /// bus that carries the sound of the virtual camera (0 = A)
    pub vcam_bus: u8,
    /// headphones (PFL / program) sound card ("" = off) and volume
    #[serde(default)]
    pub cue_device: String,
    #[serde(default = "one")]
    pub cue_volume: f32,
    /// instant replay: cameras kept, seconds, speed…
    pub replay: ReplaySettings,
    /// PTZ cameras (VISCA over the network)
    pub ptz: Vec<crate::ptz::PtzCamera>,
    /// MIDI controller used ("" = none) and its learnt controls
    pub midi_device: String,
    pub midi_bindings: Vec<crate::midi::Binding>,
    /// interface zoom (1.0 = 100 %)
    pub ui_scale: f32,
    /// width of a source tile in points
    pub tile_width: f32,
    /// all sources on one scrolling row (else grouped by kind)
    pub tiles_one_row: bool,
    /// LAN remote control (phone, Companion, Stream Deck…)
    pub remote_enabled: bool,
    pub remote_port: u16,
    /// vMix-style tally on TCP 8099 (Tally Arbiter, Wi-Fi tally lights); read only
    #[serde(default)]
    pub vmix_tally: bool,
    /// access key carried by every remote request
    pub remote_key: String,
    /// livestream destinations (keys stay on this machine)
    pub stream: crate::stream::StreamSettings,
    /// presenter bar on the projector screen (shows when the pointer nears the bottom edge)
    pub presenter_bar: bool,
    /// how often the control window redraws (the output keeps its own frame rate)
    pub ui_fps: u32,
    /// Fit + Blur for every input
    pub fit_blur_all: bool,
    /// preset files opened or saved lately, newest first (at most 10)
    pub recent_presets: Vec<String>,
    /// Social Stream Ninja session for audience comments (stays on this machine)
    #[serde(default)]
    pub ssn_session: String,
    /// 9:16 copy recorded / streamed beside the program
    #[serde(default)]
    pub vertical: crate::vertical::VerticalSettings,
    /// backup source when the picture on air stops, checklist before going live
    #[serde(default)]
    pub safety: SafetySettings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SafetySettings {
    pub failover: bool,
    /// seconds without a new frame before the backup is taken
    pub failover_secs: f32,
    /// backup for sources without their own
    pub fallback: Option<u32>,
    /// no backup available: cover the program with the slate
    pub slate_if_none: bool,
    /// ask the checklist when LIVE is pressed
    pub checklist: bool,
    /// things to tick by hand before going live
    pub items: Vec<String>,
}

impl Default for SafetySettings {
    fn default() -> Self {
        Self {
            failover: false,
            failover_secs: 3.0,
            fallback: None,
            slate_if_none: true,
            checklist: true,
            items: vec!["Đã nói thử micro MC và khách mời".into(), "Đã kiểm tra tiêu đề, mô tả, ảnh bìa buổi live".into()],
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30,
            video_bitrate_kbps: 8000,
            record_folder: None,
            live_thumbnails: true,
            output_display: None,
            ndi_output: false,
            vcam_bus: 2,
            cue_device: String::new(),
            cue_volume: 1.0,
            replay: ReplaySettings::default(),
            ptz: vec![],
            midi_device: String::new(),
            midi_bindings: vec![],
            ndi_name: "Haidangshow Program".into(),
            ui_scale: 1.0,
            tile_width: 210.0,
            tiles_one_row: false,
            remote_enabled: false,
            vmix_tally: false,
            remote_port: 8090,
            remote_key: String::new(),
            stream: Default::default(),
            presenter_bar: true,
            ui_fps: 30,
            fit_blur_all: false,
            recent_presets: vec![],
            ssn_session: String::new(),
            vertical: Default::default(),
            safety: Default::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixerState {
    pub inputs: Vec<Input>,
    pub preview: Option<u32>,
    pub program: Option<u32>,
    pub transition: TransitionKind,
    pub transition_ms: u32,
    pub pips: [Option<Pip>; PIP_SLOTS],
    pub master_volume: f32,
    pub settings: Settings,
    pub next_id: u32,
    /// program graphics: logo, clock, score, lower third, ticker…
    #[serde(default)]
    pub overlays: crate::overlay::Overlays,
    /// scene layout: split screen presenter / content, guest grid…
    #[serde(default)]
    pub scene: SceneSettings,
    #[serde(default)]
    pub trans: TransitionOptions,
    /// audio buses A–G (mix-minus, headphones, a second recorder…)
    #[serde(default)]
    pub buses: [AudioBus; crate::audio::BUSES],
    /// countdown page, slate, poll and lucky draw texts
    #[serde(default)]
    pub show: ShowSettings,
    /// named step lists run with one key (Alt+1…9), from the deck or at a set time
    #[serde(default)]
    pub macros: Vec<Macro>,
    #[serde(default)]
    pub schedule: Vec<ScheduleItem>,
}

/// one step of a macro: wait, then a LAN API command (the same `action` + parameters)
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacroStep {
    /// seconds to wait before this step
    pub wait: f32,
    pub action: String,
    /// "key=value&key=value"
    pub params: String,
}

impl MacroStep {
    pub fn new(wait: f32, action: &str, params: &str) -> Self {
        Self { wait, action: action.into(), params: params.into() }
    }

    pub fn param_pairs(&self) -> Vec<(String, String)> {
        self.params
            .split('&')
            .filter_map(|kv| {
                let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                let k = k.trim();
                (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Macro {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

impl Macro {
    /// seconds from start to the last step
    pub fn length(&self) -> f32 {
        self.steps.iter().map(|s| s.wait.max(0.0)).sum()
    }
}

/// run a macro at a clock time (today only, or every day)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleItem {
    pub enabled: bool,
    /// "HH:MM" local time
    pub time: String,
    /// macro name
    pub run: String,
    pub daily: bool,
    /// day it last ran ("YYYY-MM-DD"), so it runs once per day even after a restart
    pub last_run: String,
}

impl Default for ScheduleItem {
    fn default() -> Self {
        Self { enabled: true, time: "19:30".into(), run: String::new(), daily: false, last_run: String::new() }
    }
}

/// "19:30", "7:05", "19h30", "19.30" → (hour, minute)
pub fn parse_clock(t: &str) -> Option<(u32, u32)> {
    let t = t.trim().to_lowercase();
    let (h, m) = t.split_once([':', 'h', '.']).unwrap_or((t.as_str(), "0"));
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, if m.trim().is_empty() { 0 } else { m.trim().parse().ok()? });
    (h < 24 && m < 60).then_some((h, m))
}

/// texts of the live show graphics (what is on air lives in the app, not here)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowSettings {
    pub countdown: crate::overlay::Countdown,
    pub slate: crate::overlay::Slate,
    /// the poll being prepared (votes are counted on the one on air)
    pub poll: crate::overlay::Poll,
    pub draw_title: String,
    /// lucky draw entries, one per line
    pub draw_names: String,
    /// take the winner out of the list after each draw
    pub draw_remove_winner: bool,
    /// show a comment as soon as it arrives (else pick it from the list)
    pub comment_auto: bool,
    /// seconds a comment stays on air (0 = until hidden)
    pub comment_secs: f32,
}

impl Default for ShowSettings {
    fn default() -> Self {
        Self {
            countdown: Default::default(),
            slate: Default::default(),
            poll: Default::default(),
            draw_title: "Bốc thăm may mắn".into(),
            draw_names: String::new(),
            draw_remove_winner: true,
            comment_auto: false,
            comment_secs: 12.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneSettings {
    pub kind: crate::layout::SceneKind,
    /// cameras / guests in the layout, in order
    pub people: Vec<u32>,
    /// people on the left of the content
    pub people_left: bool,
    pub background: [u8; 3],
    /// px at 1080p
    pub border: f32,
    pub radius: f32,
    pub border_color: [u8; 3],
    /// name plate on each person
    pub names: bool,
    /// length of the move between layouts, seconds
    pub duration: f32,
    /// outline of each person's picture (rectangle fills the box)
    #[serde(default)]
    pub people_shape: PipShape,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self { kind: Default::default(), people: vec![], people_left: false, background: [0x00, 0x3a, 0x70], border: 0.0, radius: 18.0, border_color: [0xff, 0xff, 0xff], names: true, duration: 0.6, people_shape: PipShape::Rect }
    }
}

impl Default for MixerState {
    fn default() -> Self {
        Self { inputs: vec![], preview: None, program: None, transition: TransitionKind::Fade, transition_ms: 800, pips: Default::default(), master_volume: 1.0, settings: Settings::default(), next_id: 1, overlays: Default::default(), scene: Default::default(), trans: Default::default(), buses: Default::default(), show: Default::default(), macros: vec![], schedule: vec![] }
    }
}

impl MixerState {
    pub fn add_input(&mut self, name: impl Into<String>, kind: InputKind, source: impl Into<String>) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let name: String = name.into();
        self.inputs.push(Input::new(id, crate::files::nfc(&name), kind, source));
        if kind.has_picture() {
            if self.program.is_none() {
                self.program = Some(id);
            } else if self.preview.is_none() {
                self.preview = Some(id);
            }
        }
        id
    }

    pub fn remove_input(&mut self, id: u32) {
        self.inputs.retain(|i| i.id != id);
        if self.preview == Some(id) {
            self.preview = None;
        }
        if self.program == Some(id) {
            self.program = None;
        }
        for slot in self.pips.iter_mut() {
            if slot.as_ref().is_some_and(|p| p.input_id == id) {
                *slot = None;
            }
        }
        // nobody falls back to a source that is gone
        for i in &mut self.inputs {
            if i.backup == Some(id) {
                i.backup = None;
            }
        }
        if self.settings.safety.fallback == Some(id) {
            self.settings.safety.fallback = None;
        }
    }

    pub fn input(&self, id: u32) -> Option<&Input> {
        self.inputs.iter().find(|i| i.id == id)
    }
    pub fn input_mut(&mut self, id: u32) -> Option<&mut Input> {
        self.inputs.iter_mut().find(|i| i.id == id)
    }

    /// put/remove an input in a PiP slot (same input again toggles it on/off)
    pub fn toggle_pip_slot(&mut self, slot: usize, input_id: u32) {
        let Some(entry) = self.pips.get_mut(slot) else { return };
        match entry {
            Some(p) if p.input_id == input_id => p.enabled = !p.enabled,
            _ => *entry = Some(Pip::preset(input_id, slot)),
        }
    }

    pub fn active_pip_inputs(&self) -> Vec<u32> {
        self.pips.iter().flatten().filter(|p| p.enabled).map(|p| p.input_id).collect()
    }

    /// the production as a preset file: no stream keys, no remote key, no list of recent files
    pub fn to_preset(&self) -> Self {
        let mut p = self.clone();
        for t in &mut p.settings.stream.targets {
            t.key.clear();
        }
        p.settings.remote_key.clear();
        p.settings.recent_presets.clear();
        p.settings.ssn_session.clear();
        p.settings.vertical.target.key.clear();
        // this machine's folder (it has the user name in it); opening keeps the local one
        p.settings.record_folder = None;
        p
    }

    /// open a preset: its sources, graphics, layouts, audio and output size; this machine keeps
    /// its stream keys, remote control, folders, screens and interface settings
    pub fn apply_preset(&mut self, mut preset: Self) {
        let mine = &self.settings;
        let s = &mut preset.settings;
        for t in &mut s.stream.targets {
            if let Some(old) = mine.stream.targets.iter().find(|o| o.platform == t.platform && o.server == t.server && !o.key.is_empty()) {
                t.key = old.key.clone();
            }
        }
        s.remote_enabled = mine.remote_enabled;
        s.remote_port = mine.remote_port;
        s.remote_key = mine.remote_key.clone();
        s.ssn_session = mine.ssn_session.clone();
        if s.vertical.target.server == mine.vertical.target.server {
            s.vertical.target.key = mine.vertical.target.key.clone();
        }
        s.record_folder = mine.record_folder.clone();
        s.output_display = mine.output_display;
        s.ui_scale = mine.ui_scale;
        s.ui_fps = mine.ui_fps;
        s.tile_width = mine.tile_width;
        s.tiles_one_row = mine.tiles_one_row;
        s.live_thumbnails = mine.live_thumbnails;
        s.recent_presets = mine.recent_presets.clone();
        for input in &mut preset.inputs {
            input.name = crate::files::nfc(&input.name);
        }
        preset.next_id = preset.next_id.max(preset.inputs.iter().map(|i| i.id + 1).max().unwrap_or(1));
        *self = preset;
    }

    /// put a preset file first in the recent list
    pub fn remember_preset(&mut self, path: &str) {
        let list = &mut self.settings.recent_presets;
        list.retain(|p| p != path);
        list.insert(0, path.to_string());
        list.truncate(10);
    }

    pub fn load(path: &std::path::Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut state: Self = serde_json::from_str(&text).ok()?;
        // names saved by older versions straight from macOS file names (decomposed accents)
        for input in &mut state.inputs {
            input.name = crate::files::nfc(&input.name);
        }
        Some(state)
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

/// Live transition between program (A) and preview (B).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionState {
    pub from: u32,
    pub to: u32,
    pub kind: TransitionKind,
    /// 0..1
    pub progress: f32,
    /// auto transition: start time (seconds, monotonic) and duration
    pub auto: Option<(f64, f32)>,
    /// DIP: colour (sRGB 0..1) in 0..3; STINGER: cut point in 3
    pub opts: [f32; 4],
}

/// Audio follow video gain of an input (0..1, before volume).
pub fn on_air_factor(input_id: u32, program: Option<u32>, transition: Option<&TransitionState>, pips: &[u32]) -> f32 {
    let mut f: f32 = 0.0;
    match transition {
        Some(t) => {
            if t.from == input_id {
                f = f.max(1.0 - t.progress);
            }
            if t.to == input_id {
                f = f.max(t.progress);
            }
        }
        None => {
            if program == Some(input_id) {
                f = 1.0;
            }
        }
    }
    if pips.contains(&input_id) {
        f = 1.0;
    }
    f
}

pub fn input_gain(input: &Input, program: Option<u32>, transition: Option<&TransitionState>, pips: &[u32]) -> f32 {
    if input.muted {
        return 0.0;
    }
    if !input.audio_follow || !input.kind.has_picture() {
        return input.volume;
    }
    input.volume * on_air_factor(input.id, program, transition, pips)
}

/// smooth ease in/out used for auto transitions
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    -((std::f32::consts::PI * t).cos() - 1.0) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_inputs_go_to_program_then_preview() {
        let mut s = MixerState::default();
        let a = s.add_input("A", InputKind::TestPattern, "testsrc2");
        let mic = s.add_input("Mic", InputKind::Microphone, "dev");
        let b = s.add_input("B", InputKind::TestPattern, "smptebars");
        assert_eq!(s.program, Some(a));
        assert_eq!(s.preview, Some(b));
        assert_ne!(s.preview, Some(mic));
    }

    #[test]
    fn afv_follows_program_and_transition() {
        let mut s = MixerState::default();
        let a = s.add_input("A", InputKind::Camera, "0");
        let b = s.add_input("B", InputKind::Camera, "1");
        let t = TransitionState { from: a, to: b, kind: TransitionKind::Fade, progress: 0.25, auto: None, opts: [0.0; 4] };
        assert!((input_gain(s.input(a).unwrap(), s.program, Some(&t), &[]) - 0.75).abs() < 1e-6);
        assert!((input_gain(s.input(b).unwrap(), s.program, Some(&t), &[]) - 0.25).abs() < 1e-6);
        assert_eq!(input_gain(s.input(b).unwrap(), s.program, None, &[]), 0.0);
        assert_eq!(input_gain(s.input(b).unwrap(), s.program, None, &[b]), 1.0);
    }

    #[test]
    fn microphones_are_always_audible_unless_muted() {
        let mut s = MixerState::default();
        let m = s.add_input("Mic", InputKind::Microphone, "dev");
        assert_eq!(input_gain(s.input(m).unwrap(), s.program, None, &[]), 1.0);
        s.input_mut(m).unwrap().muted = true;
        assert_eq!(input_gain(s.input(m).unwrap(), s.program, None, &[]), 0.0);
    }

    #[test]
    fn pip_slots_toggle_and_clear_on_remove() {
        let mut s = MixerState::default();
        let a = s.add_input("A", InputKind::Camera, "0");
        s.toggle_pip_slot(0, a);
        assert_eq!(s.active_pip_inputs(), vec![a]);
        s.toggle_pip_slot(0, a);
        assert!(s.active_pip_inputs().is_empty());
        s.remove_input(a);
        assert!(s.pips[0].is_none());
        assert_eq!(s.program, None);
    }

    #[test]
    fn presets_carry_the_production_but_not_the_keys() {
        let mut here = MixerState::default();
        here.settings.stream.targets[0].key = "SECRET".into();
        here.settings.remote_key = "abc".into();
        here.settings.ssn_session = "ssn-secret".into();
        here.settings.record_folder = Some("/rec".into());
        here.add_input("Cam", InputKind::Camera, "0");
        let preset = here.to_preset();
        assert!(preset.settings.stream.targets.iter().all(|t| t.key.is_empty()));
        assert!(preset.settings.remote_key.is_empty());
        assert_eq!(preset.settings.record_folder, None);
        assert!(preset.settings.ssn_session.is_empty());

        // another event: other sources, 9:16; this machine's keys and folders stay
        let mut event = MixerState::default();
        event.add_input("Slide", InputKind::Document, "a.pptx");
        event.settings.width = 1080;
        event.settings.height = 1920;
        here.apply_preset(event);
        assert_eq!(here.inputs.len(), 1);
        assert_eq!(here.inputs[0].kind, InputKind::Document);
        assert_eq!((here.settings.width, here.settings.height), (1080, 1920));
        assert_eq!(here.settings.stream.targets[0].key, "SECRET");
        assert_eq!(here.settings.remote_key, "abc");
        assert_eq!(here.settings.ssn_session, "ssn-secret");
        assert_eq!(here.settings.record_folder.as_deref(), Some("/rec"));
        for i in 0..12 {
            here.remember_preset(&format!("/p/{i}.hds"));
        }
        here.remember_preset("/p/5.hds");
        assert_eq!(here.settings.recent_presets.len(), 10);
        assert_eq!(here.settings.recent_presets[0], "/p/5.hds");
    }

    #[test]
    fn state_round_trips_as_json() {
        let mut s = MixerState::default();
        s.add_input("Cam", InputKind::Camera, "0");
        let dir = std::env::temp_dir().join(format!("hds-state-{}", std::process::id()));
        let file = dir.join("state.json");
        s.save(&file).unwrap();
        assert_eq!(MixerState::load(&file).unwrap(), s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
