//! Program outputs besides the window: NDI (the program picture + master sound as an NDI source on
//! the network) and the list of displays for the full-screen projector output.

use crate::audio::{Block, SAMPLE_RATE};
use crate::gpu::FrameSlot;
use crate::macos::DisplayInfo;
use crate::ndi;
use crossbeam_channel::Receiver;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct NdiOutput {
    pub slot: FrameSlot,
    stop: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    pub name: String,
}

impl NdiOutput {
    pub fn start(name: &str, audio: Receiver<Block>, w: u32, h: u32, fps: u32) -> Result<Self, String> {
        let mut sender = ndi::Sender::new(name)?;
        let slot: FrameSlot = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let (sl, s) = (slot.clone(), stop.clone());
        std::thread::Builder::new()
            .name("ndi-out".into())
            .spawn(move || {
                while !s.load(Ordering::Relaxed) {
                    while let Ok(block) = audio.try_recv() {
                        sender.send_audio(&block, SAMPLE_RATE);
                    }
                    let frame = sl.lock().unwrap().take();
                    match frame {
                        // clock_video: this call paces the loop at the frame rate
                        Some(f) if f.len() == crate::source::i420_size(w, h) => sender.send_i420(&f, w, h, fps),
                        _ => std::thread::sleep(Duration::from_millis(4)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { slot, stop, error, name: name.to_string() })
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }
}

impl Drop for NdiOutput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// a display the projector can go full screen on
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub number: usize,
    pub info: DisplayInfo,
}

impl Display {
    pub fn label(&self) -> String {
        let main = if self.info.main { " (màn hình chính)" } else { "" };
        format!("Màn hình {} · {}×{}{main}", self.number, self.info.pixels_wide, self.info.pixels_high)
    }
}

/// connected displays (macOS); empty elsewhere
pub fn displays() -> Vec<Display> {
    crate::macos::displays().into_iter().enumerate().map(|(i, info)| Display { number: i + 1, info }).collect()
}
