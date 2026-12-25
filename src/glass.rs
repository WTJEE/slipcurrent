//! The colours of the song: a little light on black, and the glass in front of it.
//!
//! GPUI has no backdrop filter, so both are computed here. The light is soft to begin
//! with, so a panel in front of it only needs the glass itself: a black veil, streaks of
//! reflected light and an edge that catches it. Menus and dialogs float over sharp
//! content; they render what a frosted slab at their exact position would show.

use crate::ui::waves::{Tones, tones};
use gpui::*;
use image::{Frame, RgbaImage};
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const W: usize = 960;
const H: usize = 600;

pub type Rgb = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub a: Rgb,
    pub b: Rgb,
    /// Light version of the main hue, for progress and the current track.
    pub accent: Rgb,
    /// For the living background.
    pub tones: Tones,
    /// Light from above, from the side and from below.
    pub flood: [Rgb; 3],
}

impl Default for Palette {
    fn default() -> Self {
        Self { a: [0.13, 0.17, 0.27], b: [0.12, 0.15, 0.24], accent: [0.42, 0.70, 1.0], tones: tones(0.575, 0.50, 0.85), flood: flood(0.60, 0.72, 0.62) }
    }
}

pub fn hsl(h: f32, s: f32, l: f32) -> Rgb {
    let c: Rgba = Hsla { h: h.rem_euclid(1.0), s, l, a: 1.0 }.into();
    [c.r, c.g, c.b]
}

/// The second hue, at most a small turn away from the first, so that the two blend cleanly.
fn near(a: f32, b: f32) -> f32 {
    let d = (b - a + 0.5).rem_euclid(1.0) - 0.5;
    a + d.clamp(-0.10, 0.10)
}

/// The second hue again, but far enough from the first to be seen next to it.
fn turned(a: f32, b: f32) -> f32 {
    let d = (b - a + 0.5).rem_euclid(1.0) - 0.5;
    a + if d.abs() < 0.09 { 0.11f32.copysign(d) } else { d.clamp(-0.22, 0.22) }
}

/// A hue as bright as white text on it allows, whatever the hue.
fn lit(h: f32, s: f32, brightness: f32) -> Rgb {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let bright = |c: Rgb| linear(c[0]) * 0.2126 + linear(c[1]) * 0.7152 + linear(c[2]) * 0.0722;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..12 {
        let l = (low + high) / 2.0;
        if bright(hsl(h, s, l)) < brightness { low = l } else { high = l }
    }
    hsl(h, s, low)
}

fn flood(h1: f32, h2: f32, s: f32) -> [Rgb; 3] {
    [lit(h1, s, 0.135), lit(h2, s, 0.085), lit(h2, s, 0.045)]
}

/// What lies behind everything: black, with a breath of the song's colours from above
/// and behind the cover in the player.
pub fn floor(p: &Palette, w: u32, h: u32) -> Arc<RenderImage> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    let (fw, fh) = (w as f32, h as f32);
    // Centre, reach and strength of each light, in parts of the window.
    let spots = [(0.60, -0.24, 0.42, 0.40, p.flood[0], 0.50), (0.29, 0.38, 0.24, 0.36, p.flood[0], 0.20), (1.06, -0.10, 0.22, 0.40, p.flood[1], 0.26), (0.50, 1.16, 0.55, 0.16, p.flood[2], 0.20)];
    let columns: Vec<[f32; 4]> = (0..w).map(|x| spots.map(|s| (-((x as f32 / fw - s.0) / s.2).powi(2)).exp())).collect();
    out.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        let v = y as f32 / fh;
        let rows = spots.map(|s| (-((v - s.1) / s.3).powi(2)).exp() * s.5);
        for (x, o) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut c: Rgb = [0.0; 3];
            for i in 0..4 {
                let k = columns[x][i] * rows[i];
                for n in 0..3 {
                    // Lights add up without ever washing out.
                    c[n] += (1.0 - c[n] * 1.6).max(0.0) * spots[i].4[n] * k;
                }
            }
            put(o, c, 1.0, x, y);
        }
    });
    to_image(w, h, out)
}

/// What a sheet of glass is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pane {
    /// The bars above and below the content.
    Panel,
    /// The round lens in the player.
    Lens,
}

/// The glass alone, to be laid over whatever is behind it.
fn pane_pixels(kind: Pane, w: usize, h: usize, radius: f32, scale: f32) -> Vec<u8> {
    let (fw, fh) = (w as f32, h as f32);
    let radius = radius.min(fw / 2.0).min(fh / 2.0);
    let (hx, hy) = (fw / 2.0 - radius, fh / 2.0 - radius);
    let (veil, sheen, line) = match kind {
        Pane::Panel => (0.72, 0.082, 0.36),
        Pane::Lens => (0.62, 0.15, 0.85),
    };
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, o) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (px, py) = (x as f32 + 0.5 - fw / 2.0, y as f32 + 0.5 - fh / 2.0);
            let (qx, qy) = (px.abs() - hx, py.abs() - hy);
            let (mx, my) = (qx.max(0.0), qy.max(0.0));
            let len = (mx * mx + my * my).sqrt();
            let depth = radius - len - qx.max(qy).min(0.0);
            if depth <= -0.5 {
                continue;
            }
            let (nx, ny) = if len > 0.0 { (mx / len * px.signum(), my / len * py.signum()) } else if qx > qy { (px.signum(), 0.0) } else { (0.0, py.signum()) };
            let d = depth / scale;
            let (u, v) = (x as f32 / fw, y as f32 / fh);
            // Two streaks of light lie across the glass, softer towards its foot.
            let t = (x as f32 + y as f32 * 0.42) / (fw + fh * 0.42);
            let streak = |at: f32, wide: f32| (-((t - at) / wide).powi(2)).exp();
            let mut light = sheen * (0.42 + 0.95 * streak(0.12, 0.20) + 0.55 * streak(0.66, 0.11)) * (1.0 - 0.72 * smooth(v));
            // The rim: a hairline, brightest where it faces the light, and a breath of it inside.
            let facing = -(nx * 0.50 + ny * 0.87);
            let across = 0.55 + 0.45 * (u * std::f32::consts::PI).sin();
            let edge = (1.0 - (d - 0.6).abs()).clamp(0.0, 1.0);
            light += edge * line * (0.30 + 0.90 * facing.max(0.0).powi(2) * across + 0.32 * (-facing).max(0.0).powi(3));
            light += (1.0 - d / 9.0).clamp(0.0, 1.0).powi(3) * line * 0.22 * (0.35 + 0.65 * facing.max(0.0));
            if kind == Pane::Lens {
                // A groove for the progress ring, and a second bevel around it.
                let r = (px * px + py * py).sqrt() / (fw / 2.0);
                light += 0.07 * (-((r - 0.86) * fw / 2.0 / scale / 0.9).powi(2)).exp();
                light += 0.10 * smooth((r - 0.86) / 0.14) * (0.25 + 0.75 * facing.max(0.0));
            }
            let light = light.clamp(0.0, 0.92);
            let a = 1.0 - (1.0 - veil) * (1.0 - light);
            let c = (0.035 * veil * (1.0 - light) + light) / a;
            let n = (52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract()).fract();
            let c = (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            *o = [c, c, c, (a * (depth + 0.5).clamp(0.0, 1.0) * 255.0 + n) as u8];
        }
    });
    out
}

type PaneKey = (Pane, u32, u32, u32, u32);

thread_local! {
    /// Sheets by shape, with the moment each was last used. Equal tiles share one.
    static PANES: RefCell<(u64, HashMap<PaneKey, (u64, Arc<RenderImage>)>)> = RefCell::default();
}

/// Glass filling its (relative) parent, to be its first child.
pub fn pane(kind: Pane, radius: f32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let scale = window.scale_factor();
        let dev = |p: Pixels| (f32::from(p) * scale).round();
        let (w, h) = (dev(bounds.size.width), dev(bounds.size.height));
        if w < 2.0 || h < 2.0 {
            return;
        }
        let key = (kind, w as u32, h as u32, (radius * 10.0) as u32, (scale * 100.0) as u32);
        let img = PANES.with_borrow_mut(|(now, all)| {
            *now += 1;
            if !all.contains_key(&key) && all.len() >= 72 {
                // Only shapes left over from other window sizes get this old.
                let old: Vec<_> = { let mut v: Vec<_> = all.iter().map(|(k, p)| (p.0, *k)).collect(); v.sort_unstable_by_key(|p| p.0); v.into_iter().take(24).map(|p| p.1).collect() };
                for k in old {
                    if let Some((_, img)) = all.remove(&k) {
                        window.drop_image(img).ok();
                    }
                }
            }
            let entry = all.entry(key).or_insert_with(|| (0, to_image(w as u32, h as u32, pane_pixels(kind, w as usize, h as usize, radius * scale, scale))));
            entry.0 = *now;
            entry.1.clone()
        });
        let at = Bounds { origin: point(px(dev(bounds.left()) / scale), px(dev(bounds.top()) / scale)), size: size(px(w / scale), px(h / scale)) };
        window.paint_image(at, at, Corners::default(), img, 0, false).ok();
    })
    .absolute()
    .inset_0()
    .size_full()
}

impl Palette {
    /// Two dominant hues of the cover, with lightness fixed so that text stays readable on any art.
    pub fn from_cover(path: &str) -> Option<Self> {
        let img = image::open(path).ok()?.thumbnail(48, 48).to_rgb8();
        let mut bins = [0f32; 24];
        let mut total = 0.0;
        for p in img.pixels() {
            let [r, g, b] = p.0.map(|v| v as f32 / 255.0);
            let c: Hsla = Rgba { r, g, b, a: 1.0 }.into();
            let weight = c.s * (1.0 - (2.0 * c.l - 1.0).abs());
            bins[(c.h * 24.0) as usize % 24] += weight;
            total += weight;
        }
        if total / ((img.width() * img.height()) as f32) < 0.04 {
            // Black-and-white art gets silver light.
            return Some(Self { a: [0.2, 0.21, 0.24], b: [0.18, 0.19, 0.22], accent: [0.90, 0.91, 0.94], tones: tones(0.6, 0.6, 0.06), flood: flood(0.62, 0.62, 0.08) });
        }
        let best = |skip: Option<usize>| {
            (0..24usize)
                .filter(|i| skip.is_none_or(|s| { let d = i.abs_diff(s); d.min(24 - d) >= 3 }))
                .max_by(|x, y| bins[*x].total_cmp(&bins[*y]))
                .unwrap_or(0)
        };
        let first = best(None);
        let second = best(Some(first));
        let h1 = (first as f32 + 0.5) / 24.0;
        let h2 = if bins[second] > bins[first] * 0.12 { (second as f32 + 0.5) / 24.0 } else { h1 + 0.09 };
        Some(Self { a: hsl(h1, 0.45, 0.27), b: hsl(h2, 0.45, 0.30), accent: hsl(h1, 0.62, 0.74), tones: tones(h1, near(h1, h2), 0.72), flood: flood(h1, turned(h1, h2), 0.66) })
    }

    /// Colours for a track without artwork, matching the tile drawn in its place.
    pub fn from_hue(h: f32) -> Self {
        Self { a: hsl(h, 0.42, 0.46), b: hsl(h + 0.1, 0.5, 0.2), accent: hsl(h, 0.62, 0.76), tones: tones(h, h + 0.08, 0.72), flood: flood(h, h + 0.12, 0.62) }
    }
}

pub struct Backdrop {
    sharp: Vec<Rgb>,
    soft: Vec<Rgb>,
}

impl Backdrop {
    /// Quiet and dark, for the library.
    pub fn library(art: &[Rgb]) -> Self {
        const TOP: Rgb = [0.030, 0.030, 0.034];
        const LOW: Rgb = [0.012, 0.012, 0.014];
        let mut px = blur(art, 60);
        let gain = 0.17 / luma(&px).max(0.17);
        shade(&mut px, |c, u, v| {
            let k = smooth(u * 0.35 + v * 0.75);
            let light = gain * (0.46 - 0.30 * k);
            std::array::from_fn(|i| TOP[i] + (LOW[i] - TOP[i]) * k + c[i] * light)
        });
        Self::from_pixels(px)
    }

    fn from_pixels(sharp: Vec<Rgb>) -> Self {
        let soft = blur(&sharp, 26);
        Self { sharp, soft }
    }
}

/// The look of one track.
pub struct Scene {
    room: Backdrop,
    pub palette: Palette,
}

impl Scene {
    /// Takes the colours of the cover, none of its pixels. `name` stands in when there is no cover.
    pub fn new(cover: Option<&str>, name: &str) -> Self {
        let palette = cover.and_then(Palette::from_cover).unwrap_or_else(|| {
            if name.is_empty() { Palette::default() } else { Palette::from_hue(md5::compute(name).0[0] as f32 / 255.0) }
        });
        Self { room: Backdrop::library(&currents(&palette)), palette }
    }
}

fn luma(px: &[Rgb]) -> f32 {
    px.iter().map(|c| c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11).sum::<f32>() / px.len() as f32
}

fn shade(px: &mut [Rgb], f: impl Fn(Rgb, f32, f32) -> Rgb + Sync) {
    px.par_chunks_mut(W).enumerate().for_each(|(y, row)| {
        for (x, c) in row.iter_mut().enumerate() {
            *c = f(*c, x as f32 / W as f32, y as f32 / H as f32);
        }
    });
}

pub fn to_image(w: u32, h: u32, bgra: Vec<u8>) -> Arc<RenderImage> {
    let buf = RgbaImage::from_raw(w, h, bgra).expect("buffer size");
    Arc::new(RenderImage::new(vec![Frame::new(buf)]))
}

/// Writes a pixel with ordered noise, so dark gradients do not band.
#[inline]
fn put(o: &mut [u8], c: Rgb, a: f32, x: usize, y: usize) {
    let n = (52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract()).fract();
    for k in 0..3 {
        o[2 - k] = (c[k].clamp(0.0, 1.0) * 255.0 + n) as u8;
    }
    o[3] = (a * 255.0 + 0.5) as u8;
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Stands in for artwork: slow waves between the two colours.
fn currents(p: &Palette) -> Vec<Rgb> {
    let mut out = vec![[0f32; 3]; W * H];
    shade(&mut out, |_, u, v| {
        let k = 0.5 + 0.5 * ((u * 3.1 + (v * 4.3 + u * 1.7).sin() * 0.9).sin() * 0.7 + (v * 3.7 - u * 2.1).cos() * 0.3);
        std::array::from_fn(|i| p.a[i] + (p.b[i] - p.a[i]) * smooth(k))
    });
    out
}

/// Three box passes, close to a Gaussian.
fn blur(src: &[Rgb], r: usize) -> Vec<Rgb> {
    let mut a = src.to_vec();
    for _ in 0..3 {
        a = transpose(&box_rows(&a, W, r), W, H);
        a = transpose(&box_rows(&a, H, r), H, W);
    }
    a
}

fn box_rows(src: &[Rgb], w: usize, r: usize) -> Vec<Rgb> {
    let mut out = vec![[0f32; 3]; src.len()];
    out.par_chunks_mut(w).zip(src.par_chunks(w)).for_each(|(o, s)| {
        let at = |i: isize| s[i.clamp(0, w as isize - 1) as usize];
        for k in 0..3 {
            let r = r as isize;
            let mut sum: f32 = (-r..=r).map(|i| at(i)[k]).sum();
            for x in 0..w as isize {
                o[x as usize][k] = sum / (2 * r + 1) as f32;
                sum += at(x + r + 1)[k] - at(x - r)[k];
            }
        }
    });
    out
}

fn transpose(src: &[Rgb], w: usize, h: usize) -> Vec<Rgb> {
    let mut out = vec![[0f32; 3]; src.len()];
    out.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        for (y, o) in col.iter_mut().enumerate() {
            *o = src[y * w + x];
        }
    });
    out
}

fn sample(img: &[Rgb], u: f32, v: f32) -> Rgb {
    let x = (u * W as f32 - 0.5).clamp(0.0, W as f32 - 1.001);
    let y = (v * H as f32 - 0.5).clamp(0.0, H as f32 - 1.001);
    let (xi, yi) = (x as usize, y as usize);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let at = |x: usize, y: usize| img[y.min(H - 1) * W + x.min(W - 1)];
    let (a, b, c, d) = (at(xi, yi), at(xi + 1, yi), at(xi, yi + 1), at(xi + 1, yi + 1));
    std::array::from_fn(|k| (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Slab {
    pub radius: f32,
    /// How far the rim curves inward, in logical pixels.
    pub rim: f32,
    /// 0 is clear glass, 1 fully frosted.
    pub frost: f32,
    /// White veil that lifts the panel off the background.
    pub tint: f32,
}

pub const MENU: Slab = Slab { radius: 14.0, rim: 6.0, frost: 1.0, tint: 0.085 };
/// `rect` is x, y, w, h in device pixels; `win` the window size in device pixels.
fn render(b: &Backdrop, rect: [i32; 4], win: [f32; 2], s: Slab, scale: f32) -> Vec<u8> {
    let [x0, y0, w, h] = rect;
    let (fw, fh) = (w as f32, h as f32);
    let radius = (s.radius * scale).min(fw / 2.0).min(fh / 2.0);
    let rim = (s.rim * scale).min(fw / 2.0).min(fh / 2.0);
    let (hx, hy) = (fw / 2.0 - radius, fh / 2.0 - radius);
    let mut out = vec![0u8; (w * h * 4) as usize];
    out.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (px, py) = (x as f32 + 0.5 - fw / 2.0, y as f32 + 0.5 - fh / 2.0);
            let (qx, qy) = (px.abs() - hx, py.abs() - hy);
            let (mx, my) = (qx.max(0.0), qy.max(0.0));
            let len = (mx * mx + my * my).sqrt();
            // Distance from the edge, positive inside.
            let depth = radius - len - qx.max(qy).min(0.0);
            if depth <= -0.5 {
                continue;
            }
            let (gx, gy) = (x0 as f32 + x as f32 + 0.5, y0 as f32 + y as f32 + 0.5);
            let mut c;
            if depth < rim {
                let (nx, ny) = if len > 0.0 {
                    (mx / len * px.signum(), my / len * py.signum())
                } else if qx > qy {
                    (px.signum(), 0.0)
                } else {
                    (0.0, py.signum())
                };
                // A quarter-circle bevel: flat inside, steep at the very edge.
                let t = 1.0 - (depth / rim).clamp(0.0, 1.0);
                let slope = t * t * t / (1.0 - t * t * 0.96).sqrt();
                let bend = -slope * rim * 1.5;
                let at = |k: f32| [(gx + nx * bend * k) / win[0], (gy + ny * bend * k) / win[1]];
                // Slightly different index per colour gives the faint spectral fringe.
                let clear: Rgb = std::array::from_fn(|k| {
                    let [u, v] = at([0.94, 1.0, 1.06][k]);
                    sample(&b.sharp, u, v)[k]
                });
                let [u, v] = at(1.0);
                let soft = sample(&b.soft, u, v);
                let frost = s.frost * (1.0 - smooth(t * 1.25) * 0.8);
                c = std::array::from_fn(|k| clear[k] + (soft[k] - clear[k]) * frost);
                // One bright hairline: strongest at the upper left, returning at the lower right.
                let facing = -(nx * 0.55 + ny * 0.835);
                let line = (1.0 - ((depth - 0.8 * scale) / (0.8 * scale)).abs()).max(0.0);
                let power = 0.035 + 0.075 * facing.max(0.0).powi(2) + 0.03 * (-facing).max(0.0).powi(2);
                // Dispersion shows only where the edge turns, as in a real bevel.
                let turn = (nx * ny).abs() * 0.5;
                let hue = nx * ny.signum();
                let tint = [1.0 + turn * hue, 1.0 - turn * 0.35, 1.0 - turn * hue];
                let glow = t.powi(4) * 0.02;
                for k in 0..3 {
                    c[k] += glow + line * power * tint[k];
                }
            } else {
                c = sample(&b.soft, gx / win[0], gy / win[1]);
                if s.frost < 1.0 {
                    let clear = sample(&b.sharp, gx / win[0], gy / win[1]);
                    for k in 0..3 {
                        c[k] = clear[k] + (c[k] - clear[k]) * s.frost;
                    }
                }
            }
            let veil = s.tint * (1.15 - 0.3 * (y as f32 / fh));
            for v in &mut c {
                *v += (1.0 - *v) * veil;
            }
            put(o, c, (depth + 0.5).clamp(0.0, 1.0), x, y);
        }
    });
    out
}

type Key = ([i32; 4], [i32; 2], u32, usize);

pub struct Glass {
    scene: Arc<Scene>,
    generation: u32,
    panels: HashMap<&'static str, (Key, Arc<RenderImage>)>,
}

pub type GlassRef = Rc<RefCell<Glass>>;

impl Glass {
    pub fn new(scene: Scene) -> Self {
        Self { scene: Arc::new(scene), generation: 0, panels: HashMap::new() }
    }

    pub fn set_scene(&mut self, s: Arc<Scene>) {
        self.generation += 1;
        self.scene = s;
    }

    pub fn palette(&self) -> Palette {
        self.scene.palette
    }

    /// Changes with every new set of colours.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn accent(&self) -> Hsla {
        let [r, g, b] = self.scene.palette.accent;
        Rgba { r, g, b, a: 1.0 }.into()
    }
}

/// A sheet of glass filling its (relative) parent. Every id may be visible once at a time.
pub fn slab(glass: &GlassRef, id: &'static str, s: Slab) -> impl IntoElement {
    let glass = glass.clone();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            let view = window.viewport_size();
            let dev = |p: Pixels| (f32::from(p) * scale).round() as i32;
            let rect = [dev(bounds.left()), dev(bounds.top()), dev(bounds.size.width), dev(bounds.size.height)];
            let win = [dev(view.width).max(1), dev(view.height).max(1)];
            if rect[2] < 2 || rect[3] < 2 {
                return;
            }
            let mut g = glass.borrow_mut();
            let scene = g.scene.clone();
            let key: Key = (rect, win, g.generation, (scale * 100.0) as usize);
            if g.panels.get(id).is_none_or(|p| p.0 != key) {
                let px = render(&scene.room, rect, [win[0] as f32, win[1] as f32], s, scale);
                let img = to_image(rect[2] as u32, rect[3] as u32, px);
                if let Some((_, old)) = g.panels.insert(id, (key, img)) {
                    window.drop_image(old).ok();
                }
            }
            let img = g.panels[id].1.clone();
            let snapped = Bounds {
                origin: point(px(rect[0] as f32 / scale), px(rect[1] as f32 / scale)),
                size: size(px(rect[2] as f32 / scale), px(rect[3] as f32 / scale)),
            };
            window.paint_image(snapped, snapped, Corners::default(), img, 0, false).ok();
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::{Backdrop, H, MENU, Palette, Pane, W, floor, pane_pixels, render};

    #[test]
    fn panels_have_cut_corners_and_stay_dark_under_white_art() {
        let art = vec![[1.0f32; 3]; W * H];
        for (b, slab) in [(Backdrop::library(&art), MENU)] {
            let px = render(&b, [40, 40, 1400, 900], [1920.0, 1080.0], slab, 1.0);
            assert_eq!(px[3], 0, "corner must be cut");
            let mid = &px[(450 * 1400 + 700) * 4..][..4];
            assert_eq!(mid[3], 255);
            // Text is white: the middle of a panel must stay dark enough for it.
            assert!(mid[..3].iter().all(|v| *v < 90), "{mid:?}");
        }
    }

    #[test]
    fn white_text_stays_readable_on_every_colour() {
        for i in 0..24 {
            let p = Palette::from_hue(i as f32 / 24.0);
            let img = floor(&p, 320, 200);
            let px = img.as_bytes(0).unwrap();
            let linear = |v: u8| { let v = v as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            let most = px.as_chunks::<4>().0.iter().map(|c| linear(c[2]) * 0.2126 + linear(c[1]) * 0.7152 + linear(c[0]) * 0.0722).fold(0.0, f32::max);
            assert!(1.05 / (most + 0.05) > 4.5, "hue {i}: {most}");
        }
    }

    #[test]
    fn glass_is_cut_to_shape_and_lets_light_through() {
        let px = pane_pixels(Pane::Panel, 270, 600, 20.0, 1.0);
        assert_eq!(px[3], 0, "corner must be cut");
        let mid = px[(300 * 270 + 135) * 4 + 3];
        assert!((90..230).contains(&mid), "{mid}");
    }

    #[test]
    #[ignore = "measures time"]
    fn light_is_cheap() {
        let p = Palette::default();
        let t = std::time::Instant::now();
        for _ in 0..20 {
            floor(&p, 1920, 1040);
        }
        println!("floor: {:.1} ms", t.elapsed().as_secs_f64() * 50.0);
    }
}
