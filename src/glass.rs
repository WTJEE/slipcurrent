//! Liquid glass.
//!
//! GPUI has no backdrop filter, so the material is computed here. The window
//! background is made from the album art: nearly black in the library, filling
//! the window on the playback screen. Each panel renders what a slab of glass at
//! its exact position would show: a frosted body and a bevelled edge that bends
//! the picture behind it.

use gpui::*;
use image::{Frame, RgbaImage};
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const W: usize = 960;
const H: usize = 600;

type Rgb = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub a: Rgb,
    pub b: Rgb,
    /// Light version of the main hue, for progress and the current track.
    pub accent: Rgb,
}

impl Default for Palette {
    fn default() -> Self {
        Self { a: [0.13, 0.17, 0.27], b: [0.12, 0.15, 0.24], accent: [0.42, 0.70, 1.0] }
    }
}

fn hsl(h: f32, s: f32, l: f32) -> Rgb {
    let c: Rgba = Hsla { h: h.rem_euclid(1.0), s, l, a: 1.0 }.into();
    [c.r, c.g, c.b]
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
            return Some(Self { a: [0.2, 0.21, 0.24], b: [0.18, 0.19, 0.22], accent: [0.90, 0.91, 0.94] });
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
        Some(Self { a: hsl(h1, 0.45, 0.27), b: hsl(h2, 0.45, 0.30), accent: hsl(h1, 0.82, 0.72) })
    }

    /// Colours for a track without artwork, matching the tile drawn in its place.
    pub fn from_hue(h: f32) -> Self {
        Self { a: hsl(h, 0.42, 0.46), b: hsl(h + 0.1, 0.5, 0.2), accent: hsl(h, 0.82, 0.76) }
    }
}

pub struct Backdrop {
    sharp: Vec<Rgb>,
    soft: Vec<Rgb>,
    pub image: Arc<RenderImage>,
}

impl Backdrop {
    /// Quiet and dark, for the library.
    pub fn library(art: &[Rgb]) -> Self {
        const TOP: Rgb = [0.045, 0.047, 0.054];
        const LOW: Rgb = [0.021, 0.022, 0.026];
        let mut px = blur(art, 60);
        let gain = 0.17 / luma(&px).max(0.17);
        shade(&mut px, |c, u, v| {
            let k = smooth(u * 0.35 + v * 0.75);
            let light = gain * (0.34 - 0.24 * k);
            std::array::from_fn(|i| TOP[i] + (LOW[i] - TOP[i]) * k + c[i] * light)
        });
        Self::from_pixels(px)
    }

    /// The artwork across the whole window, for the playback screen.
    pub fn stage(art: &[Rgb]) -> Self {
        let mut px = blur(art, 5);
        let gain = (0.30 / luma(&px).max(0.05)).min(1.2);
        shade(&mut px, |c, u, v| {
            // White text sits at the lower left.
            let dark = 1.0 - 0.62 * smooth((v - 0.25) / 0.75) * (1.0 - 0.35 * u);
            let grey = (c[0] + c[1] + c[2]) / 3.0;
            // Bright patches are pulled down harder than the rest.
            c.map(|x| {
                let x = (grey + (x - grey) * 1.15).max(0.0) * gain;
                x / (1.0 + 0.9 * x) * dark
            })
        });
        Self::from_pixels(px)
    }

    fn from_pixels(sharp: Vec<Rgb>) -> Self {
        let soft = blur(&sharp, 26);
        let mut bgra = vec![0u8; W * H * 4];
        bgra.par_chunks_mut(4).zip(&sharp).enumerate().for_each(|(i, (o, c))| put(o, *c, 1.0, i % W, i / W));
        Self { sharp, soft, image: to_image(W as u32, H as u32, bgra) }
    }
}

/// Everything the window needs to take on the look of one track.
pub struct Scene {
    library: Arc<Backdrop>,
    stage: Arc<Backdrop>,
    accent: Rgb,
}

impl Scene {
    pub fn new(cover: Option<&str>, name: &str) -> Self {
        let from_art = cover.and_then(|c| {
            let img = image::open(c).ok()?.resize_to_fill(W as u32, H as u32, image::imageops::FilterType::Triangle).to_rgb8();
            Some((Palette::from_cover(c)?, img.pixels().map(|p| p.0.map(|v| v as f32 / 255.0)).collect::<Vec<Rgb>>()))
        });
        let (p, art) = from_art.unwrap_or_else(|| {
            let p = if name.is_empty() { Palette::default() } else { Palette::from_hue(md5::compute(name).0[0] as f32 / 255.0) };
            (p, currents(&p))
        });
        Self { library: Arc::new(Backdrop::library(&art)), stage: Arc::new(Backdrop::stage(&art)), accent: p.accent }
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

fn to_image(w: u32, h: u32, bgra: Vec<u8>) -> Arc<RenderImage> {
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
    /// How much light the body of the glass absorbs.
    pub shade: f32,
}

pub const PANEL: Slab = Slab { radius: 24.0, rim: 10.0, frost: 1.0, tint: 0.036, shade: 0.0 };
pub const CAPSULE: Slab = Slab { radius: 30.0, rim: 12.0, frost: 1.0, tint: 0.052, shade: 0.0 };
pub const MENU: Slab = Slab { radius: 20.0, rim: 9.0, frost: 1.0, tint: 0.088, shade: 0.0 };
pub const CHIP: Slab = Slab { radius: 21.0, rim: 8.0, frost: 1.0, tint: 0.058, shade: 0.0 };
/// Smoked glass over full-window artwork.
pub const STAGE: Slab = Slab { radius: 28.0, rim: 18.0, frost: 0.9, tint: 0.025, shade: 0.56 };
pub const STAGE_CHIP: Slab = Slab { radius: 21.0, rim: 12.0, frost: 0.8, tint: 0.03, shade: 0.40 };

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
                let power = 0.075 + 0.17 * facing.max(0.0).powi(2) + 0.09 * (-facing).max(0.0).powi(2);
                // Dispersion shows only where the edge turns, as in a real bevel.
                let turn = (nx * ny).abs() * 0.5;
                let hue = nx * ny.signum();
                let tint = [1.0 + turn * hue, 1.0 - turn * 0.35, 1.0 - turn * hue];
                let glow = t.powi(4) * 0.02;
                let power = power * (1.0 + 1.6 * s.shade);
                // The edge is thin and lets through more than the body.
                let keep = 1.0 - s.shade * (1.0 - 0.75 * t * t);
                c = c.map(|v| v * keep);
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
                c = c.map(|v| v * (1.0 - s.shade));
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
    on_stage: bool,
    generation: u32,
    panels: HashMap<&'static str, (Key, Arc<RenderImage>)>,
}

pub type GlassRef = Rc<RefCell<Glass>>;

impl Glass {
    pub fn new(scene: Scene) -> Self {
        Self { scene: Arc::new(scene), on_stage: false, generation: 0, panels: HashMap::new() }
    }

    pub fn set_scene(&mut self, s: Arc<Scene>) {
        self.generation += 1;
        self.scene = s;
    }

    /// Chooses between the library and the playback screen.
    pub fn show_stage(&mut self, on: bool) {
        if self.on_stage != on {
            self.on_stage = on;
            self.generation += 1;
        }
    }

    pub fn backdrop(&self) -> Arc<Backdrop> {
        if self.on_stage { self.scene.stage.clone() } else { self.scene.library.clone() }
    }

    /// Colour of the background just above the player, for fading content out.
    pub fn floor(&self) -> Hsla {
        let [r, g, b] = sample(&self.scene.library.soft, 0.5, 0.86);
        Rgba { r, g, b, a: 1.0 }.into()
    }

    pub fn accent(&self) -> Hsla {
        let [r, g, b] = self.scene.accent;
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
            let b = g.backdrop();
            let key: Key = (rect, win, g.generation, (scale * 100.0) as usize);
            if g.panels.get(id).is_none_or(|p| p.0 != key) {
                let px = render(&b, rect, [win[0] as f32, win[1] as f32], s, scale);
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
    use super::{Backdrop, H, PANEL, STAGE, W, render};

    #[test]
    fn panels_have_cut_corners_and_stay_dark_under_white_art() {
        let art = vec![[1.0f32; 3]; W * H];
        for (b, slab) in [(Backdrop::library(&art), PANEL), (Backdrop::stage(&art), STAGE)] {
            let px = render(&b, [40, 40, 1400, 900], [1920.0, 1080.0], slab, 1.0);
            assert_eq!(px[3], 0, "corner must be cut");
            let mid = &px[(450 * 1400 + 700) * 4..][..4];
            assert_eq!(mid[3], 255);
            // Text is white: the middle of a panel must stay dark enough for it.
            assert!(mid[..3].iter().all(|v| *v < 90), "{mid:?}");
        }
    }
}
