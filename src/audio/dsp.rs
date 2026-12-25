//! 64-bit DSP. Every stage is skipped entirely when it is neutral, so that an
//! untouched signal leaves the program with exactly the samples it came in with.

use super::space::{Space, Speakers};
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
    /// Left to right, -1 to 1.
    pub balance: f64,
    /// More bass and treble the quieter it plays, as the ear needs it.
    pub full: bool,
    /// Seconds two songs overlap; 0 joins them without a gap.
    pub crossfade: f64,
    /// Loudspeakers in a room, for headphones.
    pub space: Space,
    /// Overtones that let small speakers play bass they can't reach, 0 to 1.
    pub depth: f64,
    /// Correction for the listener's own headphones.
    pub phones: Option<Phones>,
    pub phones_on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Peak,
    Low,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub shape: Shape,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

/// Measured correction for one model of headphones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Phones {
    pub name: String,
    pub filters: Vec<Filter>,
}

impl Phones {
    /// Reads the parametric format that AutoEq and Equalizer APO share. The preamp line is
    /// not needed, because headroom is worked out from the filters.
    pub fn parse(name: &str, text: &str) -> Option<Self> {
        let mut filters = vec![];
        for line in text.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            let Some(on) = words.iter().position(|w| w.eq_ignore_ascii_case("on")) else { continue };
            if !words[0].eq_ignore_ascii_case("filter") {
                continue;
            }
            let after = |key: &str| -> Option<f64> {
                let at = words.iter().position(|w| w.eq_ignore_ascii_case(key))?;
                words.get(at + 1)?.replace(',', ".").parse().ok()
            };
            let shape = match words.get(on + 1).map(|w| w.to_ascii_uppercase()).as_deref() {
                Some("PK" | "PEQ") => Shape::Peak,
                Some("LS" | "LSC" | "LSQ") => Shape::Low,
                Some("HS" | "HSC" | "HSQ") => Shape::High,
                _ => continue,
            };
            let (Some(freq), Some(gain)) = (after("fc"), after("gain")) else { continue };
            let q = after("q").unwrap_or(std::f64::consts::FRAC_1_SQRT_2);
            if (10.0..=24_000.0).contains(&freq) && gain.abs() <= 30.0 && (0.05..=30.0).contains(&q) {
                filters.push(Filter { shape, freq, gain, q });
            }
        }
        filters.truncate(40);
        (!filters.is_empty()).then(|| Self { name: name.into(), filters })
    }
}

/// How strongly each tone control moves each equalizer band.
const TONE: [[f64; 10]; 3] = [
    [1.0, 1.0, 0.8, 0.35, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.15, 0.5, 0.9, 1.0, 0.6, 0.1, 0.0],
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.15, 0.6, 1.0, 1.0],
];
const EQ_Q: f64 = std::f64::consts::SQRT_2;
/// Ready-made settings of the equalizer, in dB from bass to treble.
pub const EQ_PRESETS: [(&str, [f64; 10]); 9] = [
    ("Flat", [0.0; 10]),
    ("Bass", [6.0, 5.0, 3.5, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Rock", [4.0, 3.0, 1.5, 0.0, -1.0, -0.5, 1.0, 2.5, 3.0, 3.0]),
    ("Pop", [-0.5, 1.0, 2.0, 1.5, 0.0, 0.5, 1.5, 2.0, 1.5, 1.0]),
    ("Hip-hop", [6.0, 5.0, 2.0, 1.0, -1.0, -0.5, 1.0, 1.0, 2.0, 2.0]),
    ("Electronic", [5.0, 4.0, 1.0, -0.5, -1.5, 0.0, 1.0, 2.0, 3.5, 4.0]),
    ("Acoustic", [2.0, 2.0, 1.5, 0.5, 0.5, 0.5, 1.5, 2.0, 2.0, 1.5]),
    ("Vocal", [-3.0, -2.0, -1.0, 0.5, 2.0, 3.0, 3.0, 2.0, 0.5, 0.0]),
    ("Late night", [3.0, 2.5, 1.5, 0.5, 0.0, 0.5, 1.0, 0.5, -1.5, -3.0]),
];
/// What the loudness control adds at most.
const BOOST_DB: f64 = 9.0;

impl Default for DspSettings {
    fn default() -> Self {
        Self { volume: 1.0, eq_on: false, eq: [0.0; 10], replay_gain: false, crossfeed: false, tone: [0.0; 3], width: 0.0, boost: 0.0, balance: 0.0, full: false, crossfade: 0.0, space: Space::Off, depth: 0.0, phones: None, phones_on: false }
    }
}

impl DspSettings {
    /// Equalizer and tone controls together, in dB per band.
    pub fn curve(&self) -> [f64; 10] {
        std::array::from_fn(|i| (if self.eq_on { self.eq[i] } else { 0.0 }) + (0..3).map(|t| TONE[t][i] * self.tone[t]).sum::<f64>())
    }

    /// What equalizer and tone controls do at `n` pitches, in dB. The bands lie in the middle
    /// of ten equal parts, from 22 Hz to 22 kHz.
    pub fn response(&self, n: usize) -> Vec<f32> {
        const RATE: f64 = 96_000.0;
        let bands: Vec<Biquad> = EQ_FREQS.iter().zip(self.curve()).filter(|b| b.1 != 0.0).map(|(f, g)| Biquad::peaking(RATE, *f, g, EQ_Q)).collect();
        (0..n)
            .map(|i| {
                let f = EQ_FREQS[0] * 2f64.powf(i as f64 / (n - 1) as f64 * 10.0 - 0.5);
                bands.iter().map(|b| b.magnitude_db(RATE, f)).sum::<f64>() as f32
            })
            .collect()
    }

    pub fn eq_active(&self) -> bool {
        self.curve().iter().any(|g| g.abs() > 0.01)
    }

    /// Anything but the volume that changes the sound.
    pub fn colours(&self) -> bool {
        self.eq_active() || self.crossfeed || self.replay_gain || self.width > 0.0 || self.boost > 0.0 || self.balance != 0.0 || self.full || self.crossfade > 0.0 || self.space != Space::Off || self.depth > 0.0 || self.correction().is_some()
    }

    pub fn correction(&self) -> Option<&Phones> {
        self.phones.as_ref().filter(|_| self.phones_on)
    }

    /// Lift of the lowest and the highest notes in dB for the volume set.
    fn lift(&self) -> [f64; 2] {
        let v = self.volume_gain();
        if !self.full || v >= 1.0 || v <= 0.0 {
            return [0.0; 2];
        }
        let down = -20.0 * v.log10();
        [(down * 0.28).min(10.0), (down * 0.11).min(4.0)]
    }

    /// Every effect off; the volume stays.
    pub fn pure(&self) -> Self {
        Self { volume: self.volume, phones: self.phones.clone(), ..Default::default() }
    }

    /// Slider position to linear gain. Cubic taper; the top of the slider is exactly 1.
    pub fn volume_gain(&self) -> f64 {
        let v = self.volume.clamp(0.0, 1.0);
        if v >= 0.999 { 1.0 } else { v * v * v }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z: [[f64; 2]; 2],
}

impl Biquad {
    pub fn raw(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self { b0, b1, b2, a1, a2, z: Default::default() }
    }

    fn of(rate: f64, f: &Filter) -> Self {
        if f.shape == Shape::Peak {
            return Self::peaking(rate, f.freq, f.gain, f.q);
        }
        let a = 10f64.powf(f.gain / 40.0);
        let (sin, cos) = (2.0 * PI * f.freq / rate).sin_cos();
        let slope = 2.0 * a.sqrt() * sin / (2.0 * f.q);
        // A high shelf is a low shelf seen from the other end.
        let s = if f.shape == Shape::Low { 1.0 } else { -1.0 };
        let (up, down) = (a + 1.0, a - 1.0);
        let a0 = up + s * down * cos + slope;
        Self::raw(
            a * (up - s * down * cos + slope) / a0,
            s * 2.0 * a * (down - s * up * cos) / a0,
            a * (up - s * down * cos - slope) / a0,
            -s * 2.0 * (down + s * up * cos) / a0,
            (up + s * down * cos - slope) / a0,
        )
    }

    /// Lets only what lies below `freq` through, or above it.
    fn pass(rate: f64, freq: f64, low: bool) -> Self {
        let (sin, cos) = (2.0 * PI * freq / rate).sin_cos();
        let alpha = sin * std::f64::consts::FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let b1 = if low { 1.0 - cos } else { -1.0 - cos };
        Self::raw(b1.abs() / 2.0 / a0, b1 / a0, b1.abs() / 2.0 / a0, -2.0 * cos / a0, (1.0 - alpha) / a0)
    }

    fn peaking(rate: f64, freq: f64, gain_db: f64, q: f64) -> Self {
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
    pub fn run(&mut self, ch: usize, x: f64) -> f64 {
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

/// The ear completes a missing low note from its overtones. This adds them, so that bass can
/// be heard on speakers that are too small for it.
struct Depth {
    low: Biquad,
    band: [Biquad; 3],
    env: f64,
    fall: f64,
}

impl Depth {
    fn new(rate: f64) -> Self {
        let cut = |f, low| Biquad::pass(rate, f, low);
        Self { low: cut(105.0, true), band: [cut(85.0, false), cut(85.0, false), cut(420.0, true)], env: 0.0, fall: (-1.0 / (rate * 0.06)).exp() }
    }

    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let low = self.low.run(0, x);
        self.env = (self.env * self.fall).max(low.abs()).max(1e-9);
        // The same shape at every level: even overtones from the first part, odd ones from the second.
        let mut y = low.abs() + low * low.abs() / self.env * 0.8;
        for b in &mut self.band {
            y = b.run(0, y);
        }
        y
    }
}

/// Looks a moment ahead and turns the sound down smoothly before a peak arrives, so
/// that loud passages are held back without being bent.
struct Limiter {
    delay: Vec<[f64; 2]>,
    /// Lowest gain needed within the time looked ahead, as (moment, gain).
    low: std::collections::VecDeque<(u64, f64)>,
    held: Vec<f64>,
    sum: f64,
    at: usize,
    now: u64,
    gain: f64,
    release: f64,
    last: [f64; 2],
}

impl Limiter {
    fn new(rate: f64) -> Self {
        let n = ((rate * 0.002) as usize).max(8);
        Self { delay: vec![[0.0; 2]; n], low: Default::default(), held: vec![1.0; n], sum: n as f64, at: 0, now: 0, gain: 1.0, release: 1.0 - (-1.0 / (rate * 0.12)).exp(), last: [0.0; 2] }
    }

    fn reset(&mut self) {
        self.delay.fill([0.0; 2]);
        self.held.fill(1.0);
        self.low.clear();
        (self.sum, self.gain, self.last) = (self.held.len() as f64, 1.0, [0.0; 2]);
    }

    /// `drive` is what the sound is multiplied by afterwards.
    #[inline]
    fn run(&mut self, x: [f64; 2], drive: f64) -> [f64; 2] {
        const CEILING: f64 = 0.98;
        let n = self.delay.len() as u64;
        // Between two samples the wave can rise a little above both.
        let between = (0..2).map(|c| (x[c] + self.last[c]).abs() * 0.5 + (x[c] - self.last[c]).abs() * 0.12).fold(0.0, f64::max);
        self.last = x;
        let peak = x[0].abs().max(x[1].abs()).max(between) * drive;
        let need = if peak > CEILING { CEILING / peak } else { 1.0 };
        self.gain = (self.gain + (1.0 - self.gain) * self.release).min(need);
        while self.low.back().is_some_and(|l| l.1 >= self.gain) {
            self.low.pop_back();
        }
        self.low.push_back((self.now, self.gain));
        if self.low[0].0 + n <= self.now {
            self.low.pop_front();
        }
        self.now += 1;
        // The average over the same time turns steps into slopes that are done when the peak is here.
        let low = self.low[0].1;
        self.sum += low - self.held[self.at];
        self.held[self.at] = low;
        let old = std::mem::replace(&mut self.delay[self.at], x);
        self.at += 1;
        if self.at == self.held.len() {
            self.at = 0;
            self.sum = self.held.iter().sum();
        }
        let g = (self.sum / n as f64).min(1.0);
        [old[0] * g, old[1] * g]
    }
}

pub struct Chain {
    rate: f64,
    settings: DspSettings,
    bands: Vec<Biquad>,
    /// For the headphones.
    phones: Vec<Biquad>,
    /// Bass and treble for quiet listening.
    lift: Vec<Biquad>,
    preamp: f64,
    crossfeed: Crossfeed,
    speakers: Option<Box<Speakers>>,
    depth: Option<Depth>,
    gain: f64,
    limiter: Limiter,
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
            phones: vec![],
            lift: vec![],
            preamp: 1.0,
            crossfeed: Crossfeed::default(),
            speakers: None,
            depth: None,
            gain: 1.0,
            limiter: Limiter::new(rate as f64),
            fade: 0.0,
            fade_target: 1.0,
        };
        c.configure(settings);
        c.gain = c.target_gain();
        c
    }

    pub fn configure(&mut self, s: DspSettings) {
        let curve = s.curve();
        // Keep filter state so that dragging a slider does not click.
        let renew = |new: Vec<Biquad>, old: &mut Vec<Biquad>| {
            let was = std::mem::replace(old, new);
            for (n, o) in old.iter_mut().zip(was) {
                n.z = o.z;
            }
        };
        let phones = s.correction() != self.settings.correction();
        if phones {
            let fit = |f: &&Filter| f.freq < self.rate * 0.45;
            renew(s.correction().map(|p| p.filters.iter().filter(fit).map(|f| Biquad::of(self.rate, f)).collect()).unwrap_or_default(), &mut self.phones);
        }
        if s.lift() != self.settings.lift() {
            let [low, high] = s.lift();
            let shelves = [Filter { shape: Shape::Low, freq: 110.0, gain: low, q: 0.6 }, Filter { shape: Shape::High, freq: 8500.0, gain: high, q: 0.6 }];
            renew(if low > 0.0 { shelves.iter().map(|f| Biquad::of(self.rate, f)).collect() } else { vec![] }, &mut self.lift);
        }
        if s.space != self.settings.space {
            self.speakers = Speakers::new(self.rate, s.space).map(Box::new);
        }
        if (s.depth > 0.0) != self.depth.is_some() {
            self.depth = (s.depth > 0.0).then(|| Depth::new(self.rate));
        }
        if Self::guarded(&s) && !Self::guarded(&self.settings) {
            self.limiter.reset();
        }
        if phones || curve != self.settings.curve() {
            let new = if s.eq_active() {
                EQ_FREQS
                    .iter()
                    .zip(curve)
                    .filter(|(f, _)| **f < self.rate * 0.45)
                    .map(|(f, g)| Biquad::peaking(self.rate, *f, g, EQ_Q))
                    .collect()
            } else {
                vec![]
            };
            renew(new, &mut self.bands);
            // Headroom equal to the highest point of the combined curve, so boosting never clips.
            let peak = (0..600)
                .map(|i| 20.0 * 1000f64.powf(i as f64 / 599.0))
                .filter(|f| *f < self.rate * 0.49)
                .map(|f| self.bands.iter().chain(&self.phones).map(|b| b.magnitude_db(self.rate, f)).sum::<f64>())
                .fold(0.0, f64::max);
            self.preamp = 10f64.powf(-peak / 20.0);
        }
        self.settings = s;
    }

    pub fn settings(&self) -> &DspSettings {
        &self.settings
    }

    fn target_gain(&self) -> f64 {
        self.settings.volume_gain() * self.preamp * self.boost() / self.side() * if self.speakers.is_some() { 0.80 } else { 1.0 }
    }

    /// What one song is multiplied by so that all sound about equally loud.
    pub fn track_gain(&self, gain_db: Option<f64>, peak: Option<f64>) -> f64 {
        match gain_db.filter(|_| self.settings.replay_gain) {
            Some(db) => {
                let g = 10f64.powf(db / 20.0);
                match peak {
                    Some(p) if p > 0.0 => g.min(1.0 / p),
                    _ => g.min(1.0),
                }
            }
            None => 1.0,
        }
    }

    /// Whether peaks may grow in a way that can't be known beforehand.
    fn guarded(s: &DspSettings) -> bool {
        s.boost > 0.0 || s.space != Space::Off || s.depth > 0.0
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
        self.bands.is_empty() && self.phones.is_empty() && self.lift.is_empty() && self.settings.balance == 0.0 && !self.settings.crossfeed && self.settings.width <= 0.0 && !Self::guarded(&self.settings) && self.target_gain() == 1.0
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
        let drive = if Self::guarded(&self.settings) && volume > 0.0 { target / volume } else { 0.0 };
        let balance = self.settings.balance.clamp(-1.0, 1.0);
        let sides = [(1.0 - balance).min(1.0), (1.0 + balance).min(1.0)];
        for f in buf.chunks_exact_mut(2) {
            for b in self.bands.iter_mut().chain(&mut self.phones).chain(&mut self.lift) {
                f[0] = b.run(0, f[0]);
                f[1] = b.run(1, f[1]);
            }
            if let Some(d) = &mut self.depth {
                let more = d.run((f[0] + f[1]) * 0.5) * self.settings.depth * 1.6;
                f[0] += more;
                f[1] += more;
            }
            if side != 1.0 {
                let (m, s) = ((f[0] + f[1]) * 0.5, (f[0] - f[1]) * 0.5 * side);
                (f[0], f[1]) = (m + s, m - s);
            }
            if let Some(s) = &mut self.speakers {
                [f[0], f[1]] = s.run([f[0], f[1]]);
            }
            if self.settings.crossfeed && self.speakers.is_none() {
                self.crossfeed.lp[0] += lp * (f[0] - self.crossfeed.lp[0]);
                self.crossfeed.lp[1] += lp * (f[1] - self.crossfeed.lp[1]);
                let (l, r) = (f[0], f[1]);
                f[0] = (l + 0.35 * self.crossfeed.lp[1]) / 1.35;
                f[1] = (r + 0.35 * self.crossfeed.lp[0]) / 1.35;
            }
            if drive > 0.0 {
                [f[0], f[1]] = self.limiter.run([f[0], f[1]], drive);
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
            if g != 1.0 || balance != 0.0 {
                f[0] *= g * sides[0];
                f[1] *= g * sides[1];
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
    /// Moves the rounding noise of 16 bits to where the ear is least sensitive.
    pub shaped: bool,
    errors: [[f64; 5]; 2],
}

impl Quantizer {
    pub fn new() -> Self {
        Self { rng: 0x9E37_79B9_7F4A_7C15, shaped: false, errors: Default::default() }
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
                        let v = if dither && self.shaped && ch < 2 {
                            // Lipshitz's five-step filter, made for 44.1 kHz.
                            const SHAPE: [f64; 5] = [2.033, -2.165, 1.959, -1.590, 0.6149];
                            let e = &mut self.errors[ch];
                            let want = x * scale - SHAPE.iter().zip(&*e).map(|(c, e)| c * e).sum::<f64>();
                            let got = (want + d).round();
                            e.rotate_right(1);
                            e[0] = (got - want).clamp(-2.0, 2.0);
                            got
                        } else {
                            (x * scale + d).round()
                        }
                        .clamp(-scale, scale - 1.0) as i64;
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
        assert!((Biquad::peaking(48000.0, 1000.0, 6.0, 1.4).magnitude_db(48000.0, 1000.0) - 6.0).abs() < 1e-9);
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
        let c = settled(DspSettings { replay_gain: true, ..Default::default() });
        assert!((c.track_gain(Some(6.0), Some(0.9)) - 1.0 / 0.9).abs() < 1e-12, "peak must cap the gain");
        assert_eq!(settled(DspSettings::default()).track_gain(Some(-6.0), None), 1.0);
    }

    #[test]
    fn headphone_files_are_read_and_applied() {
        let text = "Preamp: -6.1 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\nFilter 2: ON PK Fc 2000 Hz Gain -4.0 dB Q 1.41\nFilter 3: OFF PK Fc 50 Hz Gain 3 dB Q 1\nFilter 4: ON HSC Fc 10000 Hz Gain 3.0 dB Q 0.70\nrubbish";
        let p = Phones::parse("Mine", text).unwrap();
        assert_eq!(p.filters.len(), 3);
        assert!(Phones::parse("x", "hello on earth").is_none());
        let db = |f: usize, hz: f64| Biquad::of(48_000.0, &p.filters[f]).magnitude_db(48_000.0, hz);
        assert!((db(0, 5.0) - 5.5).abs() < 0.1 && db(0, 5000.0).abs() < 0.1, "low shelf");
        assert!((db(1, 2000.0) + 4.0).abs() < 0.01, "peak");
        assert!((db(2, 23_000.0) - 3.0).abs() < 0.1 && db(2, 200.0).abs() < 0.1, "high shelf");
        let s = DspSettings { phones: Some(p), phones_on: true, ..Default::default() };
        let c = settled(s.clone());
        assert!(!c.is_neutral() && c.preamp < 0.6, "headroom for the shelf");
        assert!(s.pure().phones.is_some() && settled(s.pure()).is_neutral(), "kept, but off");
    }

    #[test]
    fn quiet_listening_gets_fuller_and_never_louder_than_full_scale() {
        let s = |v| DspSettings { volume: v, full: true, ..Default::default() };
        assert!(settled(s(1.0)).is_neutral(), "nothing to make up for at full volume");
        let level = |hz: f64| {
            let mut c = settled(s(0.4));
            let mut b: Vec<f64> = (0..96_000).flat_map(|i| [(2.0 * PI * hz * i as f64 / 48_000.0).sin(); 2]).collect();
            c.process(&mut b);
            b[96_000..].iter().fold(0f64, |a, x| a.max(x.abs()))
        };
        let (low, mid) = (level(40.0), level(1000.0));
        assert!(low > mid * 1.5 && low < 1.0, "{low} {mid}");
        let mut b = vec![0.5; 200];
        settled(DspSettings { balance: 0.5, ..Default::default() }).process(&mut b);
        assert!((b[0] - 0.25).abs() < 1e-9 && b[1] == 0.5, "to the right");
    }

    #[test]
    fn limiter_bends_nothing_it_can_turn_down_in_time() {
        // A tone that suddenly gets loud: after the limiter it must still be a clean tone.
        let mut c = settled(DspSettings { boost: 1.0, ..Default::default() });
        let mut b: Vec<f64> = (0..96_000).flat_map(|i| [(2.0 * PI * 1000.0 * i as f64 / 48_000.0).sin() * if i < 24_000 { 0.05 } else { 0.9 }; 2]).collect();
        c.process(&mut b);
        assert!(b.iter().all(|x| x.abs() <= 1.0));
        let x: Vec<f64> = b.chunks_exact(2).map(|f| f[0]).skip(48_000).take(4800).collect();
        let fit = |hz: f64| {
            let (s, c) = x.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| { let (a, b) = (2.0 * PI * hz * i as f64 / 48_000.0).sin_cos(); (s + v * a, c + v * b) });
            s.hypot(c) * 2.0 / x.len() as f64
        };
        assert!(fit(3000.0) < fit(1000.0) * 0.003, "third harmonic {} of {}", fit(3000.0), fit(1000.0));
    }

    #[test]
    fn shaped_noise_leaves_the_middle_quieter() {
        let noise = |shaped| {
            let (mut q, mut out) = (Quantizer { shaped, ..Quantizer::new() }, vec![]);
            q.write(&vec![0.0; 88_200], Sample::Int { store: 16, valid: 16 }, 2, true, &mut out);
            let x: Vec<f64> = out.chunks_exact(4).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64).collect();
            // Power around 3 to 4 kHz, where hearing is keenest.
            (0..60).map(|k| { let w = 2.0 * PI * (3000.0 + k as f64 * 17.0) / 44_100.0; let (s, c) = x.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| (s + v * (w * i as f64).sin(), c + v * (w * i as f64).cos())); s * s + c * c }).sum::<f64>()
        };
        assert!(noise(true) < noise(false) * 0.1);
    }

    #[test]
    fn spatial_audio_and_deep_bass_stay_within_full_scale() {
        for space in [Space::Studio, Space::Room, Space::Hall] {
            let mut c = settled(DspSettings { space, depth: 1.0, tone: [6.0, 0.0, 6.0], width: 1.0, ..Default::default() });
            assert!(!c.is_neutral());
            let mut seed = 1u32;
            let mut b: Vec<f64> = (0..192_000).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); if seed >> 31 == 0 { 1.0 } else { -1.0 } }).collect();
            c.process(&mut b);
            assert!(b.iter().all(|x| x.abs() <= 1.0), "{space:?} clips");
        }
        // A 50 Hz note gains overtones that a small speaker can play, and nothing else changes.
        let part = |depth: f64, hz: f64| {
            let mut c = settled(DspSettings { depth, ..Default::default() });
            let mut b: Vec<f64> = (0..96_000).flat_map(|i| [(2.0 * PI * 50.0 * i as f64 / 48_000.0).sin() * 0.3; 2]).collect();
            c.process(&mut b);
            let (s, c) = b[96_000..].chunks_exact(2).enumerate().fold((0.0, 0.0), |(s, c), (i, f)| { let (a, b) = (2.0 * PI * hz * i as f64 / 48_000.0).sin_cos(); (s + f[0] * a, c + f[0] * b) });
            s.hypot(c) * 2.0 / 48_000.0
        };
        assert!(part(0.0, 100.0) < 1e-6 && part(1.0, 100.0) > 0.03 && part(1.0, 150.0) > 0.01, "{} {}", part(1.0, 100.0), part(1.0, 150.0));
        assert!(DspSettings { depth: 0.5, ..Default::default() }.colours() && !DspSettings { space: Space::Room, ..Default::default() }.pure().colours());
    }

    #[test]
    fn the_curve_shown_is_the_curve_heard() {
        let s = DspSettings { eq_on: true, eq: EQ_PRESETS[2].1, ..Default::default() };
        let shown = s.response(121);
        assert!((shown[6] - 4.0).abs() < 1.5 && shown.iter().all(|g| g.abs() < 12.0));
        assert!(DspSettings::default().response(30).iter().all(|g| *g == 0.0));
    }

    #[test]
    #[ignore = "measures time"]
    fn everything_at_once_is_cheap() {
        let mut c = settled(DspSettings { space: Space::Hall, depth: 1.0, boost: 1.0, width: 1.0, eq_on: true, eq: [3.0; 10], ..Default::default() });
        let mut b = vec![0.1; 960_000];
        let t = std::time::Instant::now();
        c.process(&mut b);
        println!("{:.2} % of one core at 48 kHz", t.elapsed().as_secs_f64() * 10.0);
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
