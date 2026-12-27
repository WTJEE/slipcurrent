//! The living background: hills of light made of thousands of fine points, a marble
//! head made of points above them, and the waves at the bottom of the window.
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
    /// Loudness from bass to treble, empty when unknown.
    bands: Vec<f32>,
    /// The lens in the player (middle and radius), and the height of the line being sung.
    lens: (f32, f32, f32),
    verse: (Option<f32>, f32),
    /// Pushes everything apart for a moment when a new song begins.
    burst: f32,
    /// The record in the empty panel, how long it still turns, and how far it has turned.
    disc: Option<(Arc<RenderImage>, (usize, usize, u32))>,
    spin: (f32, f32),
    /// Dust around the symbols in the library, by the size of the tile.
    tiles: Vec<(u32, u32, Arc<RenderImage>)>,
    /// The light below the curve of the equalizer.
    field: Option<(Arc<RenderImage>, Vec<f32>, (usize, usize))>,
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

/// A point without a hard edge.
#[inline]
fn add_soft(plane: &mut [u16], (w, h): (usize, usize), x: f32, y: f32, v: f32) {
    if !(x >= 1.0 && y >= 1.0 && x < (w - 2) as f32 && y < (h - 2) as f32) {
        return;
    }
    let (xi, yi) = (x as usize, y as usize);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    // Weights of four neighbours for a dot about two pixels wide.
    let near = |f: f32| [0.20 * (1.0 - f), 0.80 - 0.60 * f, 0.20 + 0.60 * f, 0.20 * f];
    let (across, down) = (near(fx), near(fy));
    for (r, b) in down.iter().enumerate() {
        let row = &mut plane[(yi - 1 + r) * w + xi - 1..][..4];
        for (p, a) in row.iter_mut().zip(across) {
            *p = p.saturating_add((v * a * b + 0.5) as u16);
        }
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

/// So many threads help with a picture. More of them mostly wait for each other.
const HANDS: usize = 3;

fn hands() -> &'static rayon::ThreadPool {
    static HELP: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    HELP.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(HANDS).thread_name(|i| format!("waves {i}")).build().expect("threads"))
}

/// Turns the plane into a picture and clears it for the next one.
fn develop(plane: &mut [u16], (w, h): (usize, usize), ink: &[u32]) -> Arc<RenderImage> {
    let mut px = vec![0u8; w * h * 4];
    let lines = |(out, plane): (&mut [u8], &mut [u16])| {
        // Most of a picture is empty, and that is seen for sixteen points at once.
        for (out, plane) in out.chunks_mut(64).zip(plane.chunks_mut(16)) {
            if plane.iter().fold(0, |all, v| all | v) == 0 {
                continue;
            }
            for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(plane) {
                if *v > 0 {
                    // Brightness becomes how much the point covers of what lies behind it.
                    let level = (*v as usize).min(LEVELS - 1);
                    *o = ink[level.max(LEVELS * 3 / 5)].to_le_bytes();
                    o[3] = (level * 5 / 8).min(255) as u8;
                    *v = 0;
                }
            }
        }
    };
    // To wake others costs more than a small picture does.
    if w * h < 400_000 {
        lines((&mut px, plane));
    } else {
        let part = w * h.div_ceil(HANDS).max(1);
        hands().install(|| px.par_chunks_mut(part * 4).zip(plane.par_chunks_mut(part)).for_each(lines));
    }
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
                loose: random() > 0.975,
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
            bands: vec![],
            lens: (0.0, 0.0, 0.0),
            verse: (None, 0.0),
            burst: 0.0,
            disc: None,
            spin: (6.0, 0.0),
            tiles: vec![],
            field: None,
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
        self.spin.0 = self.spin.0.max(3.0);
    }

    pub fn hear(&mut self, bands: &[f32]) {
        self.bands.clear();
        self.bands.extend_from_slice(bands);
    }

    /// Where the strands in the player have to go: around the lens, then to the line being sung.
    pub fn aim(&mut self, lens: (f32, f32, f32), verse: Option<f32>) {
        self.lens = lens;
        self.verse.0 = verse;
    }

    /// A new song: everything flies apart a little and finds its place again.
    pub fn kick(&mut self) {
        self.burst = 1.0;
        self.settle = self.settle.max(2.0);
    }

    /// Loudness at `f`, 0 for the bass and 1 for the treble. Without a known sound, the clock decides.
    fn loud(&self, f: f32, still: f32) -> f32 {
        if self.bands.is_empty() {
            return still;
        }
        let f = f.clamp(0.0, 1.0) * (self.bands.len() - 1) as f32;
        let (i, k) = (f as usize, f.fract());
        self.bands[i] + (self.bands[(i + 1).min(self.bands.len() - 1)] - self.bands[i]) * k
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
        self.spin.0 = (self.spin.0 - dt).max(0.0);
        self.spin.1 = (self.spin.1 + dt * self.swell.max(smooth(self.spin.0 / 2.5))) % 7200.0;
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
            self.burst = 0.0;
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
        self.burst = if last { 0.0 } else { self.burst * (-dt * 2.2).exp() };
        let aim = self.verse.0.unwrap_or(self.lens.1);
        self.verse.1 += (aim - self.verse.1) * if self.verse.1 == 0.0 { 1.0 } else { (dt * 3.0).min(1.0) };
        self.rise = if last { 1.0 } else { (self.rise + dt * 0.75).min(1.0) };
        let beat = beat.unwrap_or(0.35 + 0.15 * (self.time * 1.3).sin()) * self.swell;
        self.shake += (beat - self.shake) * (dt * if beat > self.shake { 12.0 } else { 3.5 }).min(1.0);
        for (now, to) in self.lean.1.iter_mut().zip(self.lean.0) {
            *now += (to - *now) * (dt * 4.0).min(1.0);
        }
        self.tint(if last { 1.0 } else { (dt * 3.5).min(1.0) });

        let (top, high) = match place {
            Place::Stage => (0.0, room.h),
            _ => (0.0, (room.head.1 + 70.0).min(room.h)),
        };
        let k = room.scale * (MOST / (room.w * high * room.scale * room.scale).max(1.0)).sqrt().min(1.0);
        let area = (((room.w * k).round() as usize).max(8), ((high * k).round() as usize).max(8));
        self.plane.resize(area.0 * area.1, 0);
        self.hills(area, k, high);
        if place == Place::Hero && room.head.1 > 60.0 {
            self.head(area, k);
        }
        if place == Place::Stage && self.lens.2 > 0.0 {
            self.strands(area, k);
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
        let stage = self.place == Place::Stage;
        // In the player they fill the lower half.
        let part = if stage { 0.54 } else { 1.0 };
        let (w, h, high) = (area.0 as f32, area.1 as f32 * part, high * part);
        let base = area.1 as f32 - h;
        let t = self.time;
        let rise = smooth(self.rise);
        let strong = 0.75 + 0.8 * self.shake;
        // Waves of light and height, each a sum of an angle across and one into the distance.
        let kinds: [(f32, f32, f32, f32); 4] = [(0.85, 0.55, 0.32, 0.50), (1.55, -0.95, -0.46, 0.27), (0.42, 1.75, 0.55, 0.20), (3.1, 1.3, -0.85, 0.07)];
        let wide = 5.2 * (w / h / 3.0).max(0.7);
        // Everything of one column, side by side, so that the processor takes several at once.
        let mut across = [([0f32; COLS], [0f32; COLS]); 4];
        let mut along = [0f32; COLS];
        for c in 0..COLS {
            along[c] = c as f32 / (COLS - 1) as f32 * 2.0 - 1.0;
            for (waves, kind) in across.iter_mut().zip(kinds) {
                (waves.0[c], waves.1[c]) = (kind.0 * (along[c] * wide)).sin_cos();
            }
        }
        // With a horizon in the middle, near rows fall off the lower edge.
        let horizon = h * if stage { 0.26 } else { 0.52 } + self.lean.1[1] * 5.0 * k;
        let turn = self.lean.1[0] * 14.0 * k;
        let light = (if stage { 330.0 } else { 430.0 }) * rise * (k * k * (high * self.room.w) / 620_000.0).clamp(0.7, 2.2);
        // The waves keep clear of the face.
        let (face, broad) = (self.room.head.0 * k, self.room.head.1.max(1.0) * k * 0.30);
        let aside = |x: f32| 0.10 + 0.90 * smooth(((x - face).abs() / broad - 0.75) / 0.9);
        for r in 0..ROWS {
            let d = r as f32 / (ROWS - 1) as f32;
            // Rows lie closer together near the viewer, and drift slowly towards them.
            let z = 1.05 + 4.6 * d.powf(1.35);
            let into: [(f32, f32); 4] = kinds.map(|(_, b, speed, _)| (b * z * 1.6 + t * speed).sin_cos());
            let persp = 1.0 / z;
            let far = smooth((1.0 - d) / 0.22);
            let (mut ys, mut slopes) = ([0f32; COLS], [0f32; COLS]);
            for i in 0..4 {
                let ((sa, ca), (sb, cb), a, steep) = (&across[i], into[i], kinds[i].3, kinds[i].3 * kinds[i].0);
                for c in 0..COLS {
                    ys[c] += a * (sa[c] * cb + ca[c] * sb);
                    slopes[c] += steep * (ca[c] * cb - sa[c] * sb);
                }
            }
            let (mut xs, mut lums) = ([0f32; COLS], [0f32; COLS]);
            for c in 0..COLS {
                let (y, slope) = (ys[c], slopes[c]);
                let sx = w * 0.5 + along[c] * wide * persp * h * 0.92 + turn * persp;
                let sy = horizon + (0.56 - y * 0.62 * strong) * persp * h * 0.78;
                let v = sy / h;
                // Crests and the slopes turned to the light shine, valleys sink into black.
                let crest = smooth((y + 0.55) * 0.75);
                let side = smooth(0.5 + slope * 0.75);
                let near = 1.0 - smooth((v - 0.62) / 0.38);
                (xs[c], ys[c]) = (sx, sy);
                lums[c] = light * (0.07 + 1.05 * crest * crest * (0.25 + 0.75 * side)) * far * near;
            }
            if stage {
                for (lum, sx) in lums.iter_mut().zip(xs) {
                    *lum *= (1.0 - 0.72 * smooth((0.5 - (sx / w - 0.29).abs() * 2.2) / 0.16)) * (1.0 - 0.85 * smooth((sx / w - 0.44) / 0.10));
                }
            } else {
                for (lum, sx) in lums.iter_mut().zip(xs) {
                    *lum *= (0.12 + 0.88 * smooth((sx / w - 0.24) / 0.34)) * smooth((w - sx) / (70.0 * k)) * aside(sx);
                }
            }
            for c in 0..COLS {
                if lums[c] > 1.0 {
                    add(&mut self.plane, area, xs[c], base + ys[c], lums[c] * 1.5);
                }
            }
        }
    }

    /// Strands of light that wind around each other from one side of the player to the other.
    /// They open to let the lens through and gather again behind the line being sung.
    fn strands(&mut self, area: (usize, usize), k: f32) {
        const STRANDS: usize = 9;
        const THREADS: usize = 4;
        let (w, t) = (self.room.w, self.time);
        let (lx, ly, lr) = self.lens;
        let rise = smooth(self.rise);
        let steps = (w / 2.6) as usize;
        for c in 0..steps {
            let x = (c as f32 + 0.5) / steps as f32 * w;
            let u = x / w;
            // How near the lens is, and how far along the way to the words.
            let near = (-((x - lx) / (lr * 1.05)).powi(2)).exp();
            let over = smooth((x - lx - lr) / (w * 0.22));
            let mid = ly + (self.verse.1 - ly) * over + (u * 5.0 - t * 0.35).sin() * 16.0 * (1.0 - near);
            let loud = self.loud((u * 2.0 - 1.0).abs(), 0.45 + 0.20 * (u * 9.0 - t * 1.1).sin());
            let calm = 13.0 + (0.25 + loud) * (46.0 - 16.0 * over) * (0.35 + 0.65 * self.swell);
            let wide = calm + (lr * (1.16 + 0.10 * self.shake) - calm).max(0.0) * near + 90.0 * self.burst * self.burst;
            // Quieter behind the words, gone at both edges.
            let ends = smooth(u / 0.10) * smooth((1.0 - u) / 0.12) * (1.0 - 0.66 * over);
            for s in 0..STRANDS {
                let own = s as f32 / STRANDS as f32;
                let way = if s % 2 == 0 { 1.0 } else { -1.0 };
                let turn = x * 0.0105 * way - t * 0.55 + own * TAU + (x * 0.0031 + own * 9.0).sin() * 0.8;
                let (up, front) = turn.sin_cos();
                // Light that runs along the strand.
                let run = (u * 1.6 - t * 0.21 + own * 3.7).rem_euclid(1.0);
                let lit = (0.24 + 0.76 * smooth(front * 0.5 + 0.5)) * (0.55 + 1.7 * (-(run / 0.07).powi(2)).exp() * self.swell) * ends * rise;
                for j in 0..THREADS {
                    let j = j as f32 - (THREADS - 1) as f32 / 2.0;
                    let y = mid + up * wide * (0.80 + 0.20 * (own * 17.0).sin()) + j * (1.3 + 2.4 * (0.5 - 0.5 * front));
                    let v = 640.0 * lit * (1.0 - 0.20 * j.abs());
                    add(&mut self.plane, area, (x + j * 0.7) * k, y * k, v * k.max(0.8));
                }
            }
        }
    }

    /// A record made of dust for a panel in which nothing plays yet. It turns for a while
    /// and comes to rest. Returns whether there is a new picture.
    pub fn draw_disc(&mut self, w: f32, h: f32, scale: f32, old: &mut Vec<Arc<RenderImage>>) -> bool {
        let area = (((w * scale).round() as usize).max(8), ((h * scale).round() as usize).max(8));
        let key = (area.0, area.1, self.ink[LEVELS / 2]);
        let known = self.disc.as_ref().is_some_and(|d| d.1 == key);
        if self.disc.is_none() {
            self.spin.0 = 10.0;
        }
        if known && self.resting() {
            return false;
        }
        let t = self.spin.1;
        let mut plane = vec![0u16; area.0 * area.1];
        let (mx, my, r) = (area.0 as f32 / 2.0, area.1 as f32 * 0.54, (area.0 as f32 * 0.43).min(area.1 as f32 * 1.02));
        const TILT: f32 = 0.40;
        const GROOVES: usize = 30;
        for g in 0..GROOVES {
            let d = g as f32 / (GROOVES - 1) as f32;
            // The label, a gap, then the grooves.
            let at = if g < 5 { 0.07 + 0.045 * g as f32 } else { 0.32 + 0.68 * (g - 5) as f32 / (GROOVES - 6) as f32 };
            let n = (at * r * TAU / (2.5 * scale)) as usize;
            for i in 0..n {
                let (seat, long) = self.fibres[(i * 7 + g * 131) % self.fibres.len()];
                let turn = (i as f32 + 0.5 * seat) / n as f32 * TAU;
                let (sin, cos) = (turn + t * 0.9).sin_cos();
                // Two fans of light stay where they are while the record turns below them.
                let shine = (2.0 * (turn + t * 0.9) - 0.9).cos().max(0.0).powi(4);
                let wave = (turn * 3.0 + d * 5.0 - t * 1.4).sin() * 0.020 * r * d;
                let v = if g < 5 { 210.0 } else { 70.0 + 420.0 * shine } * (0.45 + 0.75 * long);
                let (x, y) = (mx + cos * at * r, my + sin * at * r * TILT - wave);
                if long > 0.985 {
                    // A few grains rise from it.
                    let up = (t * 0.12 + seat).fract();
                    add_big(&mut plane, area, x, y - up * r * 0.55, 330.0 * (1.0 - up) * smooth(up * 6.0));
                } else {
                    add_soft(&mut plane, area, x, y, v);
                }
            }
        }
        old.extend(self.disc.replace((develop(&mut plane, area, &self.ink), key)).map(|d| d.0));
        true
    }

    /// Neither music nor the pointer moves the small pictures.
    fn resting(&self) -> bool {
        self.spin.0 <= 0.0 && self.swell == 0.0
    }

    /// A ring of dust around the symbol on a tile, in front of it and behind it. Makes one
    /// picture for each size in `want`. Returns whether there is a new one.
    pub fn draw_tiles(&mut self, want: &[u32], scale: f32, old: &mut Vec<Arc<RenderImage>>) -> bool {
        let ink = self.ink[LEVELS / 2];
        let (keep, gone) = std::mem::take(&mut self.tiles).into_iter().partition::<Vec<_>, _>(|p| want.contains(&p.0));
        old.extend(gone.into_iter().map(|g| g.2));
        self.tiles = keep;
        let mut new = false;
        for &size in want {
            let at = self.tiles.iter().position(|p| p.0 == size);
            if self.resting() && at.is_some_and(|i| self.tiles[i].1 == ink) {
                continue;
            }
            let n = ((size as f32 * scale).round() as usize).max(8);
            let (half, t) = (n as f32 / 2.0, self.spin.1);
            let mut plane = vec![0u16; n * n];
            let (ls, lc) = (-0.42f32 + 0.10 * (t * 0.5).sin()).sin_cos();
            let count = (n as f32 * 7.0).min(1400.0) as usize;
            let beat = 1.0 + 0.10 * self.shake;
            for i in 0..count {
                let (seat, long) = self.fibres[(i * 13 + 5) % self.fibres.len()];
                let own = i as f32 / count as f32 + seat * 0.01;
                // Three bands; the inner ones are faster.
                let band = (i % 3) as f32;
                let r = half * (0.60 + 0.13 * band + 0.05 * (long - 0.5)) * beat;
                let (sin, cos) = (own * TAU * 3.0 + t * (1.25 - 0.25 * band)).sin_cos();
                let (x, y) = (cos * r, sin * r * 0.36 + (own * TAU * 6.0 + t * 1.7).sin() * half * 0.03);
                let (x, y) = (x * lc - y * ls, x * ls + y * lc);
                // Behind the symbol nothing is seen.
                let hidden = if sin < 0.0 { smooth(((x * x + y * y).sqrt() / half - 0.30) / 0.10) } else { 1.0 };
                let comet = (-((own * 3.0).fract() * 3.0).powi(2)).exp();
                let v = (90.0 + 520.0 * comet) * (0.55 + 0.45 * sin) * hidden * (0.5 + 0.7 * long);
                add_soft(&mut plane, (n, n), half + x, half + y, v);
            }
            // Stars far behind.
            for i in 0..n / 3 {
                let (a, b) = self.fibres[(i * 29 + 11) % self.fibres.len()];
                let (dx, dy) = (a * 2.0 - 1.0, b * 2.0 - 1.0);
                if dx * dx + dy * dy > 0.20 {
                    add_soft(&mut plane, (n, n), a * n as f32, b * n as f32, 90.0 + 90.0 * (t * 1.3 + i as f32).sin());
                }
            }
            let img = develop(&mut plane, (n, n), &self.ink);
            match at {
                Some(i) => old.push(std::mem::replace(&mut self.tiles[i], (size, ink, img)).2),
                None => self.tiles.push((size, ink, img)),
            }
            new = true;
        }
        new
    }

    pub fn tile(&self, size: u32) -> Option<Arc<RenderImage>> {
        self.tiles.iter().find(|p| p.0 == size).map(|p| p.2.clone())
    }

    pub fn disc(&self) -> Option<Arc<RenderImage>> {
        self.disc.as_ref().map(|d| d.0.clone())
    }

    pub fn drop_disc(&mut self, old: &mut Vec<Arc<RenderImage>>) {
        old.extend(self.disc.take().map(|d| d.0));
    }

    /// Dust that hangs below the curve of the equalizer and jumps with the music. `curve`
    /// holds heights from 0 at the bottom to 1 at the top. Returns whether there is a new picture.
    pub fn draw_field(&mut self, w: f32, h: f32, scale: f32, curve: &[f32], old: &mut Vec<Arc<RenderImage>>) -> bool {
        const DEEP: usize = 22;
        let area = (((w * scale).round() as usize).max(8), ((h * scale).round() as usize).max(8));
        if curve.len() < 2 || self.swell == 0.0 && self.field.as_ref().is_some_and(|f| f.1 == curve && f.2 == area) {
            return false;
        }
        let mut plane = vec![0u16; area.0 * area.1];
        let (n, t) = ((w / 4.0) as usize, self.time);
        for i in 0..n {
            let u = (i as f32 + 0.5) / n as f32;
            let f = u * (curve.len() - 1) as f32;
            let (a, b) = (curve[f as usize], curve[(f as usize + 1).min(curve.len() - 1)]);
            let top = a + (b - a) * f.fract();
            let loud = self.loud(u, 0.35 + 0.15 * (u * 11.0 - t).sin()) * self.swell;
            let ends = smooth(u / 0.04) * smooth((1.0 - u) / 0.04);
            for r in 0..DEEP {
                let d = r as f32 / (DEEP - 1) as f32;
                let sway = (u * 17.0 + t * 1.2 - d * 4.0).sin() * 0.012 * (1.0 + 2.0 * loud) * d;
                let y = top * (1.0 - d) + 0.02 * d + sway;
                // What sounds now lights the dust from below.
                let lit = (1.0 - d).powi(3) * 0.75 + 0.10 + 1.1 * smooth((loud - (1.0 - d) * 0.9) * 3.0) * self.swell;
                add_soft(&mut plane, area, (u + if r % 2 == 0 { 0.0 } else { 0.5 / n as f32 }) * area.0 as f32, (1.0 - y) * area.1 as f32, 720.0 * lit * ends);
            }
        }
        old.extend(self.field.replace((develop(&mut plane, area, &self.ink), curve.to_vec(), area)).map(|f| f.0));
        true
    }

    pub fn field(&self) -> Option<Arc<RenderImage>> {
        self.field.as_ref().map(|f| f.0.clone())
    }

    pub fn drop_field(&mut self, old: &mut Vec<Arc<RenderImage>>) {
        old.extend(self.field.take().map(|f| f.0));
    }

    /// A head of fine dust that light shines through: both sides are seen at once, and it is
    /// brightest where the surface turns away. It comes together when it appears, sways
    /// slowly, follows the pointer, and trembles where the bass runs through it.
    fn head(&mut self, area: (usize, usize), k: f32) {
        let (cx, tall) = (self.room.head.0 * k, self.room.head.1 * k);
        // The cut of the neck ends just above the tiles.
        let (cy, r, t) = (tall * 0.445 + 16.0 * k, tall * 0.362, self.time);
        // He looks past the viewer, to his right, where the greeting is.
        let (ys, yc) = (-0.29 + 0.07 * (t * 0.24).sin() + self.lean.1[0] * 0.24).sin_cos();
        let (ts, tc) = (0.05 + 0.03 * (t * 0.31).sin() + self.lean.1[1] * 0.12).sin_cos();
        let (rise, away) = (smooth(self.rise), (1.0 - smooth(self.rise)).powi(2) + 0.16 * self.burst * self.burst);
        let shake = self.shake;
        // A small head needs fewer points. They are in random order, so any first part will do.
        let share = 0.68 * (tall / 480.0).powf(1.3).clamp(0.40, 1.0);
        let count = (self.head.len() as f32 * share) as usize;
        let level = 290.0 * (1.0 + 0.35 * shake) * rise;
        let mut grains = std::mem::take(&mut self.grains);
        hands().install(|| self.head[..count]
            .par_iter()
            .with_min_len(12_000)
            .map(|g| {
                let ([x, y, z], [nx, ny, nz]) = (g.at, g.out);
                // Rings run down from the crown with the bass.
                let turn = (y * 7.0 + t * 4.2 + x * 1.5) * (1.0 / TAU);
                let turn = (turn - turn.floor()) * 2.0;
                let ring = (4.0 * turn * (1.0 - turn)).max(0.0);
                let mut push = 0.035 * shake * ring * ring * (0.4 + 0.6 * g.beat) + away * (0.25 + 1.3 * g.beat);
                let mut light = g.light;
                let mut lift = 0.0;
                if g.loose {
                    let life = (t * 0.11 + g.beat).fract();
                    push += life * (0.12 + 0.5 * shake);
                    lift = life * life * 0.20;
                    light *= 1.6 * (1.0 - life);
                }
                let (x, y, z) = (x + nx * push, y + ny * push + lift, z + nz * push);
                let (x, z, nz) = (x * yc + z * ys, z * yc - x * ys, nz * yc - nx * ys);
                let (y, z, nz) = (y * tc - z * ts, z * tc + y * ts, nz * tc + ny * ts);
                let p = 4.6 / (4.6 - z);
                // Where the surface turns away the points crowd together by themselves; taking some
                // light off there keeps the outline as soft as the rest.
                let shine = (if nz > 0.0 { 1.0 } else { 0.26 }) * (0.50 + 0.50 * nz.abs().min(1.0));
                (cx + x * p * r, cy - y * p * r, light * shine * level)
            })
            .collect_into_vec(&mut grains));

        for (i, &(x, y, v)) in grains.iter().enumerate() {
// Lids, pupils and lips are drawn finely, everything else softly.
            match self.head[i].light {
                _ if i % 160 == 0 => add_big(&mut self.plane, area, x, y, v * 1.5),
                l if l > 0.62 => add(&mut self.plane, area, x, y, v),
                _ => add_soft(&mut self.plane, area, x, y, v),
            }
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

    const ROOM: Room = Room { w: 1320.0, h: 840.0, scale: 1.0, head: (900.0, 330.0) };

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
        let mut w = Waves::new(tones(0.6, 0.62, 0.8));
        let mut turns = 0;
        let go = |w: &mut Waves, place, playing| w.advance(0.033, place, ROOM, playing, None, &mut vec![]);
        while w.draw_disc(200.0, 120.0, 1.0, &mut old) | w.draw_tiles(&[42, 132], 1.0, &mut old) {
            go(&mut w, Place::Quiet, false);
            turns += 1;
            assert!(turns < 1000, "the record comes to rest");
        }
        assert!(turns > 100 && w.disc().is_some());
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
        w.aim((600.0, 380.0, 210.0), Some(300.0));
        let t = std::time::Instant::now();
        for _ in 0..200 {
            w.advance(0.033, Place::Stage, Room { w: 1920.0, h: 1040.0, ..ROOM }, true, Some(0.4), &mut vec![]);
        }
        println!("strands: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
        let t = std::time::Instant::now();
        for _ in 0..200 {
            w.look(0.0, 0.0);
            w.draw_disc(300.0, 170.0, 1.0, &mut vec![]);
        }
        println!("disc: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
        let t = std::time::Instant::now();
        for _ in 0..200 {
            w.draw_field(700.0, 200.0, 1.0, &[0.5, 0.7, 0.4], &mut vec![]);
        }
        println!("field: {:.2} ms a frame", t.elapsed().as_secs_f64() * 5.0);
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
