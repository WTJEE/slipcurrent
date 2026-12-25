//! 64-bit DSP. Every stage is skipped entirely when it is neutral, so that an
//! untouched signal leaves the program with exactly the samples it came in with.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const EQ_FREQS: [f64; 10] = [
    31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DspSettings {
    pub volume: f64,
    pub eq_on: bool,
    pub eq: [f64; 10],
    pub replay_gain: bool,
    pub crossfeed: bool,
    /// Bass, vocals and treble in dB, on top of the equalizer.
    pub tone: [f64; 3],
    /// Stereo width, 0 (as recorded) to 1.
    pub width: f64,
    /// Extra loudness, 0 to 1. A limiter keeps the peaks in place.
    pub boost: f64,
}

/// How strongly each tone control moves each equalizer band.
const TONE: [[f64; 10]; 3] = [
    [1.0, 1.0, 0.8, 0.35, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.15, 0.5, 0.9, 1.0, 0.6, 0.1, 0.0],
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.15, 0.6, 1.0, 1.0],
];
/// What the loudness control adds at most.
const BOOST_DB: f64 = 9.0;

impl Default for DspSettings {
    fn default() -> Self {
        Self { volume: 1.0, eq_on: false, eq: [0.0; 10], replay_gain: false, crossfeed: false, tone: [0.0; 3], width: 0.0, boost: 0.0 }
    }
}

impl DspSettings {
    /// Equalizer and tone controls together, in dB per band.
    pub fn curve(&self) -> [f64; 10] {
        std::array::from_fn(|i| (if self.eq_on { self.eq[i] } else { 0.0 }) + (0..3).map(|t| TONE[t][i] * self.tone[t]).sum::<f64>())
    }

    pub fn eq_active(&self) -> bool {
        self.curve().iter().any(|g| g.abs() > 0.01)
    }

    /// Anything but the volume that changes the sound.
    pub fn colours(&self) -> bool {
        self.eq_active() || self.crossfeed || self.replay_gain || self.width > 0.0 || self.boost > 0.0
    }

    /// Every effect off; the volume stays.
    pub fn pure(&self) -> Self {
        Self { volume: self.volume, ..Default::default() }
    }

    /// Slider position to linear gain. Cubic taper; the top of the slider is exactly 1.
    pub fn volume_gain(&self) -> f64 {
        let v = self.volume.clamp(0.0, 1.0);
        if v >= 0.999 { 1.0 } else { v * v * v }
    }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z: [[f64; 2]; 2],
}

impl Biquad {
    fn peaking(rate: f64, freq: f64, gain_db: f64) -> Self {
        let q = std::f64::consts::SQRT_2;
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * freq / rate;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * w.cos() / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * w.cos() / a0,
            a2: (1.0 - alpha / a) / a0,
            z: Default::default(),
        }
    }

    #[inline]
    fn run(&mut self, ch: usize, x: f64) -> f64 {
        let z = &mut self.z[ch];
        let y = self.b0 * x + z[0];
        z[0] = self.b1 * x - self.a1 * y + z[1];
        z[1] = self.b2 * x - self.a2 * y;
        y
    }

    fn magnitude_db(&self, rate: f64, freq: f64) -> f64 {
        let w = 2.0 * PI * freq / rate;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let n = (self.b0 + self.b1 * c1 + self.b2 * c2).powi(2) + (self.b1 * s1 + self.b2 * s2).powi(2);
        let d = (1.0 + self.a1 * c1 + self.a2 * c2).powi(2) + (self.a1 * s1 + self.a2 * s2).powi(2);
        10.0 * (n / d).log10()
    }
}

/// Bauer-style crossfeed: each ear also hears a low-passed, delayed-by-phase
/// portion of the opposite channel, as it would from loudspeakers.
#[derive(Default)]
struct Crossfeed {
    lp: [f64; 2],
}

pub struct Chain {
    rate: f64,
    settings: DspSettings,
    bands: Vec<Biquad>,
    preamp: f64,
    crossfeed: Crossfeed,
    track_gain: f64,
    gain: f64,
    /// Peak level the limiter sees, falling slowly.
    level: f64,
    /// Transport fade, 0..1. Prevents clicks on pause, seek and stop.
    fade: f64,
    pub fade_target: f64,
}

impl Chain {
    pub fn new(rate: u32, settings: DspSettings) -> Self {
        let mut c = Self {
            rate: rate as f64,
            settings: DspSettings::default(),
            bands: vec![],
            preamp: 1.0,
            crossfeed: Crossfeed::default(),
            track_gain: 1.0,
            gain: 1.0,
            level: 0.0,
            fade: 0.0,
            fade_target: 1.0,
        };
        c.configure(settings);
        c.gain = c.target_gain();
        c
    }

    pub fn configure(&mut self, s: DspSettings) {
        let curve = s.curve();
        if curve != self.settings.curve() {
            let old = std::mem::take(&mut self.bands);
            if s.eq_active() {
                self.bands = EQ_FREQS
                    .iter()
                    .zip(curve)
                    .filter(|(f, _)| **f < self.rate * 0.45)
                    .map(|(f, g)| Biquad::peaking(self.rate, *f, g))
                    .collect();
                // Keep filter state so that dragging a slider does not click.
                for (n, o) in self.bands.iter_mut().zip(old) {
                    n.z = o.z;
                }
            }
            // Headroom equal to the highest point of the combined curve, so boosting never clips.
            let peak = (0..200)
                .map(|i| 20.0 * 1000f64.powf(i as f64 / 199.0))
                .filter(|f| *f < self.rate * 0.49)
                .map(|f| self.bands.iter().map(|b| b.magnitude_db(self.rate, f)).sum::<f64>())
                .fold(0.0, f64::max);
            self.preamp = 10f64.powf(-peak / 20.0);
        }
        self.settings = s;
    }

    pub fn set_track_gain(&mut self, gain_db: Option<f64>, peak: Option<f64>) {
        self.track_gain = match gain_db {
            Some(db) => {
                let g = 10f64.powf(db / 20.0);
                match peak {
                    Some(p) if p > 0.0 => g.min(1.0 / p),
                    _ => g.min(1.0),
                }
            }
            None => 1.0,
        };
    }

    fn target_gain(&self) -> f64 {
        let rg = if self.settings.replay_gain { self.track_gain } else { 1.0 };
        self.settings.volume_gain() * rg * self.preamp * self.boost() / self.side()
    }

    fn boost(&self) -> f64 {
        if self.settings.boost > 0.0 { 10f64.powf(self.settings.boost * BOOST_DB / 20.0) } else { 1.0 }
    }

    /// Factor for what differs between left and right. The same factor is taken
    /// off the overall level, because that is the most a channel can grow by.
    fn side(&self) -> f64 {
        1.0 + 0.7 * self.settings.width.clamp(0.0, 1.0)
    }

    /// True when `process` leaves samples untouched.
    pub fn is_neutral(&self) -> bool {
        self.bands.is_empty() && !self.settings.crossfeed && self.settings.width <= 0.0 && self.settings.boost <= 0.0 && self.target_gain() == 1.0
    }

    pub fn faded_out(&self) -> bool {
        self.fade == 0.0 && self.fade_target == 0.0
    }

    pub fn restart_fade(&mut self) {
        self.fade = 0.0;
        self.fade_target = 1.0;
    }

    /// Processes interleaved stereo in place.
    pub fn process(&mut self, buf: &mut [f64]) {
        let target = self.target_gain();
        if self.is_neutral() && self.gain == 1.0 && self.fade == 1.0 && self.fade_target == 1.0 {
            return;
        }
        let fade_step = 1.0 / (self.rate * 0.008);
        let smooth = 1.0 - (-1.0 / (self.rate * 0.01)).exp();
        // First-order low-pass at 700 Hz, cross level about -9 dB below direct.
        let lp = 1.0 - (-2.0 * PI * 700.0 / self.rate).exp();
        let side = self.side();
        // What the signal is multiplied by before the volume, and so what the limiter has to catch.
        let volume = self.settings.volume_gain();
        let drive = if self.settings.boost > 0.0 && volume > 0.0 { target / volume } else { 0.0 };
        let release = (-1.0 / (self.rate * 0.18)).exp();
        for f in buf.chunks_exact_mut(2) {
            for b in &mut self.bands {
                f[0] = b.run(0, f[0]);
                f[1] = b.run(1, f[1]);
            }
            if self.settings.crossfeed {
                self.crossfeed.lp[0] += lp * (f[0] - self.crossfeed.lp[0]);
                self.crossfeed.lp[1] += lp * (f[1] - self.crossfeed.lp[1]);
                let (l, r) = (f[0], f[1]);
                f[0] = (l + 0.35 * self.crossfeed.lp[1]) / 1.35;
                f[1] = (r + 0.35 * self.crossfeed.lp[0]) / 1.35;
            }
            if side != 1.0 {
                let (m, s) = ((f[0] + f[1]) * 0.5, (f[0] - f[1]) * 0.5 * side);
                (f[0], f[1]) = (m + s, m - s);
            }
            if drive > 0.0 {
                self.level = (self.level * release).max(f[0].abs().max(f[1].abs()) * drive);
                if self.level > 1.0 {
                    f[0] /= self.level;
                    f[1] /= self.level;
                }
            }
            if self.gain != target {
                self.gain += (target - self.gain) * smooth;
                if (self.gain - target).abs() < 1e-7 {
                    self.gain = target;
                }
            }
            if self.fade != self.fade_target {
                self.fade = if self.fade < self.fade_target {
                    (self.fade + fade_step).min(self.fade_target)
                } else {
                    (self.fade - fade_step).max(self.fade_target)
                };
            }
            let g = self.gain * self.fade;
            if g != 1.0 {
                f[0] *= g;
                f[1] *= g;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sample {
    Int { store: u8, valid: u8 },
    Float32,
}

/// Quantiser. Adds TPDF dither only when precision is actually being thrown away.
pub struct Quantizer {
    rng: u64,
}

impl Quantizer {
    pub fn new() -> Self {
        Self { rng: 0x9E37_79B9_7F4A_7C15 }
    }

    #[inline]
    fn uniform(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Stereo input, `channels` wide output; extra channels are silent.
    pub fn write(&mut self, input: &[f64], fmt: Sample, channels: usize, dither: bool, out: &mut Vec<u8>) {
        out.clear();
        for f in input.chunks_exact(2) {
            for ch in 0..channels {
                let x = if ch < 2 { f[ch] } else { 0.0 };
                match fmt {
                    Sample::Float32 => out.extend_from_slice(&(x.clamp(-1.0, 1.0) as f32).to_le_bytes()),
                    Sample::Int { store, valid } => {
                        let scale = (1i64 << (valid - 1)) as f64;
                        let d = if dither && ch < 2 { self.uniform() - self.uniform() } else { 0.0 };
                        let v = (x * scale + d).round().clamp(-scale, scale - 1.0) as i64;
                        let v = (v << (store - valid)) as i32;
                        out.extend_from_slice(&v.to_le_bytes()[..store as usize / 8]);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(settings: DspSettings) -> Chain {
        let mut c = Chain::new(48000, settings);
        c.process(&mut vec![0.0; 48000]);
        c
    }

    #[test]
    fn neutral_chain_is_bit_perfect_for_16_and_24_bit() {
        for bits in [16u8, 24] {
            let scale = (1i64 << (bits - 1)) as f64;
            let ints: Vec<i64> = (0..100_000i64)
                .map(|i| (i.wrapping_mul(7_919_333) % (2 * scale as i64)) - scale as i64)
                .collect();
            let mut buf: Vec<f64> = ints.iter().map(|v| *v as f64 / scale).collect();
            settled(DspSettings::default()).process(&mut buf);
            for (store, valid) in [(24u8, 24u8), (32, 24), (32, 32)] {
                let mut out = vec![];
                Quantizer::new().write(&buf, Sample::Int { store, valid }, 2, false, &mut out);
                let n = store as usize / 8;
                for (i, c) in out.chunks_exact(n).enumerate() {
                    let mut b = [0u8; 4];
                    b[4 - n..].copy_from_slice(c);
                    let got = (i32::from_le_bytes(b) as i64) >> (32 - bits);
                    let low = i32::from_le_bytes(b) as i64 & ((1i64 << (32 - bits)) - 1);
                    assert_eq!((got, low), (ints[i], 0), "{bits}-bit into {store}/{valid}");
                }
            }
        }
    }

    #[test]
    fn eq_boost_hits_its_frequency_and_never_clips() {
        let mut s = DspSettings { eq_on: true, ..Default::default() };
        s.eq = [12.0; 10];
        let mut c = settled(s);
        let peak = (0..200)
            .map(|i| 20.0 * 1000f64.powf(i as f64 / 199.0))
            .map(|f| {
                let mut buf: Vec<f64> = (0..9600)
                    .flat_map(|i| [(2.0 * PI * f * i as f64 / 48000.0).sin(); 2])
                    .collect();
                c.process(&mut buf);
                buf[9600..].iter().fold(0f64, |a, b| a.max(b.abs()))
            })
            .fold(0.0, f64::max);
        assert!(peak <= 1.01 && peak > 0.9, "peak {peak}");
        assert!((Biquad::peaking(48000.0, 1000.0, 6.0).magnitude_db(48000.0, 1000.0) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn tone_width_and_loudness_work_without_clipping() {
        let rms = |b: &[f64]| (b.iter().map(|x| x * x).sum::<f64>() / b.len() as f64).sqrt();
        // Loud bass on the left, quieter highs on the right.
        let sound = |level: f64| -> Vec<f64> {
            (0..48_000).flat_map(|i| { let t = 2.0 * PI * i as f64 / 48_000.0; [level * (60.0 * t).sin(), level * 0.6 * (3000.0 * t).sin()] }).collect()
        };
        let all = DspSettings { tone: [8.0, 8.0, 8.0], width: 1.0, boost: 1.0, ..Default::default() };
        let mut loud = sound(1.0);
        settled(all).process(&mut loud);
        assert!(loud.iter().all(|x| x.abs() <= 1.0 + 1e-9), "clips");
        let (mut quiet, plain) = (sound(0.1), sound(0.1));
        settled(DspSettings { boost: 1.0, ..Default::default() }).process(&mut quiet);
        assert!((rms(&quiet) / rms(&plain) - 10f64.powf(BOOST_DB / 20.0)).abs() < 0.01, "quiet music gets the full boost");
        let mut mono: Vec<f64> = (0..9600).flat_map(|i| [(i as f64 * 0.05).sin() * 0.5; 2]).collect();
        settled(DspSettings { width: 1.0, ..Default::default() }).process(&mut mono);
        assert!(mono.chunks_exact(2).all(|f| f[0] == f[1]), "the middle stays in the middle");
        let s = DspSettings { tone: [6.0, 0.0, 0.0], ..Default::default() };
        assert!(s.eq_active() && s.colours() && !s.pure().colours());
        assert!(!settled(DspSettings { width: 0.2, ..Default::default() }).is_neutral());
    }

    #[test]
    fn volume_and_replay_gain_leave_neutral_state() {
        assert!(settled(DspSettings::default()).is_neutral());
        assert!(!settled(DspSettings { volume: 0.5, ..Default::default() }).is_neutral());
        let mut c = settled(DspSettings { replay_gain: true, ..Default::default() });
        c.set_track_gain(Some(6.0), Some(0.9));
        assert!((c.target_gain() - 1.0 / 0.9).abs() < 1e-12, "peak must cap the gain");
    }

    #[test]
    fn dither_is_centered_and_small() {
        let mut out = vec![];
        Quantizer::new().write(&vec![0.0; 200_000], Sample::Int { store: 16, valid: 16 }, 2, true, &mut out);
        let v: Vec<f64> = out.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64).collect();
        assert!(v.iter().all(|x| x.abs() <= 1.0));
        assert!((v.iter().sum::<f64>() / v.len() as f64).abs() < 0.01);
    }
}
