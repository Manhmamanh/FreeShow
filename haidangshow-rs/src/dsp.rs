//! Per-input sound processing on the mixer thread: noise gate → 3-band EQ → compressor.
//! Interleaved stereo f32 at 48 kHz.

use serde::{Deserialize, Serialize};

const RATE: f32 = crate::audio::SAMPLE_RATE as f32;

/// settings of one input's processing (saved with the input)
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioFx {
    pub gate_on: bool,
    /// dBFS below which the input is closed
    pub gate_threshold: f32,
    pub eq_on: bool,
    /// dB: low shelf 120 Hz, peak 1 kHz, high shelf 8 kHz
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub comp_on: bool,
    /// dBFS where compression starts
    pub comp_threshold: f32,
    /// 1:1 … 20:1
    pub comp_ratio: f32,
    /// dB added after compression
    pub comp_makeup: f32,
}

impl Default for AudioFx {
    fn default() -> Self {
        Self { gate_on: false, gate_threshold: -45.0, eq_on: false, low: 0.0, mid: 0.0, high: 0.0, comp_on: false, comp_threshold: -18.0, comp_ratio: 3.0, comp_makeup: 3.0 }
    }
}

impl AudioFx {
    pub fn any(&self) -> bool {
        self.gate_on || self.eq_on || self.comp_on
    }

    /// a good starting point for a speaking voice
    pub fn voice() -> Self {
        Self { gate_on: true, gate_threshold: -50.0, eq_on: true, low: -4.0, mid: 2.0, high: 3.0, comp_on: true, comp_threshold: -20.0, comp_ratio: 3.5, comp_makeup: 4.0 }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    /// state per channel (direct form I): x1, x2, y1, y2
    z: [[f32; 4]; 2],
}

enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

impl Biquad {
    /// RBJ audio EQ cookbook
    fn design(&mut self, shape: Shape, freq: f32, q: f32, db: f32) {
        let a = 10f32.powf(db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq / RATE;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a),
            Shape::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (a * ((a + 1.0) - (a - 1.0) * cos + s), 2.0 * a * ((a - 1.0) - (a + 1.0) * cos), a * ((a + 1.0) - (a - 1.0) * cos - s), (a + 1.0) + (a - 1.0) * cos + s, -2.0 * ((a - 1.0) + (a + 1.0) * cos), (a + 1.0) + (a - 1.0) * cos - s)
            }
            Shape::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (a * ((a + 1.0) + (a - 1.0) * cos + s), -2.0 * a * ((a - 1.0) + (a + 1.0) * cos), a * ((a + 1.0) + (a - 1.0) * cos - s), (a + 1.0) - (a - 1.0) * cos + s, 2.0 * ((a - 1.0) - (a + 1.0) * cos), (a + 1.0) - (a - 1.0) * cos - s)
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    fn run(&mut self, c: usize, x: f32) -> f32 {
        let z = &mut self.z[c];
        let y = self.b0 * x + self.b1 * z[0] + self.b2 * z[1] - self.a1 * z[2] - self.a2 * z[3];
        z[1] = z[0];
        z[0] = x;
        z[3] = z[2];
        z[2] = if y.abs() < 1e-20 { 0.0 } else { y };
        y
    }
}

fn coef(ms: f32) -> f32 {
    (-1.0 / (ms * 0.001 * RATE)).exp()
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

fn lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// running state of one input's processing
#[derive(Default)]
pub struct FxState {
    eq: [Biquad; 3],
    eq_for: Option<(f32, f32, f32)>,
    /// compressor: peak envelope (linear)
    comp_env: f32,
    /// gate: envelope, gain 0..1, samples left to hold open
    gate_env: f32,
    gate_gain: f32,
    gate_hold: u32,
    /// last compressor gain reduction (dB, ≤ 0) for the meter
    pub reduction: f32,
}

impl FxState {
    pub fn process(&mut self, fx: &AudioFx, buf: &mut [f32]) {
        if !fx.any() {
            self.reduction = 0.0;
            return;
        }
        if fx.eq_on && self.eq_for != Some((fx.low, fx.mid, fx.high)) {
            self.eq_for = Some((fx.low, fx.mid, fx.high));
            self.eq[0].design(Shape::LowShelf, 120.0, 0.707, fx.low.clamp(-15.0, 15.0));
            self.eq[1].design(Shape::Peak, 1000.0, 0.8, fx.mid.clamp(-15.0, 15.0));
            self.eq[2].design(Shape::HighShelf, 8000.0, 0.707, fx.high.clamp(-15.0, 15.0));
        }
        let gate_th = lin(fx.gate_threshold.clamp(-90.0, 0.0));
        let (g_att, g_rel, g_env_rel) = (coef(1.0), coef(120.0), coef(40.0));
        let comp_th = fx.comp_threshold.clamp(-60.0, 0.0);
        let ratio = fx.comp_ratio.clamp(1.0, 20.0);
        let makeup = lin(fx.comp_makeup.clamp(0.0, 24.0));
        let (c_att, c_rel) = (coef(5.0), coef(150.0));
        let mut min_gain_db = 0f32;
        for frame in buf.chunks_exact_mut(2) {
            let (mut l, mut r) = (frame[0], frame[1]);
            if fx.gate_on {
                let lv = l.abs().max(r.abs());
                self.gate_env = if lv > self.gate_env { lv } else { self.gate_env * g_env_rel + lv * (1.0 - g_env_rel) };
                let open = if self.gate_env > gate_th {
                    self.gate_hold = (RATE * 0.12) as u32;
                    true
                } else if self.gate_hold > 0 {
                    self.gate_hold -= 1;
                    true
                } else {
                    false
                };
                let (target, k) = if open { (1.0, g_att) } else { (0.0, g_rel) };
                self.gate_gain = target + (self.gate_gain - target) * k;
                l *= self.gate_gain;
                r *= self.gate_gain;
            }
            if fx.eq_on {
                for b in &mut self.eq {
                    l = b.run(0, l);
                    r = b.run(1, r);
                }
            }
            if fx.comp_on {
                let lv = l.abs().max(r.abs());
                let k = if lv > self.comp_env { c_att } else { c_rel };
                self.comp_env = lv + (self.comp_env - lv) * k;
                let over = db(self.comp_env) - comp_th;
                let gr = if over > 0.0 { -over * (1.0 - 1.0 / ratio) } else { 0.0 };
                min_gain_db = min_gain_db.min(gr);
                let g = lin(gr) * makeup;
                l *= g;
                r *= g;
            }
            frame[0] = l;
            frame[1] = r;
        }
        self.reduction = min_gain_db;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, secs: f32) -> Vec<f32> {
        let n = (RATE * secs) as usize;
        (0..n).flat_map(|i| {
            let v = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / RATE).sin();
            [v, v]
        }).collect()
    }

    fn peak(b: &[f32]) -> f32 {
        b.iter().fold(0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn eq_boosts_and_cuts_its_band() {
        let fx = AudioFx { eq_on: true, low: 12.0, high: -12.0, ..Default::default() };
        let mut s = FxState::default();
        let mut lo = sine(60.0, 0.1, 0.5);
        s.process(&fx, &mut lo);
        let gain_lo = db(peak(&lo[lo.len() / 2..]) / 0.1);
        assert!((10.0..13.0).contains(&gain_lo), "low {gain_lo}");
        let mut s = FxState::default();
        let mut hi = sine(15000.0, 0.5, 0.5);
        s.process(&fx, &mut hi);
        let gain_hi = db(peak(&hi[hi.len() / 2..]) / 0.5);
        assert!((-13.0..-9.0).contains(&gain_hi), "high {gain_hi}");
        // 1 kHz is left alone
        let mut s = FxState::default();
        let mut mid = sine(1000.0, 0.5, 0.5);
        s.process(&AudioFx { eq_on: true, ..Default::default() }, &mut mid);
        assert!((peak(&mid[mid.len() / 2..]) - 0.5).abs() < 0.01);
    }

    #[test]
    fn compressor_tames_loud_parts() {
        let fx = AudioFx { comp_on: true, comp_threshold: -20.0, comp_ratio: 4.0, comp_makeup: 0.0, ..Default::default() };
        let mut s = FxState::default();
        let mut loud = sine(500.0, 1.0, 0.5); // 0 dBFS, 20 dB over at 4:1 → -20 + 5 = -15 dBFS
        s.process(&fx, &mut loud);
        let out = db(peak(&loud[loud.len() / 2..]));
        assert!((-16.0..-14.0).contains(&out), "out {out}");
        assert!(s.reduction < -10.0);
        let mut quiet = sine(500.0, 0.05, 0.3); // -26 dBFS, under the threshold
        let mut s = FxState::default();
        s.process(&fx, &mut quiet);
        assert!((peak(&quiet[quiet.len() / 2..]) - 0.05).abs() < 0.003);
    }

    #[test]
    fn gate_closes_on_hiss_and_opens_on_speech() {
        let fx = AudioFx { gate_on: true, gate_threshold: -40.0, ..Default::default() };
        let mut s = FxState::default();
        let mut hiss = sine(3000.0, 0.003, 1.0); // -50 dBFS
        s.process(&fx, &mut hiss);
        assert!(peak(&hiss[hiss.len() / 2..]) < 0.0005);
        let mut voice = sine(300.0, 0.3, 0.3);
        s.process(&fx, &mut voice);
        assert!(peak(&voice[voice.len() / 2..]) > 0.29);
    }

    #[test]
    fn off_changes_nothing() {
        let mut s = FxState::default();
        let mut b = sine(440.0, 0.7, 0.1);
        let orig = b.clone();
        s.process(&AudioFx::default(), &mut b);
        assert_eq!(b, orig);
    }
}
