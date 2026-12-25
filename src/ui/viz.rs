//! Painted pieces: the waveform seek bar and the live spectrum current.

use gpui::*;

/// Log-spaced spectrum of the newest samples, 0..1 per band.
pub fn spectrum(samples: &[f32], rate: f32, bands: usize) -> Vec<f32> {
    const N: usize = 2048;
    if samples.len() < N {
        return vec![0.0; bands];
    }
    let mut re: Vec<f32> = samples[samples.len() - N..]
        .iter()
        .enumerate()
        .map(|(i, s)| s * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()))
        .collect();
    let mut im = vec![0f32; N];
    fft(&mut re, &mut im);
    let bin = |f: f32| ((f / rate * N as f32) as usize).clamp(1, N / 2 - 1);
    (0..bands)
        .map(|b| {
            let f = |b: usize| 35.0 * (460f32).powf(b as f32 / bands as f32);
            let (lo, hi) = (bin(f(b)), bin(f(b + 1)));
            let p = (lo..=hi).map(|i| re[i] * re[i] + im[i] * im[i]).fold(0.0, f32::max);
            let db = 10.0 * (p / (N as f32 / 4.0).powi(2) + 1e-12).log10() + b as f32 / bands as f32 * 14.0;
            ((db + 66.0) / 62.0).clamp(0.0, 1.0)
        })
        .collect()
}

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = -std::f32::consts::TAU / len as f32;
        for i in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (a * k as f32).sin_cos();
                let (p, q) = (i + k, i + k + len / 2);
                let (tr, ti) = (re[q] * c - im[q] * s, re[q] * s + im[q] * c);
                (re[q], im[q]) = (re[p] - tr, im[p] - ti);
                (re[p], im[p]) = (re[p] + tr, im[p] + ti);
            }
        }
        len <<= 1;
    }
}

/// A thin rounded line, the calm way to show progress.
pub fn paint_line(b: Bounds<Pixels>, progress: f32, color: Hsla, window: &mut Window) {
    let mid = b.top() + b.size.height / 2.0;
    let split = b.left() + b.size.width * progress.clamp(0.0, 1.0);
    let line = |r: Pixels, c| fill(Bounds::from_corners(point(b.left(), mid - px(2.)), point(r, mid + px(2.))), c).corner_radii(px(2.));
    window.paint_quad(line(b.right(), white().opacity(0.14)));
    window.paint_quad(line(split.max(b.left() + px(4.)), color));
}

/// The shape of the song in soft rounded bars. Falls back to a line until it is known.
pub fn paint_wave(b: Bounds<Pixels>, peaks: Option<&[f32]>, progress: f32, color: Hsla, window: &mut Window) {
    let Some(p) = peaks.filter(|p| !p.is_empty()) else { return paint_line(b, progress, color, window) };
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let mid = b.top() + px(h / 2.0);
    let (step, bar) = (7.0, 3.0);
    let n = ((w / step) as usize).max(1);
    for i in 0..n {
        let (a, z) = (i * p.len() / n, ((i + 1) * p.len() / n).max(i * p.len() / n + 1));
        let part = &p[a..z.min(p.len())];
        let v = part.iter().sum::<f32>() / part.len() as f32;
        let tall = (v * h * 0.8).max(bar);
        // The bar under the playhead fills gradually.
        let done = (progress * n as f32 - i as f32).clamp(0.0, 1.0);
        let c = white().opacity(0.16).blend(color.opacity(done));
        window.paint_quad(fill(Bounds::new(point(b.left() + px(i as f32 * step), mid - px(tall / 2.0)), size(px(bar), px(tall))), c).corner_radii(px(bar / 2.0)));
    }
}

/// The spectrum drawn as one smooth crest of water.
pub fn paint_current(b: Bounds<Pixels>, bands: &[f32], accent: Hsla, window: &mut Window) {
    if bands.len() < 3 || bands.iter().all(|b| *b < 0.01) {
        return;
    }
    for (scale, alpha) in [(1.0, 0.035), (0.68, 0.045), (0.38, 0.06)] {
        let at = |i: usize| {
            let edge = (std::f32::consts::PI * i as f32 / (bands.len() - 1) as f32).sin().powf(0.5);
            point(
                b.left() + b.size.width * (i as f32 / (bands.len() - 1) as f32),
                b.bottom() - b.size.height * (bands[i] * edge * scale),
            )
        };
        let mut p = PathBuilder::fill();
        p.move_to(b.bottom_left());
        p.line_to(at(0));
        for i in 1..bands.len() - 1 {
            let (c, n) = (at(i), at(i + 1));
            p.curve_to(point((c.x + n.x) / 2.0, (c.y + n.y) / 2.0), c);
        }
        p.line_to(at(bands.len() - 1));
        p.line_to(b.bottom_right());
        p.close();
        if let Ok(path) = p.build() {
            window.paint_path(path, accent.opacity(alpha));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn spectrum_finds_the_tone() {
        let s: Vec<f32> = (0..2048).map(|i| (i as f32 / 48000.0 * 1000.0 * std::f32::consts::TAU).sin()).collect();
        let b = super::spectrum(&s, 48000.0, 48);
        let top = (0..48).max_by(|x, y| b[*x].total_cmp(&b[*y])).unwrap();
        let f = 35.0 * 460f32.powf(top as f32 / 48.0);
        assert!((800.0..1200.0).contains(&f), "{f}");
    }
}
