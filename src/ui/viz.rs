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

pub fn paint_wave(b: Bounds<Pixels>, peaks: Option<&[f32]>, progress: f32, accent: Hsla, window: &mut Window) {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let mid = b.top() + px(h / 2.0);
    let split = b.left() + px(w * progress.clamp(0.0, 1.0));
    let rest = white().opacity(0.26);
    match peaks {
        Some(p) if !p.is_empty() => {
            let step = 4.0;
            let n = (w / step) as usize;
            for i in 0..n {
                let (a, z) = (i * p.len() / n, ((i + 1) * p.len() / n).max(i * p.len() / n + 1));
                let v = p[a..z.min(p.len())].iter().cloned().fold(0.0, f32::max);
                let bar = (v.powf(1.3) * h).max(2.5);
                let x = b.left() + px(i as f32 * step);
                let color = if x < split { accent } else { rest };
                window.paint_quad(fill(Bounds::new(point(x, mid - px(bar / 2.0)), size(px(2.4), px(bar))), color).corner_radii(px(1.2)));
            }
        }
        _ => {
            let line = |l: Pixels, r: Pixels, c| fill(Bounds::from_corners(point(l, mid - px(2.)), point(r, mid + px(2.))), c).corner_radii(px(2.));
            window.paint_quad(line(b.left(), b.right(), rest));
            window.paint_quad(line(b.left(), split, accent));
        }
    }
    window.paint_quad(
        fill(Bounds::new(point(split - px(1.5), mid - px(h / 2.0)), size(px(3.), px(h))), white()).corner_radii(px(1.5)),
    );
}

/// The spectrum drawn as one smooth crest of water.
pub fn paint_current(b: Bounds<Pixels>, bands: &[f32], accent: Hsla, window: &mut Window) {
    if bands.len() < 3 || bands.iter().all(|b| *b < 0.01) {
        return;
    }
    for (scale, alpha) in [(1.0, 0.09), (0.68, 0.13), (0.38, 0.18)] {
        let at = |i: usize| {
            let edge = (std::f32::consts::PI * i as f32 / (bands.len() - 1) as f32).sin().powf(0.5);
            point(
                b.left() + b.size.width * (i as f32 / (bands.len() - 1) as f32),
                b.bottom() - b.size.height * (bands[i] * edge * scale).max(0.004),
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
