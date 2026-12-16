//! Audio engine: one channel per input, mixed on a wall-clock paced thread at 48 kHz stereo.
//!
//! The mixer thread produces exactly 48 000 frames per second of real time, whatever the sound card does,
//! so recordings always get continuous audio (silence when nothing plays) that stays in sync with the video.

use crossbeam_channel::{Receiver, Sender};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// mixer block: 10 ms
pub const BLOCK_FRAMES: usize = 480;
/// max audio kept per input before old samples are dropped (keeps latency low)
const MAX_BUFFER_SAMPLES: usize = SAMPLE_RATE as usize * CHANNELS / 4;

pub type Block = Arc<Vec<f32>>;
type MicTargets = Arc<Mutex<Vec<Arc<Channel>>>>;

fn f32_store(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed)
}
fn f32_load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

/// One audio source (microphone, video/music file, camera's linked mic). Interleaved stereo f32 at 48 kHz.
pub struct Channel {
    buf: Mutex<VecDeque<f32>>,
    gain: AtomicU32,
    /// highest pre-fader sample since the meter was last read
    peak: AtomicU32,
    taps: Mutex<Vec<Sender<Block>>>,
}

impl Channel {
    pub(crate) fn new() -> Self {
        Self { buf: Mutex::new(VecDeque::with_capacity(MAX_BUFFER_SAMPLES)), gain: AtomicU32::new(0f32.to_bits()), peak: AtomicU32::new(0), taps: Mutex::new(vec![]) }
    }

    /// add interleaved stereo samples (from a capture callback or decoder)
    pub fn push(&self, samples: &[f32]) {
        let mut buf = self.buf.lock().unwrap();
        buf.extend(samples.iter().copied());
        let excess = buf.len().saturating_sub(MAX_BUFFER_SAMPLES);
        if excess > 0 {
            buf.drain(..excess + excess % CHANNELS);
        }
    }

    pub fn set_gain(&self, gain: f32) {
        f32_store(&self.gain, gain.max(0.0))
    }

    /// pre-fader peak (0..1) since the last call
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }

    /// raw (pre-fader) blocks of this channel, e.g. a camera's microphone for its ISO recording
    pub fn tap(&self) -> Receiver<Block> {
        let (tx, rx) = crossbeam_channel::bounded(400);
        self.taps.lock().unwrap().push(tx);
        rx
    }

    fn pull(&self, out: &mut [f32]) {
        let mut buf = self.buf.lock().unwrap();
        let n = out.len().min(buf.len());
        for (o, s) in out.iter_mut().zip(buf.drain(..n)) {
            *o = s;
        }
        // underrun: silence
        for o in out[n..].iter_mut() {
            *o = 0.0;
        }
    }
}

#[derive(Default)]
struct Shared {
    channels: Mutex<HashMap<u32, Arc<Channel>>>,
    master_gain: AtomicU32,
    master_peak: AtomicU32,
    master_taps: Mutex<Vec<Sender<Block>>>,
    /// mixed audio waiting for the sound card
    output: Mutex<VecDeque<f32>>,
    output_enabled: AtomicBool,
    stop: AtomicBool,
}

pub struct Engine {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    _output: Option<cpal::Stream>,
    inputs: Mutex<HashMap<String, (cpal::Stream, MicTargets)>>,
}

impl Engine {
    /// `play_out`: also play the mix on the default sound card (off in tests)
    pub fn start(play_out: bool) -> Self {
        let shared = Arc::new(Shared::default());
        f32_store(&shared.master_gain, 1.0);
        let output = if play_out { open_output(shared.clone()) } else { None };
        shared.output_enabled.store(output.is_some(), Ordering::Relaxed);
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("audio-mixer".into()).spawn(move || mixer_loop(s)).expect("audio thread");
        Self { shared, thread: Some(thread), _output: output, inputs: Mutex::new(HashMap::new()) }
    }

    pub fn channel(&self, id: u32) -> Arc<Channel> {
        self.shared.channels.lock().unwrap().entry(id).or_insert_with(|| Arc::new(Channel::new())).clone()
    }

    pub fn existing_channel(&self, id: u32) -> Option<Arc<Channel>> {
        self.shared.channels.lock().unwrap().get(&id).cloned()
    }

    pub fn remove_channel(&self, id: u32) {
        if let Some(ch) = self.shared.channels.lock().unwrap().remove(&id) {
            // stop capture streams that only fed this channel
            let mut inputs = self.inputs.lock().unwrap();
            inputs.retain(|_, (_, targets)| {
                let mut t = targets.lock().unwrap();
                t.retain(|c| !Arc::ptr_eq(c, &ch));
                !t.is_empty()
            });
        }
    }

    pub fn set_master_gain(&self, gain: f32) {
        f32_store(&self.shared.master_gain, gain)
    }

    pub fn take_master_peak(&self) -> f32 {
        f32::from_bits(self.shared.master_peak.swap(0, Ordering::Relaxed))
    }

    /// the program mix (post fader), for recording
    pub fn tap_master(&self) -> Receiver<Block> {
        let (tx, rx) = crossbeam_channel::bounded(400);
        self.shared.master_taps.lock().unwrap().push(tx);
        rx
    }

    pub fn has_output(&self) -> bool {
        self.shared.output_enabled.load(Ordering::Relaxed)
    }

    /// capture a microphone/interface (by device name) into a channel; one capture per device is shared
    pub fn attach_microphone(&self, device_name: &str, channel: Arc<Channel>) -> Result<(), String> {
        let mut inputs = self.inputs.lock().unwrap();
        if let Some((_, targets)) = inputs.get(device_name) {
            let mut t = targets.lock().unwrap();
            if !t.iter().any(|c| Arc::ptr_eq(c, &channel)) {
                t.push(channel);
            }
            return Ok(());
        }
        let targets = Arc::new(Mutex::new(vec![channel]));
        let stream = open_input(device_name, targets.clone())?;
        inputs.insert(device_name.to_string(), (stream, targets));
        Ok(())
    }

    pub fn detach_microphone(&self, device_name: &str, channel: &Arc<Channel>) {
        let mut inputs = self.inputs.lock().unwrap();
        let empty = inputs.get(device_name).map(|(_, targets)| {
            let mut t = targets.lock().unwrap();
            t.retain(|c| !Arc::ptr_eq(c, channel));
            t.is_empty()
        });
        if empty == Some(true) {
            // dropping the stream stops the capture
            inputs.remove(device_name);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn mixer_loop(shared: Arc<Shared>) {
    let start = Instant::now();
    let mut produced: u64 = 0;
    let mut gains: HashMap<u32, f32> = HashMap::new();
    let mut scratch = vec![0f32; BLOCK_FRAMES * CHANNELS];
    while !shared.stop.load(Ordering::Relaxed) {
        let due = (start.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
        // catch up at most 0.5 s (e.g. after the machine slept)
        if due > produced + SAMPLE_RATE as u64 / 2 {
            produced = due - BLOCK_FRAMES as u64;
        }
        while produced + BLOCK_FRAMES as u64 <= due {
            let block = mix_block(&shared, &mut gains, &mut scratch);
            shared.master_taps.lock().unwrap().retain(|tx| !matches!(tx.try_send(block.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
            if shared.output_enabled.load(Ordering::Relaxed) {
                let mut out = shared.output.lock().unwrap();
                out.extend(block.iter().copied());
                // never let the sound card queue grow beyond 150 ms
                let max = SAMPLE_RATE as usize * CHANNELS * 15 / 100;
                let excess = out.len().saturating_sub(max);
                out.drain(..excess - excess % CHANNELS);
            }
            produced += BLOCK_FRAMES as u64;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn mix_block(shared: &Shared, gains: &mut HashMap<u32, f32>, scratch: &mut [f32]) -> Block {
    let mut mix = vec![0f32; BLOCK_FRAMES * CHANNELS];
    let channels: Vec<(u32, Arc<Channel>)> = shared.channels.lock().unwrap().iter().map(|(k, v)| (*k, v.clone())).collect();
    gains.retain(|id, _| channels.iter().any(|(c, _)| c == id));
    for (id, ch) in channels {
        ch.pull(scratch);
        let peak = scratch.iter().fold(0f32, |m, s| m.max(s.abs()));
        if peak > f32_load(&ch.peak) {
            f32_store(&ch.peak, peak);
        }
        {
            let mut taps = ch.taps.lock().unwrap();
            if !taps.is_empty() {
                let raw: Block = Arc::new(scratch.to_vec());
                taps.retain(|tx| !matches!(tx.try_send(raw.clone()), Err(crossbeam_channel::TrySendError::Disconnected(_))));
            }
        }
        // ramp the gain over the block (no clicks when cutting/fading)
        let target = f32_load(&ch.gain);
        let current = gains.entry(id).or_insert(target);
        let step = (target - *current) / BLOCK_FRAMES as f32;
        for frame in 0..BLOCK_FRAMES {
            let g = *current + step * frame as f32;
            for c in 0..CHANNELS {
                mix[frame * CHANNELS + c] += scratch[frame * CHANNELS + c] * g;
            }
        }
        *current = target;
    }
    let master = f32_load(&shared.master_gain);
    let mut peak = 0f32;
    for s in mix.iter_mut() {
        *s = (*s * master).clamp(-1.0, 1.0);
        peak = peak.max(s.abs());
    }
    if peak > f32_load(&shared.master_peak) {
        f32_store(&shared.master_peak, peak);
    }
    Arc::new(mix)
}

/// linear resampler for one interleaved stream (good enough for speech/monitoring)
struct Resampler {
    ratio: f64,
    pos: f64,
    last: [f32; CHANNELS],
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { ratio: from as f64 / to as f64, pos: 0.0, last: [0.0; CHANNELS] }
    }
    /// stereo in -> stereo out
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if (self.ratio - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        let frames = input.len() / CHANNELS;
        let frame = |i: isize, last: &[f32; CHANNELS], c: usize| if i < 0 { last[c] } else { input[i as usize * CHANNELS + c] };
        while self.pos < frames as f64 {
            let i = self.pos.floor() as isize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..CHANNELS {
                let a = frame(i - 1, &self.last, c);
                let b = frame(i, &self.last, c);
                out.push(a + (b - a) * t);
            }
            self.pos += self.ratio;
        }
        self.pos -= frames as f64;
        if frames > 0 {
            for c in 0..CHANNELS {
                self.last[c] = input[(frames - 1) * CHANNELS + c];
            }
        }
    }
}

fn to_stereo(input: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.clear();
    if channels == 0 {
        return;
    }
    for frame in input.chunks(channels) {
        let l = frame[0];
        let r = if channels > 1 { frame[1] } else { l };
        out.push(l);
        out.push(r);
    }
}

pub fn input_device_names() -> Vec<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().input_devices().map(|devs| devs.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

fn open_input(device_name: &str, targets: Arc<Mutex<Vec<Arc<Channel>>>>) -> Result<cpal::Stream, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let device = host.input_devices().map_err(|e| e.to_string())?.find(|d| d.name().map(|n| n == device_name).unwrap_or(false)).ok_or_else(|| format!("Không tìm thấy micro \"{device_name}\""))?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let mut resampler = Resampler::new(rate, SAMPLE_RATE);
    let mut stereo = vec![];
    let mut resampled = vec![];
    let mut deliver = move |data: &[f32]| {
        to_stereo(data, channels, &mut stereo);
        resampled.clear();
        resampler.process(&stereo, &mut resampled);
        for ch in targets.lock().unwrap().iter() {
            ch.push(&resampled);
        }
    };
    let err = |e| log::warn!("microphone: {e}");
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(&config.into(), move |data: &[f32], _| deliver(data), err, None),
        cpal::SampleFormat::I16 => {
            let mut tmp = vec![];
            device.build_input_stream(
                &config.into(),
                move |data: &[i16], _| {
                    tmp.clear();
                    tmp.extend(data.iter().map(|s| *s as f32 / 32768.0));
                    deliver(&tmp)
                },
                err,
                None,
            )
        }
        cpal::SampleFormat::I32 => {
            let mut tmp = vec![];
            device.build_input_stream(
                &config.into(),
                move |data: &[i32], _| {
                    tmp.clear();
                    tmp.extend(data.iter().map(|s| *s as f32 / 2_147_483_648.0));
                    deliver(&tmp)
                },
                err,
                None,
            )
        }
        other => return Err(format!("Định dạng micro không hỗ trợ: {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn open_output(shared: Arc<Shared>) -> Option<cpal::Stream> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    if config.sample_format() != cpal::SampleFormat::F32 {
        log::warn!("sound card is not f32, monitoring disabled");
        return None;
    }
    let channels = config.channels() as usize;
    let mut resampler = Resampler::new(SAMPLE_RATE, config.sample_rate().0);
    let mut pending: VecDeque<f32> = VecDeque::new();
    let mut tmp = vec![];
    let stream = device
        .build_output_stream(
            &config.into(),
            move |data: &mut [f32], _| {
                let frames = data.len() / channels;
                while pending.len() < frames * CHANNELS {
                    let chunk: Vec<f32> = {
                        let mut out = shared.output.lock().unwrap();
                        let n = out.len().min(BLOCK_FRAMES * CHANNELS);
                        out.drain(..n).collect()
                    };
                    if chunk.is_empty() {
                        break;
                    }
                    tmp.clear();
                    resampler.process(&chunk, &mut tmp);
                    pending.extend(tmp.iter().copied());
                }
                for f in 0..frames {
                    let l = pending.pop_front().unwrap_or(0.0);
                    let r = pending.pop_front().unwrap_or(0.0);
                    for c in 0..channels {
                        data[f * channels + c] = match c {
                            0 => l,
                            1 => r,
                            _ => 0.0,
                        };
                    }
                }
            },
            |e| log::warn!("sound card: {e}"),
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(stream)
}

/// dBFS of a 0..1 peak (-60 floor)
pub fn to_db(peak: f32) -> f32 {
    if peak <= 0.0 {
        -60.0
    } else {
        (20.0 * peak.log10()).max(-60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_channels_with_gain_in_real_time() {
        let engine = Engine::start(false);
        let rx = engine.tap_master();
        let a = engine.channel(1);
        a.set_gain(0.5);
        // 0.2 s of a constant 0.8 signal
        a.push(&vec![0.8; SAMPLE_RATE as usize * CHANNELS / 5]);
        std::thread::sleep(Duration::from_millis(300));
        let blocks: Vec<Block> = rx.try_iter().collect();
        let samples: Vec<f32> = blocks.iter().flat_map(|b| b.iter().copied()).collect();
        // wall-clock paced: about 0.3 s produced (allow scheduler slack)
        let seconds = samples.len() as f32 / (SAMPLE_RATE as f32 * CHANNELS as f32);
        assert!((0.2..0.45).contains(&seconds), "produced {seconds} s");
        // the signal is in there at half volume, then silence after it ran out
        let max = samples.iter().fold(0f32, |m, s| m.max(*s));
        assert!((max - 0.4).abs() < 0.01, "max {max}");
        assert_eq!(*samples.last().unwrap(), 0.0);
        assert!(a.take_peak() > 0.79);
    }

    #[test]
    fn channel_taps_get_raw_audio_even_when_faded_out() {
        let engine = Engine::start(false);
        let ch = engine.channel(7);
        ch.set_gain(0.0);
        let tap = ch.tap();
        ch.push(&vec![0.5; 4800]);
        std::thread::sleep(Duration::from_millis(100));
        let raw: Vec<f32> = tap.try_iter().flat_map(|b| b.iter().copied().collect::<Vec<_>>()).collect();
        assert!(raw.iter().any(|s| (*s - 0.5).abs() < 1e-6));
        assert_eq!(engine.take_master_peak(), 0.0);
    }

    #[test]
    fn resampler_keeps_duration() {
        let mut r = Resampler::new(44_100, 48_000);
        let input = vec![0.25f32; 44_100 * 2];
        let mut out = vec![];
        r.process(&input, &mut out);
        let frames = out.len() / 2;
        assert!((47_990..=48_010).contains(&frames), "{frames}");
    }

    #[test]
    fn buffer_is_capped() {
        let ch = Channel::new();
        ch.push(&vec![0.1; MAX_BUFFER_SAMPLES * 3]);
        assert!(ch.buf.lock().unwrap().len() <= MAX_BUFFER_SAMPLES);
        assert_eq!(ch.buf.lock().unwrap().len() % CHANNELS, 0);
    }
}
