//! How loud a song is to the ear, after ITU-R BS.1770, for files without ReplayGain tags.

use super::decode::{Decoder, Input};
use super::dsp::Biquad;
use anyhow::Result;
use std::f64::consts::PI;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// What ReplayGain 2 aims for, in LUFS.
const TARGET: f64 = -18.0;
/// Very quiet recordings are not lifted further than this, because their noise would come along.
const MOST: f64 = 12.0;

pub struct Meter {
    filters: [Biquad; 2],
    /// Frames in 100 ms.
    step: usize,
    sum: f64,
    filled: usize,
    steps: Vec<f64>,
    pub peak: f64,
}

impl Meter {
    pub fn new(rate: u32) -> Self {
        let rate = rate as f64;
        // The head as a shelf, then the ear's deafness to very low notes.
        let (k, q, a) = ((PI * 1681.974450955533 / rate).tan(), 0.7071752369554196, 10f64.powf(3.999843853973347 / 20.0));
        let b = a.powf(0.4996667741545416);
        let n = 1.0 + k / q + k * k;
        let shelf = Biquad::raw((a + b * k / q + k * k) / n, 2.0 * (k * k - a) / n, (a - b * k / q + k * k) / n, 2.0 * (k * k - 1.0) / n, (1.0 - k / q + k * k) / n);
        let (k, q) = ((PI * 38.13547087602444 / rate).tan(), 0.5003270373238773);
        let n = 1.0 + k / q + k * k;
        let low_cut = Biquad::raw(1.0, -2.0, 1.0, 2.0 * (k * k - 1.0) / n, (1.0 - k / q + k * k) / n);
        Self { filters: [shelf, low_cut], step: (rate / 10.0) as usize, sum: 0.0, filled: 0, steps: vec![], peak: 0.0 }
    }

    pub fn push(&mut self, stereo: &[f64]) {
        for f in stereo.chunks_exact(2) {
            for (ch, x) in f.iter().enumerate() {
                self.peak = self.peak.max(x.abs());
                let y = self.filters[0].run(ch, *x);
                let y = self.filters[1].run(ch, y);
                self.sum += y * y;
            }
            self.filled += 1;
            if self.filled == self.step {
                self.steps.push(self.sum / self.step as f64);
                (self.sum, self.filled) = (0.0, 0);
            }
        }
    }

    /// In LUFS; `None` for silence and for sounds too short to tell.
    pub fn loudness(&self) -> Option<f64> {
        let level = |p: f64| -0.691 + 10.0 * p.log10();
        // Blocks of 400 ms, one every 100 ms. Silence doesn't count, nor do passages far below the rest.
        let blocks: Vec<f64> = self.steps.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).filter(|p| level(*p) > -70.0).collect();
        let mean = |b: &[f64]| b.iter().sum::<f64>() / b.len() as f64;
        if blocks.is_empty() {
            return None;
        }
        let gate = level(mean(&blocks)) - 10.0;
        let loud: Vec<f64> = blocks.into_iter().filter(|p| level(*p) > gate).collect();
        (!loud.is_empty()).then(|| level(mean(&loud)))
    }
}

/// Gain in dB and peak of a file, as its ReplayGain tags would say.
pub fn measure(path: &Path) -> Result<Option<(f64, f64)>> {
    let mut dec = Decoder::open(&Input::File(path.into()), Arc::new(AtomicBool::new(false)))?;
    let mut meter = None;
    let mut buf = vec![];
    while dec.next(&mut buf)?.is_some() {
        meter.get_or_insert_with(|| Meter::new(dec.info.rate)).push(&buf);
    }
    Ok(meter.and_then(|m| Some(((TARGET - m.loudness()?).min(MOST), m.peak))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_tone_reads_as_the_standard_says() {
        for rate in [44_100u32, 48_000, 96_000] {
            let tone = |level: f64, secs: usize| -> Vec<f64> { (0..rate as usize * secs).flat_map(|i| [level * (2.0 * PI * 997.0 * i as f64 / rate as f64).sin(); 2]).collect() };
            let mut m = Meter::new(rate);
            m.push(&tone(0.1, 3));
            let l = m.loudness().unwrap();
            assert!((l + 20.0).abs() < 0.1, "{rate}: {l}");
            // Silence around it changes nothing.
            m.push(&vec![0.0; rate as usize * 10]);
            assert!((m.loudness().unwrap() + 20.0).abs() < 0.4);
            assert!((m.peak - 0.1).abs() < 1e-3);
        }
        assert_eq!(Meter::new(48_000).loudness(), None);
    }
}
