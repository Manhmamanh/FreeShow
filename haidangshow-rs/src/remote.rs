//! LAN control: a small HTTP server so a phone (built-in web remote), Bitfocus Companion,
//! Stream Deck, a scoreboard app or any tool able to call a URL can drive the mixer:
//! scores, lower third, ticker, timer, overlays on/off, CUT/AUTO, sources, pages.
//!
//! Every request must carry the access key (`k=`), shown in the app with a QR code.
//!   GET /?k=KEY                     phone remote (web page)
//!   GET /api/state?k=KEY            current state (JSON)
//!   GET /api/cmd?k=KEY&action=…     run a command (see README for the list)
//!   GET /score?k=KEY                scorekeeper page (tap a side = that side won the rally)
//!   GET /overlay?k=KEY              transparent overlay page for OBS Browser Source
//!   GET /draw?k=KEY                 tablet page: draw / circle / annotate over the live program
//!   GET /deck?k=KEY                 Stream Deck style key grid (pages of 5 x 3 keys, editable)
//!   GET /program.jpg?k=KEY&n=N      latest program picture (204 when unchanged)

use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use crate::gpu::ProgramTap;
use crate::overlay::OverlayTap;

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
    pub fn start(port: u16, key: &str, tap: Arc<OverlayTap>, program: Arc<ProgramTap>) -> Result<Self, String> {
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Không mở được cổng {port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let (tx, rx) = crossbeam_channel::unbounded();
        let state = Arc::new(Mutex::new("{}".to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp, k) = (state.clone(), stop.clone(), key.to_string());
        let guard = Arc::new(Mutex::new(Guard::default()));
        std::thread::Builder::new()
            .name("remote".into())
            .spawn(move || {
                while !sp.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            if guard.lock().unwrap().blocked(peer.ip(), Instant::now()) {
                                let _ = stream.set_nonblocking(false);
                                respond(&mut stream, "429 Too Many Requests", "text/plain; charset=utf-8", "Nhập sai mã quá nhiều lần. Đợi 1 phút rồi quét lại mã QR.".as_bytes());
                                continue;
                            }
                            let (tx, st, k, tap, program, guard) = (tx.clone(), st.clone(), k.clone(), tap.clone(), program.clone(), guard.clone());
                            std::thread::spawn(move || handle(stream, &k, &tx, &st, &tap, &program, &guard, peer.ip()));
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

/// random 8-character access key (older 6-character keys keep working)
pub fn new_key() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut r = rand::thread_rng();
    (0..8).map(|_| CHARS[r.gen_range(0..CHARS.len())] as char).collect()
}

/// wrong keys per address: 10 misses within a minute lock that address out for a minute,
/// so the key cannot be guessed by trying
#[derive(Default)]
struct Guard {
    misses: HashMap<IpAddr, (u32, Instant)>,
}

impl Guard {
    const MAX_MISSES: u32 = 10;
    const WINDOW: Duration = Duration::from_secs(60);

    fn blocked(&mut self, ip: IpAddr, now: Instant) -> bool {
        match self.misses.get(&ip) {
            Some((n, since)) if now.duration_since(*since) < Self::WINDOW => *n >= Self::MAX_MISSES,
            Some(_) => {
                self.misses.remove(&ip);
                false
            }
            None => false,
        }
    }

    fn record(&mut self, ip: IpAddr, ok: bool, now: Instant) {
        if ok {
            return;
        }
        let e = self.misses.entry(ip).or_insert((0, now));
        if now.duration_since(e.1) >= Self::WINDOW {
            *e = (0, now);
        }
        e.0 += 1;
        if e.0 >= Self::MAX_MISSES {
            // the lock-out runs a full minute from the last miss
            e.1 = now;
        }
        if self.misses.len() > 4096 {
            self.misses.retain(|_, (_, since)| now.duration_since(*since) < Self::WINDOW);
        }
    }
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
    respond_with(stream, status, kind, "", body)
}

fn respond_with(stream: &mut TcpStream, status: &str, kind: &str, extra: &str, body: &[u8]) {
    let _ = stream.set_nodelay(true);
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: X-Frame\r\nCache-Control: no-store\r\n{extra}Connection: close\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

/// answers one request; a wrong access key counts as a miss for `peer`
#[allow(clippy::too_many_arguments)]
fn handle(mut stream: TcpStream, key: &str, tx: &Sender<Command>, state: &Mutex<String>, tap: &OverlayTap, program: &ProgramTap, guard: &Mutex<Guard>, peer: IpAddr) {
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
        // an empty request (connection opened then closed) is not a guess
        if !method.is_empty() {
            guard.lock().unwrap().record(peer, false, Instant::now());
        }
        return respond(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", "Sai mã truy cập (k=…). Quét lại mã QR trong app Haidangshow.".as_bytes());
    }
    params.remove("k");
    match path {
        "/" | "/remote" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", REMOTE_HTML.as_bytes()),
        "/score" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", SCORE_HTML.as_bytes()),
        "/overlay" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", OVERLAY_HTML.as_bytes()),
        "/draw" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", DRAW_HTML.as_bytes()),
        // tally light for a camera operator: red on air, green in preview
        "/tally" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", TALLY_HTML.as_bytes()),
        // Stream Deck style key grid; deck.js is shared with the Stream Deck plugin
        "/deck" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", DECK_HTML.as_bytes()),
        "/deck.js" => respond(&mut stream, "200 OK", "text/javascript; charset=utf-8", DECK_JS.as_bytes()),
        "/program.jpg" => {
            let have = params.get("n").and_then(|n| n.parse().ok()).unwrap_or(0);
            let w = params.get("w").and_then(|n| n.parse().ok()).unwrap_or(1280u32).clamp(320, 1920);
            match program.jpeg(have, w) {
                Some((n, jpg)) => respond_with(&mut stream, "200 OK", "image/jpeg", &format!("X-Frame: {n}\r\n"), &jpg),
                None => respond(&mut stream, "204 No Content", "text/plain", b""),
            }
        }
        "/overlay.png" => {
            let have = params.get("n").and_then(|n| n.parse().ok()).unwrap_or(0);
            match tap.png(have) {
                Some((n, png)) => respond_with(&mut stream, "200 OK", "image/png", &format!("X-Frame: {n}\r\n"), &png),
                None => respond(&mut stream, "204 No Content", "text/plain", b""),
            }
        }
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

const TALLY_HTML: &str = r##"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes"><title>Tally · Haidangshow</title>
<style>
*{box-sizing:border-box;margin:0;font-family:-apple-system,system-ui,"Segoe UI",Roboto,sans-serif}
html,body{height:100%;background:#0b1220;color:#fff;overflow:hidden}
#one{position:fixed;inset:0;display:none;flex-direction:column;align-items:center;justify-content:center;gap:2vh;transition:background .15s;text-align:center;padding:4vw}
#one.pgm{background:#e5293f}#one.pvw{background:#14a058}#one.off{background:#111827}
#state{font-size:min(16vw,22vh);font-weight:900;letter-spacing:.04em;line-height:1;white-space:nowrap;max-width:100%}
#name{font-size:min(8vw,7vh);font-weight:700;opacity:.95}
#hint{position:fixed;bottom:max(12px,env(safe-area-inset-bottom));left:0;right:0;text-align:center;font-size:13px;opacity:.6}
#pick{padding:18px;max-width:760px;margin:auto}
h1{font-size:20px;margin:6px 0 4px}p{opacity:.7;font-size:14px;margin-bottom:14px}
#list{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:10px}
#list button{padding:18px 10px;border-radius:12px;border:2px solid #24314d;background:#131c2e;color:#fff;font-size:16px;font-weight:600;text-align:left}
#list button.pgm{border-color:#e5293f;background:#3a1119}#list button.pvw{border-color:#14a058;background:#0f2e20}
#list small{display:block;font-weight:400;opacity:.65;font-size:12px;margin-top:4px}
#st{position:fixed;top:8px;right:12px;font-size:12px;opacity:.8}
</style></head><body>
<div id="st">…</div>
<div id="pick"><h1>Đèn Tally</h1><p>Chọn camera của bạn. Màn hình chuyển ĐỎ khi đang lên sóng, XANH khi ở Preview. Để điện thoại cạnh camera, bật độ sáng tối đa và tắt tự khoá màn hình.</p><div id="list"></div></div>
<div id="one" class="off"><div id="state">—</div><div id="name"></div><div id="hint">Chạm 2 lần để chọn camera khác</div></div>
<script>
const Q=new URLSearchParams(location.search),K=Q.get('k')||'';let S={},sel=Q.get('n')?+Q.get('n'):(+localStorage.getItem('tally_n')||0),last='';
const $=i=>document.getElementById(i);
function status(i){if((S.onair||[]).includes(i.id))return'pgm';if(S.preview===i.id)return'pvw';return'off'}
function draw(){const ins=S.inputs||[];if(sel){const i=ins.find(x=>x.n===sel);$('pick').style.display='none';$('one').style.display='flex';
 if(!i){$('one').className='off';$('state').textContent='—';$('name').textContent='Nguồn '+sel+' không còn';return}
 const s=status(i);$('one').className=s;$('state').textContent=s==='pgm'?'ON AIR':s==='pvw'?'PREVIEW':'—';$('name').textContent=i.n+'. '+i.name;
 if(s==='pgm'&&last!=='pgm'&&navigator.vibrate)navigator.vibrate([200,80,200]);last=s;document.title=(s==='pgm'?'🔴 ':s==='pvw'?'🟢 ':'')+i.name}
 else{$('pick').style.display='block';$('one').style.display='none';const L=$('list');L.innerHTML='';ins.forEach(i=>{const b=document.createElement('button');b.className=status(i);b.innerHTML=i.n+'. '+i.name.replace(/</g,'&lt;')+'<small>'+i.kind+'</small>';b.onclick=()=>{sel=i.n;localStorage.setItem('tally_n',sel);lock();draw()};L.appendChild(b)})}}
async function poll(){try{const r=await fetch('/api/state?k='+K,{cache:'no-store'});S=await r.json();draw();$('st').textContent='●';$('st').style.color='#9fffc0'}catch(e){$('st').textContent='mất kết nối';$('st').style.color='#ffd0d0'}}
let wl=null;async function lock(){try{if('wakeLock'in navigator&&!wl)wl=await navigator.wakeLock.request('screen')}catch(e){}}
$('one').ondblclick=()=>{sel=0;localStorage.removeItem('tally_n');draw()};
document.addEventListener('visibilitychange',()=>{if(document.visibilityState==='visible'){wl=null;lock()}});
poll();setInterval(poll,300);
</script></body></html>"##;

const DECK_HTML: &str = include_str!("../assets/deck/deck.html");
const DECK_JS: &str = include_str!("../assets/deck/deck.js");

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

<div class="card"><h2>Bố cục khung hình</h2>
<div class="row" id="lay"><button data-k="full" onclick="cmd('layout',{kind:'full'})">Toàn màn hình</button><button data-k="split" onclick="cmd('layout',{kind:'split'})">Chia đôi</button><button data-k="wide" onclick="cmd('layout',{kind:'wide'})">Nội dung lớn</button></div>
<div class="row" id="lay2"><button data-k="sidebar" onclick="cmd('layout',{kind:'sidebar'})">Cột khách</button><button data-k="grid" onclick="cmd('layout',{kind:'grid'})">Lưới khách</button><button onclick="cmd('layout',{side:S.layout?.left?'right':'left'})">↔ Đổi bên</button></div>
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
document.querySelectorAll('#lay button,#lay2 button').forEach(b=>{if(b.dataset.k)b.classList.toggle('on',S.layout?.kind===b.dataset.k)});
const box=srcs;box.innerHTML='';(S.inputs||[]).forEach(i=>{const b=document.createElement('button');b.textContent=i.n+'. '+i.name;
if(i.id===S.program)b.className='pgm';else if(i.id===S.preview)b.className='pvw';b.onclick=()=>cmd('preview',{n:i.n});box.appendChild(b)})}
poll();setInterval(poll,1000);
</script></body></html>"##;

/// tablet page (iPad + Apple Pencil, or a finger): draw, circle, underline, arrows, frames and
/// text callouts over the live program; strokes show on the output as they are drawn
const DRAW_HTML: &str = r##"<!doctype html>
<html lang="vi"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no,viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes">
<title>Haidangshow · Bàn diễn giả</title>
<style>
:root{--navy:#003A70;--orange:#F37021;--bg:#0b1220;--card:#121c30;--line:#2a3a5a;--text:#e8eef8;--muted:#8a9bb8}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;-webkit-user-select:none;user-select:none;-webkit-touch-callout:none}
html,body{margin:0;height:100%;background:var(--bg);color:var(--text);font:14px/1.3 -apple-system,system-ui,Segoe UI,Roboto,sans-serif;overflow:hidden;overscroll-behavior:none}
#bar{display:flex;flex-wrap:wrap;gap:6px;align-items:center;padding:8px 10px;background:var(--card);border-bottom:1px solid var(--line)}
#bar .g{display:flex;gap:4px;align-items:center}#bar .sep{width:1px;height:30px;background:var(--line);margin:0 2px}
button{min-width:44px;height:40px;border:0;border-radius:9px;background:#1a263e;color:var(--text);font-size:14px;font-weight:600;padding:0 10px}
button.on{background:var(--orange);color:#fff}button:active{transform:scale(.96)}
.sw{width:30px;height:30px;min-width:30px;border-radius:50%;border:2px solid #0000;padding:0}.sw.on{border-color:#fff;box-shadow:0 0 0 2px var(--orange)}
#st{margin-left:auto;font-size:12px;color:var(--muted)}
#bar2{display:flex;flex-wrap:wrap;gap:6px;align-items:center;padding:6px 10px;background:#0f1828;border-bottom:1px solid var(--line)}
#bar2 .lbl{font-size:11px;color:var(--muted);text-transform:uppercase;letter-spacing:.05em}#bar2 .g{display:flex;gap:4px;flex-wrap:wrap}
button.big{min-width:64px;font-size:20px}button.pgm{background:#e5293f;color:#fff}
#bar,#bar2{position:relative;z-index:2}
#wrap{position:absolute;left:0;right:0;bottom:0;display:flex;align-items:center;justify-content:center}
#stage{position:relative;background:#000;box-shadow:0 0 0 1px var(--line);touch-action:none}
#stage img,#stage canvas{position:absolute;inset:0;width:100%;height:100%}
#stage img{object-fit:fill;pointer-events:none}
#hint{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;color:var(--muted);pointer-events:none;text-align:center;padding:20px}
/* clean view: toolbars hidden, a small floating pill keeps the essentials */
body.min #bar,body.min #bar2{display:none}
#mini{position:fixed;top:max(10px,env(safe-area-inset-top));right:max(10px,env(safe-area-inset-right));z-index:5;display:none;gap:6px;align-items:center;background:#121c30d9;padding:6px;border-radius:14px;box-shadow:0 4px 18px #0008;-webkit-backdrop-filter:blur(8px);backdrop-filter:blur(8px);transition:opacity .4s}
body.min #mini{display:flex}#mini.idle{opacity:.35}
#mini button{height:44px;min-width:48px}#mini .dot{width:12px;height:12px;border-radius:50%;margin:0 4px;flex:none}
#toast{position:fixed;left:50%;bottom:24px;transform:translateX(-50%);background:#121c30;border:1px solid var(--line);padding:10px 14px;border-radius:12px;z-index:9;display:none;max-width:90vw;text-align:center}
</style></head><body>
<div id="bar">
 <div class="g" id="tools"></div><span class="sep"></span>
 <div class="g" id="colors"></div><span class="sep"></span>
 <div class="g" id="widths"></div><span class="sep"></span>
 <div class="g"><button onclick="cmd('ink',{op:'undo'})">↺ Hoàn tác</button><button onclick="cmd('ink',{op:'clear'})">Xoá hết</button></div><span class="sep"></span>
 <div class="g"><button id="pen" onclick="penOnly=!penOnly;this.classList.toggle('on',penOnly)" title="Chỉ nhận Apple Pencil, bỏ qua tay chạm (chống chạm nhầm bằng lòng bàn tay)">✎ Chỉ bút</button></div><span class="sep"></span>
 <div class="g"><button id="fs" onclick="full()" title="Toàn màn hình">⛶ Toàn màn hình</button><button onclick="mini(true)" title="Ẩn các thanh nút, chỉ còn hình để vẽ">▲ Ẩn thanh</button></div>
 <span id="st">đang kết nối…</span>
</div>
<div id="bar2">
 <div class="g"><button class="big" onclick="cmd('page',{delta:-1})">◀</button><button class="big" onclick="cmd('page',{delta:1})">▶</button></div><span class="sep"></span>
 <span class="lbl">Lên sóng</span><div class="g" id="srcs"></div><span class="sep"></span>
 <span class="lbl">Bố cục</span><div class="g" id="lays"></div>
</div>
<div id="mini"><span class="dot" id="dot"></span><button onclick="cmd('page',{delta:-1})">◀</button><button onclick="cmd('page',{delta:1})">▶</button><button onclick="cmd('ink',{op:'undo'})" title="Hoàn tác">↺</button><button id="mtool" onclick="cycleTool()" title="Đổi công cụ">Bút</button><button onclick="full()" title="Toàn màn hình">⛶</button><button onclick="mini(false)" title="Hiện các thanh nút">☰ Hiện</button></div>
<div id="toast"></div>
<div id="wrap"><div id="stage"><img id="pic" alt=""><canvas id="cv"></canvas><div id="hint">Đang chờ hình Program…</div></div></div>
<script>
const K=new URLSearchParams(location.search).get('k')||'';
const TOOLS=[['pen','Bút'],['highlighter','Dạ quang'],['circle','Khoanh'],['underline','Gạch chân'],['arrow','Mũi tên'],['rect','Khung'],['text','Chữ'],['eraser','Tẩy']];
const COLORS=['e5293f','f37021','ffd600','1fae5c','2f80ed','003a70','ffffff','111111'];
const WIDTHS=[[4,'Mảnh'],[7,'Vừa'],[12,'Đậm']];
const LAYS=[['full','Toàn màn hình'],['split','Chia đôi'],['wide','Nội dung lớn'],['sidebar','Cột khách'],['grid','Lưới khách']];
let tool='pen',color='e5293f',width=7,penOnly=false,aspect=16/9,frame=0,cur=null,seq=0,busy=false,queued=null;
const $=id=>document.getElementById(id);
function chips(box,list,get,set,render){box.innerHTML='';list.forEach(v=>{const b=document.createElement('button');render(b,v);b.onclick=()=>{set(v);chips(box,list,get,set,render)};if(get(v))b.classList.add('on');box.appendChild(b)})}
function ui(){chips($('tools'),TOOLS,v=>v[0]===tool,v=>tool=v[0],(b,v)=>b.textContent=v[1]);
chips($('colors'),COLORS,v=>v===color,v=>color=v,(b,v)=>{b.className='sw';b.style.background='#'+v});
chips($('widths'),WIDTHS,v=>v[0]===width,v=>width=v[0],(b,v)=>b.textContent=v[1])}
ui();
const stage=$('stage'),cv=$('cv'),ctx=cv.getContext('2d');
// sources and layouts: one tap = on air (with the app's transition)
let S={},sig='';
async function state(){try{const r=await fetch('/api/state?k='+K);S=await r.json()}catch(e){}
const key=JSON.stringify([S.inputs,S.program,S.layout]);if(key!==sig){sig=key;
const box=$('srcs');box.innerHTML='';(S.inputs||[]).slice(0,10).forEach(i=>{const b=document.createElement('button');b.textContent=i.name;if(i.id===S.program)b.className='pgm';b.onclick=()=>{cmd('program',{n:i.n,tr:'auto'});setTimeout(state,300)};box.appendChild(b)});
const lb=$('lays');lb.innerHTML='';LAYS.forEach(([k,t])=>{const b=document.createElement('button');b.textContent=t;if(S.layout?.kind===k)b.className='on';b.onclick=()=>{cmd('layout',{kind:k});setTimeout(state,300)};lb.appendChild(b)});fit()}
setTimeout(state,1000)}
function fit(){const min=document.body.classList.contains('min');const top=min?0:$('bar').offsetHeight+$('bar2').offsetHeight;$('wrap').style.top=top+'px';const pad=min?0:12;const W=innerWidth-pad,H=innerHeight-top-pad;let w=W,h=W/aspect;if(h>H){h=H;w=H*aspect}
stage.style.width=w+'px';stage.style.height=h+'px';const r=devicePixelRatio||1;cv.width=w*r;cv.height=h*r;ctx.setTransform(r,0,0,r,0,0);redraw()}
addEventListener('resize',fit);
// clean view + full screen (remembered on this device)
function toast(t){const e=$('toast');e.textContent=t;e.style.display='block';clearTimeout(toast.t);toast.t=setTimeout(()=>e.style.display='none',4500)}
function mini(on){document.body.classList.toggle('min',on);try{localStorage.setItem('hds-min',on?'1':'')}catch(e){}$('mtool').textContent=(TOOLS.find(t=>t[0]===tool)||['','Bút'])[1];wake();setTimeout(fit,30)}
function isFull(){return document.fullscreenElement||document.webkitFullscreenElement}
function full(){const d=document.documentElement;
 if(isFull()){(document.exitFullscreen||document.webkitExitFullscreen).call(document);return}
 const f=d.requestFullscreen||d.webkitRequestFullscreen;
 if(f){Promise.resolve(f.call(d)).then(()=>setTimeout(fit,200)).catch(()=>toast('Trình duyệt không cho toàn màn hình. Trên iPad: nút Chia sẻ → Thêm vào MH chính, rồi mở từ biểu tượng đó.'))}
 else{toast('Trên iPhone/iPad: nút Chia sẻ → Thêm vào MH chính, rồi mở từ biểu tượng đó để xem toàn màn hình.')}}
['fullscreenchange','webkitfullscreenchange'].forEach(n=>document.addEventListener(n,()=>{$('fs').classList.toggle('on',!!isFull());setTimeout(fit,150)}));
function cycleTool(){const order=['pen','highlighter','circle','underline','arrow','eraser'];tool=order[(order.indexOf(tool)+1)%order.length];ui();$('mtool').textContent=(TOOLS.find(t=>t[0]===tool)||['',''])[1]}
function wake(){$('mini').classList.remove('idle');clearTimeout(wake.t);wake.t=setTimeout(()=>$('mini').classList.add('idle'),3000)}
$('mini').addEventListener('pointerdown',wake);
try{if(localStorage.getItem('hds-min'))document.body.classList.add('min')}catch(e){}
function q(p){return Math.round(p[0]*10000)+','+Math.round(p[1]*10000)}
async function cmd(a,p={}){try{await fetch('/api/cmd?'+new URLSearchParams({k:K,action:a,...p}))}catch(e){}}
// one request at a time; while busy only the newest version of the stroke waits
function send(s,done){const pts=s.pts.length>1500?s.pts.filter((_,i)=>i%Math.ceil(s.pts.length/1500)===0||i===s.pts.length-1):s.pts;
const p={id:s.id,tool:s.tool,color:s.color,w:s.w,pts:pts.map(q).join(';')};if(s.text)p.text=s.text;if(done)p.done=1;
if(busy){queued=p;return}go(p)}
async function go(p){busy=true;try{await fetch('/api/cmd?'+new URLSearchParams({k:K,action:'ink_stroke',...p}))}catch(e){}busy=false;if(queued){const n=queued;queued=null;go(n)}}
let lastSend=0;
function pos(e){const r=stage.getBoundingClientRect();return[Math.min(1,Math.max(0,(e.clientX-r.left)/r.width)),Math.min(1,Math.max(0,(e.clientY-r.top)/r.height))]}
function ok(e){return!(penOnly&&e.pointerType==='touch')}
stage.addEventListener('pointerdown',e=>{if(!ok(e))return;e.preventDefault();stage.setPointerCapture(e.pointerId);const p=pos(e);
if(tool==='text'){const t=prompt('Nội dung chú thích');if(t&&t.trim()){send({id:'t'+Date.now(),tool,color,w:width,pts:[p],text:t.trim()},true)}return}
cur={id:'s'+Date.now()+'-'+(seq++),tool,color,w:width,pts:[p]};if(tool!=='pen'&&tool!=='highlighter'&&tool!=='eraser')cur.pts=[p,p];redraw()});
stage.addEventListener('pointermove',e=>{if(!cur||!ok(e))return;e.preventDefault();
const evs=e.getCoalescedEvents?e.getCoalescedEvents():[e];
for(const ev of evs){const p=pos(ev);if(cur.pts.length===2&&!['pen','highlighter','eraser'].includes(cur.tool)){cur.pts[1]=p}else{const l=cur.pts[cur.pts.length-1];if(Math.hypot((p[0]-l[0])*aspect,p[1]-l[1])>0.002)cur.pts.push(p)}}
redraw();const now=performance.now();if(now-lastSend>70){lastSend=now;send(cur,false)}});
function end(e){if(!cur)return;const s=cur;cur=null;
const a=s.pts[0],b=s.pts[s.pts.length-1];if(s.pts.length===2&&Math.hypot((b[0]-a[0])*aspect,b[1]-a[1])<0.01&&s.tool!=='eraser'){redraw();return}
send(s,true);drafts.push({s,t:performance.now()});redraw()}
stage.addEventListener('pointerup',end);stage.addEventListener('pointercancel',end);
// strokes stay drawn here until the program picture carries them
let drafts=[];
function draw(s){const W=stage.clientWidth,H=stage.clientHeight,P=s.pts.map(p=>[p[0]*W,p[1]*H]);const lw=Math.max(1.5,s.w*H/1080);
ctx.lineCap='round';ctx.lineJoin='round';ctx.strokeStyle='#'+s.color;ctx.fillStyle='#'+s.color;ctx.lineWidth=lw;ctx.globalAlpha=1;
if(s.tool==='eraser'){ctx.strokeStyle='rgba(255,255,255,.5)';ctx.lineWidth=H*0.06;ctx.setLineDash([])}
if(s.tool==='highlighter'){ctx.globalAlpha=.38;ctx.lineWidth=lw*3.2;ctx.lineCap='square'}
const[a,b]=[P[0],P[P.length-1]];ctx.beginPath();
if(s.tool==='circle'){ctx.ellipse((a[0]+b[0])/2,(a[1]+b[1])/2,Math.abs(b[0]-a[0])/2,Math.abs(b[1]-a[1])/2,0,0,Math.PI*2);ctx.stroke()}
else if(s.tool==='rect'){ctx.strokeRect(Math.min(a[0],b[0]),Math.min(a[1],b[1]),Math.abs(b[0]-a[0]),Math.abs(b[1]-a[1]))}
else if(s.tool==='underline'||s.tool==='arrow'){ctx.moveTo(a[0],a[1]);ctx.lineTo(b[0],b[1]);ctx.stroke();
 if(s.tool==='arrow'){const d=Math.hypot(b[0]-a[0],b[1]-a[1])||1,ux=(b[0]-a[0])/d,uy=(b[1]-a[1])/d,h=Math.min(Math.max(lw*3.6,10),d*.8),bx=b[0]-ux*h,by=b[1]-uy*h;
 ctx.beginPath();ctx.moveTo(b[0],b[1]);ctx.lineTo(bx-uy*h*.55,by+ux*h*.55);ctx.lineTo(bx+uy*h*.55,by-ux*h*.55);ctx.closePath();ctx.fill()}}
else{ctx.moveTo(a[0],a[1]);P.slice(1).forEach(p=>ctx.lineTo(p[0],p[1]));if(P.length===1)ctx.lineTo(a[0]+.1,a[1]+.1);ctx.stroke()}
ctx.globalAlpha=1}
function redraw(){ctx.clearRect(0,0,cv.width,cv.height);const now=performance.now();drafts=drafts.filter(d=>now-d.t<1500);drafts.forEach(d=>{if(d.s.tool!=='eraser')draw(d.s)});if(cur)draw(cur)}
// live program picture (only fetched while this page is open)
let url=null,fails=0;
async function poll(){try{const r=await fetch('/program.jpg?'+new URLSearchParams({k:K,n:frame,w:Math.min(1920,Math.round(stage.clientWidth*(devicePixelRatio||1)))}));
if(r.status===200){frame=+r.headers.get('X-Frame')||frame+1;const b=await r.blob();const u=URL.createObjectURL(b);const img=$('pic');img.onload=()=>{if(url)URL.revokeObjectURL(url);url=u;const a=img.naturalWidth/img.naturalHeight;if(Math.abs(a-aspect)>.01){aspect=a;fit()}$('hint').style.display='none';
 // a newer picture carries the finished strokes
 const now=performance.now();drafts=drafts.filter(d=>now-d.t<350);redraw()};img.src=u}
$('st').textContent='● trực tiếp';$('st').style.color='#1fae5c';$('dot').style.background='#1fae5c';fails=0}catch(e){if(++fails>2){$('st').textContent='mất kết nối';$('st').style.color='#e5293f';$('dot').style.background='#e5293f'}}
setTimeout(poll,document.hidden?1500:250)}
fit();poll();state();
</script></body></html>"##;

/// transparent page for OBS → Browser Source (1920 x 1080): shows the app's overlay graphics
const OVERLAY_HTML: &str = r##"<!doctype html>
<html><head><meta charset="utf-8"><title>Haidangshow Overlay</title>
<style>html,body{margin:0;background:transparent;overflow:hidden;width:100vw;height:100vh}
img{position:fixed;inset:0;width:100vw;height:100vh;object-fit:contain}</style></head><body>
<img id="a"><img id="b" style="opacity:0">
<script>
const K=new URLSearchParams(location.search).get('k')||'';let n=0,front=a,back=b,busy=false;
async function tick(){if(busy)return;busy=true;try{
const r=await fetch('/overlay.png?k='+K+'&n='+n,{cache:'no-store'});
if(r.status===200){n=+r.headers.get('X-Frame')||n+1;const u=URL.createObjectURL(await r.blob());
await new Promise(ok=>{back.onload=ok;back.onerror=ok;back.src=u});
back.style.opacity=1;front.style.opacity=0;const old=front.src;[front,back]=[back,front];if(old.startsWith('blob:'))URL.revokeObjectURL(old)}
}catch(e){}busy=false}
setInterval(tick,120);tick();
</script></body></html>"##;

/// scorekeeper page: tap the left / right half when that side wins the rally
const SCORE_HTML: &str = r##"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<meta name="apple-mobile-web-app-capable" content="yes"><meta name="theme-color" content="#0b1220">
<title>Tỷ số · Haidangshow</title>
<style>
:root{--navy:#003A70;--orange:#F37021;--bg:#0b1220;--card:#121c30;--line:#2a3a5a;--text:#e8eef8;--muted:#8a9bb8;--red:#e5293f;--green:#1fae5c;--ball:#ffd600}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;touch-action:manipulation;user-select:none;-webkit-user-select:none}
body{margin:0;background:var(--bg);color:var(--text);font:15px/1.3 -apple-system,system-ui,Segoe UI,Roboto,sans-serif;padding:10px 10px 30px}
header{display:flex;align-items:center;gap:8px;margin-bottom:10px}
header b{color:var(--orange);font-size:16px}
select,input{min-height:40px;border-radius:10px;border:1px solid var(--line);background:var(--card);color:var(--text);padding:0 10px;font-size:15px}
#st{margin-left:auto;font-size:12px;color:var(--muted)}
.board{display:grid;grid-template-columns:1fr 1fr;gap:8px}
.side{position:relative;border-radius:16px;background:var(--card);border:1px solid var(--line);padding:12px 8px 14px;text-align:center;min-height:250px;display:flex;flex-direction:column;justify-content:center;overflow:hidden;cursor:pointer}
.side:active{transform:scale(.985)}
.side .strip{position:absolute;left:0;right:0;top:0;height:8px}
.side .name{font-weight:800;font-size:18px;margin-top:6px;min-height:24px;word-break:break-word}
.side .pts{font-size:min(30vw,128px);font-weight:900;line-height:1;margin:6px 0;font-variant-numeric:tabular-nums}
.side .small{font-size:14px;color:var(--muted);min-height:18px}
.side .ball{position:absolute;top:16px;right:12px;width:22px;height:22px;border-radius:50%;background:var(--ball);box-shadow:0 0 0 3px #0008;display:none}
.side.serving .ball{display:block}
.side.flash{background:#1d3358}
.side.win{border-color:var(--orange);box-shadow:0 0 0 2px var(--orange) inset}
.hint{font-size:12px;color:var(--muted);text-align:center;margin:6px 0 10px}
.row{display:flex;gap:8px;flex-wrap:wrap;margin-top:8px}
button{flex:1;min-width:70px;min-height:50px;border:0;border-radius:12px;background:#1a263e;color:var(--text);font-size:16px;font-weight:700}
button:active{transform:scale(.97)}
.undo{background:var(--orange);color:#fff}.on{background:var(--green);color:#fff}.danger{background:#3a1520;color:#ffb3be}
.info{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:10px;margin-top:10px;text-align:center}
.info .per{font-size:20px;font-weight:800;color:var(--orange)}
.sets{display:flex;gap:6px;justify-content:center;flex-wrap:wrap;margin-top:6px}
.sets span{background:#1a263e;border-radius:8px;padding:4px 8px;font-variant-numeric:tabular-nums}
.call{font-size:18px;font-weight:800;margin-top:4px}
.clock{font-size:28px;font-weight:800;font-variant-numeric:tabular-nums}
details{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:10px;margin-top:10px}
summary{font-weight:700;color:var(--muted)}
.grid{display:grid;grid-template-columns:1fr 1fr;gap:8px;margin-top:8px}
.grid label{font-size:12px;color:var(--muted);display:block}
.grid input,.grid select{width:100%}
.hide{display:none!important}
a{color:var(--muted)}
</style></head><body>
<header><b>TỶ SỐ</b><select id="sport" onchange="cmd('sport',{name:this.value})">
<option value="football">⚽ Bóng đá</option><option value="basketball">🏀 Bóng rổ</option><option value="volleyball">🏐 Bóng chuyền</option>
<option value="tennis">🎾 Tennis</option><option value="pickleball">🥒 Pickleball</option><option value="badminton">🏸 Cầu lông</option>
<option value="tabletennis">🏓 Bóng bàn</option><option value="other">🏆 Khác</option></select>
<span id="st">đang kết nối…</span></header>

<div class="board">
<div class="side" id="A" onclick="tap('a',this)"><div class="strip" id="ca"></div><div class="ball"></div><div class="name" id="na">A</div><div class="pts" id="pa">0</div><div class="small" id="xa"></div></div>
<div class="side" id="B" onclick="tap('b',this)"><div class="strip" id="cb"></div><div class="ball"></div><div class="name" id="nb">B</div><div class="pts" id="pb">0</div><div class="small" id="xb"></div></div>
</div>
<div class="hint" id="hint">Chạm vào bên thắng pha bóng</div>

<div class="row"><button onclick="cmd('score',{team:'a',delta:-1})">−1 A</button><button class="undo" id="undo" onclick="cmd('undo')">↶ Hoàn tác</button><button onclick="cmd('score',{team:'b',delta:-1})">−1 B</button></div>

<div class="row sets-only"><button onclick="cmd('serve')">⇄ Đổi giao</button><button id="next" onclick="if(confirm('Kết thúc '+(B.set_name||'set')+' này với tỷ số hiện tại?'))cmd('next_set')">Set kế ▶</button></div>
<div class="row bb-only"><button onclick="cmd('score',{team:'a',delta:2})">A +2</button><button onclick="cmd('score',{team:'a',delta:3})">A +3</button><button onclick="cmd('score',{team:'b',delta:2})">B +2</button><button onclick="cmd('score',{team:'b',delta:3})">B +3</button></div>
<div class="row bb-only"><button onclick="cmd('foul',{team:'a'})">Lỗi A <span id="fa">0</span></button><button onclick="cmd('foul',{team:'b'})">Lỗi B <span id="fb">0</span></button><button onclick="cmd('foul',{team:'a',delta:-99});cmd('foul',{team:'b',delta:-99})">Lỗi về 0</button></div>
<div class="row fb-only"><button onclick="cmd('red',{team:'a'})">🟥 Thẻ đỏ A</button><button onclick="cmd('red',{team:'b'})">🟥 Thẻ đỏ B</button><button onclick="cmd('red',{team:'a',delta:-9});cmd('red',{team:'b',delta:-9})">Xoá thẻ</button></div>

<div class="info"><div class="per" id="per"></div><div class="call" id="call"></div><div class="sets" id="sets"></div>
<div class="clock-only"><div class="clock" id="mc">00:00</div>
<div class="row"><button class="on" id="mgo" onclick="cmd('match',{op:'toggle'})">▶ Chạy giờ</button><button onclick="cmd('match',{op:'reset'})">⟲ Về 0</button></div>
<div class="row"><input id="period" placeholder="Hiệp 1 / Q2" style="flex:1"><button style="flex:0 0 80px" onclick="setv('score.period','period')">Lưu</button></div></div></div>

<div class="row"><button id="show" onclick="cmd('show',{item:'score',on:'toggle'})">Hiện bảng</button><button onclick="cmd('swap')">⇆ Đổi bên</button><button class="danger" onclick="if(confirm('Bắt đầu trận mới? Tỷ số và các set về 0.'))cmd('score_reset')">Trận mới</button></div>

<details><summary>Đội, giải & luật</summary>
<div class="grid">
<div><label>Đội A</label><input id="ta"></div><div><label>Đội B</label><input id="tb"></div>
<div style="grid-column:1/3"><label>Giải / trận</label><input id="lg"></div>
</div>
<div class="row"><button onclick="setv('score.team_a','ta');setv('score.team_b','tb');setv('score.league','lg')">Lưu tên</button></div>
<div class="grid sets-only">
<div><label>Số set (best of)</label><select id="bo" onchange="cmd('rules',{best_of:this.value})"><option>1</option><option>3</option><option>5</option><option>7</option></select></div>
<div><label id="ptl">Điểm / set</label><input id="pt" type="number" inputmode="numeric" onchange="cmd('rules',{points:this.value})"></div>
<div><label id="lpl">Set quyết định</label><input id="lp" type="number" inputmode="numeric" onchange="cmd('rules',{last:this.value})"></div>
<div class="pk-only"><label>Kiểu tính</label><select id="so" onchange="cmd('rules',{side_out:this.value})"><option value="1">Side-out (bên giao)</option><option value="0">Rally (mọi pha)</option></select></div>
<div class="pk-only"><label>Nội dung</label><select id="db" onchange="cmd('rules',{doubles:this.value})"><option value="1">Đôi (người giao 1-2)</option><option value="0">Đơn</option></select></div>
<div class="tn-only"><label>40-40</label><select id="gp" onchange="cmd('rules',{golden:this.value})"><option value="0">AD (lợi thế)</option><option value="1">Golden point</option></select></div>
</div>
<p class="hint"><a id="rl" href="#">Mở bảng điều khiển đầy đủ</a></p>
</details>

<script>
const K=new URLSearchParams(location.search).get('k')||'';let S={},B={},editing=null,last={a:0,b:0};
rl.href='/?k='+K;
document.addEventListener('focusin',e=>editing=e.target.id);document.addEventListener('focusout',()=>editing=null);
async function cmd(a,p={}){const q=new URLSearchParams({k:K,action:a,...p});try{await fetch('/api/cmd?'+q);poll()}catch(e){}}
function setv(key,id){cmd('set',{key,value:document.getElementById(id).value});document.getElementById(id).blur()}
function tap(t,el){const now=Date.now();if(now-last[t]<300)return;last[t]=now;navigator.vibrate&&navigator.vibrate(12);
el.classList.add('flash');setTimeout(()=>el.classList.remove('flash'),150);cmd('point',{team:t})}
function val(id,v){if(editing!==id){const e=document.getElementById(id);if(e&&e.value!=String(v))e.value=v}}
function vis(cls,on){document.querySelectorAll('.'+cls).forEach(e=>e.classList.toggle('hide',!on))}
let polling=false;
async function poll(){if(polling)return;polling=true;try{const r=await fetch('/api/state?k='+K,{cache:'no-store'});S=await r.json();draw();st.textContent='● đã kết nối';st.style.color='#1fae5c'}catch(e){st.textContent='mất kết nối';st.style.color='#e5293f'}polling=false}
const hex=c=>'#'+c.map(x=>x.toString(16).padStart(2,'0')).join('');
function draw(){const o=S.overlays||{},sc=o.score||{};B=S.board||{};
if(editing!=='sport')sport.value=B.sport||'football';
na.textContent=sc.team_a||'A';nb.textContent=sc.team_b||'B';ca.style.background=hex(sc.color_a||[214,43,43]);cb.style.background=hex(sc.color_b||[30,111,217]);
pa.textContent=(B.points||[0,0])[0];pb.textContent=(B.points||[0,0])[1];
A.classList.toggle('serving',B.serve===1);document.getElementById('B').classList.toggle('serving',B.serve===2);
A.classList.toggle('win',B.winner===0);document.getElementById('B').classList.toggle('win',B.winner===1);
const sets=B.has_sets,sw=B.sets_won||[0,0],g=B.games||[0,0];
let xa='',xb='';if(B.sport==='tennis'){xa='Game '+g[0]+' · Set '+sw[0];xb='Game '+g[1]+' · Set '+sw[1]}else if(sets){xa=B.set_name+' thắng: '+sw[0];xb=B.set_name+' thắng: '+sw[1]}
if(B.sport==='basketball'){xa='Lỗi '+(sc.fouls||[0,0])[0];xb='Lỗi '+(sc.fouls||[0,0])[1]}
if(B.sport==='football'){xa=(sc.red||[0,0])[0]?'🟥×'+sc.red[0]:'';xb=(sc.red||[0,0])[1]?'🟥×'+sc.red[1]:''}
document.getElementById('xa').textContent=xa;document.getElementById('xb').textContent=xb;
fa.textContent=(sc.fouls||[0,0])[0];fb.textContent=(sc.fouls||[0,0])[1];
per.textContent=B.period||'';call.textContent=B.call?'Gọi điểm: '+B.call:'';
document.getElementById('sets').innerHTML=(B.sets||[]).map((s,i)=>'<span>'+(B.set_name||'Set')+' '+(i+1)+': '+s[0]+'-'+s[1]+'</span>').join('');
document.getElementById('next').textContent=(B.set_name||'Set')+' kế ▶';
hint.textContent=sets?'Chạm vào bên thắng pha bóng — tự tính set, giao bóng':'Chạm vào đội ghi điểm (+1)';
undo.disabled=!B.undo;undo.style.opacity=B.undo?1:.45;
vis('sets-only',sets);vis('bb-only',B.sport==='basketball');vis('fb-only',B.sport==='football');vis('clock-only',!sets);
vis('pk-only',B.sport==='pickleball');vis('tn-only',B.sport==='tennis');
mc.textContent=S.match_clock||'00:00';mgo.textContent=S.match_running?'⏸ Dừng giờ':'▶ Chạy giờ';mgo.className=S.match_running?'danger':'on';
show.textContent=sc.enabled?'✓ Bảng đang hiện':'Hiện bảng';show.className=sc.enabled?'on':'';
const r=sc.rules||{};val('bo',r.best_of||3);val('pt',r.points||0);val('lp',r.last_points||0);val('so',r.side_out?1:0);val('db',r.doubles?1:0);val('gp',r.golden_point?1:0);
ptl.textContent=B.sport==='tennis'?'Game / set':'Điểm / set';lpl.textContent=B.sport==='tennis'?'Super tie-break (0 = không)':'Điểm set quyết định';
val('ta',sc.team_a||'');val('tb',sc.team_b||'');val('lg',sc.league||'');val('period',sc.period||'')}
poll();setInterval(poll,700);document.addEventListener('visibilitychange',()=>{if(!document.hidden)poll()});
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
    fn wrong_keys_lock_out_for_a_minute() {
        let mut g = Guard::default();
        let (ip, other) = ("10.0.0.5".parse().unwrap(), "10.0.0.6".parse().unwrap());
        let t = Instant::now();
        for i in 0..Guard::MAX_MISSES {
            assert!(!g.blocked(ip, t), "blocked after {i} misses");
            g.record(ip, false, t + Duration::from_secs(1));
        }
        assert!(g.blocked(ip, t + Duration::from_secs(2)));
        assert!(!g.blocked(other, t + Duration::from_secs(2)), "other devices keep working");
        assert!(g.blocked(ip, t + Duration::from_secs(60)));
        assert!(!g.blocked(ip, t + Duration::from_secs(62)), "free again a minute after the last miss");
        // misses spread over time never lock out
        let mut g = Guard::default();
        for i in 0..30u64 {
            g.record(ip, false, t + Duration::from_secs(i * 7));
            assert!(!g.blocked(ip, t + Duration::from_secs(i * 7)));
        }
        assert_eq!(new_key().len(), 8);
    }

    #[test]
    fn server_round_trip() {
        let r = Remote::start(0, "key123", Arc::default(), Arc::default());
        // port 0 is not reachable by URL; bind a real free port instead
        drop(r);
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let r = Remote::start(port, "key123", Arc::default(), Arc::default()).unwrap();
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
        assert!(get("/score?k=key123").contains("TỶ SỐ"));
        assert!(get("/overlay?k=key123").contains("overlay.png"));
        // nothing drawn yet: no picture
        assert!(get("/overlay.png?k=key123&n=0").starts_with("HTTP/1.1 204"));
        assert!(get("/draw?k=key123").contains("ink_stroke"));
        assert!(get("/draw?k=key123").contains("Ẩn thanh"));
        assert!(get("/deck?k=key123").contains("Haidangshow Deck"));
        let js = get("/deck.js?k=key123");
        assert!(js.contains("text/javascript") && js.contains("export const ACTIONS"));
        assert!(get("/deck.js?k=wrong").starts_with("HTTP/1.1 403"));
        // no program picture yet (nothing composed in this test)
        assert!(get("/program.jpg?k=key123&n=0").starts_with("HTTP/1.1 204"));
        assert!(get("/api/cmd?k=key123&action=score&team=a&delta=1").contains("\"ok\":true"));
        let c = r.commands.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(c.action, "score");
        assert_eq!(c.get("team"), Some("a"));
    }
}
