//! vMix-compatible tally on TCP port 8099, so Tally Arbiter, Wi-Fi tally lights and other tools
//! written for vMix show which camera is live. Read-only on purpose: it answers
//! `SUBSCRIBE TALLY`, `TALLY`, `XML` and `VERSION`; `FUNCTION` (remote control) is refused,
//! since this port has no access key (control goes through the remote API with its key).
//!
//! Tally string: one digit per input in input order, 0 = off, 1 = program, 2 = preview.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Shared {
    version: u64,
    tally: String,
    xml: String,
}

pub struct TallyServer {
    pub port: u16,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
}

/// input as seen by vMix clients
pub struct TallyInput<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub program: bool,
    pub preview: bool,
}

/// "TALLY OK" digits: 1 program, 2 preview, 0 off
pub fn tally_string(inputs: &[TallyInput]) -> String {
    inputs.iter().map(|i| if i.program { '1' } else if i.preview { '2' } else { '0' }).collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// a small vMix-style XML state (inputs, active, preview) for tools that poll `XML`
pub fn xml(inputs: &[TallyInput]) -> String {
    let mut x = String::from("<vmix><version>27.0.0.0</version><edition>Haidangshow</edition><inputs>");
    for (n, i) in inputs.iter().enumerate() {
        x.push_str(&format!("<input key=\"hds-{n}\" number=\"{}\" type=\"{}\" title=\"{}\" state=\"Running\">{}</input>", n + 1, esc(i.kind), esc(i.name), esc(i.name)));
    }
    x.push_str("</inputs>");
    let active = inputs.iter().position(|i| i.program).map(|n| n + 1).unwrap_or(0);
    let preview = inputs.iter().position(|i| i.preview).map(|n| n + 1).unwrap_or(0);
    x.push_str(&format!("<active>{active}</active><preview>{preview}</preview></vmix>"));
    x
}

impl TallyServer {
    pub fn start(port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Không mở được cổng {port}: {e}"))?;
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, sp) = (shared.clone(), stop.clone());
        std::thread::Builder::new()
            .name("vmix-tally".into())
            .spawn(move || {
                while !sp.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (sh, sp) = (sh.clone(), sp.clone());
                            std::thread::spawn(move || client(stream, &sh, &sp));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { port, shared, stop })
    }

    /// new state; subscribed clients get a `TALLY OK` line when the tally changed
    pub fn update(&self, inputs: &[TallyInput]) {
        let tally = tally_string(inputs);
        let mut s = self.shared.lock().unwrap();
        if s.tally != tally || s.xml.is_empty() {
            s.tally = tally;
            s.xml = xml(inputs);
            s.version += 1;
        } else {
            // names may change without the tally changing
            let x = xml(inputs);
            if x != s.xml {
                s.xml = x;
            }
        }
    }
}

impl Drop for TallyServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn client(stream: TcpStream, shared: &Mutex<Shared>, stop: &AtomicBool) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = stream.set_nodelay(true);
    let Ok(mut out) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut subscribed = false;
    let mut sent = u64::MAX;
    while !stop.load(Ordering::Relaxed) {
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) => {
                let cmd = line.trim().to_string();
                line.clear();
                let upper = cmd.to_ascii_uppercase();
                let reply = if upper == "SUBSCRIBE TALLY" {
                    subscribed = true;
                    sent = u64::MAX;
                    "SUBSCRIBE OK TALLY\r\n".to_string()
                } else if upper == "UNSUBSCRIBE TALLY" {
                    subscribed = false;
                    "UNSUBSCRIBE OK TALLY\r\n".to_string()
                } else if upper == "TALLY" {
                    format!("TALLY OK {}\r\n", shared.lock().unwrap().tally)
                } else if upper == "XML" {
                    let x = shared.lock().unwrap().xml.clone();
                    format!("XML {}\r\n{x}", x.len())
                } else if upper == "VERSION" {
                    "VERSION OK 27.0.0.0\r\n".to_string()
                } else if upper.starts_with("FUNCTION") {
                    "FUNCTION ER Haidangshow chỉ gửi tally qua cổng này; điều khiển dùng API có mã truy cập\r\n".to_string()
                } else if upper.starts_with("SUBSCRIBE") {
                    "SUBSCRIBE ER Only TALLY\r\n".to_string()
                } else if cmd.is_empty() {
                    continue;
                } else {
                    format!("{} ER Unknown\r\n", upper.split_whitespace().next().unwrap_or(""))
                };
                if out.write_all(reply.as_bytes()).is_err() {
                    return;
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        if subscribed {
            let (v, t) = {
                let s = shared.lock().unwrap();
                (s.version, s.tally.clone())
            };
            if v != sent {
                sent = v;
                if out.write_all(format!("TALLY OK {t}\r\n").as_bytes()).is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn inputs(pgm: usize, pvw: usize) -> Vec<TallyInput<'static>> {
        (0..4).map(|i| TallyInput { name: ["Cam A", "Cam B", "Slide", "Khách <1>"][i], kind: "Camera", program: i == pgm, preview: i == pvw }).collect()
    }

    #[test]
    fn speaks_vmix_tally() {
        assert_eq!(tally_string(&inputs(0, 2)), "1020");
        assert!(xml(&inputs(1, 0)).contains("<active>2</active><preview>1</preview>"));
        assert!(xml(&inputs(1, 0)).contains("Khách &lt;1&gt;"));

        let srv = TallyServer::start(0).unwrap();
        srv.update(&inputs(0, 1));
        let mut c = TcpStream::connect(("127.0.0.1", srv.port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        c.write_all(b"SUBSCRIBE TALLY\r\n").unwrap();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "SUBSCRIBE OK TALLY\r\n");
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "TALLY OK 1200\r\n");
        // cut: camera B live, A in preview
        srv.update(&inputs(1, 0));
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "TALLY OK 2100\r\n");
        // control is refused
        c.write_all(b"FUNCTION Cut\r\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with("FUNCTION ER"));
        c.write_all(b"XML\r\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        let n: usize = line.trim().strip_prefix("XML ").unwrap().parse().unwrap();
        let mut body = vec![0u8; n];
        r.read_exact(&mut body).unwrap();
        assert!(String::from_utf8(body).unwrap().ends_with("</vmix>"));
    }
}
