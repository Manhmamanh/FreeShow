//! PTZ cameras over VISCA: Sony VISCA-over-IP (UDP 52381), raw VISCA over TCP (5678, PTZOptics…)
//! or raw VISCA over UDP (1259). Pan/tilt, zoom, focus, home, presets.

use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    /// Sony VISCA over IP (8-byte header), UDP 52381
    #[default]
    SonyUdp,
    /// VISCA bytes over TCP (PTZOptics, many Chinese PTZ), port 5678
    Tcp,
    /// VISCA bytes over UDP, port 1259
    RawUdp,
}

impl Protocol {
    pub const ALL: [Protocol; 3] = [Protocol::SonyUdp, Protocol::Tcp, Protocol::RawUdp];
    pub fn label(self) -> &'static str {
        match self {
            Protocol::SonyUdp => "VISCA over IP (UDP 52381)",
            Protocol::Tcp => "VISCA TCP (5678)",
            Protocol::RawUdp => "VISCA UDP (1259)",
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Protocol::SonyUdp => 52381,
            Protocol::Tcp => 5678,
            Protocol::RawUdp => 1259,
        }
    }
}

/// one PTZ camera (saved in the settings)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PtzCamera {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub protocol: Protocol,
    /// the source showing this camera (its preset buttons can also put it in Preview)
    pub input: Option<u32>,
    /// names of presets 1–8
    pub presets: Vec<String>,
}

impl Default for PtzCamera {
    fn default() -> Self {
        Self { name: "PTZ 1".into(), host: String::new(), port: Protocol::SonyUdp.default_port(), protocol: Protocol::SonyUdp, input: None, presets: vec![String::new(); 8] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    UpLeft,
    UpRight,
    DownLeft,
    DownRight,
    Stop,
}

/// VISCA command bytes (camera address 1)
pub mod visca {
    use super::Move;

    /// speed 0..1 → pan 1..0x18, tilt 1..0x17
    pub fn pan_tilt(dir: Move, speed: f32) -> Vec<u8> {
        let s = speed.clamp(0.0, 1.0);
        let pan = 1 + (s * 23.0).round() as u8;
        let tilt = 1 + (s * 22.0).round() as u8;
        let (x, y) = match dir {
            Move::Up => (3, 1),
            Move::Down => (3, 2),
            Move::Left => (1, 3),
            Move::Right => (2, 3),
            Move::UpLeft => (1, 1),
            Move::UpRight => (2, 1),
            Move::DownLeft => (1, 2),
            Move::DownRight => (2, 2),
            Move::Stop => (3, 3),
        };
        vec![0x81, 0x01, 0x06, 0x01, pan, tilt, x, y, 0xFF]
    }

    /// zoom: > 0 tele, < 0 wide, 0 stop; |speed| 0..1
    pub fn zoom(speed: f32) -> Vec<u8> {
        let p = (speed.abs().clamp(0.0, 1.0) * 7.0).round() as u8;
        let code = if speed > 0.0 { 0x20 | p } else if speed < 0.0 { 0x30 | p } else { 0x00 };
        vec![0x81, 0x01, 0x04, 0x07, code, 0xFF]
    }

    pub fn home() -> Vec<u8> {
        vec![0x81, 0x01, 0x06, 0x04, 0xFF]
    }

    pub fn auto_focus(on: bool) -> Vec<u8> {
        vec![0x81, 0x01, 0x04, 0x38, if on { 0x02 } else { 0x03 }, 0xFF]
    }

    /// focus: > 0 far, < 0 near, 0 stop
    pub fn focus(dir: i8) -> Vec<u8> {
        let code = match dir.signum() {
            1 => 0x02,
            -1 => 0x03,
            _ => 0x00,
        };
        vec![0x81, 0x01, 0x04, 0x08, code, 0xFF]
    }

    /// preset 0..=127
    pub fn recall(n: u8) -> Vec<u8> {
        vec![0x81, 0x01, 0x04, 0x3F, 0x02, n & 0x7F, 0xFF]
    }

    pub fn save(n: u8) -> Vec<u8> {
        vec![0x81, 0x01, 0x04, 0x3F, 0x01, n & 0x7F, 0xFF]
    }

    /// Sony VISCA-over-IP packet: type 0x0100 (command), length, sequence, payload
    pub fn sony_packet(payload: &[u8], seq: u32) -> Vec<u8> {
        let mut p = vec![0x01, 0x00];
        p.extend((payload.len() as u16).to_be_bytes());
        p.extend(seq.to_be_bytes());
        p.extend_from_slice(payload);
        p
    }
}

/// a connection to one camera; commands are sent from a background thread
pub struct Link {
    tx: Sender<Vec<u8>>,
    pub key: String,
    pub error: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl Link {
    pub fn key_of(cam: &PtzCamera) -> String {
        format!("{:?}|{}|{}", cam.protocol, cam.host.trim(), cam.port)
    }

    pub fn open(cam: &PtzCamera) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let error = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (host, port, proto, e) = (cam.host.trim().to_string(), cam.port, cam.protocol, error.clone());
        let _ = std::thread::Builder::new().name("ptz".into()).spawn(move || run(rx, &host, port, proto, e));
        Self { tx, key: Self::key_of(cam), error }
    }

    pub fn send(&self, cmd: Vec<u8>) {
        let _ = self.tx.send(cmd);
    }
}

fn run(rx: Receiver<Vec<u8>>, host: &str, port: u16, proto: Protocol, error: std::sync::Arc<std::sync::Mutex<Option<String>>>) {
    let set = |e: Option<String>| *error.lock().unwrap() = e;
    let addr = match (host, port).to_socket_addrs().map(|mut a| a.next()) {
        Ok(Some(a)) => a,
        _ => {
            set(Some(format!("Không tìm thấy địa chỉ \"{host}\"")));
            return;
        }
    };
    let mut seq: u32 = 0;
    let mut udp: Option<UdpSocket> = None;
    let mut tcp: Option<TcpStream> = None;
    for cmd in rx.iter() {
        let result: Result<(), String> = match proto {
            Protocol::SonyUdp | Protocol::RawUdp => {
                if udp.is_none() {
                    udp = UdpSocket::bind(("0.0.0.0", 0)).ok();
                }
                let pkt = if proto == Protocol::SonyUdp {
                    seq = seq.wrapping_add(1);
                    visca::sony_packet(&cmd, seq)
                } else {
                    cmd
                };
                udp.as_ref().ok_or("Không mở được cổng UDP".to_string()).and_then(|s| s.send_to(&pkt, addr).map(|_| ()).map_err(|e| e.to_string()))
            }
            Protocol::Tcp => {
                if tcp.is_none() {
                    tcp = TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).ok();
                    if let Some(t) = &tcp {
                        let _ = t.set_nodelay(true);
                        let _ = t.set_write_timeout(Some(Duration::from_millis(800)));
                    }
                }
                match tcp.as_mut() {
                    Some(t) => t.write_all(&cmd).map_err(|e| {
                        tcp = None;
                        e.to_string()
                    }),
                    None => Err(format!("Không kết nối được {addr}")),
                }
            }
        };
        set(result.err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visca_bytes() {
        assert_eq!(visca::pan_tilt(Move::Left, 1.0), vec![0x81, 0x01, 0x06, 0x01, 0x18, 0x17, 0x01, 0x03, 0xFF]);
        assert_eq!(visca::pan_tilt(Move::Stop, 0.0), vec![0x81, 0x01, 0x06, 0x01, 0x01, 0x01, 0x03, 0x03, 0xFF]);
        assert_eq!(visca::zoom(1.0), vec![0x81, 0x01, 0x04, 0x07, 0x27, 0xFF]);
        assert_eq!(visca::zoom(-0.5), vec![0x81, 0x01, 0x04, 0x07, 0x34, 0xFF]);
        assert_eq!(visca::zoom(0.0), vec![0x81, 0x01, 0x04, 0x07, 0x00, 0xFF]);
        assert_eq!(visca::recall(3), vec![0x81, 0x01, 0x04, 0x3F, 0x02, 0x03, 0xFF]);
        assert_eq!(visca::save(3), vec![0x81, 0x01, 0x04, 0x3F, 0x01, 0x03, 0xFF]);
        assert_eq!(visca::sony_packet(&visca::home(), 7), vec![0x01, 0x00, 0x00, 0x05, 0, 0, 0, 7, 0x81, 0x01, 0x06, 0x04, 0xFF]);
    }

    #[test]
    fn sends_over_udp_and_tcp() {
        // Sony UDP
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let cam = PtzCamera { host: "127.0.0.1".into(), port: server.local_addr().unwrap().port(), protocol: Protocol::SonyUdp, ..Default::default() };
        let link = Link::open(&cam);
        link.send(visca::home());
        let mut buf = [0u8; 64];
        let (n, _) = server.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &visca::sony_packet(&visca::home(), 1)[..]);
        // TCP
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cam = PtzCamera { host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port(), protocol: Protocol::Tcp, ..Default::default() };
        let link = Link::open(&cam);
        link.send(visca::recall(2));
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut got = [0u8; 7];
        std::io::Read::read_exact(&mut s, &mut got).unwrap();
        assert_eq!(got.to_vec(), visca::recall(2));
    }
}
