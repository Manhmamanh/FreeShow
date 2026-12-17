//! MIDI controllers (APC, nanoKONTROL, X-Touch Mini…): a note or a knob/fader (CC) runs a
//! mixer command. Bindings are learnt: pick a command, then touch the control.

use crossbeam_channel::Receiver;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Control {
    Note,
    Cc,
}

/// one incoming message we care about
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub control: Control,
    pub channel: u8,
    pub number: u8,
    /// velocity / CC value 0..127 (a note-off is a Note with value 0)
    pub value: u8,
}

/// parse a raw MIDI message
pub fn parse(msg: &[u8]) -> Option<Event> {
    let (&status, rest) = msg.split_first()?;
    let channel = status & 0x0F;
    let (number, value) = (*rest.first()?, *rest.get(1).unwrap_or(&0));
    match status & 0xF0 {
        0x90 => Some(Event { control: Control::Note, channel, number, value }),
        0x80 => Some(Event { control: Control::Note, channel, number, value: 0 }),
        0xB0 => Some(Event { control: Control::Cc, channel, number, value }),
        _ => None,
    }
}

/// a control bound to a command (remote-API style: "cut", "program&n=2", "volume&n=3")
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub control: Control,
    pub channel: u8,
    pub number: u8,
    pub command: String,
}

impl Binding {
    pub fn matches(&self, e: &Event) -> bool {
        self.control == e.control && self.channel == e.channel && self.number == e.number
    }

    pub fn label(&self) -> String {
        match self.control {
            Control::Note => format!("Nốt {} (kênh {})", self.number, self.channel + 1),
            Control::Cc => format!("Núm CC {} (kênh {})", self.number, self.channel + 1),
        }
    }
}

/// commands a binding can run: (command, label). A fader / knob suits the "volume" ones.
pub fn commands(inputs: &[(usize, String)]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = [
        ("cut", "CUT"),
        ("auto", "AUTO (chuyển cảnh)"),
        ("ftb", "Fade đen"),
        ("rec", "REC bật/tắt"),
        ("live", "LIVE bật/tắt"),
        ("replay&op=mark", "Replay: đánh dấu"),
        ("replay&op=play", "Replay: phát điểm cuối"),
        ("replay&op=stop", "Replay: dừng"),
        ("show&item=lower", "Tên khách bật/tắt"),
        ("data&target=lower&op=next", "Tên khách: người tiếp"),
        ("show&item=ticker", "Chữ chạy bật/tắt"),
        ("show&item=score", "Tỷ số bật/tắt"),
        ("ptz&cam=1&preset=1", "PTZ 1: preset 1"),
        ("ptz&cam=1&preset=2", "PTZ 1: preset 2"),
        ("ptz&cam=1&preset=3", "PTZ 1: preset 3"),
        ("ptz&cam=1&preset=4", "PTZ 1: preset 4"),
        ("ptz&cam=2&preset=1", "PTZ 2: preset 1"),
        ("ptz&cam=2&preset=2", "PTZ 2: preset 2"),
        ("master", "Âm lượng Master (núm/fader)"),
        ("tbar", "T-Bar (fader)"),
    ]
    .into_iter()
    .map(|(c, l)| (c.to_string(), l.to_string()))
    .collect();
    for (n, name) in inputs {
        v.push((format!("preview&n={n}"), format!("Preview ← {n}. {name}")));
        v.push((format!("program&n={n}&tr=cut"), format!("Program ← {n}. {name}")));
        v.push((format!("volume&n={n}"), format!("Âm lượng {n}. {name} (núm/fader)")));
        v.push((format!("mute&n={n}"), format!("Tắt tiếng {n}. {name}")));
    }
    v
}

/// names of the MIDI inputs
pub fn ports() -> Vec<String> {
    let Ok(m) = midir::MidiInput::new("Haidangshow") else { return vec![] };
    m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()
}

/// listening to one MIDI input
pub struct Listener {
    _conn: midir::MidiInputConnection<()>,
    pub name: String,
    pub events: Receiver<Event>,
}

impl Listener {
    pub fn open(name: &str) -> Result<Self, String> {
        let mut m = midir::MidiInput::new("Haidangshow").map_err(|e| e.to_string())?;
        m.ignore(midir::Ignore::All);
        let port = m.ports().into_iter().find(|p| m.port_name(p).map(|n| n == name).unwrap_or(false)).ok_or_else(|| format!("Không thấy thiết bị MIDI \"{name}\""))?;
        let (tx, rx) = crossbeam_channel::bounded(256);
        let conn = m
            .connect(
                &port,
                "haidangshow-in",
                move |_, msg, _| {
                    if let Some(e) = parse(msg) {
                        let _ = tx.try_send(e);
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        Ok(Self { _conn: conn, name: name.to_string(), events: rx })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notes_and_knobs() {
        assert_eq!(parse(&[0x92, 60, 100]), Some(Event { control: Control::Note, channel: 2, number: 60, value: 100 }));
        assert_eq!(parse(&[0x80, 60, 64]), Some(Event { control: Control::Note, channel: 0, number: 60, value: 0 }));
        assert_eq!(parse(&[0xB0, 7, 127]), Some(Event { control: Control::Cc, channel: 0, number: 7, value: 127 }));
        assert_eq!(parse(&[0xF8]), None);
        let b = Binding { control: Control::Cc, channel: 0, number: 7, command: "master".into() };
        assert!(b.matches(&parse(&[0xB0, 7, 3]).unwrap()));
        assert!(!b.matches(&parse(&[0xB1, 7, 3]).unwrap()));
        assert!(commands(&[(1, "Cam".into())]).iter().any(|(c, _)| c == "program&n=1&tr=cut"));
    }
}
