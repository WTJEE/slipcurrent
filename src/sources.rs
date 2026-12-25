//! Online catalogues: the Internet Archive's live music collection, and the
//! user's own Subsonic-compatible server (Navidrome, Gonic, Airsonic...).

use crate::model::*;
use crate::net;
use anyhow::{Context, Result, bail};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteAlbum {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub year: Option<u32>,
    pub cover: Option<String>,
    pub from: Origin,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    Archive,
    Server,
}

fn s(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Array(a) => a.first().and_then(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn year(v: &Value) -> Option<u32> {
    s(v)?.get(..4)?.parse().ok()
}

pub fn archive_url(item: &str, file: &str) -> String {
    let file: Vec<_> = file.split('/').map(net::enc).collect();
    format!("https://archive.org/download/{}/{}", net::enc(item), file.join("/"))
}

/// Concerts whose bands allow taping and free, non-commercial sharing.
/// Items in `stream_only` may not be downloaded, so they are left out altogether.
pub fn archive_search(query: &str) -> Result<Vec<RemoteAlbum>> {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !["AND", "OR", "NOT", "TO"].contains(w))
        .map(|w| format!("(title:{w} OR creator:{w})"))
        .collect();
    let mut q = "collection:etree AND format:Flac AND NOT collection:stream_only".to_string();
    for w in words {
        q += &format!(" AND {w}");
    }
    let url = format!(
        "https://archive.org/advancedsearch.php?q={}&fl[]=identifier&fl[]=title&fl[]=creator&fl[]=date&sort[]={}&rows=48&output=json",
        net::enc(&q),
        net::enc("downloads desc"),
    );
    let v = net::json(&url)?;
    let docs = v["response"]["docs"].as_array().context("The catalogue sent an invalid response")?;
    Ok(docs
        .iter()
        .filter_map(|d| {
            let id = s(&d["identifier"])?;
            Some(RemoteAlbum {
                cover: Some(format!("https://archive.org/services/img/{}", net::enc(&id))),
                title: concert_title(&s(&d["title"]).unwrap_or_else(|| id.clone()), &s(&d["creator"]).unwrap_or_default()),
                artist: s(&d["creator"]).unwrap_or_default(),
                year: year(&d["date"]),
                from: Origin::Archive,
                id,
            })
        })
        .collect())
}

/// "Band Live at Venue on 2008-06-14" becomes "Venue, 2008-06-14": the band is shown separately.
fn concert_title(title: &str, band: &str) -> String {
    let rest = title.strip_prefix(band).unwrap_or(title).trim_start();
    let rest = rest.strip_prefix("Live at ").or(rest.strip_prefix("live at ")).unwrap_or(title);
    match rest.rsplit_once(" on ") {
        Some((venue, date)) if date.starts_with(|c: char| c.is_ascii_digit()) => format!("{venue}, {date}"),
        _ => rest.to_string(),
    }
}

pub fn archive_album(a: &RemoteAlbum) -> Result<Vec<Track>> {
    let v = net::json(&format!("https://archive.org/metadata/{}", net::enc(&a.id)))?;
    parse_archive(&v, a)
}

fn parse_archive(v: &Value, a: &RemoteAlbum) -> Result<Vec<Track>> {
    let files = v["files"].as_array().context("Recording not found")?;
    let secs = |f: &Value| -> f64 {
        s(&f["length"])
            .and_then(|l| l.split(':').try_fold(0.0, |acc, p| p.parse::<f64>().ok().map(|p| acc * 60.0 + p)))
            .unwrap_or(0.0)
    };
    let mut out: Vec<Track> = files
        .iter()
        .filter(|f| s(&f["format"]).is_some_and(|x| x.to_lowercase().contains("flac") && !x.contains("Print")))
        .filter_map(|f| {
            let name = s(&f["name"]).filter(|n| n.to_lowercase().ends_with(".flac"))?;
            let bits = s(&f["format"]).filter(|x| x.starts_with("24")).map(|_| 24);
            Some(Track {
                id: format!("ia:{}/{name}", a.id),
                title: s(&f["title"]).unwrap_or_else(|| name.trim_end_matches(".flac").rsplit('/').next().unwrap_or(&name).into()),
                artist: s(&f["creator"]).or(s(&f["artist"])).unwrap_or_else(|| a.artist.clone()),
                album: a.title.clone(),
                album_artist: a.artist.clone(),
                no: s(&f["track"]).and_then(|t| t.split('/').next()?.parse().ok()).unwrap_or(0),
                disc: 1,
                year: a.year,
                secs: secs(f),
                ext: "flac".into(),
                rate: 0,
                bits,
                kbps: None,
                source: Source::Archive { item: a.id.clone(), file: name, md5: s(&f["md5"]) },
                cover: a.cover.clone(),
                gain_db: None,
                peak: None,
                added: 0,
            })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    // Track numbers are often missing or restart per disc; file order is the running order.
    for (i, t) in out.iter_mut().enumerate() {
        t.no = i as u32 + 1;
    }
    if out.is_empty() {
        bail!("This recording has no FLAC files");
    }
    Ok(out)
}

const AUDIUS: &str = "https://api.audius.co/v1/tracks";

pub const GENRES: [(&str, &str); 8] = [
    ("All", ""),
    ("Electronic", "Electronic"),
    ("Hip-hop", "Hip-Hop/Rap"),
    ("House", "House"),
    ("Techno", "Techno"),
    ("Pop", "Pop"),
    ("Rock", "Rock"),
    ("Lo-fi", "Lo-Fi"),
];

pub fn audius_url(id: &str) -> String {
    format!("{AUDIUS}/{}/stream?app_name=Slipcurrent", net::enc(id))
}

/// What people are listening to this week on Audius, an open platform run for independent artists.
pub fn audius_popular(genre: &str) -> Result<Vec<Track>> {
    let g = if genre.is_empty() { String::new() } else { format!("&genre={}", net::enc(genre)) };
    Ok(parse_audius(&net::json(&format!("{AUDIUS}/trending?app_name=Slipcurrent&time=week&limit=60{g}"))?))
}

pub fn audius_search(q: &str) -> Result<Vec<Track>> {
    Ok(parse_audius(&net::json(&format!("{AUDIUS}/search?app_name=Slipcurrent&limit=30&query={}", net::enc(q)))?))
}

fn parse_audius(v: &Value) -> Vec<Track> {
    let yes = |v: &Value| v.as_bool() == Some(true);
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        // Only full, public tracks: no previews of paid ones.
        .filter(|t| yes(&t["is_streamable"]) && yes(&t["access"]["stream"]) && !yes(&t["is_stream_gated"]) && !yes(&t["is_unlisted"]))
        .filter_map(|t| {
            let id = s(&t["id"])?;
            let artist = s(&t["user"]["name"])?;
            Some(Track {
                id: format!("au:{id}"),
                title: s(&t["title"])?,
                album: s(&t["album_backlink"]["playlist_name"]).unwrap_or_else(|| s(&t["genre"]).unwrap_or_default()),
                album_artist: artist.clone(),
                artist,
                no: 0,
                disc: 1,
                year: year(&t["release_date"]),
                secs: t["duration"].as_f64().unwrap_or(0.0),
                ext: "mp3".into(),
                rate: 0,
                bits: None,
                kbps: Some(320),
                cover: s(&t["artwork"]["480x480"]).filter(|u| u.starts_with("https://")),
                source: Source::Audius { downloadable: yes(&t["is_downloadable"]) && yes(&t["access"]["download"]) && !yes(&t["is_download_gated"]), id },
                gain_db: None,
                peak: None,
                added: 0,
            })
        })
        .collect()
}

impl ServerLogin {
    /// Subsonic token auth: the password itself is never sent.
    pub fn url(&self, method: &str, params: &[(&str, &str)]) -> String {
        let salt = format!("{:x}", md5::compute(format!("{}{:?}", now(), std::time::Instant::now())));
        let token = format!("{:x}", md5::compute(format!("{}{salt}", self.password)));
        let mut u = format!(
            "{}/rest/{method}.view?u={}&t={token}&s={salt}&v=1.16.1&c=Slipcurrent&f=json",
            self.url.trim_end_matches('/'),
            net::enc(&self.user),
        );
        for (k, v) in params {
            u += &format!("&{k}={}", net::enc(v));
        }
        u
    }

    fn call(&self, method: &str, params: &[(&str, &str)]) -> Result<Value> {
        let mut v = net::json(&self.url(method, params))?;
        let r = v["subsonic-response"].take();
        match r["status"].as_str() {
            Some("ok") => Ok(r),
            Some(_) => bail!("{}", s(&r["error"]["message"]).unwrap_or_else(|| "The server rejected the request".into())),
            None => bail!("There's no Subsonic server at this address"),
        }
    }

    pub fn ping(&self) -> Result<()> {
        self.call("ping", &[]).map(|_| ())
    }

    pub fn search(&self, q: &str) -> Result<(Vec<RemoteAlbum>, Vec<Track>)> {
        let r = self.call("search3", &[("query", q), ("albumCount", "24"), ("songCount", "40"), ("artistCount", "0")])?;
        let r = &r["searchResult3"];
        Ok((self.albums(&r["album"]), self.songs(&r["song"])))
    }

    pub fn newest(&self) -> Result<Vec<RemoteAlbum>> {
        let r = self.call("getAlbumList2", &[("type", "newest"), ("size", "48")])?;
        Ok(self.albums(&r["albumList2"]["album"]))
    }

    pub fn album(&self, id: &str) -> Result<Vec<Track>> {
        let r = self.call("getAlbum", &[("id", id)])?;
        Ok(self.songs(&r["album"]["song"]))
    }

    fn albums(&self, v: &Value) -> Vec<RemoteAlbum> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(RemoteAlbum {
                    id: s(&a["id"])?,
                    title: s(&a["name"]).or(s(&a["title"]))?,
                    artist: s(&a["artist"]).unwrap_or_default(),
                    year: year(&a["year"]),
                    // Stored without credentials; signed when fetched.
                    cover: s(&a["coverArt"]).map(|c| format!("server-cover:{c}")),
                    from: Origin::Server,
                })
            })
            .collect()
    }

    fn songs(&self, v: &Value) -> Vec<Track> {
        let num = |v: &Value| v.as_u64().map(|n| n as u32);
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let id = s(&t["id"])?;
                let ext = s(&t["suffix"]).unwrap_or_else(|| "flac".into()).to_lowercase();
                let lossless = ["flac", "wav", "alac", "aiff"].contains(&ext.as_str());
                let artist = s(&t["artist"]).unwrap_or_default();
                Some(Track {
                    id: format!("ss:{id}"),
                    title: s(&t["title"])?,
                    album: s(&t["album"]).unwrap_or_default(),
                    album_artist: s(&t["displayAlbumArtist"]).unwrap_or_else(|| artist.clone()),
                    artist,
                    no: num(&t["track"]).unwrap_or(0),
                    disc: num(&t["discNumber"]).unwrap_or(1),
                    year: num(&t["year"]),
                    secs: t["duration"].as_f64().unwrap_or(0.0),
                    rate: num(&t["samplingRate"]).unwrap_or(0),
                    bits: num(&t["bitDepth"]).filter(|b| *b > 0 && lossless),
                    kbps: num(&t["bitRate"]),
                    ext,
                    source: Source::Server { id },
                    cover: s(&t["coverArt"]).map(|c| format!("server-cover:{c}")),
                    gain_db: t["replayGain"]["trackGain"].as_f64(),
                    peak: t["replayGain"]["trackPeak"].as_f64(),
                    added: 0,
                })
            })
            .collect()
    }
}

/// Fetches remote cover art into the local cover cache.
pub fn fetch_cover(cover: &str, server: Option<&ServerLogin>) -> Option<String> {
    if let Some(url) = cover.strip_prefix(crate::spotify::COVER) {
        return crate::library::store_cover_in("spotify", &net::bytes(url, 8 << 20).ok()?);
    }
    let url = match cover.strip_prefix("server-cover:") {
        Some(id) => server?.url("getCoverArt", &[("id", id), ("size", "640")]),
        None if cover.starts_with("https://") => cover.to_string(),
        None => return None,
    };
    let data = net::bytes(&url, 24 << 20).ok()?;
    if url.starts_with("https://archive.org/") && is_waveform(&data) {
        return None;
    }
    crate::library::store_cover(&data)
}

/// The Internet Archive shows a white waveform on black when a recording has no picture.
fn is_waveform(data: &[u8]) -> bool {
    let Ok(img) = image::load_from_memory(data) else { return false };
    let img = img.thumbnail_exact(40, 40).to_rgb8();
    let grey = img.pixels().all(|p| p.0.iter().max().unwrap() - p.0.iter().min().unwrap() < 14);
    let black = |y: u32| (0..40).all(|x| img.get_pixel(x, y).0[1] < 14);
    grey && [0, 1, 2, 37, 38, 39].into_iter().all(black)
}

const KEYRING: &str = "Slipcurrent";

pub fn save_password(login: &ServerLogin) -> Result<()> {
    Ok(keyring::Entry::new(KEYRING, &login.user)?.set_password(&login.password)?)
}

pub fn load_password(login: &mut ServerLogin) {
    if let Ok(p) = keyring::Entry::new(KEYRING, &login.user).and_then(|e| e.get_password()) {
        login.password = p;
    }
}

pub fn forget_password(login: &ServerLogin) {
    if let Ok(e) = keyring::Entry::new(KEYRING, &login.user) {
        e.delete_credential().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_pictures_are_not_artwork() {
        let png = |f: fn(u32, u32) -> [u8; 3]| {
            let mut out = std::io::Cursor::new(vec![]);
            image::RgbImage::from_fn(180, 180, |x, y| image::Rgb(f(x, y))).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        assert!(is_waveform(&png(|x, y| if y.abs_diff(90) < x % 40 { [255; 3] } else { [0; 3] })));
        assert!(!is_waveform(&png(|x, _| [x as u8, 60, 20])));
        assert!(!is_waveform(&png(|_, _| [240; 3])));
    }

    #[test]
    fn concert_titles_lead_with_the_venue() {
        assert_eq!(concert_title("Some Band Live at Big Hall on 2008-06-14", "Some Band"), "Big Hall, 2008-06-14");
        assert_eq!(concert_title("Studio Session", "Some Band"), "Studio Session");
    }

    #[test]
    fn archive_metadata() {
        let v: Value = serde_json::from_str(
            r#"{"files":[
              {"name":"d1t02.flac","format":"Flac","title":"B","length":"3:05","md5":"aa"},
              {"name":"d1t01.flac","format":"24bit Flac","title":"A","length":"61.5"},
              {"name":"x.ffp","format":"Flac FingerPrint"},{"name":"a.mp3","format":"VBR MP3"}]}"#,
        )
        .unwrap();
        let a = RemoteAlbum { id: "it em".into(), title: "T".into(), artist: "X".into(), year: None, cover: None, from: Origin::Archive };
        let t = parse_archive(&v, &a).unwrap();
        let got: Vec<_> = t.iter().map(|t| (t.no, t.title.as_str(), t.secs, t.bits)).collect();
        assert_eq!(got, [(1, "A", 61.5, Some(24)), (2, "B", 185.0, None)]);
        assert_eq!(t[0].url(None).unwrap(), "https://archive.org/download/it%20em/d1t01%2Eflac");
    }

    #[test]
    fn cached_name_ignores_rotating_credentials() {
        let l = ServerLogin { url: "http://h/".into(), user: "u".into(), password: "secret".into() };
        let (a, b) = (l.url("download", &[("id", "1")]), l.url("download", &[("id", "1")]));
        assert!(!a.contains("secret") && a != b);
        assert_eq!(net::cached_path(&a, "flac"), net::cached_path(&b, "flac"));
        assert_ne!(net::cached_path(&a, "flac"), net::cached_path(&l.url("download", &[("id", "2")]), "flac"));
    }

    #[test]
    fn audius_keeps_only_playable_tracks_and_respects_download_choice() {
        let v: Value = serde_json::from_str(
            r#"{"data":[
              {"id":"a","title":"T","user":{"name":"N"},"duration":10,"is_streamable":true,"access":{"stream":true,"download":true},"is_downloadable":false},
              {"id":"b","title":"U","user":{"name":"N"},"duration":10,"is_streamable":true,"access":{"stream":true,"download":true},"is_downloadable":true},
              {"id":"c","title":"V","user":{"name":"N"},"is_streamable":true,"is_stream_gated":true,"access":{"stream":false}}]}"#,
        )
        .unwrap();
        let got: Vec<_> = parse_audius(&v).iter().map(|t| (t.title.clone(), t.can_download(), t.quality())).collect();
        assert_eq!(got, [("T".into(), false, "MP3 320".into()), ("U".into(), true, "MP3 320".to_string())]);
    }

    /// Talks to the real catalogue: cargo test -- --ignored
    #[test]
    #[ignore]
    fn live_archive_stream() {
        let found = archive_search("jack johnson bonnaroo").unwrap();
        let tracks = archive_album(&found[0]).unwrap();
        let t = tracks.iter().filter(|t| t.secs > 10.0).min_by(|a, b| a.secs.total_cmp(&b.secs)).unwrap();
        println!("{} / {} / {}", found[0].title, t.title, t.secs);
        let r = t.request(1, 5.0, None).unwrap();
        let mut d = crate::audio::decode::Decoder::open(&r.input, Default::default()).unwrap();
        println!("{:?}", d.info);
        d.seek(5.0).unwrap();
        let mut buf = vec![];
        let at = d.next(&mut buf).unwrap().unwrap();
        assert!((at - 5.0).abs() < 0.001 && !buf.is_empty());
        let Source::Archive { md5, .. } = &t.source else { panic!() };
        let dest = std::env::temp_dir().join(format!("slipcurrent-dl-{}.flac", std::process::id()));
        net::download(&t.url(None).unwrap(), &dest, md5.as_deref(), &Default::default(), |_, _| {}).unwrap();
        crate::library::write_tags(&dest, t).unwrap();
        let back = crate::library::read_track(&dest);
        println!("downloaded: {} {} {}", back.title, back.quality(), back.secs);
        assert!((back.secs - t.secs).abs() < 1.0);
        std::fs::remove_file(dest).ok();
    }
}
