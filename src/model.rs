use crate::audio::OutputSettings;
use crate::audio::decode::{Input, Request};
use crate::audio::dsp::DspSettings;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Local(PathBuf),
    /// Internet Archive file.
    Archive { item: String, file: String, md5: Option<String> },
    /// Audius track. Artists decide themselves whether it may be downloaded.
    Audius { id: String, downloadable: bool },
    /// Song on the user's own Subsonic-compatible server.
    Server { id: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub no: u32,
    pub disc: u32,
    pub year: Option<u32>,
    pub secs: f64,
    pub ext: String,
    pub rate: u32,
    pub bits: Option<u32>,
    pub kbps: Option<u32>,
    pub source: Source,
    /// Local image file, or a URL that has not been fetched yet.
    pub cover: Option<String>,
    pub gain_db: Option<f64>,
    pub peak: Option<f64>,
    pub added: u64,
}

impl Track {
    pub fn is_local(&self) -> bool {
        matches!(self.source, Source::Local(_))
    }

    pub fn can_download(&self) -> bool {
        !matches!(self.source, Source::Local(_) | Source::Audius { downloadable: false, .. })
    }

    /// From a source that has nothing better than MP3.
    pub fn mp3_only(&self) -> bool {
        matches!(self.source, Source::Audius { .. })
    }

    pub fn lossless(&self) -> bool {
        self.bits.is_some() || ["flac", "wav", "aiff", "aif"].contains(&self.ext.as_str())
    }

    pub fn quality(&self) -> String {
        let khz = |r: u32| {
            let k = r as f64 / 1000.0;
            if k.fract() == 0.0 { format!("{k:.0}") } else { format!("{k:.1}") }
        };
        match (self.bits, self.rate, self.kbps) {
            (Some(b), r, _) if r > 0 => format!("{} {b}/{}", self.ext.to_uppercase(), khz(r)),
            (None, _, Some(k)) if !self.lossless() => format!("{} {k}", self.ext.to_uppercase()),
            _ => self.ext.to_uppercase(),
        }
    }

    pub fn request(&self, token: u64, start: f64, server: Option<&ServerLogin>) -> anyhow::Result<Request> {
        let input = match &self.source {
            Source::Local(p) => Input::File(p.clone()),
            _ => Input::Stream { url: self.url(server)?, ext: self.ext.clone() },
        };
        Ok(Request { token, input, gain_db: self.gain_db, peak: self.peak, start, blend: 0.0 })
    }

    pub fn url(&self, server: Option<&ServerLogin>) -> anyhow::Result<String> {
        match &self.source {
            Source::Local(_) => anyhow::bail!("Local file"),
            Source::Archive { item, file, .. } => Ok(crate::sources::archive_url(item, file)),
            Source::Audius { id, .. } => Ok(crate::sources::audius_url(id)),
            Source::Server { id } => server
                .map(|s| s.url("download", &[("id", id)]))
                .ok_or_else(|| anyhow::anyhow!("Sign in to your server in Settings")),
        }
    }

    pub fn album_key(&self) -> String {
        format!("{}\u{1}{}", self.album_artist.to_lowercase(), self.album.to_lowercase())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerLogin {
    pub url: String,
    pub user: String,
    /// Lives in Windows' Credential Manager or a Mac's Keychain, never on disk.
    #[serde(skip)]
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playlist {
    pub id: u64,
    pub name: String,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// Everything about the user that must survive a restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub folders: Vec<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub liked: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub recent: Vec<Track>,
    pub plays: HashMap<String, u32>,
    pub dsp: DspSettings,
    pub output: OutputSettings,
    pub server: Option<ServerLogin>,
    /// Client ID of the user's own Spotify app. The sign-in itself lives in the Credential Manager.
    pub spotify_id: String,
    /// Spotify's background player has been set up.
    pub spotify_player: bool,
    /// Position in `soloist::QUALITY`; the first is lossless.
    pub spotify_quality: usize,
    /// Position in `soloist::LOUDNESS`; the first is off.
    pub spotify_loudness: usize,
    /// Show Audius, which only has MP3.
    pub show_mp3: bool,
    /// The whole window follows the cover, not only the full player.
    pub tinted: bool,
    /// Widths of the library and the queue, 0 for the usual ones.
    pub panels: (f32, f32),
    /// No moving background.
    pub still: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub queue: Vec<Track>,
    pub queue_pos: usize,
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Case- and diacritic-insensitive form for searching ("zolc" finds "Żółć").
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ą' | 'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'ć' | 'č' | 'ç' => 'c',
            'ę' | 'é' | 'è' | 'ê' | 'ë' | 'ě' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ł' => 'l',
            'ń' | 'ñ' | 'ň' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
            'ś' | 'š' => 's',
            'ú' | 'ù' | 'û' | 'ü' | 'ů' => 'u',
            'ź' | 'ż' | 'ž' => 'z',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folding_and_clock() {
        assert_eq!(fold("Zażółć GĘŚLĄ Jaźń"), "zazolc gesla jazn");
        assert_eq!((clock(65.9), clock(3725.0)), ("1:05".into(), "1:02:05".into()));
    }
}
