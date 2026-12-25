//! Playback engine: one thread decodes, one feeds the sound card.

pub mod decode;
pub mod dsp;
pub mod space;
pub mod loudness;
pub mod output;

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use decode::{Decoder, Request, SourceInfo};
use dsp::{Chain, DspSettings, Quantizer, Sample};
use output::Output;
use parking_lot::Mutex;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, WindowFunction};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OutputSettings {
    pub device: Option<String>,
    pub exclusive: bool,
    pub upsample: bool,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self { device: None, exclusive: true, upsample: false }
    }
}

#[derive(Debug)]
pub enum Event {
    /// This track is now audible.
    Started(u64),
    /// Everything queued has been played.
    Finished,
    Failed(u64, String),
    Notice(String),
}

/// What the signal goes through right now, for the "signal path" display.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub token: u64,
    pub position: f64,
    pub playing: bool,
    pub buffering: bool,
    pub source: SourceInfo,
    pub path: Option<SignalPath>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignalPath {
    pub device: String,
    pub exclusive: bool,
    pub rate: u32,
    pub bits: String,
    pub resampled: bool,
    pub processed: bool,
    pub bit_perfect: bool,
}

enum Cmd {
    Play(Request, Arc<AtomicBool>, u64),
    SetNext(Option<Request>),
    Seek(f64, u64),
    Stop(u64),
}

enum Msg {
    Audio { generation: u64, token: u64, start: f64, info: SourceInfo, gain: (Option<f64>, Option<f64>), blend: f64, data: Vec<f64> },
    End { generation: u64 },
}

impl Msg {
    fn generation(&self) -> u64 {
        match self {
            Msg::Audio { generation, .. } | Msg::End { generation } => *generation,
        }
    }
}

struct Shared {
    generation: AtomicU64,
    playing: AtomicBool,
    /// Another player needs the device now.
    release: AtomicBool,
    /// Another player had the device until just now.
    handover: AtomicBool,
    dsp: Mutex<(u64, DspSettings)>,
    out: Mutex<(u64, OutputSettings)>,
    status: Mutex<Status>,
    /// Most recent mono samples, for the visualiser.
    scope: Mutex<VecDeque<f32>>,
}

pub struct Engine {
    cmd: Sender<Cmd>,
    shared: Arc<Shared>,
    cancel: Mutex<Arc<AtomicBool>>,
    pub events: Receiver<Event>,
}

const BLOCKS: usize = 48;
const SCOPE: usize = 2048;

impl Engine {
    pub fn new(dsp: DspSettings, out: OutputSettings) -> Self {
        let (cmd, cmd_rx) = unbounded();
        let (msg_tx, msg_rx) = bounded(BLOCKS);
        let (ev_tx, events) = unbounded();
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            release: AtomicBool::new(false),
            handover: AtomicBool::new(false),
            dsp: Mutex::new((0, dsp)),
            out: Mutex::new((0, out)),
            status: Default::default(),
            scope: Default::default(),
        });
        let (s, e) = (shared.clone(), ev_tx.clone());
        std::thread::Builder::new()
            .name("decode".into())
            .spawn(move || decode_loop(cmd_rx, msg_tx, s, e))
            .expect("thread");
        let s = shared.clone();
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || Renderer::new(msg_rx, s, ev_tx).run())
            .expect("thread");
        Self { cmd, shared, cancel: Default::default(), events }
    }

    fn bump(&self) -> u64 {
        self.shared.generation.fetch_add(1, SeqCst) + 1
    }

    pub fn play(&self, req: Request) {
        let cancel = Arc::new(AtomicBool::new(false));
        // Unblocks a decoder that is still waiting for the network.
        std::mem::replace(&mut *self.cancel.lock(), cancel.clone()).store(true, SeqCst);
        let g = self.bump();
        {
            let mut st = self.shared.status.lock();
            st.token = req.token;
            st.position = req.start;
            st.buffering = true;
        }
        self.shared.playing.store(true, SeqCst);
        let _ = self.cmd.send(Cmd::Play(req, cancel, g));
    }

    /// Queued behind the current track and joined to it without a gap.
    pub fn set_next(&self, req: Option<Request>) {
        let _ = self.cmd.send(Cmd::SetNext(req));
    }

    pub fn seek(&self, secs: f64) {
        let g = self.bump();
        self.shared.status.lock().position = secs;
        let _ = self.cmd.send(Cmd::Seek(secs, g));
    }

    pub fn stop(&self) {
        self.cancel.lock().store(true, SeqCst);
        self.shared.playing.store(false, SeqCst);
        self.shared.status.lock().buffering = false;
        let g = self.bump();
        let _ = self.cmd.send(Cmd::Stop(g));
    }

    pub fn set_playing(&self, on: bool) {
        self.shared.playing.store(on, SeqCst);
    }

    /// Pauses and gives the device up at once, so another app can be heard.
    pub fn yield_device(&self) {
        self.set_playing(false);
        self.shared.release.store(true, SeqCst);
        self.shared.handover.store(true, SeqCst);
    }

    pub fn set_dsp(&self, s: DspSettings) {
        let mut d = self.shared.dsp.lock();
        d.0 += 1;
        d.1 = s;
    }

    pub fn set_output(&self, s: OutputSettings) {
        let mut o = self.shared.out.lock();
        o.0 += 1;
        o.1 = s;
    }

    pub fn status(&self) -> Status {
        let mut s = self.shared.status.lock().clone();
        s.playing = self.shared.playing.load(SeqCst);
        s
    }

    pub fn scope(&self) -> Vec<f32> {
        self.shared.scope.lock().iter().copied().collect()
    }
}

struct Playing {
    req: Request,
    dec: Decoder,
}

fn decode_loop(cmd: Receiver<Cmd>, out: Sender<Msg>, shared: Arc<Shared>, ev: Sender<Event>) {
    let mut cur: Option<Playing> = None;
    let mut next: Option<Request> = None;
    let mut generation = 0;
    let mut cancel = Arc::new(AtomicBool::new(false));
    // A finished track is remembered so that it can still be seeked while its tail plays.
    let mut last: Option<Request> = None;
    let mut ended = false;

    let open = |req: Request, cancel: &Arc<AtomicBool>| -> Option<Playing> {
        let r = Decoder::open(&req.input, cancel.clone()).and_then(|mut dec| {
            if req.start > 0.0 {
                dec.seek(req.start)?;
            }
            Ok(dec)
        });
        match r {
            Ok(dec) => Some(Playing { req, dec }),
            Err(e) => {
                if !cancel.load(SeqCst) {
                    let _ = ev.send(Event::Failed(req.token, e.to_string()));
                }
                None
            }
        }
    };

    loop {
        let c = if cur.is_some() {
            cmd.try_recv().ok()
        } else {
            match cmd.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };
        match c {
            Some(Cmd::Play(req, c, g)) => {
                (generation, cancel, next) = (g, c, None);
                last = Some(req.clone());
                cur = None;
                ended = false;
                if g == shared.generation.load(SeqCst) {
                    cur = open(req, &cancel);
                }
            }
            Some(Cmd::SetNext(n)) => {
                next = n;
                // Arrived after the current track had been decoded: continue seamlessly.
                if ended && let Some(n) = next.take() {
                    last = Some(n.clone());
                    cur = open(n, &cancel);
                    ended = false;
                }
            }
            Some(Cmd::Seek(secs, g)) => {
                generation = g;
                // The decoder may already be ahead, on a track that is not audible yet.
                let audible = shared.status.lock().token;
                match &mut cur {
                    Some(p) if p.req.token == audible => {
                        if let Err(e) = p.dec.seek(secs) {
                            let _ = ev.send(Event::Notice(e.to_string()));
                        }
                    }
                    _ => {
                        if let Some(mut r) = last.clone().filter(|r| r.token == audible) {
                            if let Some(p) = cur.take() {
                                next = Some(p.req);
                            }
                            r.start = secs;
                            cur = open(r, &cancel);
                            ended = false;
                        }
                    }
                }
            }
            Some(Cmd::Stop(g)) => {
                generation = g;
                (cur, next, last) = (None, None, None);
                ended = false;
            }
            None => {}
        }

        let Some(p) = &mut cur else { continue };
        let mut data = vec![];
        let msg = match p.dec.next(&mut data) {
            Ok(Some(start)) => Msg::Audio {
                generation,
                token: p.req.token,
                start,
                info: p.dec.info.clone(),
                gain: (p.req.gain_db, p.req.peak),
                blend: p.req.blend,
                data,
            },
            r => {
                if let Err(e) = r
                    && !cancel.load(SeqCst)
                {
                    let _ = ev.send(Event::Notice(format!("Playback was interrupted: {e}")));
                }
                match next.take() {
                    Some(n) => {
                        last = Some(p.req.clone());
                        cur = open(n, &cancel);
                        if cur.is_some() {
                            continue;
                        }
                    }
                    None => {
                        last = Some(p.req.clone());
                        cur = None;
                    }
                }
                ended = true;
                Msg::End { generation }
            }
        };
        // Wait for room, but stay responsive to commands.
        let mut msg = Some(msg);
        while let Some(m) = msg.take() {
            if let Err(e) = out.send_timeout(m, Duration::from_millis(20)) {
                if e.is_disconnected() {
                    return;
                }
                if shared.generation.load(SeqCst) == generation && cmd.is_empty() {
                    msg = Some(e.into_inner());
                } else if shared.generation.load(SeqCst) == generation {
                    // Only a SetNext can be pending without a new generation.
                    if let Ok(Cmd::SetNext(n)) = cmd.try_recv() {
                        next = n;
                    }
                    msg = Some(e.into_inner());
                }
            }
        }
    }
}

/// Sinc resampler with its delay removed from the beginning of the stream.
struct Src {
    inner: Async<f64>,
    pending: Vec<f64>,
    trim: usize,
}

const CHUNK: usize = 1024;

impl Src {
    fn new(from: u32, to: u32) -> Result<Self> {
        let p = SincInterpolationParameters::new(256, WindowFunction::BlackmanHarris2);
        let inner = Async::new_sinc(to as f64 / from as f64, 1.0, &p, CHUNK, 2, FixedAsync::Input)?;
        Ok(Self { trim: inner.output_delay(), inner, pending: vec![] })
    }

    fn push(&mut self, data: &[f64], out: &mut Vec<f64>) -> Result<()> {
        self.pending.extend_from_slice(data);
        let mut used = 0;
        while self.pending.len() - used >= CHUNK * 2 {
            let a = InterleavedSlice::new(&self.pending[used..used + CHUNK * 2], 2, CHUNK)?;
            let r = self.inner.process(&a, None)?.take_data();
            let cut = (self.trim * 2).min(r.len());
            self.trim -= cut / 2;
            out.extend_from_slice(&r[cut..]);
            used += CHUNK * 2;
        }
        self.pending.drain(..used);
        Ok(())
    }

    fn flush(&mut self, out: &mut Vec<f64>) -> Result<()> {
        let pad = CHUNK * 2 - self.pending.len() % (CHUNK * 2);
        self.push(&vec![0.0; pad], out)
    }
}

struct Segment {
    token: u64,
    start: f64,
    frames: usize,
    info: SourceInfo,
}

struct Renderer {
    rx: Receiver<Msg>,
    shared: Arc<Shared>,
    ev: Sender<Event>,
    out: Option<Output>,
    running: bool,
    chain: Chain,
    src: Option<Src>,
    src_rate: u32,
    /// Rate of the samples waiting in `ready`.
    ready_rate: u32,
    quant: Quantizer,
    ready: VecDeque<f64>,
    segments: VecDeque<Segment>,
    generation: u64,
    announced: u64,
    dsp_seen: u64,
    out_seen: u64,
    held: Option<Msg>,
    ended: bool,
    gain: (Option<f64>, Option<f64>),
    /// Gain of the current song as applied so far.
    level: f64,
    /// Song the last block belonged to.
    pulled: u64,
    /// While two songs overlap: frames mixed so far, and how many there are.
    mix: Option<(usize, usize)>,
    retry_at: Instant,
}

impl Renderer {
    fn new(rx: Receiver<Msg>, shared: Arc<Shared>, ev: Sender<Event>) -> Self {
        let dsp = shared.dsp.lock().1.clone();
        Self {
            rx,
            shared,
            ev,
            out: None,
            running: false,
            chain: Chain::new(48_000, dsp),
            src: None,
            src_rate: 0,
            ready_rate: 0,
            quant: Quantizer::new(),
            ready: VecDeque::new(),
            segments: VecDeque::new(),
            generation: 0,
            announced: 0,
            dsp_seen: 0,
            out_seen: 0,
            held: None,
            ended: false,
            gain: (None, None),
            level: 1.0,
            pulled: 0,
            mix: None,
            retry_at: Instant::now(),
        }
    }

    fn run(mut self) {
        let _ = wasapi::initialize_mta();
        pro_audio_priority();
        let mut idle_since = Instant::now();
        loop {
            self.sync_generation();
            self.sync_settings();
            let playing = self.shared.playing.load(SeqCst);
            if !playing && (!self.running || self.chain.faded_out()) {
                self.halt();
                // Give the device back to other programs after a short pause.
                if self.shared.release.swap(false, SeqCst) || idle_since.elapsed() > Duration::from_secs(4) {
                    self.out = None;
                }
                std::thread::sleep(Duration::from_millis(15));
                continue;
            }
            idle_since = Instant::now();
            if playing && self.chain.faded_out() {
                self.chain.restart_fade();
            }
            self.chain.fade_target = if playing { 1.0 } else { 0.0 };
            if let Err(e) = self.step() {
                // Unplugged or taken over: reopen on whatever is available now.
                self.out = None;
                self.running = false;
                if self.retry_at.elapsed() > Duration::from_secs(5) {
                    let _ = self.ev.send(Event::Notice(format!("Audio device: {e}")));
                }
                self.retry_at = Instant::now();
                std::thread::sleep(Duration::from_millis(400));
            }
        }
    }

    fn halt(&mut self) {
        if self.running {
            if let Some(o) = &self.out {
                o.stop();
            }
            self.running = false;
        }
    }

    fn clear(&mut self) {
        self.ready.clear();
        self.segments.clear();
        self.mix = None;
        self.pulled = 0;
        self.ended = false;
        self.src = None;
        self.src_rate = 0;
    }

    fn sync_generation(&mut self) {
        let g = self.shared.generation.load(SeqCst);
        if g != self.generation {
            self.generation = g;
            self.clear();
            self.announced = 0;
            self.chain.restart_fade();
            if self.held.as_ref().is_some_and(|m| m.generation() != g) {
                self.held = None;
            }
        }
        // Drop stale audio even while paused so the decoder is never stuck behind it.
        while self.held.is_none() {
            match self.rx.try_recv() {
                Ok(m) if m.generation() == g => self.held = Some(m),
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    fn sync_settings(&mut self) {
        let (n, dsp) = { let d = self.shared.dsp.lock(); (d.0, d.1.clone()) };
        if n != self.dsp_seen {
            self.dsp_seen = n;
            self.chain.configure(dsp);
            self.publish_path();
        }
        let n = self.shared.out.lock().0;
        if n != self.out_seen {
            self.out_seen = n;
            self.halt();
            self.out = None;
        }
    }

    fn open_for(&mut self, rate: u32) -> Result<()> {
        self.halt();
        self.out = None;
        let cfg = self.shared.out.lock().1.clone();
        let open = || Output::open(cfg.device.as_deref(), rate, cfg.exclusive, cfg.upsample);
        let (mut out, mut why) = open()?;
        if self.shared.handover.swap(false, SeqCst) {
            // Spotify's player needs a moment to let go of an exclusive device.
            for _ in 0..8 {
                if why.is_none() {
                    break;
                }
                drop(out);
                std::thread::sleep(Duration::from_millis(200));
                (out, why) = open()?;
            }
        }
        if let Some(w) = why {
            let _ = self.ev.send(Event::Notice(format!("Exclusive mode isn't available, playing in shared mode. {w}")));
        }
        let old_rate = self.chain_rate();
        if old_rate != Some(out.rate) {
            let dsp = self.shared.dsp.lock().1.clone();
            self.chain = Chain::new(out.rate, dsp);
        }
        self.chain.restart_fade();
        self.out = Some(out);
        Ok(())
    }

    fn chain_rate(&self) -> Option<u32> {
        self.out.as_ref().map(|o| o.rate)
    }

    fn publish_path(&self) {
        let Some(o) = &self.out else { return };
        let mut st = self.shared.status.lock();
        let resampled = o.rate != st.source.rate;
        let processed = !self.untouched();
        let out_bits = match o.sample {
            Sample::Int { valid, .. } => valid as u32,
            Sample::Float32 => 0,
        };
        st.path = Some(SignalPath {
            device: o.device.clone(),
            exclusive: o.exclusive,
            rate: o.rate,
            bits: match o.sample {
                Sample::Int { valid, .. } => format!("{valid} bit"),
                Sample::Float32 => "32 bit float".into(),
            },
            resampled,
            processed,
            bit_perfect: o.exclusive && !resampled && !processed && st.source.bits.is_some_and(|b| b <= out_bits),
        });
    }

    /// True while samples reach the sound card as they were decoded.
    fn untouched(&self) -> bool {
        self.chain.is_neutral() && self.chain.settings().crossfade <= 0.0 && self.level == 1.0
    }

    /// Lines a block up with what is waiting: on top of the end of the last song while the
    /// two overlap, behind it otherwise.
    fn join(&mut self, buf: &[f64]) {
        let mut buf = buf;
        if let Some((done, all)) = &mut self.mix {
            let n = (*all - *done).min(buf.len() / 2);
            let from = self.ready.len() / 2 - (*all - *done);
            for i in 0..n {
                // Weights add up to one, so that the sum can't clip.
                let k = ((*done + i) as f64 + 0.5) / *all as f64;
                let up = (k * std::f64::consts::FRAC_PI_2).sin().powi(2);
                for ch in 0..2 {
                    let s = &mut self.ready[(from + i) * 2 + ch];
                    *s = *s * (1.0 - up) + buf[i * 2 + ch] * up;
                }
            }
            *done += n;
            buf = &buf[n * 2..];
            if *done == *all {
                self.mix = None;
            }
        }
        self.ready.extend(buf);
    }

    /// The new song ended before the old one had faded out: let the rest play.
    fn unmix(&mut self) {
        if let Some((done, all)) = self.mix.take()
            && let Some(seg) = self.segments.back_mut()
        {
            seg.frames += all - done;
        }
    }

    /// Moves one decoded block through resampling and DSP into `ready`.
    /// Returns false when nothing could be added.
    fn pull(&mut self) -> Result<bool> {
        let msg = match self.held.take() {
            Some(m) => m,
            None => match self.rx.try_recv() {
                Ok(m) => m,
                Err(_) => return Ok(false),
            },
        };
        if msg.generation() != self.generation {
            return Ok(true);
        }
        match msg {
            Msg::End { .. } => {
                self.flush_resampler()?;
                self.unmix();
                self.ended = true;
                Ok(false)
            }
            Msg::Audio { generation, token, start, info, gain, blend, data } => {
                if self.out.is_none() || self.src_rate != info.rate {
                    let reopen = self.out.is_none() || self.needs_reopen(info.rate);
                    if self.src_rate != 0 {
                        self.flush_resampler()?;
                    }
                    if reopen && !self.ready.is_empty() {
                        // Play out the previous rate first.
                        self.src_rate = 0;
                        self.src = None;
                        self.unmix();
                        self.held = Some(Msg::Audio { generation, token, start, info, gain, blend, data });
                        return Ok(false);
                    }
                    if reopen {
                        let held = Msg::Audio { generation, token, start, info: info.clone(), gain, blend, data };
                        if let Err(e) = self.open_for(info.rate) {
                            self.held = Some(held);
                            return Err(e);
                        }
                        self.held = Some(held);
                        let to = self.out.as_ref().map(|o| o.rate).unwrap_or(info.rate);
                        self.src = if to != info.rate { Some(Src::new(info.rate, to)?) } else { None };
                        self.src_rate = info.rate;
                        return Ok(true);
                    }
                    let to = self.out.as_ref().map(|o| o.rate).unwrap_or(info.rate);
                    self.src = if to != info.rate { Some(Src::new(info.rate, to)?) } else { None };
                    self.src_rate = info.rate;
                }
                let rate = self.out.as_ref().map_or(info.rate, |o| o.rate) as f64;
                let fresh = token != self.pulled;
                if fresh {
                    self.unmix();
                    let tail = self.segments.back().map_or(0, |s| s.frames);
                    let over = ((blend * rate) as usize).min(tail);
                    if self.pulled != 0 && over as f64 > rate * 0.05 {
                        if let Some(seg) = self.segments.back_mut() {
                            seg.frames -= over;
                        }
                        self.mix = Some((0, over));
                    }
                    self.pulled = token;
                }
                self.gain = gain;
                let mut buf = match &mut self.src {
                    Some(s) => {
                        let mut v = vec![];
                        s.push(&data, &mut v)?;
                        v
                    }
                    None => data,
                };
                let target = self.chain.track_gain(self.gain.0, self.gain.1);
                if fresh {
                    self.level = target;
                }
                if self.level != 1.0 || target != 1.0 {
                    let step = 1.0 / (rate * 0.05);
                    for f in buf.chunks_exact_mut(2) {
                        self.level += (target - self.level).clamp(-step, step);
                        f[0] *= self.level;
                        f[1] *= self.level;
                    }
                }
                self.segments.push_back(Segment { token, start, frames: buf.len() / 2, info });
                self.ready_rate = rate as u32;
                self.join(&buf);
                Ok(true)
            }
        }
    }

    /// Opens a device again while decoded sound is still waiting: after a longer pause,
    /// or when another device was chosen.
    fn resume(&mut self) -> Result<()> {
        let rate = self.segments.front().map_or(self.ready_rate, |s| s.info.rate);
        self.open_for(rate)?;
        if let Some(to) = self.out.as_ref().map(|o| o.rate) {
            self.rebase(to)?;
        }
        self.publish_path();
        Ok(())
    }

    /// Converts what is waiting to the rate of a new device.
    fn rebase(&mut self, to: u32) -> Result<()> {
        let from = std::mem::replace(&mut self.ready_rate, to);
        if from == to || from == 0 {
            return Ok(());
        }
        self.unmix();
        let mut out = vec![];
        let mut src = Src::new(from, to)?;
        src.push(self.ready.make_contiguous(), &mut out)?;
        src.flush(&mut out)?;
        // Every frame belongs to a song; rounding goes to the last one.
        let k = to as f64 / from as f64;
        for s in &mut self.segments {
            s.frames = (s.frames as f64 * k).round() as usize;
        }
        let total: usize = self.segments.iter().map(|s| s.frames).sum();
        out.resize(total * 2, 0.0);
        self.ready = out.into();
        self.src = if self.src_rate != 0 && self.src_rate != to { Some(Src::new(self.src_rate, to)?) } else { None };
        Ok(())
    }

    fn needs_reopen(&self, rate: u32) -> bool {
        // The shared-mode mixer has one fixed rate; exclusive mode follows the track.
        self.out.as_ref().is_some_and(|o| o.exclusive) && self.src_rate != rate
    }

    fn flush_resampler(&mut self) -> Result<()> {
        if let Some(s) = &mut self.src {
            let mut v = vec![];
            s.flush(&mut v)?;
            for x in &mut v {
                *x *= self.level;
            }
            if let Some(seg) = self.segments.back_mut() {
                seg.frames += v.len() / 2;
            }
            self.join(&v);
        }
        self.src = None;
        self.src_rate = 0;
        Ok(())
    }

    fn step(&mut self) -> Result<()> {
        if self.held.is_some() {
            // More was queued after what looked like the end.
            self.ended = false;
        }
        if self.out.is_none() && !self.ready.is_empty() {
            self.resume()?;
        }
        let period = self.out.as_ref().map_or(1, |o| o.period_frames);
        // To overlap two songs, the end of the first has to be here before the second begins.
        let ahead = (self.chain.settings().crossfade * self.out.as_ref().map_or(0.0, |o| o.rate as f64)) as usize;
        while self.ready.len() / 2 < period + ahead && !self.ended {
            if !self.pull()? {
                break;
            }
        }
        if self.out.is_none() {
            // Nothing decoded yet.
            if self.ended {
                self.finish();
            }
            self.shared.status.lock().buffering = !self.ended;
            std::thread::sleep(Duration::from_millis(5));
            return Ok(());
        }
        if self.ready.is_empty() && self.ended {
            self.finish();
            return Ok(());
        }
        if !self.running && self.ready.is_empty() {
            self.shared.status.lock().buffering = true;
            std::thread::sleep(Duration::from_millis(5));
            return Ok(());
        }
        let Some(out) = &self.out else { return Ok(()) };
        if self.running && !out.wait() {
            anyhow::bail!("the device stopped responding");
        }
        // Exclusive event mode always takes exactly one full buffer.
        let want = if out.exclusive { out.period_frames } else { out.writable()? };
        if want == 0 {
            return Ok(());
        }
        // What the next song still has to be mixed into waits.
        let open = self.mix.map_or(0, |(done, all)| all - done);
        let have = (self.ready.len() / 2).saturating_sub(open).min(want);
        let mut frame: Vec<f64> = self.ready.drain(..have * 2).collect();
        self.chain.process(&mut frame);
        frame.resize(want * 2, 0.0);

        let source_bits = self.segments.front().and_then(|s| s.info.bits);
        let dither = match out.sample {
            Sample::Float32 => false,
            Sample::Int { valid, .. } => {
                let exact = self.src.is_none()
                    && self.untouched()
                    && source_bits.is_some_and(|b| b <= valid as u32);
                // Below 24 bits the rounding error of a 32-bit container is far under any DAC's noise.
                !exact && valid < 32
            }
        };
        self.quant.shaped = out.rate <= 48_000 && matches!(out.sample, Sample::Int { valid: 16, .. });
        let mut bytes = Vec::with_capacity(want * 8);
        self.quant.write(&frame, out.sample, out.channels, dither, &mut bytes);
        out.write(&bytes)?;
        if !self.running {
            out.start()?;
            self.running = true;
        }
        self.advance(have);
        {
            let mut sc = self.shared.scope.lock();
            sc.extend(frame.chunks_exact(2).map(|f| ((f[0] + f[1]) * 0.5) as f32));
            let extra = sc.len().saturating_sub(SCOPE);
            sc.drain(..extra);
        }
        self.shared.status.lock().buffering = have == 0;
        Ok(())
    }

    fn finish(&mut self) {
        // The last buffer is still in the hardware.
        if self.running {
            if let Some(o) = &self.out {
                o.wait();
                o.wait();
            }
        }
        self.halt();
        self.ended = false;
        self.shared.playing.store(false, SeqCst);
        self.shared.status.lock().buffering = false;
        let _ = self.ev.send(Event::Finished);
    }

    fn advance(&mut self, mut frames: usize) {
        let Some(rate) = self.out.as_ref().map(|o| o.rate as f64) else { return };
        while frames > 0 {
            let Some(seg) = self.segments.front_mut() else { break };
            if seg.token != self.announced && seg.frames > 0 {
                self.announced = seg.token;
                {
                    let mut st = self.shared.status.lock();
                    st.token = seg.token;
                    st.source = seg.info.clone();
                }
                let _ = self.ev.send(Event::Started(seg.token));
                self.publish_path();
            }
            let Some(seg) = self.segments.front_mut() else { break };
            let n = seg.frames.min(frames);
            seg.frames -= n;
            seg.start += n as f64 / rate;
            frames -= n;
            self.shared.status.lock().position = seg.start;
            if seg.frames == 0 {
                self.segments.pop_front();
            }
        }
    }
}

fn pro_audio_priority() {
    let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    let mut index = 0;
    // SAFETY: `task` is a valid nul-terminated wide string and `index` outlives the call.
    unsafe {
        windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_keeps_time_and_tone() {
        let mut s = Src::new(44_100, 96_000).unwrap();
        let sine = |rate: f64, n: usize| -> Vec<f64> {
            (0..n).flat_map(|i| [(i as f64 / rate * 1000.0 * std::f64::consts::TAU).sin() * 0.5; 2]).collect()
        };
        let mut out = vec![];
        for c in sine(44_100.0, 44_100).chunks(700) {
            s.push(c, &mut out).unwrap();
        }
        s.flush(&mut out).unwrap();
        // Fit the tone (the delay has a sub-sample remainder) and measure what is left over.
        let w = std::f64::consts::TAU * 1000.0 / 96_000.0;
        let x: Vec<f64> = (0..86_400).map(|i| out[(i + 2000) * 2]).collect();
        let n = x.len() as f64;
        let c = x.iter().enumerate().map(|(i, v)| v * (w * i as f64).cos()).sum::<f64>() * 2.0 / n;
        let d = x.iter().enumerate().map(|(i, v)| v * (w * i as f64).sin()).sum::<f64>() * 2.0 / n;
        assert!((c.hypot(d) - 0.5).abs() < 1e-5);
        let phase = c.atan2(d) - (w * 2000.0) % std::f64::consts::TAU;
        assert!((phase.sin() / w).abs() < 1.0, "more than one sample off");
        let rest = x.iter().enumerate().map(|(i, v)| (v - c * (w * i as f64).cos() - d * (w * i as f64).sin()).powi(2)).sum::<f64>() / n;
        let db = 10.0 * (rest / 0.125).log10();
        println!("resampler error {db:.1} dB");
        assert!(db < -100.0, "{db}");
    }

    fn renderer() -> Renderer {
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            playing: AtomicBool::new(true),
            release: Default::default(),
            handover: Default::default(),
            dsp: Mutex::new((0, DspSettings::default())),
            out: Mutex::new((0, OutputSettings::default())),
            status: Default::default(),
            scope: Default::default(),
        });
        Renderer::new(bounded(1).1, shared, unbounded().0)
    }

    #[test]
    fn waiting_sound_moves_to_a_device_with_another_rate() {
        let mut r = renderer();
        (r.ready_rate, r.src_rate) = (44_100, 44_100);
        for (token, frames) in [(1, 10_000), (2, 20_000)] {
            r.segments.push_back(Segment { token, start: 0.0, frames, info: SourceInfo::default() });
            r.ready.extend(vec![0.25; frames * 2]);
        }
        r.rebase(48_000).unwrap();
        let frames: Vec<usize> = r.segments.iter().map(|s| s.frames).collect();
        assert_eq!(frames, [10_884, 21_769]);
        assert_eq!(r.ready.len(), (10_884 + 21_769) * 2);
        assert!((r.ready[20_000] - 0.25).abs() < 1e-3);
        assert!(r.src.is_some(), "what follows has to be converted too");
        r.rebase(48_000).unwrap();
        assert_eq!(r.ready.len(), (10_884 + 21_769) * 2);
    }

    /// Two songs of a second each, a constant 0.5 and a constant -0.5.
    fn overlap(blend: f64) -> (Vec<f64>, Vec<(u64, usize)>) {
        let mut r = renderer();
        for (token, v) in [(1, 0.5), (2, -0.5)] {
            for _ in 0..10 {
                if token != r.pulled {
                    r.unmix();
                    let over = ((blend * 1000.0) as usize).min(r.segments.back().map_or(0, |s| s.frames));
                    if r.pulled != 0 && over > 50 {
                        r.segments.back_mut().unwrap().frames -= over;
                        r.mix = Some((0, over));
                    }
                    r.pulled = token;
                    r.segments.push_back(Segment { token, start: 0.0, frames: 0, info: SourceInfo::default() });
                }
                r.segments.back_mut().unwrap().frames += 100;
                r.join(&[v; 200]);
            }
        }
        r.unmix();
        (r.ready.iter().copied().collect(), r.segments.iter().map(|s| (s.token, s.frames)).collect())
    }

    #[test]
    fn songs_overlap_without_losing_a_frame() {
        let (plain, seg) = overlap(0.0);
        assert_eq!((plain.len(), seg), (4000, vec![(1, 1000), (2, 1000)]));
        let (mixed, seg) = overlap(0.35);
        assert_eq!((mixed.len(), seg), (3300, vec![(1, 650), (2, 1000)]));
        assert!(mixed.iter().all(|x| x.abs() <= 0.5));
        assert!((mixed[(650 + 175) * 2]).abs() < 0.01, "even in the middle");
        // Longer than the first song: the second simply starts with it.
        let (all, seg) = overlap(5.0);
        assert_eq!((all.len(), seg), (2000, vec![(1, 0), (2, 1000)]));
    }
}
