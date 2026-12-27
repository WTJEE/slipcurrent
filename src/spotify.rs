//! Spotify through its official Web API. Sign-in is Authorization Code with PKCE,
//! so only a Client ID is needed. Songs are played by Spotify's own background
//! player (see `soloist`); here they are only chosen.
//! Nothing Spotify returns is written to the saved state.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use crossbeam_channel::Receiver;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::net::enc;

/// The address to register in the Spotify dashboard. The port may differ at run time.
pub const REDIRECT: &str = "http://127.0.0.1:8898/callback";
const PORT: u16 = 8898;
/// A Client ID put in while compiling, so that the people this build is for don't have to bring one.
pub const BUILT_IN: Option<&str> = match option_env!("SLIPCURRENT_SPOTIFY_ID") {
    // An empty setting on the build server means none.
    Some(id) if !id.is_empty() => Some(id),
    _ => None,
};
const SCOPES: &str = "playlist-read-private playlist-read-collaborative user-library-read user-library-modify user-read-playback-state user-modify-playback-state";
const KEYRING: &str = "Slipcurrent Spotify";
/// Marks cover art that belongs to Spotify and may only be kept for the session.
pub const COVER: &str = "spotify-cover:";

/// Set while compiling to try the app against a local stand-in for Spotify.
pub const MOCK: Option<&str> = option_env!("SLIPCURRENT_SPOTIFY_MOCK");

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// The background player isn't in the account's list of devices.
    NoDevice,
    /// The sign-in has expired or was withdrawn.
    SignedOut,
    Cancelled,
    Other(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Fault::NoDevice => "Spotify doesn't see Slipcurrent's player yet. Try again in a moment.",
            Fault::SignedOut => "Your Spotify sign-in has expired. Connect again.",
            Fault::Cancelled => "Cancelled",
            Fault::Other(s) => s,
        })
    }
}

type Res<T> = Result<T, Fault>;

fn other<T>(s: impl Into<String>) -> Res<T> {
    Err(Fault::Other(s.into()))
}

/// An artist as songs and albums name them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Who {
    pub name: String,
    /// Empty if Spotify didn't tell.
    pub uri: String,
}

/// The names in one line.
pub fn names(who: &[Who]) -> String {
    who.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub uri: String,
    /// Page of the song on Spotify.
    pub url: String,
    pub title: String,
    pub artist: String,
    pub by: Vec<Who>,
    pub album: String,
    /// Empty if Spotify didn't tell.
    pub album_uri: String,
    pub cover: Option<String>,
    pub secs: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// Empty for the user's liked songs.
    pub id: String,
    pub uri: String,
    pub url: String,
    pub title: String,
    pub owner: String,
    /// Whose album this is.
    pub by: Vec<Who>,
    pub year: String,
    /// Album, single, EP or compilation.
    pub sort: &'static str,
    pub cover: Option<String>,
    pub total: u32,
}

/// What a search came up with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub songs: Vec<Song>,
    pub artists: Vec<List>,
    pub albums: Vec<List>,
    /// Whether there is more of each: songs, artists, albums.
    pub more: [bool; 3],
}

/// What the account has saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub name: String,
    pub lists: Vec<List>,
    pub albums: Vec<List>,
    /// Everyone on the saved albums and the newest liked songs.
    pub artists: Vec<List>,
    pub liked: u32,
}

impl List {
    pub fn is_artist(&self) -> bool {
        self.uri.starts_with("spotify:artist:")
    }

    pub fn is_album(&self) -> bool {
        self.uri.starts_with("spotify:album:")
    }

    pub fn liked() -> Self {
        Self { url: "https://open.spotify.com/collection/tracks".into(), title: "Liked songs".into(), ..Default::default() }
    }

    /// The page of an artist or album, as far as its name and address tell. Spotify fills in the rest.
    fn of(uri: &str, title: &str) -> Option<Self> {
        let (kind, id) = uri.strip_prefix("spotify:")?.split_once(':')?;
        (matches!(kind, "artist" | "album") && !id.is_empty()).then(|| Self {
            id: id.into(),
            uri: uri.into(),
            url: format!("https://open.spotify.com/{kind}/{}", enc(id)),
            title: title.into(),
            ..Default::default()
        })
    }

    pub fn artist(w: &Who) -> Option<Self> {
        Self::of(&w.uri, &w.name).filter(Self::is_artist)
    }

    pub fn album_of(s: &Song) -> Option<Self> {
        Some(Self { cover: s.cover.clone(), ..Self::of(&s.album_uri, &s.album).filter(Self::is_album)? })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub songs: Vec<Song>,
    pub total: u32,
    pub next: Option<u32>,
    /// More about the list itself, if the answer had it.
    pub about: Option<List>,
}

/// What to start: `uris`, or `context` at the song `at`.
#[derive(Clone, Debug, PartialEq)]
pub struct Play {
    pub context: Option<String>,
    pub uris: Vec<String>,
    pub at: Option<String>,
    /// Where in the first song to begin, in seconds.
    pub position: f64,
}

pub enum Event {
    /// Show this page in the browser.
    Open(String),
    SignIn(Res<Arc<Client>>),
    Home(Res<Library>),
    Songs(String, u32, Res<Page>),
    /// Results of a search, or more of one sort: 0 songs, 1 artists, 2 albums.
    Found(String, Option<usize>, Res<Found>),
    /// An artist with their picture.
    About(String, Res<List>),
    /// An artist's albums (0) or singles (1) from this place on, and where the next part begins.
    Releases(String, usize, u32, Res<(Vec<List>, Option<u32>)>),
    Liked(String, Res<bool>),
    /// The answer to liking a song or taking that back.
    Saved(String, Res<bool>),
    /// Details of a song the player only named.
    Details(Song),
    /// Starting a song didn't work.
    Failed(Fault),
    /// From the player with this number.
    Player(u32, crate::soloist::Event),
}

struct Token {
    access: String,
    until: Instant,
    refresh: String,
}

pub struct Client {
    id: String,
    accounts: String,
    api: String,
    agent: ureq::Agent,
    token: Mutex<Token>,
    /// No requests before this moment: Spotify asked for a break.
    blocked: Mutex<Option<Instant>>,
    /// Spotify's ID for our player, looked up once.
    device: Mutex<Option<String>>,
    keep: bool,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(concat!("Slipcurrent/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn hosts() -> (String, String) {
    match MOCK {
        Some(m) => (m.into(), format!("{m}/v1")),
        None => ("https://accounts.spotify.com".into(), "https://api.spotify.com/v1".into()),
    }
}

fn random() -> String {
    let mut b = [0u8; 48];
    getrandom::fill(&mut b).expect("system random numbers");
    B64.encode(b)
}

fn challenge(verifier: &str) -> String {
    B64.encode(Sha256::digest(verifier.as_bytes()))
}

fn stored(id: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(KEYRING, id).ok()
}

/// Picks `code` out of the request line Spotify's redirect produces.
/// `None` means the request is not that redirect.
fn callback(line: &str, state: &str) -> Option<Res<String>> {
    let query = line.strip_prefix("GET /callback?")?.split(' ').next()?;
    let get = |k: &str| {
        query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(|v| percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned())
    };
    if get("state").as_deref() != Some(state) {
        return None;
    }
    Some(match (get("code"), get("error")) {
        (Some(c), _) => Ok(c),
        (_, Some(e)) if e == "access_denied" => other("You declined access on the Spotify page"),
        (_, e) => other(format!("Spotify refused the sign-in ({})", e.unwrap_or_default())),
    })
}

fn answer(mut s: TcpStream, state: &str) -> Option<Res<String>> {
    // Accepted sockets inherit the listener's non-blocking mode on Windows.
    s.set_nonblocking(false).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut line = String::new();
    BufReader::new((&s).take(8192)).read_line(&mut line).ok()?;
    let got = callback(&line, state);
    let (status, text) = match &got {
        Some(Ok(_)) => ("200 OK", "Spotify is connected. You can go back to Slipcurrent."),
        Some(Err(_)) => ("200 OK", "Spotify wasn't connected. Go back to Slipcurrent to try again."),
        None => ("404 Not Found", "Nothing here."),
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Slipcurrent</title><body style=\"margin:0;height:100vh;display:grid;place-items:center;background:#0b0b0d;color:#f2f2f2;font:18px system-ui\"><p>{text}</p>"
    );
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    got
}

/// Runs the whole sign-in. `open` has to show the address in the user's browser.
pub fn sign_in(id: &str, cancel: &AtomicBool, open: impl Fn(String)) -> Res<Client> {
    sign_in_at(hosts(), id, cancel, true, open)
}

fn sign_in_at((accounts, api): (String, String), id: &str, cancel: &AtomicBool, keep: bool, open: impl Fn(String)) -> Res<Client> {
    // With PKCE, Spotify accepts any port of a registered loopback address.
    let listener = TcpListener::bind(("127.0.0.1", PORT))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        .and_then(|l| l.set_nonblocking(true).map(|_| l))
        .map_err(|_| Fault::Other("Can't listen for the answer from Spotify".into()))?;
    let port = listener.local_addr().map_or(PORT, |a| a.port());
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let (verifier, state) = (random(), random());
    open(format!(
        "{accounts}/authorize?client_id={}&response_type=code&redirect_uri={}&state={state}&scope={}&code_challenge_method=S256&code_challenge={}",
        enc(id),
        enc(&redirect),
        enc(SCOPES),
        challenge(&verifier),
    ));
    let end = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if cancel.load(Relaxed) {
            return Err(Fault::Cancelled);
        }
        if Instant::now() > end {
            return other("Spotify didn't answer. Try connecting again.");
        }
        match listener.accept() {
            Ok((s, _)) => {
                if let Some(r) = answer(s, &state) {
                    break r?;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(80)),
        }
    };
    let c = Client {
        id: id.into(),
        accounts,
        api,
        agent: agent(),
        token: Mutex::new(Token { access: String::new(), until: Instant::now(), refresh: String::new() }),
        blocked: Mutex::new(None),
        device: Mutex::new(None),
        keep,
    };
    c.fetch_token(&mut c.token.lock(), &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("client_id", id), ("code_verifier", &verifier)])?;
    Ok(c)
}

impl Client {
    /// Picks up an earlier sign-in, without asking the network.
    pub fn restore(id: &str) -> Option<Self> {
        let refresh = stored(id)?.get_password().ok()?;
        let (accounts, api) = hosts();
        Some(Self {
            id: id.into(),
            accounts,
            api,
            agent: agent(),
            token: Mutex::new(Token { access: String::new(), until: Instant::now(), refresh }),
            blocked: Mutex::new(None),
        device: Mutex::new(None),
            keep: true,
        })
    }

    pub fn forget(id: &str) {
        if let Some(e) = stored(id) {
            e.delete_credential().ok();
        }
    }

    fn fetch_token(&self, t: &mut Token, form: &[(&str, &str)]) -> Res<()> {
        let mut r = self
            .agent
            .post(format!("{}/api/token", self.accounts))
            .send_form(form.iter().copied())
            .map_err(|_| Fault::Other("Can't reach Spotify".into()))?;
        let status = r.status().as_u16();
        let v: Value = r.body_mut().read_json().unwrap_or_default();
        if status != 200 {
            return match (v["error"].as_str(), status) {
                (Some("invalid_grant"), _) => Err(Fault::SignedOut),
                (Some("invalid_client"), _) => other("Spotify doesn't know this Client ID"),
                _ => other(format!("Spotify couldn't sign you in (error {status})")),
            };
        }
        let Some(access) = v["access_token"].as_str() else { return other("Spotify sent an invalid response") };
        t.access = access.into();
        t.until = Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60));
        // A new refresh token replaces the old one, which stops working.
        if let Some(new) = v["refresh_token"].as_str()
            && new != t.refresh
        {
            t.refresh = new.into();
            if self.keep
                && let Some(e) = stored(&self.id)
                && e.set_password(new).is_err()
            {
                eprintln!("The Spotify sign-in could not be saved");
            }
        }
        Ok(())
    }

    /// The current access token; a rejected one is replaced.
    fn access(&self, rejected: Option<&str>) -> Res<String> {
        let mut t = self.token.lock();
        if t.access.is_empty() || Instant::now() >= t.until || rejected == Some(&t.access) {
            let refresh = t.refresh.clone();
            self.fetch_token(&mut t, &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &self.id)])?;
        }
        Ok(t.access.clone())
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Res<Value> {
        let url = format!("{}{path}", self.api);
        let mut rejected = None;
        for attempt in 0..4 {
            if let Some(t) = *self.blocked.lock()
                && let Some(left) = t.checked_duration_since(Instant::now())
            {
                return other(format!("Spotify's request limit is used up. Try again in {}.", wait_text(left.as_secs() + 1)));
            }
            let token = self.access(rejected.as_deref())?;
            let auth = format!("Bearer {token}");
            let sent = match (method, body) {
                ("GET", _) => self.agent.get(&url).header("Authorization", &auth).call(),
                ("DELETE", _) => self.agent.delete(&url).header("Authorization", &auth).call(),
                ("PUT", Some(b)) => self.agent.put(&url).header("Authorization", &auth).send_json(b),
                ("PUT", None) => self.agent.put(&url).header("Authorization", &auth).send_empty(),
                _ => self.agent.post(&url).header("Authorization", &auth).send_empty(),
            };
            let Ok(mut r) = sent else { return other("Can't reach Spotify") };
            let status = r.status().as_u16();
            let retry = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            let v: Value = r.body_mut().with_config().limit(16 << 20).read_json().unwrap_or_default();
            let e = &v["error"];
            let reason = e["reason"].as_str().unwrap_or_default();
            match status {
                200..=299 => return Ok(v),
                401 if rejected.is_none() => rejected = Some(token),
                401 => return Err(Fault::SignedOut),
                403 if reason == "PREMIUM_REQUIRED" => return other("Spotify only lets Premium accounts control playback"),
                403 if path.starts_with("/playlists/") => return other("Spotify shares the songs only for playlists you own or edit. You can still play this one."),
                403 if path.starts_with("/me/player") => return other("Spotify didn't allow that. Controlling playback needs Premium, and some actions aren't available for every song."),
                403 => return other("Spotify refused. The owner of the Client ID needs Premium, and your account has to be added under User Management in the Spotify dashboard."),
                404 if path.starts_with("/me/player") => return Err(Fault::NoDevice),
                404 => return other("Spotify doesn't share this list with other apps"),
                429 => {
                    let wait = Duration::from_secs(retry.unwrap_or(1));
                    if reason == "QUOTA_EXCEEDED" || attempt >= 2 || wait > Duration::from_secs(5) {
                        *self.blocked.lock() = Some(Instant::now() + wait.max(Duration::from_secs(5)));
                    } else {
                        std::thread::sleep(wait);
                    }
                }
                _ => return other(format!("Spotify returned error {status}")),
            }
        }
        other("Spotify is busy. Try again in a moment.")
    }

    /// Up to `pages` pages of fifty entries.
    fn pages(&self, path: &str, pages: usize) -> Res<Vec<Value>> {
        let mut all = vec![];
        for page in 0..pages {
            let mut v = self.call("GET", &format!("{path}?limit=50&offset={}", page * 50), None)?;
            if let Value::Array(a) = v["items"].take() {
                all.extend(a);
            }
            if v["next"].is_null() {
                break;
            }
        }
        Ok(all)
    }

    pub fn home(&self) -> Res<Library> {
        // All at once: waiting for one after the other takes four times as long.
        let (me, lists, saved, liked) = std::thread::scope(|s| {
            let me = s.spawn(|| self.call("GET", "/me", None));
            let lists = s.spawn(|| self.pages("/me/playlists", 6));
            let saved = s.spawn(|| self.pages("/me/albums", 6));
            let liked = self.call("GET", "/me/tracks?limit=50&offset=0", None);
            let lost = |_| Fault::Other("Spotify couldn't be asked".into());
            (me.join().map_err(lost), lists.join().map_err(lost), saved.join().map_err(lost), liked)
        });
        let me = me??;
        let name = text(&me["display_name"]).or(text(&me["id"])).unwrap_or_default();
        let lists = lists??.iter().filter_map(list).collect();
        // The playlists are worth showing even if one of these fails.
        let saved = saved.and_then(|r| r).unwrap_or_default();
        let liked = liked.unwrap_or_default();
        let songs = liked["items"].as_array().into_iter().flatten().map(|i| &i["track"]);
        let mut artists: Vec<List> = vec![];
        for a in saved.iter().map(|i| &i["album"]).chain(songs).filter_map(|v| v["artists"].as_array()).flatten() {
            if let Some(a) = artist(a)
                && !artists.iter().any(|x| x.uri == a.uri)
            {
                artists.push(a);
            }
        }
        artists.sort_by_cached_key(|a| crate::model::fold(&a.title));
        Ok(Library {
            name,
            lists,
            albums: saved.iter().filter_map(|i| album(&i["album"])).collect(),
            artists,
            liked: liked["total"].as_u64().unwrap_or(0) as u32,
        })
    }

    pub fn songs(&self, l: &List, offset: u32) -> Res<Page> {
        if l.is_artist() {
            return self.songs_by(l, offset);
        }
        if l.is_album() {
            // The album itself brings its first songs along.
            let (about, v) = if offset == 0 {
                let mut v = self.call("GET", &format!("/albums/{}", enc(&l.id)), None)?;
                (album(&v), v["tracks"].take())
            } else {
                (None, self.call("GET", &format!("/albums/{}/tracks?limit=50&offset={offset}", enc(&l.id)), None)?)
            };
            let l = about.as_ref().unwrap_or(l);
            let items = v["items"].as_array().map_or(&[][..], |a| a);
            // Songs of an album don't name it themselves.
            let songs = items.iter().filter_map(song).map(|s| Song { album: l.title.clone(), album_uri: l.uri.clone(), cover: l.cover.clone(), ..s }).collect();
            let next = (!v["next"].is_null() && !items.is_empty()).then_some(offset + items.len() as u32);
            return Ok(Page { songs, total: v["total"].as_u64().unwrap_or(0) as u32, next, about });
        }
        let (path, step) = if l.id.is_empty() { ("/me/tracks".to_string(), 50) } else { (format!("/playlists/{}/items", enc(&l.id)), 100) };
        let v = self.call("GET", &format!("{path}?limit={step}&offset={offset}"), None)?;
        let songs = v["items"].as_array().into_iter().flatten().filter_map(|i| song(&i["item"]).or_else(|| song(&i["track"]))).collect();
        Ok(Page { songs, total: v["total"].as_u64().unwrap_or(0) as u32, next: (!v["next"].is_null()).then_some(offset + step), about: None })
    }

    fn songs_by(&self, l: &List, offset: u32) -> Res<Page> {
        let q = format!("artist:\"{}\"", l.title.replace('"', " "));
        let theirs = |t: &&Value| t["artists"].as_array().is_some_and(|a| a.iter().any(|a| a["uri"].as_str() == Some(&l.uri)));
        let (mut songs, mut at) = (vec![], offset);
        // Namesakes can fill a whole answer, so a few more are asked for if it held little.
        for _ in 0..3 {
            let v = self.call("GET", &format!("/search?type=track&limit=10&offset={at}&q={}", enc(&q)), None)?;
            let v = &v["tracks"];
            songs.extend(v["items"].as_array().into_iter().flatten().filter(theirs).filter_map(song));
            at += 10;
            if v["next"].is_null() || at >= 100 {
                return Ok(Page { songs, total: 0, next: None, about: None });
            }
            if songs.len() >= 5 {
                break;
            }
        }
        // The total also counts namesakes, so it isn't shown.
        Ok(Page { songs, total: 0, next: Some(at), about: None })
    }

    pub fn about(&self, artist_id: &str) -> Res<List> {
        artist(&self.call("GET", &format!("/artists/{}", enc(artist_id)), None)?).ok_or(Fault::Other("Spotify doesn't know this artist".into()))
    }

    /// Albums of an artist, or their singles and EPs, newest first.
    pub fn releases(&self, artist_id: &str, singles: bool, offset: u32) -> Res<(Vec<List>, Option<u32>)> {
        let kind = if singles { "single" } else { "album,compilation" };
        let v = self.call("GET", &format!("/artists/{}/albums?include_groups={kind}&limit=10&offset={offset}", enc(artist_id)), None)?;
        let all = v["items"].as_array().into_iter().flatten().filter_map(album).collect();
        Ok((all, (!v["next"].is_null()).then_some(offset + 10)))
    }

    /// Everything that matches, or from `offset` on only songs (0), artists (1) or albums (2).
    pub fn search(&self, q: &str, only: Option<usize>, offset: u32) -> Res<Found> {
        const KINDS: [&str; 3] = ["track", "artist", "album"];
        let q: String = q.chars().take(240).collect();
        let kind = only.map_or(KINDS.join(","), |k| KINDS[k].into());
        // Ten of each is the most one request may ask for.
        let v = self.call("GET", &format!("/search?type={kind}&limit=10&offset={offset}&q={}", enc(&q)), None)?;
        let items = |k: &str| v[k]["items"].as_array().cloned().unwrap_or_default();
        Ok(Found {
            songs: items("tracks").iter().filter_map(song).collect(),
            artists: items("artists").iter().filter_map(artist).collect(),
            albums: items("albums").iter().filter_map(album).collect(),
            more: ["tracks", "artists", "albums"].map(|k| v[k]["next"].is_string()),
        })
    }

    pub fn song(&self, id: &str) -> Res<Song> {
        song(&self.call("GET", &format!("/tracks/{}", enc(id)), None)?).ok_or(Fault::Other("Spotify doesn't know this song".into()))
    }

    pub fn is_liked(&self, uri: &str) -> Res<bool> {
        Ok(self.call("GET", &format!("/me/library/contains?uris={}", enc(uri)), None)?[0].as_bool() == Some(true))
    }

    pub fn set_liked(&self, uri: &str, on: bool) -> Res<bool> {
        self.call(if on { "PUT" } else { "DELETE" }, &format!("/me/library?uris={}", enc(uri)), None)?;
        Ok(on)
    }

    fn device(&self, name: &str) -> Res<Option<String>> {
        let mut known = self.device.lock();
        if known.is_none() {
            *known = pick_device(&self.call("GET", "/me/player/devices", None)?["devices"], name);
        }
        Ok(known.clone())
    }

    /// Looks the player called `name` up, so that the first song needn't wait for it.
    pub fn find(&self, name: &str) {
        self.device(name).ok();
    }

    /// Starts music on the player called `name`, which may only just have come online.
    pub fn play(&self, p: &Play, name: &str) -> Res<()> {
        let mut body = match &p.context {
            Some(c) => json!({ "context_uri": c }),
            None => json!({ "uris": p.uris }),
        };
        if let Some(at) = &p.at {
            body["offset"] = json!({ "uri": at });
        }
        if p.position > 0.0 {
            body["position_ms"] = json!((p.position * 1000.0) as u64);
        }
        for wait in [0, 400, 800, 1500, 2500] {
            std::thread::sleep(Duration::from_millis(wait));
            let Some(d) = self.device(name)? else { continue };
            match self.call("PUT", &format!("/me/player/play?device_id={}", enc(&d)), Some(&body)) {
                Err(Fault::NoDevice) => *self.device.lock() = None,
                r => return r.map(|_| ()),
            }
        }
        Err(Fault::NoDevice)
    }
}

/// Starts what was asked for last. Clicks that were overtaken by another one are skipped.
pub fn starter(c: &Client, name: &str, asked: &Receiver<Play>, tell: impl Fn(Event)) {
    while let Ok(mut p) = asked.recv() {
        while let Ok(newer) = asked.try_recv() {
            p = newer;
        }
        if let Err(e) = c.play(&p, name)
            && asked.is_empty()
        {
            tell(Event::Failed(e));
        }
    }
}

fn wait_text(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs.div_ceil(60)),
        _ => format!("{} h", secs.div_ceil(3600)),
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// The smallest picture that is still sharp at the sizes used here.
fn picture(v: &Value) -> Option<String> {
    let all: Vec<_> = v.as_array()?.iter().filter_map(|i| Some((i["width"].as_u64().unwrap_or(640), text(&i["url"])?))).collect();
    let best = all.iter().filter(|i| i.0 >= 200).min_by_key(|i| i.0).or_else(|| all.iter().max_by_key(|i| i.0))?;
    (best.1.starts_with("https://") || MOCK.is_some()).then(|| format!("{COVER}{}", best.1))
}

fn page_url(v: &Value) -> String {
    text(&v["external_urls"]["spotify"]).filter(|u| u.starts_with("https://open.spotify.com/")).unwrap_or_else(|| "https://open.spotify.com".into())
}

fn who(v: &Value) -> Vec<Who> {
    v.as_array().into_iter().flatten().filter_map(|a| Some(Who { name: text(&a["name"])?, uri: text(&a["uri"]).unwrap_or_default() })).collect()
}

fn song(v: &Value) -> Option<Song> {
    if v["type"].as_str() != Some("track") || v["is_local"].as_bool() == Some(true) {
        return None;
    }
    let by = who(&v["artists"]);
    Some(Song {
        uri: text(&v["uri"]).filter(|u| u.starts_with("spotify:track:"))?,
        url: page_url(v),
        title: text(&v["name"])?,
        artist: names(&by),
        by,
        album: text(&v["album"]["name"]).unwrap_or_default(),
        album_uri: text(&v["album"]["uri"]).unwrap_or_default(),
        cover: picture(&v["album"]["images"]),
        secs: v["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0,
    })
}

fn list(v: &Value) -> Option<List> {
    Some(List {
        id: text(&v["id"])?,
        uri: text(&v["uri"])?,
        url: page_url(v),
        title: text(&v["name"]).unwrap_or_else(|| "Untitled playlist".into()),
        owner: text(&v["owner"]["display_name"]).unwrap_or_default(),
        cover: picture(&v["images"]),
        total: v["items"]["total"].as_u64().or(v["tracks"]["total"].as_u64()).unwrap_or(0) as u32,
        ..Default::default()
    })
}

fn album(v: &Value) -> Option<List> {
    let by = who(&v["artists"]);
    let total = v["total_tracks"].as_u64().unwrap_or(0) as u32;
    Some(List {
        id: text(&v["id"])?,
        uri: text(&v["uri"]).filter(|u| u.starts_with("spotify:album:"))?,
        url: page_url(v),
        title: text(&v["name"])?,
        owner: names(&by),
        by,
        year: v["release_date"].as_str().and_then(|d| d.get(..4)).filter(|y| *y != "0000").unwrap_or_default().into(),
        sort: match v["album_type"].as_str() {
            // Spotify files short records under singles.
            Some("single") if total > 3 => "EP",
            Some("single") => "Single",
            Some("compilation") => "Compilation",
            _ => "Album",
        },
        cover: picture(&v["images"]),
        total,
    })
}

fn artist(v: &Value) -> Option<List> {
    Some(List {
        id: text(&v["id"])?,
        uri: text(&v["uri"]).filter(|u| u.starts_with("spotify:artist:"))?,
        url: page_url(v),
        title: text(&v["name"])?,
        cover: picture(&v["images"]),
        ..Default::default()
    })
}

fn pick_device(v: &Value, name: &str) -> Option<String> {
    let ours = v.as_array()?.iter().find(|d| d["name"].as_str() == Some(name) && d["is_restricted"].as_bool() != Some(true))?;
    text(&ours["id"])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each request with the next canned response and records what was asked.
    fn server(answers: Vec<(&'static str, &'static str, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|(status, head, body)| {
                    let (mut s, _) = l.accept().unwrap();
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let (mut seen, mut len) = (String::new(), 0);
                    loop {
                        let mut line = String::new();
                        r.read_line(&mut line).unwrap();
                        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                            len = n.trim().parse().unwrap();
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                        seen += &line;
                    }
                    let mut b = vec![0; len];
                    r.read_exact(&mut b).unwrap();
                    seen += &String::from_utf8(b).unwrap();
                    write!(s, "HTTP/1.1 {status}\r\n{head}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    seen
                })
                .collect()
        });
        (url, h)
    }

    /// Answers each path once, in whatever order they are asked for.
    fn by_path(answers: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            for _ in 0..answers.len() {
                let (mut s, _) = l.accept().unwrap();
                let lines: Vec<String> = BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                let body = answers.iter().find(|a| lines[0].starts_with(&format!("GET {}", a.0))).expect(&lines[0]).1;
                write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (url, h)
    }

    fn client(url: &str, valid: bool) -> Client {
        let until = Instant::now() + Duration::from_secs(if valid { 600 } else { 0 });
        Client {
            id: "abc".into(),
            accounts: url.into(),
            api: url.into(),
            agent: agent(),
            token: Mutex::new(Token { access: "one".into(), until, refresh: "old".into() }),
            blocked: Mutex::new(None),
        device: Mutex::new(None),
            keep: false,
        }
    }

    #[test]
    fn challenge_matches_the_rfc_example() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert!((43..=128).contains(&random().len()));
        assert_ne!(random(), random());
    }

    #[test]
    fn only_our_own_redirect_is_accepted() {
        assert_eq!(callback("GET /callback?code=a%2Fb&state=s HTTP/1.1", "s"), Some(Ok("a/b".into())));
        assert_eq!(callback("GET /callback?code=a&state=x HTTP/1.1", "s"), None);
        assert_eq!(callback("GET /callback?code=a HTTP/1.1", "s"), None);
        assert_eq!(callback("GET /favicon.ico HTTP/1.1", "s"), None);
        assert!(matches!(callback("GET /callback?error=access_denied&state=s HTTP/1.1", "s"), Some(Err(_))));
    }

    #[test]
    fn whole_sign_in() {
        let (url, h) = server(vec![("200 OK", "", r#"{"access_token":"t","expires_in":3600,"refresh_token":"r"}"#)]);
        let c = sign_in_at((url.clone(), url), "my id", &AtomicBool::new(false), false, |page| {
            let get = |k: &str| page.split(['?', '&']).find_map(|p| p.strip_prefix(k)).unwrap().to_string();
            let to = percent_encoding::percent_decode_str(&get("redirect_uri=")).decode_utf8().unwrap().into_owned();
            assert!(page.contains("client_id=my%20id") && page.contains("code_challenge_method=S256"));
            let state = get("state=");
            std::thread::spawn(move || agent().get(format!("{to}?code=xyz&state={state}")).call().unwrap());
        })
        .unwrap();
        let t = c.token.lock();
        assert_eq!((t.access.as_str(), t.refresh.as_str()), ("t", "r"));
        let asked = h.join().unwrap().remove(0);
        assert!(asked.contains("grant_type=authorization_code") && asked.contains("code=xyz") && asked.contains("code_verifier="));
        assert!(!asked.to_lowercase().contains("secret"));
    }

    #[test]
    fn expired_token_is_refreshed_and_the_new_refresh_token_kept() {
        let (url, h) = server(vec![
            ("200 OK", "", r#"{"access_token":"two","expires_in":3600,"refresh_token":"new"}"#),
            ("200 OK", "", "[true]"),
        ]);
        let c = client(&url, false);
        assert_eq!(c.is_liked("spotify:track:1"), Ok(true));
        assert_eq!(c.token.lock().refresh, "new");
        assert!(h.join().unwrap()[1].contains("Bearer two"));
    }

    #[test]
    fn withdrawn_access_signs_out() {
        let (url, h) = server(vec![("401 Unauthorized", "", "{}"), ("400 Bad Request", "", r#"{"error":"invalid_grant"}"#)]);
        assert_eq!(client(&url, true).search("x", None, 0), Err(Fault::SignedOut));
        h.join().unwrap();
    }

    #[test]
    fn used_up_quota_stops_further_requests() {
        let (url, h) = server(vec![("429 Too Many Requests", "Retry-After: 7200\r\n", r#"{"error":{"status":429,"reason":"QUOTA_EXCEEDED"}}"#)]);
        let c = client(&url, true);
        assert!(c.search("x", None, 0).unwrap_err().to_string().contains("2 h"));
        h.join().unwrap();
        // The server is gone: this can only pass if nothing is sent.
        assert!(c.search("y", None, 0).unwrap_err().to_string().contains("limit"));
    }

    #[test]
    fn short_rate_limits_are_waited_out() {
        let (url, h) = server(vec![("429 Too Many Requests", "Retry-After: 0\r\n", "{}"), ("200 OK", "", r#"{"tracks":{"items":[]}}"#)]);
        assert_eq!(client(&url, true).search("x", None, 0), Ok(Found::default()));
        h.join().unwrap();
    }

    #[test]
    fn playlist_items_skip_what_cannot_be_played() {
        let (url, h) = server(vec![(
            "200 OK",
            "",
            r#"{"total":140,"next":"more","items":[
              {"item":{"type":"track","uri":"spotify:track:1","name":"A","artists":[{"name":"X"},{"name":"Y"}],"duration_ms":61000,
                "external_urls":{"spotify":"https://open.spotify.com/track/1"},
                "album":{"name":"Z","images":[{"url":"https://i/640","width":640},{"url":"https://i/300","width":300},{"url":"https://i/64","width":64}]}}},
              {"item":null},{"item":{"type":"episode","uri":"spotify:episode:1","name":"E"}},
              {"item":{"type":"track","is_local":true,"uri":"spotify:local:1","name":"L","artists":[]}}]}"#,
        )]);
        let l = List { id: "id".into(), uri: "spotify:playlist:id".into(), ..List::liked() };
        let p = client(&url, true).songs(&l, 0).unwrap();
        assert_eq!((p.total, p.next, p.songs.len()), (140, Some(100), 1));
        assert_eq!((p.songs[0].artist.as_str(), p.songs[0].secs, p.songs[0].cover.as_deref()), ("X, Y", 61.0, Some("spotify-cover:https://i/300")));
        assert!(h.join().unwrap()[0].starts_with("GET /playlists/id/items?limit=100&offset=0 "));
    }

    #[test]
    fn the_library_has_playlists_albums_artists_and_liked_songs() {
        let (url, h) = by_path(vec![
            ("/me ", r#"{"id":"u","display_name":"Me"}"#),
            ("/me/playlists?", r#"{"next":null,"items":[{"id":"p","uri":"spotify:playlist:p","name":"P","owner":{"display_name":"Me"},"items":{"total":3}}]}"#),
            ("/me/albums?", r#"{"next":null,"items":[{"album":{"id":"a","uri":"spotify:album:a","name":"A","total_tracks":9,"artists":[{"id":"1","uri":"spotify:artist:1","name":"Zed"}]}}]}"#),
            ("/me/tracks?", r#"{"total":812,"items":[{"track":{"artists":[{"id":"1","uri":"spotify:artist:1","name":"Zed"},{"id":"2","uri":"spotify:artist:2","name":"Ada"}]}}]}"#),
            ("/albums/a ", r#"{"id":"a","uri":"spotify:album:a","name":"A","album_type":"album","release_date":"2019-04","total_tracks":51,"artists":[{"id":"1","uri":"spotify:artist:1","name":"Zed"}],
                "tracks":{"total":51,"next":"x","items":[{"type":"track","uri":"spotify:track:1","name":"One","artists":[{"name":"Zed"}],"duration_ms":1000}]}}"#),
            ("/albums/a/tracks?limit=50&offset=1 ", r#"{"total":51,"next":null,"items":[{"type":"track","uri":"spotify:track:2","name":"Two","artists":[{"name":"Zed"}]}]}"#),
            ("/search?type=track&limit=10&offset=10&", r#"{"tracks":{"next":null,"items":[
                {"type":"track","uri":"spotify:track:3","name":"Three","artists":[{"name":"Guest","uri":"spotify:artist:2"},{"name":"Zed","uri":"spotify:artist:1"}]}]}}"#),
            ("/search?type=track&limit=10&offset=0&", r#"{"tracks":{"next":"x","items":[
                {"type":"track","uri":"spotify:track:1","name":"One","artists":[{"name":"Zed","uri":"spotify:artist:1"}]},
                {"type":"track","uri":"spotify:track:2","name":"Two","artists":[{"name":"Zed","uri":"spotify:artist:other"}]}]}}"#),
        ]);
        let c = client(&url, true);
        let l = c.home().unwrap();
        assert_eq!((l.name.as_str(), l.lists.len(), l.albums[0].total, l.liked), ("Me", 1, 9, 812));
        assert_eq!(l.artists.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Ada", "Zed"]);
        // Known only by its address, an album still gets its name, year and artist.
        let bare = List::of("spotify:album:a", "").unwrap();
        let a = c.songs(&bare, 0).unwrap();
        assert_eq!((a.songs[0].album.as_str(), a.songs[0].album_uri.as_str(), a.next), ("A", "spotify:album:a", Some(1)));
        let about = a.about.unwrap();
        assert_eq!((about.year.as_str(), about.sort, about.by[0].uri.as_str()), ("2019", "Album", "spotify:artist:1"));
        assert_eq!(c.songs(&about, 1).unwrap().songs[0].album, "A");
        // Songs of namesakes are left out, and the next answer makes up for them.
        let by = c.songs(&l.artists[1], 0).unwrap();
        assert_eq!((by.songs.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), by.next), (vec!["One", "Three"], None));
        h.join().unwrap();
    }

    #[test]
    fn search_finds_songs_artists_and_albums() {
        let (url, h) = server(vec![
            ("200 OK", "", r#"{"tracks":{"next":null,"items":[{"type":"track","uri":"spotify:track:1","name":"One","artists":[{"name":"Zed","uri":"spotify:artist:1"},{"name":"Ada","uri":"spotify:artist:2"}],"album":{"name":"A","uri":"spotify:album:a"}}]},
                "artists":{"next":null,"items":[{"id":"1","uri":"spotify:artist:1","name":"Zed","images":[{"url":"https://i/z","width":320}]},null]},
                "albums":{"next":"more","items":[{"id":"e","uri":"spotify:album:e","name":"E","album_type":"single","total_tracks":5,"release_date":"2021","artists":[{"name":"Zed","uri":"spotify:artist:1"}]}]}}"#),
            ("200 OK", "", r#"{"albums":{"next":null,"items":[]}}"#),
        ]);
        let c = client(&url, true);
        let f = c.search("zed & co", None, 0).unwrap();
        assert_eq!((f.songs.len(), f.artists.len(), f.albums.len(), f.more), (1, 1, 1, [false, false, true]));
        assert_eq!((f.albums[0].sort, f.albums[0].year.as_str(), f.albums[0].owner.as_str()), ("EP", "2021", "Zed"));
        assert_eq!(f.artists[0].cover.as_deref(), Some("spotify-cover:https://i/z"));
        // Every name and the album lead to their own page.
        let to: Vec<_> = f.songs[0].by.iter().filter_map(List::artist).map(|l| l.id).collect();
        assert_eq!((to, List::album_of(&f.songs[0]).unwrap().id), (vec!["1".to_string(), "2".into()], "a".into()));
        assert_eq!(List::artist(&Who { name: "Local".into(), uri: String::new() }), None);
        assert_eq!(c.search("zed & co", Some(2), 10), Ok(Found::default()));
        let asked = h.join().unwrap();
        assert!(asked[0].starts_with("GET /search?type=track,artist,album&limit=10&offset=0&q=zed%20%26%20co "), "{}", asked[0]);
        assert!(asked[1].starts_with("GET /search?type=album&limit=10&offset=10&"));
    }

    #[test]
    fn an_artist_has_a_picture_albums_and_singles() {
        let (url, h) = by_path(vec![
            ("/artists/1 ", r#"{"id":"1","uri":"spotify:artist:1","name":"Zed","images":[{"url":"https://i/z","width":320}]}"#),
            ("/artists/1/albums?include_groups=album,compilation&limit=10&offset=0 ", r#"{"next":"x","items":[{"id":"a","uri":"spotify:album:a","name":"A","album_type":"album","total_tracks":9,"artists":[]}]}"#),
            ("/artists/1/albums?include_groups=single&limit=10&offset=10 ", r#"{"next":null,"items":[{"id":"s","uri":"spotify:album:s","name":"S","album_type":"single","total_tracks":1,"artists":[]}]}"#),
        ]);
        let c = client(&url, true);
        assert_eq!(c.about("1").unwrap().cover.as_deref(), Some("spotify-cover:https://i/z"));
        let (albums, next) = c.releases("1", false, 0).unwrap();
        assert_eq!((albums[0].sort, next), ("Album", Some(10)));
        let (singles, next) = c.releases("1", true, 10).unwrap();
        assert_eq!((singles[0].sort, next), ("Single", None));
        h.join().unwrap();
    }

    #[test]
    fn plays_only_on_our_own_player() {
        let v = json!([
            {"id":"p","type":"Smartphone","name":"Phone","is_active":true},
            {"id":"c","type":"Computer","name":"Slipcurrent (DESK)"}]);
        assert_eq!(pick_device(&v, "Slipcurrent (DESK)").as_deref(), Some("c"));
        assert_eq!(pick_device(&v, "Slipcurrent (OTHER)"), None);
        assert_eq!(pick_device(&json!([]), "x"), None);
    }

    #[test]
    fn a_player_that_came_back_is_looked_up_again() {
        let list = |id| if id == 1 { r#"{"devices":[{"id":"one","name":"S"}]}"# } else { r#"{"devices":[{"id":"two","name":"S"}]}"# };
        let (url, h) = server(vec![("200 OK", "", list(1)), ("404 Not Found", "", "{}"), ("200 OK", "", list(2)), ("200 OK", "", "{}"), ("200 OK", "", "{}")]);
        let c = client(&url, true);
        let p = Play { context: Some("spotify:playlist:1".into()), uris: vec![], at: Some("spotify:track:9".into()), position: 0.0 };
        assert_eq!(c.play(&p, "S"), Ok(()));
        // Known by now, so the second start needs a single request.
        assert_eq!(c.play(&p, "S"), Ok(()));
        let asked = h.join().unwrap();
        assert!(asked[1].starts_with("PUT /me/player/play?device_id=one ") && asked[4].starts_with("PUT /me/player/play?device_id=two "));
        let body: Value = serde_json::from_str(&asked[3][asked[3].find('{').unwrap()..]).unwrap();
        assert_eq!(body, json!({ "context_uri": "spotify:playlist:1", "offset": { "uri": "spotify:track:9" } }));
    }
}
