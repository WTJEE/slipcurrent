//! Local music: scanning, tags, covers, lyrics.

use crate::model::*;
use crate::paths;
use lofty::config::WriteOptions;
use lofty::prelude::*;
use lofty::tag::Tag;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const EXTENSIONS: [&str; 13] =
    ["flac", "wav", "aiff", "aif", "m4a", "mp3", "ogg", "oga", "aac", "mp4", "caf", "mka", "mp2"];

pub fn is_audio(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Scans folders, reusing what is already known about files. `known` is keyed by track id.
pub fn scan(roots: &[PathBuf], known: &[Track]) -> Vec<Track> {
    let known: HashMap<&str, &Track> = known.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut files: Vec<PathBuf> = roots
        .iter()
        .flat_map(|r| walkdir::WalkDir::new(r).follow_links(false).into_iter().flatten())
        .filter(|e| e.file_type().is_file() && is_audio(e.path()))
        .map(|e| e.into_path())
        .collect();
    files.sort();
    files.dedup();
    let mut tracks: Vec<Track> = files
        .par_iter()
        .map(|p| known.get(file_id(p).as_str()).map(|t| (*t).clone()).unwrap_or_else(|| read_track(p)))
        .collect();
    sort(&mut tracks);
    tracks
}

pub fn sort(tracks: &mut [Track]) {
    tracks.sort_by_cached_key(|t| (fold(&t.album_artist), t.year, fold(&t.album), t.disc, t.no, fold(&t.title)));
}

/// Changes when the file is edited, so retagged files are read again.
fn file_id(p: &Path) -> String {
    let stamp = std::fs::metadata(p)
        .ok()
        .map(|m| {
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            (m.len(), t.map_or(0, |t| t.as_secs()))
        })
        .unwrap_or_default();
    format!("{:x}", md5::compute(format!("{}|{}|{}", p.display(), stamp.0, stamp.1)))
}

pub fn read_track(p: &Path) -> Track {
    let text = |o: Option<&std::ffi::OsStr>| o.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut t = Track {
        id: file_id(p),
        title: text(p.file_stem()),
        artist: "Unknown artist".into(),
        album: text(p.parent().and_then(|d| d.file_name())),
        album_artist: String::new(),
        no: 0,
        disc: 1,
        year: None,
        secs: 0.0,
        ext: text(p.extension()).to_ascii_lowercase(),
        rate: 0,
        bits: None,
        kbps: None,
        source: Source::Local(p.into()),
        cover: folder_cover(p),
        gain_db: None,
        peak: None,
        added: std::fs::metadata(p)
            .and_then(|m| m.created())
            .ok()
            .and_then(|c| c.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(now, |d| d.as_secs()),
    };
    if let Ok(f) = lofty::read_from_path(p) {
        let pr = f.properties();
        t.secs = pr.duration().as_secs_f64();
        t.rate = pr.sample_rate().unwrap_or(0);
        t.kbps = pr.audio_bitrate().or(pr.overall_bitrate());
        t.bits = pr.bit_depth().map(u32::from).filter(|b| *b > 0);
        if ["mp3", "ogg", "oga", "aac", "mp2"].contains(&t.ext.as_str()) {
            t.bits = None;
        }
        for tag in f.primary_tag().into_iter().chain(f.first_tag()).take(1) {
            let set = |dst: &mut String, v: Option<std::borrow::Cow<str>>| {
                if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
                    *dst = v.trim().to_string();
                }
            };
            set(&mut t.title, tag.title());
            set(&mut t.artist, tag.artist());
            set(&mut t.album, tag.album());
            set(&mut t.album_artist, tag.get_string(ItemKey::AlbumArtist).map(Into::into));
            t.no = tag.track().unwrap_or(0);
            t.disc = tag.disk().unwrap_or(1);
            t.year = tag.date().map(|d| d.year as u32).filter(|y| *y > 0);
            let num = |k| tag.get_string(k).and_then(|s| s.trim().trim_end_matches(['d', 'B', ' ']).trim().parse().ok());
            t.gain_db = num(ItemKey::ReplayGainTrackGain);
            t.peak = num(ItemKey::ReplayGainTrackPeak);
            if let Some(c) = tag.pictures().first().and_then(|p| store_cover(p.data())) {
                t.cover = Some(c);
            }
        }
    }
    if t.album_artist.is_empty() {
        t.album_artist = t.artist.clone();
    }
    t
}

fn folder_cover(p: &Path) -> Option<String> {
    let dir = p.parent()?;
    let img = ["cover", "folder", "front", "album"]
        .iter()
        .flat_map(|n| ["jpg", "jpeg", "png", "webp"].map(|e| dir.join(format!("{n}.{e}"))))
        .find(|c| c.is_file())?;
    let key = md5::compute(img.to_string_lossy().as_bytes());
    let out = paths::cache("covers").join(format!("{key:x}.jpg"));
    if out.is_file() {
        return Some(out.to_string_lossy().into());
    }
    write_cover(&std::fs::read(img).ok()?, &out)
}

/// Saves a downsized copy of cover art, once per distinct image.
pub fn store_cover(data: &[u8]) -> Option<String> {
    store_cover_in("covers", data)
}

pub fn store_cover_in(kind: &str, data: &[u8]) -> Option<String> {
    let out = paths::cache(kind).join(format!("{:x}.jpg", md5::compute(data)));
    if out.is_file() {
        return Some(out.to_string_lossy().into());
    }
    write_cover(data, &out)
}

fn write_cover(data: &[u8], out: &Path) -> Option<String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    // Artwork can come from the network: refuse decompression bombs.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(512 << 20);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let img = if img.width().max(img.height()) > 640 {
        img.resize(640, 640, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let small = img.resize(256, 256, image::imageops::FilterType::Lanczos3);
    write_jpeg(&small, Path::new(&thumb(&out.to_string_lossy())))?;
    write_jpeg(&img, out)
}

/// Small version of a stored cover, for rows and grids.
pub fn thumb(cover: &str) -> String {
    format!("{}_s.jpg", cover.trim_end_matches(".jpg"))
}

fn write_jpeg(img: &image::DynamicImage, out: &Path) -> Option<String> {
    let mut buf = std::io::Cursor::new(vec![]);
    img.to_rgb8()
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90))
        .ok()?;
    let tmp = out.with_extension(format!("{:?}.tmp", std::thread::current().id()).replace(['(', ')'], ""));
    std::fs::write(&tmp, buf.into_inner()).ok()?;
    crate::paths::settle(&tmp, out).ok()?;
    Some(out.to_string_lossy().into())
}

/// Writes what the catalogue knows into a downloaded file, so it stays tidy in any player.
pub fn write_tags(path: &Path, t: &Track) -> anyhow::Result<()> {
    let mut f = lofty::read_from_path(path)?;
    if f.primary_tag().is_none() {
        let kind = f.primary_tag_type();
        f.insert_tag(Tag::new(kind));
    }
    let Some(tag) = f.primary_tag_mut() else { return Ok(()) };
    if tag.title().is_none_or(|s| s.trim().is_empty()) {
        tag.set_title(t.title.clone());
    }
    if tag.artist().is_none_or(|s| s.trim().is_empty()) {
        tag.set_artist(t.artist.clone());
    }
    if tag.album().is_none_or(|s| s.trim().is_empty()) {
        tag.set_album(t.album.clone());
    }
    if tag.track().is_none() && t.no > 0 {
        tag.set_track(t.no);
    }
    tag.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    /// (seconds, line); seconds is None for unsynchronised text.
    pub lines: Vec<(Option<f64>, String)>,
}

/// Lyrics the user already has: a .lrc/.txt next to the file, or the embedded tag.
pub fn lyrics(p: &Path) -> Option<Lyrics> {
    let text = ["lrc", "txt"]
        .iter()
        .find_map(|e| std::fs::read_to_string(p.with_extension(e)).ok())
        .or_else(|| {
            let f = lofty::read_from_path(p).ok()?;
            let tag = f.primary_tag().or(f.first_tag())?;
            tag.get_string(ItemKey::Lyrics).or(tag.get_string(ItemKey::UnsyncLyrics)).map(String::from)
        })?;
    let l = parse_lrc(&text);
    (!l.lines.is_empty()).then_some(l)
}

pub fn parse_lrc(text: &str) -> Lyrics {
    let mut lines = vec![];
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let (mut rest, mut times) = (raw.trim(), vec![]);
        while let Some((stamp, tail)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            match stamp.split_once(':').map(|(m, s)| (m.parse::<f64>(), s.parse::<f64>())) {
                Some((Ok(m), Ok(s))) => times.push(m * 60.0 + s),
                _ if stamp.contains(':') => {}
                _ => break,
            }
            rest = tail.trim_start();
        }
        if !times.is_empty() {
            lines.extend(times.into_iter().map(|t| (Some(t), rest.to_string())));
        } else if !raw.trim_start().starts_with('[') || !rest.is_empty() {
            lines.push((None, rest.to_string()));
        }
    }
    if lines.iter().any(|l| l.0.is_some()) {
        lines.retain(|l| l.0.is_some());
        lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    }
    Lyrics { lines }
}

#[derive(Clone, Debug)]
pub struct Album {
    pub key: String,
    pub title: String,
    pub artist: String,
    pub year: Option<u32>,
    pub cover: Option<String>,
    pub added: u64,
    /// Indices into the library.
    pub tracks: Vec<usize>,
}

pub fn albums(tracks: &[Track]) -> Vec<Album> {
    let mut out: Vec<Album> = vec![];
    let mut at: HashMap<String, usize> = HashMap::new();
    for (i, t) in tracks.iter().enumerate() {
        let key = t.album_key();
        let ix = *at.entry(key.clone()).or_insert_with(|| {
            out.push(Album {
                key,
                title: t.album.clone(),
                artist: t.album_artist.clone(),
                year: t.year,
                cover: None,
                added: 0,
                tracks: vec![],
            });
            out.len() - 1
        });
        let a = &mut out[ix];
        a.tracks.push(i);
        a.added = a.added.max(t.added);
        a.cover = a.cover.take().or_else(|| t.cover.clone());
    }
    out
}

pub fn matches(t: &Track, words: &[String]) -> bool {
    let hay = fold(&format!("{} {} {} {}", t.title, t.artist, t.album, t.album_artist));
    words.iter().all(|w| hay.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_is_sorted_and_headers_are_dropped() {
        let l = parse_lrc("[ar:Test]\n[00:12.50]druga\n[00:01.00][01:00.00]pierwsza\n");
        let got: Vec<_> = l.lines.iter().map(|(t, s)| (t.unwrap(), s.as_str())).collect();
        assert_eq!(got, [(1.0, "pierwsza"), (12.5, "druga"), (60.0, "pierwsza")]);
        assert_eq!(parse_lrc("bez czasu\ndalej").lines.len(), 2);
    }

    #[test]
    fn scan_reads_tags_back() {
        let dir = std::env::temp_dir().join(format!("slipcurrent-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.wav");
        crate::audio::decode::tests::write_wav(&f, 48_000, 24, &vec![0; 96_000]);
        let mut t = read_track(&f);
        assert_eq!((t.rate, t.bits, t.secs, t.title.as_str()), (48_000, Some(24), 1.0, "a"));
        t.title = "Tytuł".into();
        t.no = 7;
        write_tags(&f, &t).unwrap();
        let again = scan(&[dir.clone()], &[]);
        assert_eq!((again.len(), again[0].title.as_str(), again[0].no), (1, "Tytuł", 7));
        std::fs::remove_dir_all(dir).ok();
    }
}
