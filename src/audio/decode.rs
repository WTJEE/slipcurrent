//! Decoding: any supported file or stream to interleaved 64-bit stereo.

use crate::net;
use anyhow::{Context, Result, anyhow};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

#[derive(Clone, Debug)]
pub enum Input {
    File(PathBuf),
    Stream { url: String, ext: String },
}

/// What the engine needs to know to play something.
#[derive(Clone, Debug)]
pub struct Request {
    pub token: u64,
    pub input: Input,
    pub gain_db: Option<f64>,
    pub peak: Option<f64>,
    pub start: f64,
    /// Seconds over which this song may fade in on top of the one before.
    pub blend: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceInfo {
    pub codec: String,
    pub rate: u32,
    /// None for lossy codecs, which have no bit depth.
    pub bits: Option<u32>,
    pub channels: usize,
    pub duration: Option<f64>,
}

pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    pub info: SourceInfo,
    scratch: Vec<f64>,
    skip_until: Option<Timestamp>,
}

const LOSSLESS: [&str; 6] = ["flac", "alac", "pcm", "wavpack", "ape", "tta"];

impl Decoder {
    pub fn open(input: &Input, cancel: Arc<AtomicBool>) -> Result<Self> {
        match input {
            Input::File(p) => {
                let f = File::open(p).with_context(|| format!("Can't open {}", p.display()))?;
                Self::from_source(Box::new(f), ext_of(p))
            }
            Input::Stream { url, ext } => Self::from_source(Box::new(net::stream(url, ext, cancel)?), ext),
        }
    }

    fn from_source(src: Box<dyn MediaSource>, ext: &str) -> Result<Self> {
        let mss = MediaSourceStream::new(src, Default::default());
        let mut hint = Hint::new();
        hint.with_extension(ext);
        let format = symphonia::default::get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| anyhow!("Unknown file format ({e})"))?;
        let track = format.default_track(TrackType::Audio).context("The file has no audio")?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .context("Codec parameters are missing")?
            .clone();
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow!("Unsupported codec ({e})"))?;
        let codec = decoder.codec_info().short_name.to_string();
        let lossless = LOSSLESS.iter().any(|l| codec.starts_with(l));
        let rate = params.sample_rate.context("Unknown sample rate")?;
        let duration = track
            .num_frames
            .map(|n| n as f64 / rate as f64)
            .or_else(|| Some(track.time_base?.calc_duration(track.duration?)?.as_secs_f64()));
        let info = SourceInfo {
            bits: if lossless { params.bits_per_sample.or(params.bits_per_coded_sample).or(Some(16)) } else { None },
            codec,
            rate,
            channels: params.channels.as_ref().map(|c| c.count()).unwrap_or(2),
            duration,
        };
        let (track_id, time_base) = (track.id, track.time_base);
        Ok(Self { format, decoder, track_id, time_base, info, scratch: vec![], skip_until: None })
    }

    pub fn seek(&mut self, secs: f64) -> Result<()> {
        let track_id = self.track_id;
        // Going through nanoseconds would round to the neighbouring sample; use exact ticks.
        let to = match self.time_base {
            Some(tb) => {
                let ticks = secs.max(0.0) * tb.denom.get() as f64 / tb.numer.get() as f64;
                SeekTo::Timestamp { ts: Timestamp::new(ticks.round() as i64), track_id }
            }
            None => SeekTo::Time {
                time: Time::try_from_secs_f64(secs.max(0.0)).context("Invalid time")?,
                track_id: Some(track_id),
            },
        };
        let to = self
            .format
            .seek(SeekMode::Accurate, to)
            .map_err(|e| anyhow!("Can't seek ({e})"))?;
        self.decoder.reset();
        // An accurate seek lands on the packet before the target; drop the frames in between.
        self.skip_until = Some(to.required_ts);
        Ok(())
    }

    /// Next chunk as interleaved stereo, with its start time. `None` at the end.
    pub fn next(&mut self, out: &mut Vec<f64>) -> Result<Option<f64>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(None),
                Err(SymError::ResetRequired) => return Ok(None),
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(anyhow!("{e}")),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => continue,
                Err(e) => return Err(anyhow!("{e}")),
            };
            if decoded.frames() == 0 {
                continue;
            }
            let (rate, ch) = (decoded.spec().rate(), decoded.spec().channels().count());
            self.info.rate = rate;
            decoded.copy_to_vec_interleaved(&mut self.scratch);
            let secs = |ts: Timestamp| {
                self.time_base.and_then(|tb| tb.calc_time(ts)).map(|t| t.as_secs_f64()).unwrap_or(0.0)
            };
            let mut start = secs(packet.pts);
            let mut skip = 0;
            if let Some(want) = self.skip_until {
                let frames = ((secs(want) - start) * rate as f64).round().max(0.0) as usize;
                if frames >= self.scratch.len() / ch {
                    continue;
                }
                skip = frames;
                start += frames as f64 / rate as f64;
                self.skip_until = None;
            }
            to_stereo(&self.scratch[skip * ch..], ch, out);
            return Ok(Some(start));
        }
    }
}

pub fn ext_of(p: &Path) -> &str {
    p.extension().and_then(|e| e.to_str()).unwrap_or("")
}

/// Mono is duplicated; surround is folded down with ITU-R BS.775 weights and normalised.
fn to_stereo(input: &[f64], ch: usize, out: &mut Vec<f64>) {
    out.clear();
    match ch {
        1 => out.extend(input.iter().flat_map(|s| [*s, *s])),
        2 => out.extend_from_slice(input),
        _ => {
            const M: f64 = std::f64::consts::FRAC_1_SQRT_2;
            let (c, sl, sr) = match ch {
                3 => (Some(2), None, None),
                4 => (None, Some(2), Some(3)),
                5 => (Some(2), Some(3), Some(4)),
                _ => (Some(2), Some(4), Some(5)),
            };
            let norm = 1.0 / (1.0 + c.map_or(0.0, |_| M) + sl.map_or(0.0, |_| M));
            for f in input.chunks_exact(ch) {
                let get = |i: Option<usize>| i.map_or(0.0, |i| f[i] * M);
                out.push((f[0] + get(c) + get(sl)) * norm);
                out.push((f[1] + get(c) + get(sr)) * norm);
            }
        }
    }
}

/// Peak envelope of a whole file, for the waveform seek bar.
pub fn waveform(path: &Path, buckets: usize) -> Result<Vec<f32>> {
    let mut d = Decoder::open(&Input::File(path.into()), Default::default())?;
    let total = d.info.duration.context("Unknown length")?;
    let mut peaks = vec![0f32; buckets];
    let mut buf = vec![];
    while let Some(t) = d.next(&mut buf)? {
        let rate = d.info.rate as f64;
        for (i, f) in buf.chunks_exact(2).enumerate() {
            let b = ((t + i as f64 / rate) / total * buckets as f64) as usize;
            let p = &mut peaks[b.min(buckets - 1)];
            *p = p.max(f[0].abs().max(f[1].abs()) as f32);
        }
    }
    let max = peaks.iter().cloned().fold(1e-6, f32::max);
    peaks.iter_mut().for_each(|p| *p /= max);
    Ok(peaks)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn write_wav(path: &Path, rate: u32, bits: u16, samples: &[i32]) {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|s| s.to_le_bytes()[..bits as usize / 8].to_vec())
            .collect();
        let align = 2 * bits / 8;
        let mut w = Vec::new();
        w.extend(b"RIFF");
        w.extend((36 + data.len() as u32).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(2u16.to_le_bytes());
        w.extend(rate.to_le_bytes());
        w.extend((rate * align as u32).to_le_bytes());
        w.extend(align.to_le_bytes());
        w.extend(bits.to_le_bytes());
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        std::fs::write(path, w).unwrap();
    }

    #[test]
    fn decoding_and_seeking_are_sample_exact() {
        for bits in [16u16, 24] {
            let half = 1i64 << (bits - 1);
            let src: Vec<i32> = (0..96_000i64 * 2)
                .map(|i| ((i * 48_271) % (2 * half) - half) as i32)
                .collect();
            let path = std::env::temp_dir().join(format!("slipcurrent-test-{bits}-{}.wav", std::process::id()));
            write_wav(&path, 96_000, bits, &src);
            let mut d = Decoder::open(&Input::File(path.clone()), Default::default()).unwrap();
            assert_eq!((d.info.rate, d.info.bits), (96_000, Some(bits as u32)));
            for start in [0usize, 12_345, 50_000] {
                d.seek(start as f64 / 96_000.0).unwrap();
                let (mut got, mut buf) = (vec![], vec![]);
                while d.next(&mut buf).unwrap().is_some() {
                    got.extend(buf.iter().map(|x| (x * half as f64) as i32));
                }
                let want = &src[start * 2..];
                let bad = got.iter().zip(want).position(|(a, b)| a != b);
                assert!(bad.is_none() && got.len() == want.len(), "{bits}-bit, seek to {start}: {} vs {} samples, first difference {bad:?} {:?} {:?}", got.len(), want.len(), &got[..6], &want[..6]);
            }
            std::fs::remove_file(path).ok();
        }
    }
}
