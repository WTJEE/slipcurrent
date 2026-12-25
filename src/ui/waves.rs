//! The living background: hills of light made of thousands of fine points, a sculpted
//! head of points above them, and the waves at the bottom of the window.
//!
//! Every point adds its light to one plane of brightness at the full resolution of
//! the screen, placed between pixels so that it glides instead of jumping. One table
//! then turns brightness into the colours of the song. The window only has to show
//! a finished picture, and nothing is computed while the music rests.

use crate::glass::{Rgb, hsl, to_image};
use gpui::{Bounds, Pixels, RenderImage, point, px, size};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

const COLS: usize = 300;
const ROWS: usize = 120;
/// Points of the head: place, direction of the surface, weight. Made by `tools/head`.
static HEAD: &[u8] = include_bytes!("../../assets/head.bin");
/// How far the fibres around the lens may reach, in radii of the lens.
pub const HALO: f32 = 1.34;
/// Steps of brightness that can be told apart.
const LEVELS: usize = 1024;
/// More pixels than this are not worth their cost; the picture is stretched a little instead.
const MOST: f32 = 1_700_000.0;

/// Where the background is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    /// Behind the greeting, with the head.
    Hero,
    /// Lists stay on a plain ground.
    Quiet,
    /// Along the bottom of the full player.
    Stage,
}

/// Black, a deep tone, a full one and a pale one.
pub type Tones = [Rgb; 4];
/// Slipcurrent's own blue.
pub const BLUE: Tones = [[0.0; 3], [0.05, 0.20, 0.51], [0.18, 0.53, 1.0], [0.88, 0.95, 1.0]];

/// What the picture has to fit.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Room {
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    /// Middle of the head from the left, and the height it may fill.
    pub head: (f32, f32),
}

struct Grain {
    at: [f32; 3],
    /// Which way the surface faces here.
    out: [f32; 3],
    light: f32,
    /// Its own moment, 0..1.
    beat: f32,
    /// Leaves the surface now and then and floats away.
    loose: bool,
}

pub struct Waves {
    head: Vec<Grain>,
    /// Where its points are now, kept to save memory traffic.
    grains: Vec<(f32, f32, f32)>,
    time: f32,
    /// How loud the bass is, following the music softly.
    shake: f32,
    /// 0 at rest, 1 in full motion.
    pub swell: f32,
    /// Fades the picture in after the place changed.
    rise: f32,
    tones: Tones,
    target: Tones,
    ink: Vec<u32>,
    place: Place,
    room: Room,
    /// Keeps moving for this long although nothing plays.
    settle: f32,
    /// Where the pointer pulls the view, and where the view is.
    lean: ([f32; 2], [f32; 2]),
    plane: Vec<u16>,
    frame: Option<(Arc<RenderImage>, Bounds<Pixels>)>,
    line: Option<Arc<RenderImage>>,
    /// The carpet of waves in the player bar, and what it was drawn for.
    dock: Option<(Arc<RenderImage>, (usize, usize, u32))>,
    /// The ring around the cover, and what it was drawn for.
    ring: Option<(Arc<RenderImage>, (u32, u32, u32))>,
    /// Place and length of each fibre around the lens.
    fibres: Vec<(f32, f32)>,
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Adds a point of light between pixels. `v` is its brightness in levels.
#[inline]
fn add(plane: &mut [u16], (w, h): (usize, usize), x: f32, y: f32, v: f32) {
    if !(x >= 0.0 && y >= 0.0 && x < (w - 1) as f32 && y < (h - 1) as f32) {
        return;
    }
    let (xi, yi) = (x as usize, y as usize);
    let (fx, fy, i) = (x - xi as f32, y - yi as f32, yi * w + xi);
    let (a, b) = (v * (1.0 - fy), v * fy);
    for (i, v) in [(i, a * (1.0 - fx)), (i + 1, a * fx), (i + w, b * (1.0 - fx)), (i + w + 1, b * fx)] {
        plane[i] = plane[i].saturating_add(v as u16);
    }
}

/// A point about three pixels wide.
fn add_big(plane: &mut [u16], area: (usize, usize), x: f32, y: f32, v: f32) {
    add(plane, area, x, y, v);
    for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        add(plane, area, x + dx, y + dy, v * 0.42);
    }
}

fn ink_of(tones: &Tones) -> Vec<u32> {
    (0..LEVELS)
        .map(|i| {
            // Deep for a long way, pale only where a lot of light meets.
            let v = i as f32 / (LEVELS - 1) as f32;
            let stops = [0.0, 0.22, 0.60, 1.0];
            let s = (0..2).find(|s| v < stops[s + 1]).unwrap_or(2);
            let k = (v - stops[s]) / (stops[s + 1] - stops[s]);
            let [r, g, b]: [u8; 3] = std::array::from_fn(|c| ((tones[s][c] + (tones[s + 1][c] - tones[s][c]) * k) * 255.0 + 0.5) as u8);
            u32::from_le_bytes([b, g, r, 255])
        })
        .collect()
}

/// Turns the plane into a picture and clears it for the next one.
fn develop(plane: &mut [u16], (w, h): (usize, usize), ink: &[u32]) -> Arc<RenderImage> {
    let mut px = vec![0u8; w * h * 4];
    let part = w * 48;
    px.par_chunks_mut(part * 4).zip(plane.par_chunks_mut(part)).for_each(|(out, plane)| {
        for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(plane.iter_mut()) {
            if *v > 0 {
                // Brightness becomes how much the point covers of what lies behind it.
                let level = (*v as usize).min(LEVELS - 1);
                *o = ink[level.max(LEVELS * 3 / 5)].to_le_bytes();
                o[3] = (level * 5 / 8).min(255) as u8;
                *v = 0;
            }
        }
    });
    to_image(w as u32, h as u32, px)
}

impl Waves {
    pub fn new(tones: Tones) -> Self {
        let mut seed = 0x9E37_79B9u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let head = HEAD
            .as_chunks::<10>()
            .0
            .iter()
            .map(|b| Grain {
                at: std::array::from_fn(|i| i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as f32 / 16_000.0),
                out: std::array::from_fn(|i| b[6 + i] as i8 as f32 / 127.0),
                light: b[9] as f32 / 255.0,
                beat: random(),
                loose: random() > 0.94,
            })
            .collect();
        let fibres = (0..900).map(|_| (random(), random())).collect();
        Self {
            head,
            grains: vec![],
            time: 20.0,
            shake: 0.0,
            swell: 0.0,
            rise: 0.0,
            tones,
            target: tones,
            ink: ink_of(&tones),
            place: Place::Quiet,
            room: Room::default(),
            settle: 2.0,
            lean: ([0.0; 2], [0.0; 2]),
            plane: vec![],
            frame: None,
            line: None,
            dock: None,
            ring: None,
            fibres,
        }
    }

    pub fn colour(&mut self, t: Tones) {
        if self.target == t {
            return;
        }
        self.target = t;
        self.settle = self.settle.max(1.6);
    }

    pub fn frame(&self) -> Option<(Arc<RenderImage>, Bounds<Pixels>)> {
        self.frame.clone()
    }

    pub fn clock(&self) -> f32 {
        self.time
    }

    pub fn line(&self) -> Option<Arc<RenderImage>> {
        self.line.clone()
    }

    /// The pointer turns the view a little, -1..1 on both axes.
    pub fn look(&mut self, x: f32, y: f32) {
        self.lean.0 = [x, y];
        self.settle = self.settle.max(1.8);
    }

    /// Moves on by `dt` seconds. Pictures that are no longer needed go to `old`.
    /// `beat` is how loud the bass is, `None` when the sound isn't known; then the
    /// waves follow the clock alone. Returns whether anything changed.
    pub fn advance(&mut self, dt: f32, place: Place, room: Room, playing: bool, beat: Option<f32>, old: &mut Vec<Arc<RenderImage>>) -> bool {
        let to = playing as u8 as f32;
        self.swell += (to - self.swell) * (dt * 2.6).min(1.0);
        if (to - self.swell).abs() < 0.004 {
            self.swell = to;
        }
        if place != self.place {
            self.place = place;
            self.rise = 0.0;
            // Enough to come together and look around once.
            self.settle = self.settle.max(if place == Place::Hero { 9.0 } else { 1.5 });
        }
        let resized = room != self.room;
        self.room = room;
        if place == Place::Quiet {
            // Colours still arrive for the line in the player.
            self.settle = 0.0;
            self.time = (self.time + dt * self.swell) % 7200.0;
            self.tint(1.0);
            let gone = self.frame.take();
            let had = gone.is_some();
            old.extend(gone.map(|f| f.0));
            return had;
        }
        if self.swell == 0.0 && self.settle <= 0.0 && !resized {
            return false;
        }
        self.settle = (self.settle - dt).max(0.0);
        // Never quite asleep while it is being looked at, never hasty.
        self.time = (self.time + dt * (0.45 * smooth(self.settle / 1.8)).max(self.swell)) % 7200.0;
        let last = self.swell == 0.0 && self.settle == 0.0;
        self.rise = if last { 1.0 } else { (self.rise + dt * 0.75).min(1.0) };
        let beat = beat.unwrap_or(0.35 + 0.15 * (self.time * 1.3).sin()) * self.swell;
        self.shake += (beat - self.shake) * (dt * if beat > self.shake { 12.0 } else { 3.5 }).min(1.0);
        for (now, to) in self.lean.1.iter_mut().zip(self.lean.0) {
            *now += (to - *now) * (dt * 4.0).min(1.0);
        }
        self.tint(if last { 1.0 } else { (dt * 3.5).min(1.0) });

        let (top, high) = match place {
            Place::Stage => (room.h * 0.46, room.h * 0.54),
            _ => (0.0, (room.head.1 + 70.0).min(room.h)),
        };
        let k = room.scale * (MOST / (room.w * high * room.scale * room.scale).max(1.0)).sqrt().min(1.0);
        let area = (((room.w * k).round() as usize).max(8), ((high * k).round() as usize).max(8));
        self.plane.resize(area.0 * area.1, 0);
        self.hills(area, k, high);
        if place == Place::Hero && room.head.1 > 60.0 {
            self.head(area, k);
        }
        let img = develop(&mut self.plane, area, &self.ink);
        let bounds = Bounds::new(point(px(0.0), px(top)), size(px(room.w), px(high)));
        old.extend(self.frame.replace((img, bounds)).map(|f| f.0));
        true
    }

    fn tint(&mut self, k: f32) {
        if self.tones == self.target {
            return;
        }
        for (now, to) in self.tones.iter_mut().flatten().zip(self.target.iter().flatten()) {
            *now += (to - *now) * k;
            if (to - *now).abs() < 0.002 {
                *now = *to;
            }
        }
        self.ink = ink_of(&self.tones);
    }

    /// Rolling hills seen from low above them.
    fn hills(&mut self, area: (usize, usize), k: f32, high: f32) {
        let (w, h) = (area.0 as f32, area.1 as f32);
        let stage = self.place == Place::Stage;
        let t = self.time;
        let rise = smooth(self.rise);
        let strong = 0.75 + 0.8 * self.shake;
        // Waves of light and height, each a sum of an angle across and one into the distance.
        let kinds: [(f32, f32, f32, f32); 4] = [(0.85, 0.55, 0.32, 0.50), (1.55, -0.95, -0.46, 0.27), (0.42, 1.75, 0.55, 0.20), (3.1, 1.3, -0.85, 0.07)];
        let wide = 5.2 * (w / h / 3.0).max(0.7);
        let across: Vec<[(f32, f32); 4]> = (0..COLS).map(|c| {
            let x = (c as f32 / (COLS - 1) as f32 * 2.0 - 1.0) * wide;
            kinds.map(|(a, _, _, _)| (a * x).sin_cos())
        }).collect();
        // With a horizon in the middle, near rows fall off the lower edge.
        let horizon = h * if stage { 0.26 } else { 0.52 } + self.lean.1[1] * 5.0 * k;
        let turn = self.lean.1[0] * 14.0 * k;
        let light = (if stage { 330.0 } else { 430.0 }) * rise * (k * k * (high * self.room.w) / 620_000.0).clamp(0.7, 2.2);
        for r in 0..ROWS {
            let d = r as f32 / (ROWS - 1) as f32;
            // Rows lie closer together near the viewer, and drift slowly towards them.
            let z = 1.05 + 4.6 * d.powf(1.35);
            let into: [(f32, f32); 4] = kinds.map(|(_, b, speed, _)| (b * z * 1.6 + t * speed).sin_cos());
            let persp = 1.0 / z;
            let far = smooth((1.0 - d) / 0.22);
            for (c, x) in across.iter().enumerate() {
                let (mut y, mut slope) = (0.0, 0.0);
                for i in 0..4 {
                    let ((sa, ca), (sb, cb), a) = (x[i], into[i], kinds[i].3);
                    y += a * (sa * cb + ca * sb);
                    slope += a * kinds[i].0 * (ca * cb - sa * sb);
                }
                let u = c as f32 / (COLS - 1) as f32 * 2.0 - 1.0;
                let sx = w * 0.5 + u * wide * persp * h * 0.92 + turn * persp;
                let sy = horizon + (0.56 - y * 0.62 * strong) * persp * h * 0.78;
                let v = sy / h;
                // Crests and the slopes turned to the light shine, valleys sink into black.
                let crest = smooth((y + 0.55) * 0.75);
                let side = smooth(0.5 + slope * 0.75);
                let near = 1.0 - smooth((v - 0.62) / 0.38);
                let lum = light * (0.07 + 1.05 * crest * crest * (0.25 + 0.75 * side)) * far * near * if stage { (1.0 - 0.72 * smooth((0.5 - (sx / w - 0.29).abs() * 2.2) / 0.16)) * (1.0 - 0.85 * smooth((sx / w - 0.44) / 0.10)) } else { (0.12 + 0.88 * smooth((sx / w - 0.24) / 0.34)) * smooth((w - sx) / (70.0 * k)) };
                if lum > 1.0 {
                    add(&mut self.plane, area, sx, sy, lum * 1.5);
                }
            }
        }
    }

    /// A classical head made of points. It comes together when it appears, looks around
    /// slowly, follows the pointer, and loosens where the bass runs through it.
    fn head(&mut self, area: (usize, usize), k: f32) {
        let (cx, tall) = (self.room.head.0 * k, self.room.head.1 * k);
        let (cy, r, t) = (tall * 0.475 + 16.0 * k, tall * 0.345, self.time);
        let (ys, yc) = (-0.28 + 0.42 * (t * 0.23).sin() + self.lean.1[0] * 0.40).sin_cos();
        let (ts, tc) = (0.10 + 0.05 * (t * 0.31).sin() + self.lean.1[1] * 0.16).sin_cos();
        let (rise, away) = (smooth(self.rise), (1.0 - smooth(self.rise)).powi(2));
        let shake = self.shake;
        // A small head needs fewer points. They are stored in random order, so any first part will do.
        let share = (tall / 440.0).clamp(0.45, 1.0);
        let count = (self.head.len() as f32 * share) as usize;
        let level = 740.0 * (tall / 360.0).powf(1.2) * rise * (1.0 + 0.45 * shake) / share;
        let mut grains = std::mem::take(&mut self.grains);
        self.head[..count]
            .par_iter()
            .with_min_len(10_000)
            .map(|g| {
                let ([x, y, z], [nx, ny, nz]) = (g.at, g.out);
                // Rings run down from the crown with the bass.
                let turn = (y * 7.0 + t * 4.2 + x * 1.5) * (1.0 / TAU);
                let turn = (turn - turn.floor()) * 2.0;
                let ring = (4.0 * turn * (1.0 - turn)).max(0.0);
                let mut push = 0.07 * shake * ring * ring * (0.4 + 0.6 * g.beat) + away * (0.25 + 1.3 * g.beat);
                let mut light = g.light;
                let mut lift = 0.0;
                if g.loose {
                    let life = (t * 0.11 + g.beat).fract();
                    push += life * (0.16 + 0.5 * shake);
                    lift = life * life * 0.22;
                    light *= 1.5 * (1.0 - life);
                }
                let (x, y, z) = (x + nx * push, y + ny * push + lift, z + nz * push);
                let (x, z, nx, nz) = (x * yc + z * ys, z * yc - x * ys, nx * yc + nz * ys, nz * yc - nx * ys);
                let (y, z, ny, nz) = (y * tc - z * ts, z * tc + y * ts, ny * tc - nz * ts, nz * tc + ny * ts);
                let p = 4.2 / (4.2 - z);
                // Lit from the upper left; the far side only shows its outline.
                let lamp = (0.60 * nz + 0.50 * ny - 0.62 * nx).max(0.0);
                let edge = (1.0 - nz.abs()).max(0.0);
                let rim = edge * edge * (0.4 + 0.6 * edge);
                let shine = if nz > 0.0 { 0.16 + 0.95 * lamp * (0.55 + 0.45 * lamp) + 0.55 * rim } else { 0.07 + 0.40 * rim };
                let near = 0.35 + 0.65 * ((z + 0.8) / 1.6).clamp(0.0, 1.0);
                // The neck dissolves instead of ending in a cut.
                let foot = smooth((y + 1.42) / 0.55);
                (cx + x * p * r, cy - y * p * r, light * shine * near * foot * level)
            })
            .collect_into_vec(&mut grains);
        for (i, &(x, y, v)) in grains.iter().enumerate() {
            if v < 6.0 {
                continue;
            }
            if i % 40 == 0 { add_big(&mut self.plane, area, x, y, v * 1.5) } else { add(&mut self.plane, area, x, y, v) }
        }
        self.grains = grains;
    }

    /// The carpet of waves that fills the player bar. It lies still while nothing plays.
    /// Returns whether there is a new picture.
    pub fn draw_dock(&mut self, w: f32, h: f32, scale: f32, bands: &[f32], old: &mut Vec<Arc<RenderImage>>) -> bool {
        const ROWS: usize = 15;
        let area = (((w * scale).round() as usize).max(8), ((h * scale).round() as usize).max(8));
        let key = (area.0, area.1, self.ink[LEVELS / 2]);
        if self.swell == 0.0 && self.dock.as_ref().is_some_and(|d| d.1 == key) {
            return false;
        }
        let mut plane = vec![0u16; area.0 * area.1];
        let n = (w / 5.0) as usize;
        let t = self.time;
        for i in 0..n {
            let x = (i as f32 + 0.5) / n as f32;
            let at = x * w / 100.0;
            let side = (x * 2.0 - 1.0).abs();
            let loud = if bands.is_empty() {
                0.55 + 0.20 * (at * 0.7 - t * 0.8).sin()
            } else {
                let f = side * (bands.len() - 1) as f32;
                let (i, k) = (f as usize, f.fract());
                0.40 + 0.85 * (bands[i] + (bands[(i + 1).min(bands.len() - 1)] - bands[i]) * k)
            };
            let loud = 0.42 + (loud - 0.42) * self.swell;
            // Quieter behind the title and the buttons.
            let calm = 0.55 + 0.45 * smooth((0.80 - side) / 0.35);
            for r in 0..ROWS {
                let d = r as f32 / (ROWS - 1) as f32;
                let a = at * 0.95 - t * 1.1 + d * 2.3;
                let wave = 0.60 * a.sin() + 0.28 * (at * 2.1 + t * 0.8 + d * 3.4).sin() + 0.12 * (at * 4.3 - t * 1.9 + d).sin();
                let y = 0.98 - 0.62 * d - (0.24 + 0.16 * d) * loud * (wave + 0.35);
                let v = 860.0 * calm * (1.0 - 0.62 * d) * (0.35 + 0.65 * smooth(wave * 0.6 + 0.5)) * (0.75 + 0.45 * self.shake);
                let shift = if r % 2 == 0 { 0.0 } else { 0.5 / n as f32 };
                add_big(&mut plane, area, (x + shift) * area.0 as f32, y * area.1 as f32, v * if scale >= 1.5 { 1.0 } else { 0.62 });
            }
        }
        old.extend(self.dock.replace((develop(&mut plane, area, &self.ink), key)).map(|d| d.0));
        true
    }

    pub fn dock(&self) -> Option<Arc<RenderImage>> {
        self.dock.as_ref().map(|d| d.0.clone())
    }

    /// The wave around the progress line: rows of points that rise and fall with the
    /// sound, bright where the song has been. `w` and `h` are its size in the window.
    #[expect(clippy::too_many_arguments)]
    pub fn draw_line(&mut self, w: f32, h: f32, scale: f32, progress: f32, bands: &[f32], shape: Option<&[f32]>, old: &mut Vec<Arc<RenderImage>>) {
        const ROWS: usize = 9;
        if self.swell == 0.0 || w < 40.0 {
            old.extend(self.line.take());
            return;
        }
        let area = (((w * scale).round() as usize).max(8), ((h * scale).round() as usize).max(8));
        let mut plane = vec![0u16; area.0 * area.1];
        let n = (w / 3.6) as usize;
        let t = self.time;
        for i in 0..n {
            let x = (i as f32 + 0.5) / n as f32;
            let at = x * w / 100.0;
            let loud = if bands.is_empty() {
                0.78 + 0.16 * (at * 1.1 - t * 0.9).sin() + 0.16 * (at * 2.3 + t * 1.5).sin()
            } else {
                // Bass in the middle, treble towards both ends.
                let f = (x * 2.0 - 1.0).abs() * (bands.len() - 1) as f32;
                let (i, k) = (f as usize, f.fract());
                0.55 + 0.9 * (bands[i] + (bands[(i + 1).min(bands.len() - 1)] - bands[i]) * k)
            };
            // Loud parts of the song stand taller, wherever it is now.
            let loud = loud * shape.filter(|s| !s.is_empty()).map_or(1.0, |s| 0.62 + 0.70 * s[((x * s.len() as f32) as usize).min(s.len() - 1)]);
            let ends = (x * PI).sin().max(0.0).powf(0.4);
            let ahead = (x - progress) * w;
            let lit = if ahead > 0.0 { 0.42 + 0.55 * (-ahead / 26.0).exp() } else { 0.72 + 0.60 * (ahead / 60.0).exp() };
            for r in 0..ROWS {
                let d = r as f32 / (ROWS - 1) as f32;
                let a = at * 3.0 - t * 2.1 + d * 1.9;
                let wave = 0.68 * a.sin() + 0.32 * (at * 5.7 + t * 1.6 + d * 2.6).sin();
                let y = (wave * loud * (0.55 + 0.45 * d) + (d - 0.5) * 0.30) * ends * self.swell;
                let v = 1700.0 * lit * ends * self.swell * (0.30 + 0.70 * d) * (0.65 + 0.35 * wave);
                let (x, y) = (x * area.0 as f32, area.1 as f32 * (0.5 - y * 0.47));
                add_big(&mut plane, area, x, y, v * if scale >= 1.5 { 1.0 } else { 0.62 });
            }
        }
        old.extend(self.line.replace(develop(&mut plane, area, &self.ink)));
    }

    /// Fine fibres of light around the lens in the player, moving with the sound, and the
    /// ring that shows how much of the song has passed. `side` is the width of the picture.
    pub fn draw_ring(&mut self, side: f32, scale: f32, progress: f32, bands: &[f32], old: &mut Vec<Arc<RenderImage>>) {
        let n = (side * scale).round().max(8.0);
        let key = (n as u32, (progress * 2000.0) as u32, self.ink[LEVELS / 2]);
        if self.swell == 0.0 && self.ring.as_ref().is_some_and(|r| r.1 == key) {
            return;
        }
        let area = (n as usize, n as usize);
        let mut plane = vec![0u16; area.0 * area.1];
        let (mid, lens) = (n / 2.0, n / 2.0 / HALO);
        let t = self.time;
        let open = self.swell;
        // At rest only the ring is left.
        for (i, (seat, long)) in self.fibres.iter().enumerate().take(if self.swell > 0.0 { usize::MAX } else { 0 }) {
            let angle = (i as f32 + seat) / self.fibres.len() as f32 * TAU;
            let loud = if bands.is_empty() {
                0.62 + 0.20 * (angle * 3.0 + t * 1.1).sin() + 0.16 * (angle * 5.0 - t * 1.7).sin()
            } else {
                // Bass at the foot, treble at the top, the same on both sides.
                let f = (angle / PI - 1.0).abs() * (bands.len() - 1) as f32;
                let (i, k) = (f as usize, f.fract());
                0.34 + 1.10 * (bands[i] + (bands[(i + 1).min(bands.len() - 1)] - bands[i]) * k)
            };
            let flow = 0.72 + 0.28 * (angle * 7.0 + t * 1.3 + long * 5.0).sin();
            let reach = lens * (HALO - 1.0) * (0.10 + 0.86 * (loud * flow).clamp(0.0, 1.0) * (0.30 + 0.70 * long)) * open;
            // Fibres lean with the turn, like grass in a current.
            let bend = 0.05 * (t * 0.7 + angle * 2.0).sin();
            let steps = (reach / 2.2) as usize + 1;
            for s in 0..=steps {
                let k = s as f32 / steps as f32;
                let (sin, cos) = (angle + bend * k * k).sin_cos();
                let r = lens * 1.012 + reach * k;
                let (x, y) = (mid + sin * r, mid - cos * r);
                if s == steps { add_big(&mut plane, area, x, y, 300.0 + 520.0 * long * open) } else { add(&mut plane, area, x, y, (110.0 + 190.0 * k) * open) }
            }
        }
        // The ring, over the groove in the glass.
        let (r, wide) = (lens * 0.86, 1.5 * scale);
        let steps = (TAU * r / 0.7) as usize;
        let done = progress.clamp(0.0, 1.0);
        for s in 0..(steps as f32 * done) as usize {
            let (sin, cos) = (s as f32 / steps as f32 * TAU).sin_cos();
            for layer in 0..3 {
                let r = r + (layer as f32 - 1.0) * wide / 2.0;
                add(&mut plane, area, mid + sin * r, mid - cos * r, 560.0);
            }
        }
        let (sin, cos) = (done * TAU).sin_cos();
        for k in 0..60 {
            let (a, d) = (k as f32 * 2.399_963, (k as f32 / 60.0).sqrt() * 4.4 * scale);
            add_big(&mut plane, area, mid + sin * r + a.cos() * d, mid - cos * r + a.sin() * d, 420.0);
        }
        old.extend(self.ring.replace((develop(&mut plane, area, &self.ink), key)).map(|r| r.0));
    }

    pub fn ring(&self) -> Option<Arc<RenderImage>> {
        self.ring.as_ref().map(|r| r.0.clone())
    }

    /// Hands the ring back once the player is closed.
    pub fn drop_ring(&mut self, old: &mut Vec<Arc<RenderImage>>) {
        old.extend(self.ring.take().map(|r| r.0));
    }
}

/// Four tones for two hues and a saturation.
pub fn tones(h1: f32, h2: f32, s: f32) -> Tones {
    [[0.0; 3], hsl(h1, s, 0.20), hsl(h1 + (h2 - h1) * 0.35, s, 0.56), hsl(h2, s * 0.8, 0.95)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room { w: 1320.0, h: 840.0, scale: 1.0, head: (900.0, 300.0) };

    #[test]
    fn silence_and_lists_cost_nothing() {
        let (mut w, mut old) = (Waves::new(tones(0.6, 0.62, 0.8)), vec![]);
        let mut go = |w: &mut Waves, place, playing| w.advance(0.033, place, ROOM, playing, None, &mut old);
        assert!(go(&mut w, Place::Hero, true));
        assert!(w.frame().is_some());
        for _ in 0..500 {
            go(&mut w, Place::Hero, false);
        }
        assert!(!go(&mut w, Place::Hero, false), "silence must cost nothing");
        assert!(go(&mut w, Place::Hero, true));
        assert!(go(&mut w, Place::Quiet, true), "leaving takes the picture away");
        assert!(w.frame().is_none());
        assert!(!go(&mut w, Place::Quiet, true));
        assert!(old.len() > 2, "every picture is handed back");
    }

    #[test]
    #[ignore = "measures time"]
    fn a_frame_is_cheap() {
        let mut w = Waves::new(tones(0.6, 0.62, 0.8));
        let bands = vec![0.5; 40];
        for (place, width, h) in [(Place::Hero, 1320.0, 840.0), (Place::Hero, 1920.0, 1040.0), (Place::Stage, 1920.0, 1040.0)] {
            let room = Room { w: width, h, ..ROOM };
            let t = std::time::Instant::now();
            for _ in 0..200 {
                w.advance(0.033, place, room, true, Some(0.4), &mut vec![]);
            }
            println!("{place:?} {width}: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
        }
        let t = std::time::Instant::now();
        for _ in 0..200 {
            w.draw_line(700.0, 56.0, 1.0, 0.4, &bands, None, &mut vec![]);
        }
        println!("line: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
        let t = std::time::Instant::now();
        for _ in 0..200 {
            w.draw_dock(1920.0, 88.0, 1.0, &bands, &mut vec![]);
        }
        println!("dock: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
        let t = std::time::Instant::now();
        for _ in 0..200 {
            w.draw_ring(560.0, 1.0, 0.4, &bands, &mut vec![]);
        }
        println!("ring: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
    }
}
