//! Media behind a title: a video with an alpha channel (ProRes 4444, WebM VP8/VP9 alpha,
//! QuickTime Animation, PNG in MOV) and HTML graphics templates (CasparCG / SPX), driven with their
//! `update` / `play` / `next` / `stop` functions in a headless browser with a transparent background.

use crate::ffmpeg;
use crate::source::Source;
use crate::web::WebPage;
use std::io::Read;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// compositor id of the alpha video layer
pub const CLIP_ID: u32 = u32::MAX - 2;
/// compositor id of the HTML template layer
pub const HTML_ID: u32 = u32::MAX - 3;

/// file kinds offered in the pickers
pub const VIDEO_EXT: [&str; 6] = ["mov", "webm", "mkv", "mp4", "avi", "gif"];
pub const HTML_EXT: [&str; 3] = ["html", "htm", "json"];

/// the static FFmpeg decodes VP9 alpha only through libvpx
fn has_libvpx() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        ffmpeg::command()
            .and_then(|mut c| c.arg("-decoders").stdout(Stdio::piped()).stderr(Stdio::null()).output().ok())
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("libvpx-vp9"))
    })
}

fn is_webm(path: &str) -> bool {
    let p = path.to_lowercase();
    p.ends_with(".webm") || p.ends_with(".mkv")
}

/// a video with transparency, decoded to RGBA in real time
pub struct Clip {
    pub source: Arc<Source>,
    pub key: (String, bool, u32, u32),
    note: Arc<Mutex<Option<String>>>,
    done: Arc<AtomicBool>,
}

impl Clip {
    pub fn start(path: &str, looping: bool, w: u32, h: u32) -> Result<Self, String> {
        if !std::path::Path::new(path).is_file() {
            return Err("Không tìm thấy file video".into());
        }
        let mut cmd = ffmpeg::command().ok_or("Chưa có FFmpeg")?;
        cmd.arg("-re");
        if looping {
            cmd.args(["-stream_loop", "-1"]);
        }
        if is_webm(path) && has_libvpx() {
            // the built-in VP9 decoder drops the alpha channel
            cmd.args(["-c:v", "libvpx-vp9"]);
        }
        let vf = format!("format=rgba,scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=0x00000000,format=rgba");
        cmd.args(["-i", path, "-an", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Không chạy được FFmpeg: {e}"))?;
        let (source, pusher) = Source::pushed(w, h);
        let note = Arc::new(Mutex::new(None));
        let done = Arc::new(AtomicBool::new(false));
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let errors = Arc::new(Mutex::new(String::new()));
        let e2 = errors.clone();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            *e2.lock().unwrap() = s;
        });
        let (n2, d2) = (note.clone(), done.clone());
        std::thread::Builder::new()
            .name("title-clip".into())
            .spawn(move || {
                let mut buf = vec![0u8; (w * h * 4) as usize];
                let mut first = true;
                while !pusher.is_stopped() {
                    if stdout.read_exact(&mut buf).is_err() {
                        break;
                    }
                    if first {
                        first = false;
                        if buf.chunks_exact(4).all(|p| p[3] == 255) {
                            *n2.lock().unwrap() = Some("Video này không có nền trong suốt (thiếu kênh alpha) — nên dùng ProRes 4444 hoặc WebM có alpha".into());
                        }
                    }
                    pusher.push_rgba(buf.clone());
                }
                let _ = child.kill();
                let _ = child.wait();
                if first {
                    let e = errors.lock().unwrap().lines().last().unwrap_or("").trim().to_string();
                    *n2.lock().unwrap() = Some(if e.is_empty() { "Không đọc được video".into() } else { format!("Không đọc được video: {e}") });
                }
                d2.store(true, Ordering::Relaxed);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { source: Arc::new(source), key: (path.to_string(), looping, w, h), note, done })
    }

    /// a problem worth showing (no alpha channel, unreadable file)
    pub fn note(&self) -> Option<String> {
        self.note.lock().unwrap().clone()
    }

    /// played to the end (it keeps its last picture)
    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
}

// ------------------------------------------------------------------ HTML templates

/// one field a template asks for (SPX `DataFields`)
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub id: String,
    pub title: String,
    pub value: String,
}

/// what an HTML template file declares about itself
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemplateInfo {
    pub description: String,
    /// fields beyond the name (f0) and the title (f1)
    pub fields: Vec<Field>,
    /// labels of f0 / f1 when the template names them
    pub f0: Option<String>,
    pub f1: Option<String>,
}

/// read the SPX definition (`window.SPXGCTemplateDefinition = {...}`) of a template, if any
pub fn template_info(path: &str) -> TemplateInfo {
    if crate::ograf::is_ograf(path) {
        return crate::ograf::read(path).map(|m| m.info()).unwrap_or_default();
    }
    let Ok(html) = std::fs::read_to_string(path) else { return TemplateInfo::default() };
    parse_template_info(&html)
}

pub fn parse_template_info(html: &str) -> TemplateInfo {
    let mut info = TemplateInfo::default();
    let Some(at) = html.find("SPXGCTemplateDefinition") else { return info };
    let rest = &html[at..];
    let Some(open) = rest.find('{') else { return info };
    // the object ends at its matching brace (strings may hold braces)
    let bytes = rest.as_bytes();
    let (mut depth, mut in_str, mut esc, mut end) = (0i32, None::<u8>, false, None);
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        if let Some(q) = in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == q {
                in_str = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => in_str = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = end else { return info };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&rest[open..=end]) else { return info };
    info.description = v["description"].as_str().unwrap_or_default().to_string();
    for f in v["DataFields"].as_array().into_iter().flatten() {
        let id = f["field"].as_str().unwrap_or_default().to_string();
        let kind = f["ftype"].as_str().unwrap_or_default();
        if id.is_empty() || matches!(kind, "instruction" | "caption" | "divider" | "hidden") {
            continue;
        }
        let title = f["title"].as_str().unwrap_or(&id).to_string();
        let value = match &f["value"] {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        };
        match id.as_str() {
            "f0" => info.f0 = Some(title),
            "f1" => info.f1 = Some(title),
            _ => info.fields.push(Field { id, title, value }),
        }
    }
    info
}

/// the data handed to `update()`: f0 = name, f1 = title, plus the template's own fields
pub fn template_data(name: &str, title: &str, fields: &[(String, String)]) -> String {
    let mut m = serde_json::Map::new();
    m.insert("f0".into(), name.into());
    m.insert("f1".into(), title.into());
    m.insert("name".into(), name.into());
    m.insert("title".into(), title.into());
    for (k, v) in fields {
        if !k.trim().is_empty() {
            m.insert(k.trim().into(), v.clone().into());
        }
    }
    serde_json::Value::Object(m).to_string()
}

/// JS that waits for the template to be ready, hands it the data (CasparCG / SPX take a JSON
/// string; some templates want the object) and then calls `act` (play / next / stop)
pub fn template_js(data: Option<&str>, act: Option<&str>) -> String {
    let data = data.unwrap_or("null");
    let act = act.map(|a| format!("\"{a}\"")).unwrap_or_else(|| "null".into());
    format!(
        "(function(d,act){{var n=0;function go(){{var w=window;if((document.readyState!=='complete'||(typeof w.update!=='function'&&typeof w.play!=='function'))&&n++<100)return setTimeout(go,50);\
try{{if(d&&typeof w.update==='function'){{try{{w.update(JSON.stringify(d))}}catch(e){{w.update(d)}}}}}}catch(e){{console.error(e)}}\
try{{if(act&&typeof w[act]==='function')w[act]()}}catch(e){{console.error(e)}}}}go()}})({data},{act})"
    )
}

/// file:// link of a local template
pub fn file_url(path: &str) -> String {
    let p = std::path::Path::new(path);
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf()) };
    let mut s = String::from("file://");
    for c in abs.to_string_lossy().chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '/' | '-' | '_' | '.' | '~' => s.push(c),
            _ => {
                let mut b = [0u8; 4];
                for byte in c.encode_utf8(&mut b).bytes() {
                    s.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    s
}

/// a template page kept warm while the HTML design is chosen
pub struct Template {
    pub page: WebPage,
    pub key: (String, u32, u32),
    /// what was last sent with update()
    sent: String,
    playing: bool,
    /// stop() was called: keep the layer until the out animation is over
    stopping: Option<Instant>,
    /// the manifest, when the file is an OGraf graphic
    pub ograf: Option<crate::ograf::Manifest>,
    /// why the graphic could not be opened
    pub error: Option<String>,
}

/// how long a template gets for its out animation
const STOP_SECS: f64 = 1.5;

impl Template {
    pub fn open(path: &str, w: u32, h: u32) -> Self {
        let key = (path.to_string(), w, h);
        if crate::ograf::is_ograf(path) {
            return match crate::ograf::write_host(path, w, h) {
                Ok((host, m)) => Self { page: WebPage::open_template(&file_url(&host.to_string_lossy()), w, h), key, sent: String::new(), playing: false, stopping: None, ograf: Some(m), error: None },
                Err(e) => Self { page: WebPage::open_transparent("about:blank", w, h), key, sent: String::new(), playing: false, stopping: None, ograf: None, error: Some(e) },
            };
        }
        Self { page: WebPage::open_transparent(&file_url(path), w, h), key, sent: String::new(), playing: false, stopping: None, ograf: None, error: None }
    }

    /// run an OGraf custom action
    pub fn custom_action(&self, id: &str) {
        let id = serde_json::Value::from(id).to_string();
        self.page.eval(&format!("window.ografAction&&window.ografAction({id})"));
    }

    /// follow the lower third: play when it is switched on, update when the text changes, stop when off
    pub fn follow(&mut self, on: bool, data: &str) {
        if on {
            if !self.playing {
                self.playing = true;
                self.stopping = None;
                self.sent = data.to_string();
                self.page.eval(&template_js(Some(data), Some("play")));
            } else if self.sent != data {
                self.sent = data.to_string();
                self.page.eval(&template_js(Some(data), None));
            }
        } else if self.playing {
            self.playing = false;
            self.stopping = Some(Instant::now());
            self.page.eval(&template_js(None, Some("stop")));
        }
    }

    /// step a multi-step template
    pub fn next(&self) {
        self.page.eval(&template_js(None, Some("next")));
    }

    /// load the file again (after editing it)
    pub fn reload(&mut self) {
        if let Some(m) = &self.ograf {
            // the manifest may have changed too: write the host page again
            if let Ok((_, nm)) = crate::ograf::write_host(&self.key.0, self.key.1, self.key.2) {
                if nm != *m {
                    self.ograf = Some(nm);
                }
            }
        }
        self.playing = false;
        self.stopping = None;
        self.sent.clear();
        self.page.reload();
    }

    /// on air: playing, or still animating out
    pub fn visible(&self) -> bool {
        self.playing || self.stopping.is_some_and(|t| t.elapsed() < Duration::from_secs_f64(STOP_SECS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_spx_definition() {
        let html = r#"<script>
        window.SPXGCTemplateDefinition = {
            "description": "Lower third {blue}",
            "playmode": "lasting",
            "DataFields": [
                { "field": "f0", "ftype": "textfield", "title": "Tên", "value": "" },
                { "field": "f1", "ftype": "textfield", "title": "Chức danh", "value": "" },
                { "field": "f2", "ftype": "dropdown", "title": "Màu", "value": "blue" },
                { "field": "f9", "ftype": "instruction", "value": "Ghi chú" },
                { "field": "f3", "ftype": "number", "title": "Thời gian", "value": 5 }
            ]
        };
        </script>"#;
        let i = parse_template_info(html);
        assert_eq!(i.description, "Lower third {blue}");
        assert_eq!(i.f0.as_deref(), Some("Tên"));
        assert_eq!(i.fields.len(), 2);
        assert_eq!(i.fields[0], Field { id: "f2".into(), title: "Màu".into(), value: "blue".into() });
        assert_eq!(i.fields[1].value, "5");
        assert_eq!(parse_template_info("<html>no definition</html>"), TemplateInfo::default());
    }

    #[test]
    fn data_and_js() {
        let d = template_data("An \"B\"", "CEO", &[("f2".into(), "x".into())]);
        let v: serde_json::Value = serde_json::from_str(&d).unwrap();
        assert_eq!(v["f0"], "An \"B\"");
        assert_eq!(v["f1"], "CEO");
        assert_eq!(v["f2"], "x");
        let js = template_js(Some(&d), Some("play"));
        assert!(js.contains("\"play\"") && js.contains("w.update(JSON.stringify(d))"));
        assert!(template_js(None, Some("stop")).ends_with("(null,\"stop\")"));
        assert_eq!(file_url("/a b/Tên.html"), "file:///a%20b/T%C3%AAn.html");
    }
}

/// needs FFmpeg and a Chromium browser: `cargo test --lib titlemedia -- --ignored`
#[cfg(test)]
mod live_tests {
    use super::*;

    fn wait_frame(src: &Source, secs: f64, ok: impl Fn(&[u8]) -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed().as_secs_f64() < secs {
            if let Some(f) = src.latest() {
                if ok(&f.data) {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn see_through(d: &[u8]) -> bool {
        d.chunks_exact(4).any(|p| p[3] == 0) && d.chunks_exact(4).any(|p| p[3] == 255)
    }

    #[test]
    #[ignore]
    fn alpha_videos_keep_their_transparency() {
        let dir = std::env::temp_dir().join("hds-clip-test");
        std::fs::create_dir_all(&dir).unwrap();
        // a box moving on a transparent background, in the two usual formats
        let src = "color=c=black@0.0:s=320x180:d=2,format=rgba,drawbox=x=20:y=40:w=120:h=60:color=orange@1:t=fill:replace=1";
        for (name, codec) in [("a.webm", vec!["-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p"]), ("a.mov", vec!["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le"])] {
            let out = dir.join(name);
            let ok = std::process::Command::new("ffmpeg").args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", src]).args(&codec).arg(&out).status().unwrap();
            assert!(ok.success(), "encode {name}");
            let clip = Clip::start(out.to_str().unwrap(), false, 640, 360).unwrap();
            assert!(wait_frame(&clip.source, 5.0, see_through), "{name}: no transparent frame");
            assert_eq!(clip.note(), None, "{name}");
        }
        // a video without alpha is reported
        let out = dir.join("b.mp4");
        assert!(std::process::Command::new("ffmpeg").args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=s=320x180:d=1", "-pix_fmt", "yuv420p"]).arg(&out).status().unwrap().success());
        let clip = Clip::start(out.to_str().unwrap(), false, 640, 360).unwrap();
        let t = Instant::now();
        while clip.note().is_none() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(clip.note().unwrap_or_default().contains("alpha"));
    }

    #[test]
    #[ignore]
    fn html_template_plays_on_a_transparent_page() {
        let dir = std::env::temp_dir().join("hds-tpl-test");
        std::fs::create_dir_all(&dir).unwrap();
        let html = r#"<!doctype html><html><head><style>body{margin:0}#b{position:absolute;left:40px;top:200px;width:400px;height:80px;background:#f37021;display:none;color:#fff;font:40px sans-serif}</style>
<script>window.SPXGCTemplateDefinition={"description":"Test","DataFields":[{"field":"f0","ftype":"textfield","title":"Tên","value":""}]};
function update(s){var d=JSON.parse(s);document.getElementById('b').textContent=d.f0}
function play(){document.getElementById('b').style.display='block'}
function stop(){document.getElementById('b').style.display='none'}</script></head><body><div id="b"></div></body></html>"#;
        let path = dir.join("Mẫu thử.html");
        std::fs::write(&path, html).unwrap();
        let mut t = Template::open(path.to_str().unwrap(), 640, 360);
        // before play: only transparent frames
        std::thread::sleep(Duration::from_secs(3));
        assert!(t.page.status().label().is_empty(), "status: {}", t.page.status().label());
        t.follow(true, &template_data("An", "CEO", &[]));
        assert!(wait_frame(&t.page.source, 10.0, see_through), "the template did not play over a transparent background");
        let f = t.page.source.latest().unwrap();
        let px = |x: usize, y: usize| f.data[(y * 640 + x) * 4..][..4].to_vec();
        assert_eq!(px(5, 5)[3], 0);
        assert_eq!(px(300, 270), vec![0xf3, 0x70, 0x21, 255]);
        t.follow(false, "");
        assert!(wait_frame(&t.page.source, 5.0, |d| d.chunks_exact(4).all(|p| p[3] == 0)), "stop() did not clear the page");
        assert!(t.visible(), "kept on air for the out animation");
    }
}
