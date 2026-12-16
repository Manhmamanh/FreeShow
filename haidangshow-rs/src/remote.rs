//! LAN control: a small HTTP server so a phone (built-in web remote), Bitfocus Companion,
//! Stream Deck, a scoreboard app or any tool able to call a URL can drive the mixer:
//! scores, lower third, ticker, timer, overlays on/off, CUT/AUTO, sources, pages.
//!
//! Every request must carry the access key (`k=`), shown in the app with a QR code.
//!   GET /?k=KEY                     phone remote (web page)
//!   GET /api/state?k=KEY            current state (JSON)
//!   GET /api/cmd?k=KEY&action=…     run a command (see README for the list)

use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub action: String,
    pub params: HashMap<String, String>,
}

impl Command {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.params.get(k).map(|s| s.as_str())
    }
}

pub struct Remote {
    pub port: u16,
    pub key: String,
    pub commands: Receiver<Command>,
    /// JSON answered to /api/state (the app refreshes it)
    pub state: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
}

impl Remote {
    pub fn start(port: u16, key: &str) -> Result<Self, String> {
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Không mở được cổng {port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let (tx, rx) = crossbeam_channel::unbounded();
        let state = Arc::new(Mutex::new("{}".to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp, k) = (state.clone(), stop.clone(), key.to_string());
        std::thread::Builder::new()
            .name("remote".into())
            .spawn(move || {
                while !sp.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (tx, st, k) = (tx.clone(), st.clone(), k.clone());
                            std::thread::spawn(move || handle(stream, &k, &tx, &st));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(30)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { port, key: key.to_string(), commands: rx, state, stop })
    }

    pub fn url(&self) -> String {
        format!("http://{}:{}/?k={}", local_ip(), self.port, self.key)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// random 6-character access key
pub fn new_key() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut r = rand::thread_rng();
    (0..6).map(|_| CHARS[r.gen_range(0..CHARS.len())] as char).collect()
}

/// this machine's address in the local network (no packet is sent)
pub fn local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.168.1.1:80")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .ok()
        .filter(|ip| ip != "0.0.0.0")
        .unwrap_or_else(|| "127.0.0.1".into())
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&').filter(|p| !p.is_empty()).map(|p| {
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        (decode(k), decode(v))
    }).collect()
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn handle(mut stream: TcpStream, key: &str, tx: &Sender<Command>, state: &Mutex<String>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = vec![0u8; 16 * 1024];
    let mut n = 0;
    while n < buf.len() {
        match stream.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(m) => {
                n += m;
                if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let line = req.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    if method == "OPTIONS" {
        return respond(&mut stream, "204 No Content", "text/plain", b"");
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut params = parse_query(query);
    if params.get("k").map(|k| k.as_str()) != Some(key) {
        return respond(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", "Sai mã truy cập (k=…). Quét lại mã QR trong app Haidangshow.".as_bytes());
    }
    params.remove("k");
    match path {
        "/" | "/remote" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", REMOTE_HTML.as_bytes()),
        "/api/state" => {
            let s = state.lock().unwrap().clone();
            respond(&mut stream, "200 OK", "application/json; charset=utf-8", s.as_bytes())
        }
        "/api/cmd" => {
            let action = params.remove("action").unwrap_or_default();
            if action.is_empty() {
                return respond(&mut stream, "400 Bad Request", "application/json", br#"{"ok":false,"error":"missing action"}"#);
            }
            let _ = tx.send(Command { action, params });
            respond(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        _ => respond(&mut stream, "404 Not Found", "text/plain", b"not found"),
    }
}

const REMOTE_HTML: &str = r##"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1">
<title>Haidangshow Remote</title>
<style>
:root{--navy:#003A70;--orange:#F37021;--bg:#0b1220;--card:#121c30;--line:#2a3a5a;--text:#e8eef8;--muted:#8a9bb8;--red:#e5293f;--green:#1fae5c}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent}
body{margin:0;background:var(--bg);color:var(--text);font:15px/1.35 -apple-system,system-ui,Segoe UI,Roboto,sans-serif;padding:12px 12px 40px}
h1{font-size:17px;margin:4px 0 12px;display:flex;align-items:center;gap:8px}h1 b{color:var(--orange)}
#st{font-size:12px;color:var(--muted);margin-left:auto}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px;margin-bottom:12px}
.card h2{font-size:13px;letter-spacing:.04em;text-transform:uppercase;color:var(--muted);margin:0 0 10px;display:flex;justify-content:space-between;align-items:center}
.row{display:flex;gap:8px;flex-wrap:wrap;align-items:center}.row+.row{margin-top:8px}
button{flex:1;min-width:64px;min-height:46px;border:0;border-radius:10px;background:#1a263e;color:var(--text);font-size:15px;font-weight:600}
button:active{transform:scale(.97)}button.on{background:var(--orange);color:#fff}
.cut{background:var(--red);color:#fff}.auto{background:var(--orange);color:#fff}
input{flex:1;min-width:0;min-height:44px;border-radius:10px;border:1px solid var(--line);background:var(--bg);color:var(--text);padding:0 12px;font-size:15px}
.score{display:grid;grid-template-columns:1fr auto 1fr;gap:10px;align-items:center;text-align:center}
.score .n{font-size:44px;font-weight:800}.team{font-weight:700}
.src button.pgm{background:var(--red);color:#fff}.src button.pvw{background:var(--green);color:#fff}
.big{font-size:34px;font-weight:800;text-align:center;margin:4px 0 8px}
.sw{min-width:56px;flex:0;font-size:12px;padding:0 10px;min-height:34px}
</style></head><body>
<h1><b>HAIDANGSHOW</b> Remote <span id="st">đang kết nối…</span></h1>

<div class="card"><h2>Chuyển cảnh</h2>
<div class="row src" id="srcs"></div>
<div class="row"><button class="cut" onclick="cmd('cut')">CUT</button><button class="auto" onclick="cmd('auto')">AUTO</button><button onclick="cmd('ftb')">FTB</button></div>
<div class="row"><button onclick="cmd('page',{delta:-1})">◀ Trang</button><button onclick="cmd('page',{delta:1})">Trang ▶</button></div>
</div>

<div class="card"><h2>Tỷ số <button class="sw" id="sw-score" onclick="tog('score')">Hiện</button></h2>
<div class="score"><div class="team" id="ta">A</div><div></div><div class="team" id="tb">B</div>
<div class="n" id="sa">0</div><div>:</div><div class="n" id="sb">0</div></div>
<div class="row"><button onclick="cmd('score',{team:'a',delta:1})">+1 A</button><button onclick="cmd('score',{team:'b',delta:1})">+1 B</button></div>
<div class="row"><button onclick="cmd('score',{team:'a',delta:-1})">−1 A</button><button onclick="cmd('score_reset')">0 : 0</button><button onclick="cmd('score',{team:'b',delta:-1})">−1 B</button></div>
<div class="row"><input id="period" placeholder="Hiệp / set"><button class="sw" onclick="set('score.period','period')">Lưu</button></div>
<div class="row"><b id="mc" style="font-size:22px;min-width:70px">00:00</b><button class="auto" id="mgo" onclick="cmd('match',{op:'toggle'})">▶ Đồng hồ trận</button><button onclick="cmd('match',{op:'reset'})">⟲ Về 0</button></div>
</div>

<div class="card"><h2>Đồng hồ <button class="sw" id="sw-timer" onclick="tog('timer')">Hiện</button></h2>
<div class="big" id="tm">00:00</div>
<div class="row"><button class="auto" id="tgo" onclick="cmd('timer',{op:'toggle'})">▶ Chạy</button><button onclick="cmd('timer',{op:'reset'})">⟲ Về đầu</button></div>
<div class="row"><input id="dur" placeholder="Thời lượng, vd 5:00 hoặc 10p"><button class="sw" onclick="set('timer.duration','dur')">Đặt</button></div>
</div>

<div class="card"><h2>Tên khách (lower third) <button class="sw" id="sw-lower" onclick="tog('lower')">Hiện</button></h2>
<div class="row"><input id="ln" placeholder="Họ tên"></div>
<div class="row"><input id="lt" placeholder="Chức danh"></div>
<div class="row"><button class="auto" onclick="lower()">Lên hình</button></div>
</div>

<div class="card"><h2>Chữ chạy <button class="sw" id="sw-ticker" onclick="tog('ticker')">Hiện</button></h2>
<div class="row"><input id="tt" placeholder="Nội dung chữ chạy"><button class="sw" onclick="set('ticker.text','tt')">Lưu</button></div>
</div>

<div class="card"><h2>Lớp phủ khác</h2>
<div class="row"><button id="sw-logo" onclick="tog('logo')">Logo</button><button id="sw-info" onclick="tog('info')">Giờ / ngày</button><button onclick="cmd('show',{item:'all',on:0})">Ẩn tất cả</button></div>
<div class="row"><button onclick="cmd('ink',{tool:'laser'})">Laser</button><button onclick="cmd('ink',{tool:'spotlight'})">Tiêu điểm</button><button onclick="cmd('ink',{op:'clear'})">Xoá nét vẽ</button><button onclick="cmd('ink',{tool:'off'})">Tắt</button></div>
</div>

<script>
const K=new URLSearchParams(location.search).get('k')||'';let S={},editing=null;
document.addEventListener('focusin',e=>editing=e.target.id);document.addEventListener('focusout',()=>editing=null);
async function cmd(a,p={}){const q=new URLSearchParams({k:K,action:a,...p});try{await fetch('/api/cmd?'+q);setTimeout(poll,120)}catch(e){}}
function tog(item){cmd('show',{item,on:'toggle'})}
function set(key,id){cmd('set',{key,value:document.getElementById(id).value});document.getElementById(id).blur()}
function lower(){cmd('lower',{name:ln.value,title:lt.value,on:1})}
function val(id,v){if(editing!==id){const e=document.getElementById(id);if(e.value!==v)e.value=v}}
async function poll(){try{const r=await fetch('/api/state?k='+K);S=await r.json();draw();st.textContent='● đã kết nối';st.style.color='#1fae5c'}catch(e){st.textContent='mất kết nối';st.style.color='#e5293f'}}
function draw(){const o=S.overlays||{};
ta.textContent=o.score?.team_a||'A';tb.textContent=o.score?.team_b||'B';sa.textContent=o.score?.score_a??0;sb.textContent=o.score?.score_b??0;
tm.textContent=S.timer||'00:00';mc.textContent=S.match_clock||'00:00';mgo.textContent=S.match_running?'⏸ Dừng trận':'▶ Đồng hồ trận';tgo.textContent=S.timer_running?'⏸ Dừng':'▶ Chạy';
for(const k of['score','timer','lower','ticker','logo','info']){const b=document.getElementById('sw-'+k);if(b){b.classList.toggle('on',!!o[k]?.enabled);if(b.classList.contains('sw'))b.textContent=o[k]?.enabled?'Đang hiện':'Hiện'}}
val('period',o.score?.period||'');val('ln',o.lower?.name||'');val('lt',o.lower?.title||'');val('tt',o.ticker?.text||'');
const box=srcs;box.innerHTML='';(S.inputs||[]).forEach(i=>{const b=document.createElement('button');b.textContent=i.n+'. '+i.name;
if(i.id===S.program)b.className='pgm';else if(i.id===S.preview)b.className='pvw';b.onclick=()=>cmd('preview',{n:i.n});box.appendChild(b)})}
poll();setInterval(poll,1000);
</script></body></html>"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query() {
        let q = parse_query("k=abc&action=set&key=lower.name&value=Nguy%E1%BB%85n+V%C4%83n+A");
        assert_eq!(q["value"], "Nguyễn Văn A");
        assert_eq!(q["action"], "set");
        assert_eq!(decode("50%"), "50%");
    }

    #[test]
    fn server_round_trip() {
        let r = Remote::start(0, "key123");
        // port 0 is not reachable by URL; bind a real free port instead
        drop(r);
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let r = Remote::start(port, "key123").unwrap();
        *r.state.lock().unwrap() = r#"{"x":1}"#.into();
        let get = |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        assert!(get("/api/state?k=wrong").starts_with("HTTP/1.1 403"));
        assert!(get("/api/state?k=key123").ends_with(r#"{"x":1}"#));
        assert!(get("/?k=key123").contains("HAIDANGSHOW"));
        assert!(get("/api/cmd?k=key123&action=score&team=a&delta=1").contains("\"ok\":true"));
        let c = r.commands.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(c.action, "score");
        assert_eq!(c.get("team"), Some("a"));
    }
}
