//! CoreAudio output. Exclusive mode takes the device for Slipcurrent alone ("hog mode"),
//! sets it to the song's own sample rate and its finest whole-number format. CoreAudio is
//! handed 32-bit floats, which hold every 24-bit sample exactly.

use super::{DeviceInfo, Moved, rate_candidates};
use crate::audio::dsp::Sample;
use anyhow::{Result, anyhow, bail};
use std::cell::{Cell, UnsafeCell};
use std::ffi::{c_char, c_void};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

type Id = u32;
type ProcId = Option<IoProc>;
type IoProc = unsafe extern "C" fn(Id, *const c_void, *const c_void, *const c_void, *mut BufferList, *const c_void, *mut c_void) -> i32;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut c_void,
}

#[repr(C)]
struct BufferList {
    count: u32,
    buffers: [Buffer; 1],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Format {
    rate: f64,
    id: u32,
    flags: u32,
    packet_bytes: u32,
    packet_frames: u32,
    frame_bytes: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Range {
    min: f64,
    max: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Ranged {
    format: Format,
    range: Range,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(id: Id, at: *const Address, q: u32, qd: *const c_void, size: *mut u32) -> i32;
    fn AudioObjectGetPropertyData(id: Id, at: *const Address, q: u32, qd: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
    fn AudioObjectSetPropertyData(id: Id, at: *const Address, q: u32, qd: *const c_void, size: u32, data: *const c_void) -> i32;
    fn AudioDeviceCreateIOProcID(id: Id, f: IoProc, user: *mut c_void, out: *mut ProcId) -> i32;
    fn AudioDeviceDestroyIOProcID(id: Id, p: ProcId) -> i32;
    fn AudioDeviceStart(id: Id, p: ProcId) -> i32;
    fn AudioDeviceStop(id: Id, p: ProcId) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringGetCString(s: *const c_void, buf: *mut c_char, len: isize, encoding: u32) -> u8;
    fn CFRelease(s: *const c_void);
}

const SYSTEM: Id = 1;
const GLOBAL: u32 = code(b"glob");
const OUTPUT: u32 = code(b"outp");
const LPCM: u32 = code(b"lpcm");
const FLOAT: u32 = 1;
const SIGNED: u32 = 4;

const fn code(c: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*c)
}

fn at(selector: &[u8; 4], scope: u32) -> Address {
    Address { selector: code(selector), scope, element: 0 }
}

fn check(status: i32) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(anyhow!("CoreAudio error {status}")) }
}

/// Raw bytes of a property, in memory aligned for anything it may hold.
fn raw(id: Id, a: &Address) -> Result<(Vec<u64>, usize)> {
    let mut size = 0;
    // SAFETY: `size` tells how much room the second call has.
    unsafe {
        check(AudioObjectGetPropertyDataSize(id, a, 0, null(), &mut size))?;
        let mut v = vec![0u64; (size as usize).div_ceil(8)];
        check(AudioObjectGetPropertyData(id, a, 0, null(), &mut size, v.as_mut_ptr().cast()))?;
        Ok((v, size as usize))
    }
}

/// A property that is a row of `T`, all of which are plain numbers.
fn list<T: Copy>(id: Id, a: &Address) -> Result<Vec<T>> {
    let (v, size) = raw(id, a)?;
    // SAFETY: `raw` returned `size` valid bytes, aligned to eight.
    Ok(unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<T>(), size / size_of::<T>()) }.to_vec())
}

fn get<T: Copy>(id: Id, a: &Address) -> Result<T> {
    list(id, a)?.first().copied().ok_or_else(|| anyhow!("CoreAudio sent nothing"))
}

fn set<T: Copy>(id: Id, a: &Address, v: &T) -> Result<()> {
    // SAFETY: `v` is a live value of exactly the size given.
    check(unsafe { AudioObjectSetPropertyData(id, a, 0, null(), size_of::<T>() as u32, (v as *const T).cast()) })
}

fn text(id: Id, selector: &[u8; 4]) -> Result<String> {
    let s: usize = get(id, &at(selector, GLOBAL))?;
    let s = s as *const c_void;
    if s.is_null() {
        bail!("no name");
    }
    let mut buf = [0u8; 1024];
    // SAFETY: `s` is a CFString owned by us, and the buffer's length is passed along.
    let ok = unsafe {
        let ok = CFStringGetCString(s, buf.as_mut_ptr().cast(), buf.len() as isize, 0x0800_0100);
        CFRelease(s);
        ok
    };
    if ok == 0 {
        bail!("unreadable name");
    }
    Ok(buf.split(|b| *b == 0).next().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default())
}

fn channels(id: Id) -> usize {
    let Ok((v, size)) = raw(id, &at(b"slay", OUTPUT)) else { return 0 };
    if size < size_of::<u32>() {
        return 0;
    }
    let l = v.as_ptr().cast::<BufferList>();
    // SAFETY: CoreAudio filled in `count` buffers behind the header.
    unsafe {
        let first = (&raw const (*l).buffers).cast::<Buffer>();
        (0..(*l).count as usize).map(|i| (*first.add(i)).channels as usize).sum()
    }
}

fn default_device() -> Result<Id> {
    match get::<Id>(SYSTEM, &at(b"dOut", GLOBAL))? {
        0 => bail!("No sound output found"),
        id => Ok(id),
    }
}

fn rate_of(id: Id) -> Result<u32> {
    Ok(get::<f64>(id, &at(b"nsrt", GLOBAL))?.round() as u32)
}

pub fn devices() -> Result<Vec<DeviceInfo>> {
    let all: Vec<Id> = list(SYSTEM, &at(b"dev#", GLOBAL))?;
    Ok(all.into_iter().filter(|id| channels(*id) > 0).filter_map(|id| Some(DeviceInfo { id: text(id, b"uid ").ok()?, name: text(id, b"lnam").ok()? })).collect())
}

/// Stereo samples on their way from our thread to CoreAudio's, which must never wait.
struct Ring {
    data: Box<[UnsafeCell<f32>]>,
    /// Samples ever written and read. Their difference is what waits.
    wrote: AtomicUsize,
    read: AtomicUsize,
    /// Asks for a short fade to silence, so that stopping doesn't click.
    hush: AtomicBool,
    quiet: AtomicBool,
}

// SAFETY: a cell is only written before `wrote` passes it and only read after, by one thread each.
unsafe impl Sync for Ring {}

impl Ring {
    fn new(frames: usize) -> Self {
        Self { data: (0..frames * 2).map(|_| UnsafeCell::new(0.0)).collect(), wrote: AtomicUsize::new(0), read: AtomicUsize::new(0), hush: AtomicBool::new(false), quiet: AtomicBool::new(false) }
    }

    fn free(&self) -> usize {
        (self.data.len() - (self.wrote.load(Relaxed) - self.read.load(Acquire))) / 2
    }

    fn push(&self, samples: impl ExactSizeIterator<Item = f32>) {
        let w = self.wrote.load(Relaxed);
        let n = samples.len().min(self.free() * 2);
        for (i, s) in samples.take(n).enumerate() {
            unsafe { *self.data[(w + i) % self.data.len()].get() = s };
        }
        self.wrote.store(w + n, Release);
    }

    /// Hands out one buffer's worth of frames; silence where nothing is waiting.
    fn pull(&self, frames: usize, mut put: impl FnMut(usize, [f32; 2])) {
        let (hush, quiet) = (self.hush.load(Acquire), self.quiet.load(Relaxed));
        let r = self.read.load(Relaxed);
        let have = if hush && quiet { 0 } else { ((self.wrote.load(Acquire) - r) / 2).min(frames) };
        for i in 0..frames {
            let f = if i < have {
                let s = |c: usize| unsafe { *self.data[(r + i * 2 + c) % self.data.len()].get() };
                let k = if hush { 1.0 - (i + 1) as f32 / have as f32 } else { 1.0 };
                [s(0) * k, s(1) * k]
            } else {
                [0.0; 2]
            };
            put(i, f);
        }
        self.read.store(r + have * 2, Release);
        if hush {
            self.quiet.store(true, Release);
        }
    }
}

unsafe extern "C" fn io(_: Id, _: *const c_void, _: *const c_void, _: *const c_void, out: *mut BufferList, _: *const c_void, user: *mut c_void) -> i32 {
    // SAFETY: `user` is the ring, which outlives the callback; the buffers are CoreAudio's, sized as they say.
    unsafe {
        let ring = &*user.cast::<Ring>();
        let first = (&raw mut (*out).buffers).cast::<Buffer>();
        let count = (*out).count as usize;
        let mut frames = 0;
        for i in 0..count {
            let b = &*first.add(i);
            if !b.data.is_null() {
                std::ptr::write_bytes(b.data.cast::<u8>(), 0, b.bytes as usize);
                frames = frames.max(b.bytes as usize / 4 / b.channels.max(1) as usize);
            }
        }
        // Where left and right live: side by side, or in a buffer each.
        let mut seats = [(std::ptr::null_mut::<f32>(), 0usize); 2];
        let mut n = 0;
        for i in 0..count {
            let b = &*first.add(i);
            if b.data.is_null() {
                continue;
            }
            for c in 0..b.channels as usize {
                if n < 2 {
                    seats[n] = (b.data.cast::<f32>().add(c), b.channels as usize);
                    n += 1;
                }
            }
        }
        ring.pull(frames, |i, [l, r]| match n {
            0 => {}
            1 => *seats[0].0.add(i * seats[0].1) = (l + r) * 0.5,
            _ => {
                *seats[0].0.add(i * seats[0].1) = l;
                *seats[1].0.add(i * seats[1].1) = r;
            }
        });
    }
    0
}

/// The device taken for ourselves. Gives back how it was when dropped.
struct Hog {
    id: Id,
    rate: f64,
    stream: Option<(Id, Format)>,
}

impl Drop for Hog {
    fn drop(&mut self) {
        if let Some((s, f)) = &self.stream {
            set(*s, &at(b"pft ", GLOBAL), f).ok();
        }
        set(self.id, &at(b"nsrt", GLOBAL), &self.rate).ok();
        set(self.id, &at(b"oink", GLOBAL), &-1i32).ok();
    }
}

impl Hog {
    fn take(id: Id) -> Result<Self> {
        let (a, me) = (at(b"oink", GLOBAL), std::process::id() as i32);
        let rate = get(id, &at(b"nsrt", GLOBAL))?;
        let owner: i32 = get(id, &a)?;
        if owner != -1 && owner != me {
            bail!("Another app is using the device");
        }
        if owner != me {
            set(id, &a, &me)?;
        }
        if get::<i32>(id, &a)? != me {
            bail!("The device can't be used exclusively");
        }
        Ok(Self { id, rate, stream: None })
    }

    /// Sets the device up for `src` and returns the rate and the bits it really uses.
    fn tune(&mut self, src: u32, upsample: bool) -> Result<(u32, u32)> {
        let rates: Vec<Range> = list(self.id, &at(b"nsr#", GLOBAL))?;
        let fits = |r: u32, x: &Range| (x.min - 0.5..=x.max + 0.5).contains(&(r as f64));
        let rate = rate_candidates(src, upsample).into_iter().find(|r| rates.iter().any(|x| fits(*r, x))).ok_or_else(|| anyhow!("The device offers no usable sample rate"))?;
        let mut bits = 24;
        if let Ok(stream) = get::<Id>(self.id, &at(b"stm#", OUTPUT)) {
            let old: Format = get(stream, &at(b"pft ", GLOBAL))?;
            let best = list::<Ranged>(stream, &at(b"pfta", GLOBAL))
                .unwrap_or_default()
                .into_iter()
                .filter(|f| f.format.id == LPCM && f.format.flags & SIGNED != 0 && f.format.flags & FLOAT == 0 && f.format.channels >= 2)
                .filter(|f| fits(rate, &f.range) || (f.format.rate - rate as f64).abs() < 0.5)
                .max_by_key(|f| (f.format.channels == old.channels, f.format.bits));
            if let Some(f) = best {
                self.stream = Some((stream, old));
                set(stream, &at(b"pft ", GLOBAL), &Format { rate: rate as f64, ..f.format })?;
            }
            bits = get::<Format>(stream, &at(b"pft ", GLOBAL)).map_or(bits, |f| f.bits);
        }
        if rate_of(self.id)? != rate {
            set(self.id, &at(b"nsrt", GLOBAL), &(rate as f64))?;
        }
        // The change takes effect in its own time.
        let until = Instant::now() + Duration::from_secs(2);
        while rate_of(self.id)? != rate {
            if Instant::now() > until {
                bail!("The device didn't change its sample rate");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok((rate, bits.min(24)))
    }
}

pub struct Output {
    id: Id,
    proc: ProcId,
    ring: Box<Ring>,
    /// Follow the system when it moves to other speakers.
    follows: bool,
    looked: Cell<Instant>,
    pub rate: u32,
    pub channels: usize,
    pub sample: Sample,
    pub exclusive: bool,
    pub exact_bits: u32,
    pub device: String,
    pub period_frames: usize,
    // Last, so that the device is given back after the callback is gone.
    _hog: Option<Hog>,
}

impl Output {
    pub fn open(device: Option<&str>, src_rate: u32, exclusive: bool, upsample: bool) -> Result<(Self, Option<String>)> {
        let wanted = device.and_then(|uid| {
            let all: Vec<Id> = list(SYSTEM, &at(b"dev#", GLOBAL)).ok()?;
            all.into_iter().find(|id| channels(*id) > 0 && text(*id, b"uid ").is_ok_and(|u| u == uid))
        });
        let id = wanted.map_or_else(default_device, Ok)?;
        let mut why = None;
        if exclusive {
            let taken = Hog::take(id).and_then(|mut h| {
                let (rate, bits) = h.tune(src_rate, upsample)?;
                Self::start_on(id, wanted.is_none(), rate, bits, Some(h))
            });
            match taken {
                Ok(o) => return Ok((o, None)),
                Err(e) => why = Some(e.to_string()),
            }
        }
        Ok((Self::start_on(id, wanted.is_none(), rate_of(id)?, 0, None)?, why))
    }

    fn start_on(id: Id, follows: bool, rate: u32, exact_bits: u32, hog: Option<Hog>) -> Result<Self> {
        // Small enough to answer quickly; music has no use for less.
        let small = (rate / 48_000).max(1) * 512;
        set(id, &at(b"fsiz", GLOBAL), &small).ok();
        let buffer = get::<u32>(id, &at(b"fsiz", GLOBAL)).unwrap_or(small) as usize;
        let period_frames = (rate as usize / 20).max(buffer * 4);
        let ring = Box::new(Ring::new(period_frames));
        let mut proc = None;
        // SAFETY: the ring is boxed and only dropped after the callback has been removed.
        check(unsafe { AudioDeviceCreateIOProcID(id, io, (&raw const *ring).cast_mut().cast(), &mut proc) })?;
        let exclusive = hog.is_some();
        // The system itself moves elsewhere while we hold a device; that is no reason to follow.
        let follows = follows && !exclusive;
        Ok(Self { id, proc, ring, follows, looked: Cell::new(Instant::now()), rate, channels: 2, sample: Sample::Float32, exclusive, exact_bits, device: text(id, b"lnam").unwrap_or_default(), period_frames, _hog: hog })
    }

    /// Notices when the device is gone, was set to another rate or is no longer the one to use.
    fn look(&self) -> Result<()> {
        if self.looked.get().elapsed() < Duration::from_millis(400) {
            return Ok(());
        }
        self.looked.set(Instant::now());
        let alive = get::<u32>(self.id, &at(b"livn", GLOBAL)).is_ok_and(|a| a != 0);
        if !alive || rate_of(self.id).ok() != Some(self.rate) || (self.follows && default_device().is_ok_and(|d| d != self.id)) {
            return Err(Moved.into());
        }
        Ok(())
    }

    /// Frames that can be written now.
    pub fn writable(&self) -> Result<usize> {
        self.look()?;
        Ok(self.ring.free())
    }

    pub fn write(&self, data: &[u8]) -> Result<()> {
        self.ring.push(data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        Ok(())
    }

    pub fn start(&self) -> Result<()> {
        self.ring.quiet.store(false, Release);
        self.ring.hush.store(false, Release);
        check(unsafe { AudioDeviceStart(self.id, self.proc) })
    }

    pub fn stop(&self) {
        self.ring.hush.store(true, Release);
        let until = Instant::now() + Duration::from_millis(60);
        while !self.ring.quiet.load(Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        unsafe { AudioDeviceStop(self.id, self.proc) };
        // The callback no longer runs, so nobody else touches the reading end.
        self.ring.read.store(self.ring.wrote.load(Acquire), Release);
    }

    /// Waits until there is room worth filling. False if the device has fallen asleep.
    pub fn wait(&self) -> bool {
        self.until(self.period_frames / 3)
    }

    /// Lets everything written so far be heard.
    pub fn drain(&self) {
        self.until(self.period_frames);
        std::thread::sleep(Duration::from_millis(30));
    }

    fn until(&self, room: usize) -> bool {
        let end = Instant::now() + Duration::from_secs(1);
        while self.ring.free() < room {
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: stopping first makes sure the callback is not running when it is removed.
        unsafe {
            AudioDeviceStop(self.id, self.proc);
            AudioDeviceDestroyIOProcID(self.id, self.proc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_order_and_fades_out() {
        let r = Ring::new(4);
        r.push([1.0, -1.0, 0.5, -0.5].into_iter());
        assert_eq!(r.free(), 2);
        let mut got = vec![];
        r.pull(3, |_, f| got.push(f));
        assert_eq!(got, [[1.0, -1.0], [0.5, -0.5], [0.0, 0.0]]);
        r.push([1.0; 16].into_iter());
        assert_eq!(r.free(), 0, "never more than fits");
        r.hush.store(true, Release);
        got.clear();
        r.pull(4, |_, f| got.push(f));
        assert_eq!(got, [[0.75; 2], [0.5; 2], [0.25; 2], [0.0; 2]]);
        assert!(r.quiet.load(Acquire));
    }

    /// Plays a third of a second of silence, first shared and then exclusively.
    #[test]
    #[ignore = "needs audio hardware"]
    fn coreaudio_really_plays() {
        for d in devices().unwrap() {
            println!("{} [{}]", d.name, d.id);
        }
        for exclusive in [false, true] {
            let (o, why) = Output::open(None, 44_100, exclusive, false).unwrap();
            println!("{}: {} Hz, exclusive {} ({why:?}), {} exact bits, {} frames", o.device, o.rate, o.exclusive, o.exact_bits, o.period_frames);
            let mut left = o.rate as usize / 3;
            o.write(&vec![0; o.writable().unwrap() * 8]).unwrap();
            o.start().unwrap();
            let began = Instant::now();
            while left > 0 {
                assert!(o.wait(), "the device doesn't ask for sound");
                let n = o.writable().unwrap().min(left);
                o.write(&vec![0; n * 8]).unwrap();
                left -= n;
            }
            o.drain();
            let took = began.elapsed().as_secs_f64();
            assert!((0.25..1.5).contains(&took), "took {took} s");
            o.stop();
        }
    }
}
