//! Loudspeakers for headphones. On headphones each ear hears only its own channel, so music
//! sits inside the head. Here two loudspeakers stand in front of the listener again: each ear
//! also hears the far one, later and duller, as the head casts its shadow, and the walls answer.
//!
//! What both channels share, such as the voice, passes the head untouched. Only the
//! difference between the channels is shaped, so nothing gets coloured in the middle.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Space {
    #[default]
    Off,
    /// Two good loudspeakers in a dry room.
    Studio,
    /// A living room.
    Room,
    /// A concert hall.
    Hall,
}

/// Late, dense echoes: how loud, how long until they have died away, and how large the room is.
struct Walls {
    early: f64,
    late: f64,
    secs: f64,
    size: f64,
    /// Milliseconds until the hall answers.
    wait: f64,
}

/// First echoes: milliseconds, strength, and how far to the right they come from.
const ECHOES: [(f64, f64, f64); 8] =
    [(3.1, 0.62, -0.8), (4.3, 0.58, 0.8), (7.9, 0.46, 0.35), (9.7, 0.42, -0.45), (13.3, 0.36, 0.95), (15.1, 0.33, -0.95), (19.9, 0.26, 0.2), (23.6, 0.22, -0.15)];
/// Lengths without a common beat, in milliseconds.
const LINES: [f64; 8] = [29.7, 37.1, 41.1, 43.7, 53.3, 59.9, 67.7, 73.1];

/// The past of a signal, readable between two samples.
struct Delay {
    buf: Vec<f64>,
    at: usize,
}

impl Delay {
    fn new(longest: f64) -> Self {
        Self { buf: vec![0.0; (longest as usize + 3).next_power_of_two()], at: 0 }
    }

    #[inline]
    fn push(&mut self, x: f64) {
        self.at = (self.at + 1) & (self.buf.len() - 1);
        // Nothing may linger as a number too small to compute quickly.
        self.buf[self.at] = if x.abs() < 1e-30 { 0.0 } else { x };
    }

    /// The value `back` samples before the newest one.
    #[inline]
    fn get(&self, back: usize) -> f64 {
        self.buf[self.at.wrapping_sub(back) & (self.buf.len() - 1)]
    }

    #[inline]
    fn between(&self, back: f64) -> f64 {
        let (i, k) = (back as usize, back.fract());
        self.get(i) * (1.0 - k) + self.get(i + 1) * k
    }
}

struct Echo {
    from: usize,
    /// Delay and strength for each ear.
    ears: [(usize, f64); 2],
}

pub struct Speakers {
    /// The way around the head: time in samples, dullness, strength.
    late: f64,
    dull: f64,
    shadow: f64,
    low: f64,
    around: Delay,
    dry: [Delay; 2],
    echoes: Vec<Echo>,
    /// Walls swallow treble.
    soft: [f64; 2],
    early: f64,
    lines: Vec<(Delay, usize, f64, f64)>,
    damp: f64,
    wait: usize,
    late_gain: f64,
    /// Bass stays out of the echoes, so that it keeps its punch.
    thin: [f64; 2],
    thin_k: f64,
    soft_k: f64,
}

impl Speakers {
    pub fn new(rate: f64, kind: Space) -> Option<Self> {
        let w = match kind {
            Space::Off => return None,
            Space::Studio => Walls { early: 0.17, late: 0.05, secs: 0.25, size: 0.35, wait: 6.0 },
            Space::Room => Walls { early: 0.27, late: 0.12, secs: 0.50, size: 0.60, wait: 10.0 },
            Space::Hall => Walls { early: 0.22, late: 0.25, secs: 2.0, size: 1.20, wait: 24.0 },
        };
        let ms = rate / 1000.0;
        let pole = |hz: f64| 1.0 - (-std::f64::consts::TAU * hz / rate).exp();
        let stretch = 0.6 + w.size * 0.6;
        let echoes = ECHOES
            .iter()
            .enumerate()
            .map(|(i, &(at, g, side))| {
                // The ear turned away hears it up to a quarter of a millisecond later.
                let ear = |dir: f64| (((at * stretch + 0.26 * (1.0 - dir * side) / 2.0) * ms).round() as usize, g * (0.62 + 0.38 * dir * side));
                Echo { from: i % 2, ears: [ear(-1.0), ear(1.0)] }
            })
            .collect();
        let lines = LINES
            .iter()
            .map(|l| {
                let n = (l * w.size * ms).round().max(8.0);
                (Delay::new(n), n as usize, 0.0, 10f64.powf(-3.0 * n / (rate * w.secs)))
            })
            .collect();
        Some(Self {
            late: 0.255 * ms,
            dull: pole(950.0),
            shadow: 0.72,
            low: 0.0,
            around: Delay::new(ms),
            dry: std::array::from_fn(|_| Delay::new(60.0 * ms)),
            echoes,
            soft: [0.0; 2],
            early: w.early,
            lines,
            damp: pole(if kind == Space::Hall { 5200.0 } else { 6500.0 }),
            wait: (w.wait * ms) as usize,
            late_gain: w.late,
            thin: [0.0; 2],
            thin_k: pole(190.0),
            soft_k: pole(7000.0),
        })
    }

    #[inline]
    pub fn run(&mut self, x: [f64; 2]) -> [f64; 2] {
        // Two loudspeakers and a head, seen as sum and difference: with F for the way around the
        // head, the sum stays as it is and the difference becomes (1 - F) / (1 + F) of itself.
        let (mid, side) = ((x[0] + x[1]) * 0.5, (x[0] - x[1]) * 0.5);
        let out = side - self.around.between(self.late - 1.0);
        self.low += self.dull * ((side + out) * self.shadow - self.low);
        self.around.push(self.low);

        for c in 0..2 {
            self.thin[c] += self.thin_k * (x[c] - self.thin[c]);
            self.dry[c].push(x[c] - self.thin[c]);
        }
        let mut wet = [0.0; 2];
        for e in &self.echoes {
            for (w, (at, g)) in wet.iter_mut().zip(e.ears) {
                *w += self.dry[e.from].get(at) * g;
            }
        }
        for (w, s) in wet.iter_mut().zip(&mut self.soft) {
            *s += self.soft_k * (*w * self.early - *s);
            *w = *s;
        }

        // Eight long echoes that feed each other evenly, until no single one can be told apart.
        let mut v = [0.0; 8];
        for (v, (line, n, dark, keep)) in v.iter_mut().zip(&mut self.lines) {
            *dark += self.damp * (line.get(*n - 1) - *dark);
            *v = *dark * *keep;
        }
        for span in [1, 2, 4] {
            for i in 0..8 {
                if i & span == 0 {
                    let (a, b) = (v[i], v[i | span]);
                    (v[i], v[i | span]) = ((a + b) * std::f64::consts::FRAC_1_SQRT_2, (a - b) * std::f64::consts::FRAC_1_SQRT_2);
                }
            }
        }
        for (i, (line, ..)) in self.lines.iter_mut().enumerate() {
            line.push(v[i] + self.dry[i & 1].get(self.wait));
        }
        wet[0] += (v[0] - v[3] + v[4] - v[7]) * self.late_gain;
        wet[1] += (v[1] - v[2] + v[5] - v[6]) * self.late_gain;
        [mid + out + wet[0], mid - out + wet[1]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [Space; 3] = [Space::Studio, Space::Room, Space::Hall];

    fn level(x: &[[f64; 2]], c: usize) -> f64 {
        (x.iter().map(|v| v[c] * v[c]).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn the_far_ear_hears_later_and_duller() {
        for rate in [44_100.0, 192_000.0] {
            let ear = |hz: f64| {
                let mut s = Speakers::new(rate, Space::Studio).unwrap();
                (s.early, s.late_gain) = (0.0, 0.0);
                let out: Vec<_> = (0..rate as usize / 2).map(|i| s.run([(std::f64::consts::TAU * hz * i as f64 / rate).sin(), 0.0])).collect();
                let end = &out[rate as usize / 4..];
                level(end, 1) / level(end, 0)
            };
            let (low, high) = (ear(150.0), ear(6000.0));
            assert!(low > 0.55 && low < 1.0 && high < 0.25, "{rate}: {low} {high}");
            let mut s = Speakers::new(rate, Space::Studio).unwrap();
            (s.early, s.late_gain) = (0.0, 0.0);
            let far: Vec<f64> = (0..200).map(|i| s.run([if i == 0 { 1.0 } else { 0.0 }, 0.0])[1]).collect();
            let first = far.iter().position(|v| v.abs() > 1e-6).unwrap() as f64 / rate;
            assert!((0.00020..0.00030).contains(&first), "{first}");
        }
    }

    #[test]
    fn the_middle_keeps_its_sound() {
        let mut s = Speakers::new(48_000.0, Space::Studio).unwrap();
        (s.early, s.late_gain) = (0.0, 0.0);
        for i in 0..5000 {
            let x = (i as f64 * 0.37).sin();
            let [l, r] = s.run([x, x]);
            assert!((l - x).abs() < 1e-12 && (r - x).abs() < 1e-12);
        }
    }

    #[test]
    fn rooms_ring_out_and_differ_between_the_ears() {
        for (kind, secs) in KINDS.into_iter().zip([0.25, 0.5, 2.0]) {
            let mut s = Speakers::new(48_000.0, kind).unwrap();
            let out: Vec<_> = (0..(48_000.0 * secs * 2.4) as usize).map(|i| s.run([if i == 0 { 1.0 } else { 0.0 }; 2])).collect();
            let part = |from: f64, to: f64| level(&out[(48_000.0 * from) as usize..(48_000.0 * to) as usize], 0);
            let (start, end) = (part(0.03, 0.10), part(secs * 1.6, secs * 2.2));
            assert!(start > 1e-5 && end < start * 0.003, "{kind:?}: {start} {end}");
            let tail = &out[2400..12_000];
            let same: f64 = tail.iter().map(|v| v[0] * v[1]).sum::<f64>() / (9600.0 * level(tail, 0) * level(tail, 1));
            assert!(same.abs() < 0.45, "{kind:?}: the ears hear {same} of the same");
        }
    }
}
