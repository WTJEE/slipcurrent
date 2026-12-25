//! Spotify through its official Web API. Sign-in is Authorization Code with PKCE,
//! so only a Client ID is needed. Slipcurrent never receives Spotify audio: songs
//! play in the user's own Spotify app and are only controlled from here.
//! Nothing Spotify returns is written to the saved state.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use crossbeam_channel::{Receiver, RecvTimeoutError};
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
const SCOPES: &str = "playlist-read-private playlist-read-collaborative user-library-read user-library-modify user-read-playback-state user-modify-playback-state";
const KEYRING: &str = "Slipcurrent Spotify";
/// Marks cover art that belongs to Spotify and may only be kept for the session.
pub const COVER: &str = "spotify-cover:";

/// Set while compiling to try the app against a local stand-in for Spotify.
const MOCK: Option<&str> = option_env!("SLIPCURRENT_SPOTIFY_MOCK");

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// No Spotify app is running that could play.
    NoDevice,
    /// The sign-in has expired or was withdrawn.
    SignedOut,
    Cancelled,
    Other(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Fault::NoDevice => "Open the Spotify app on this computer, then try again",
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

#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    pub uri: String,
    /// Page of the song on Spotify.
    pub url: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<String>,
    pub secs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct List {
    /// Empty for the user's liked songs.
    pub id: String,
    pub uri: String,
    pub url: String,
    pub title: String,
    pub owner: String,
    pub cover: Option<String>,
    pub total: u32,
}

impl List {
    pub fn liked() -> Self {
        Self {
            id: String::new(),
            uri: String::new(),
            url: "https://open.spotify.com/collection/tracks".into(),
            title: "Liked songs".into(),
            owner: String::new(),
            cover: None,
            total: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub songs: Vec<Song>,
    pub total: u32,
    pub next: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playback {
    pub song: Option<Song>,
    pub playing: bool,
    pub position: f64,
    pub device: String,
    pub can_next: bool,
    pub can_prev: bool,
}

pub enum Cmd {
    /// Start `uris`, or `context` at the song `at`.
    Play { context: Option<String>, uris: Vec<String>, at: Option<String> },
    Resume,
    Pause,
    Next,
    Previous,
    /// Whether playback should be followed at all.
    Watch(bool),
}

pub enum Event {
    /// Show this page in the browser.
    Open(String),
    SignIn(Res<Arc<Client>>),
    Home(Res<(String, Vec<List>)>),
    Songs(String, u32, Res<Page>),
    Found(String, Res<Vec<Song>>),
    Liked(String, Res<bool>),
    Player(Option<Playback>),
    Failed(Fault),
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

    pub fn home(&self) -> Res<(String, Vec<List>)> {
        let me = self.call("GET", "/me", None)?;
        let name = text(&me["display_name"]).or(text(&me["id"])).unwrap_or_default();
        let mut lists = vec![];
        for page in 0..6 {
            let v = self.call("GET", &format!("/me/playlists?limit=50&offset={}", page * 50), None)?;
            lists.extend(v["items"].as_array().into_iter().flatten().filter_map(list));
            if v["next"].is_null() {
                break;
            }
        }
        Ok((name, lists))
    }

    pub fn songs(&self, list: &str, offset: u32) -> Res<Page> {
        let (path, step) = if list.is_empty() { ("/me/tracks".to_string(), 50) } else { (format!("/playlists/{}/items", enc(list)), 100) };
        let v = self.call("GET", &format!("{path}?limit={step}&offset={offset}"), None)?;
        let songs = v["items"].as_array().into_iter().flatten().filter_map(|i| song(&i["item"]).or_else(|| song(&i["track"]))).collect();
        Ok(Page { songs, total: v["total"].as_u64().unwrap_or(0) as u32, next: (!v["next"].is_null()).then_some(offset + step) })
    }

    pub fn search(&self, q: &str) -> Res<Vec<Song>> {
        // Ten is the most one request may ask for.
        let q: String = q.chars().take(240).collect();
        let v = self.call("GET", &format!("/search?type=track&limit=10&q={}", enc(&q)), None)?;
        Ok(v["tracks"]["items"].as_array().into_iter().flatten().filter_map(song).collect())
    }

    pub fn is_liked(&self, uri: &str) -> Res<bool> {
        Ok(self.call("GET", &format!("/me/library/contains?uris={}", enc(uri)), None)?[0].as_bool() == Some(true))
    }

    pub fn set_liked(&self, uri: &str, on: bool) -> Res<bool> {
        self.call(if on { "PUT" } else { "DELETE" }, &format!("/me/library?uris={}", enc(uri)), None)?;
        Ok(on)
    }

    fn player(&self) -> Res<Option<Playback>> {
        let v = self.call("GET", "/me/player", None)?;
        if v.is_null() {
            return Ok(None);
        }
        let no = |k: &str| v["actions"]["disallows"][k].as_bool() == Some(true);
        Ok(Some(Playback {
            song: song(&v["item"]),
            playing: v["is_playing"].as_bool() == Some(true),
            position: v["progress_ms"].as_f64().unwrap_or(0.0) / 1000.0,
            device: text(&v["device"]["name"]).unwrap_or_default(),
            can_next: !no("skipping_next"),
            can_prev: !no("skipping_prev"),
        }))
    }

    /// Where to play: this computer if its Spotify app is running, else what is active already.
    fn device(&self) -> Res<Option<String>> {
        let v = self.call("GET", "/me/player/devices", None)?;
        let here = std::env::var("COMPUTERNAME").unwrap_or_default();
        Ok(pick_device(&v["devices"], &here))
    }

    fn start(&self, body: Option<&Value>, open: &dyn Fn()) -> Res<()> {
        let mut device = self.device()?;
        if device.is_none() {
            open();
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(1500));
                device = self.device()?;
                if device.is_some() {
                    break;
                }
            }
        }
        let Some(d) = device else { return Err(Fault::NoDevice) };
        self.call("PUT", &format!("/me/player/play?device_id={}", enc(&d)), body).map(|_| ())
    }

    fn run(&self, c: Cmd, open: &dyn Fn()) -> Res<()> {
        match c {
            Cmd::Play { context, uris, at } => {
                let mut b = match context {
                    Some(c) => json!({ "context_uri": c }),
                    None => json!({ "uris": uris }),
                };
                if let Some(at) = at {
                    b["offset"] = json!({ "uri": at });
                }
                self.start(Some(&b), open)
            }
            Cmd::Resume => self.start(None, open),
            Cmd::Pause => self.call("PUT", "/me/player/pause", None).map(|_| ()),
            Cmd::Next => self.call("POST", "/me/player/next", None).map(|_| ()),
            Cmd::Previous => self.call("POST", "/me/player/previous", None).map(|_| ()),
            Cmd::Watch(_) => Ok(()),
        }
    }
}

/// Carries out commands in order and follows playback while it is being watched.
pub fn control(c: &Client, cmds: &Receiver<Cmd>, tell: impl Fn(Event)) {
    let (mut watch, mut playing) = (false, false);
    loop {
        let every = Duration::from_secs(if playing { 5 } else { 15 });
        let next = if watch { cmds.recv_timeout(every) } else { cmds.recv().map_err(|_| RecvTimeoutError::Disconnected) };
        match next {
            Ok(Cmd::Watch(on)) => watch = on,
            Ok(cmd) => {
                let r = c.run(cmd, &|| tell(Event::Open("spotify:".into())));
                if let Err(e) = r {
                    tell(Event::Failed(e));
                }
                // Spotify needs a moment before its state shows the change.
                std::thread::sleep(Duration::from_millis(400));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if watch && cmds.is_empty() {
            match c.player() {
                Ok(p) => {
                    playing = p.as_ref().is_some_and(|p| p.playing);
                    tell(Event::Player(p));
                }
                Err(Fault::SignedOut) => {
                    tell(Event::Failed(Fault::SignedOut));
                    return;
                }
                Err(_) => playing = false,
            }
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

fn song(v: &Value) -> Option<Song> {
    if v["type"].as_str() != Some("track") || v["is_local"].as_bool() == Some(true) {
        return None;
    }
    let artist = v["artists"].as_array()?.iter().filter_map(|a| a["name"].as_str()).collect::<Vec<_>>().join(", ");
    Some(Song {
        uri: text(&v["uri"]).filter(|u| u.starts_with("spotify:track:"))?,
        url: page_url(v),
        title: text(&v["name"])?,
        artist,
        album: text(&v["album"]["name"]).unwrap_or_default(),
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
    })
}

fn pick_device(v: &Value, here: &str) -> Option<String> {
    let usable: Vec<_> = v.as_array()?.iter().filter(|d| d["is_restricted"].as_bool() != Some(true) && d["id"].is_string()).collect();
    let computer = |d: &&&Value| d["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("computer"));
    let named = |d: &&&Value| d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(here));
    let best = usable.iter().find(|d| computer(d) && named(d)).or_else(|| usable.iter().find(|d| d["is_active"].as_bool() == Some(true)))?;
    text(&best["id"])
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

    fn client(url: &str, valid: bool) -> Client {
        let until = Instant::now() + Duration::from_secs(if valid { 600 } else { 0 });
        Client {
            id: "abc".into(),
            accounts: url.into(),
            api: url.into(),
            agent: agent(),
            token: Mutex::new(Token { access: "one".into(), until, refresh: "old".into() }),
            blocked: Mutex::new(None),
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
        assert_eq!(client(&url, true).search("x"), Err(Fault::SignedOut));
        h.join().unwrap();
    }

    #[test]
    fn used_up_quota_stops_further_requests() {
        let (url, h) = server(vec![("429 Too Many Requests", "Retry-After: 7200\r\n", r#"{"error":{"status":429,"reason":"QUOTA_EXCEEDED"}}"#)]);
        let c = client(&url, true);
        assert!(c.search("x").unwrap_err().to_string().contains("2 h"));
        h.join().unwrap();
        // The server is gone: this can only pass if nothing is sent.
        assert!(c.search("y").unwrap_err().to_string().contains("limit"));
    }

    #[test]
    fn short_rate_limits_are_waited_out() {
        let (url, h) = server(vec![("429 Too Many Requests", "Retry-After: 0\r\n", "{}"), ("200 OK", "", r#"{"tracks":{"items":[]}}"#)]);
        assert_eq!(client(&url, true).search("x"), Ok(vec![]));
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
        let p = client(&url, true).songs("id", 0).unwrap();
        assert_eq!((p.total, p.next, p.songs.len()), (140, Some(100), 1));
        assert_eq!((p.songs[0].artist.as_str(), p.songs[0].secs, p.songs[0].cover.as_deref()), ("X, Y", 61.0, Some("spotify-cover:https://i/300")));
        assert!(h.join().unwrap()[0].starts_with("GET /playlists/id/items?limit=100&offset=0 "));
    }

    #[test]
    fn plays_on_this_computer_first() {
        let v = json!([
            {"id":"p","type":"Smartphone","name":"Phone","is_active":true},
            {"id":"c","type":"Computer","name":"desk"},
            {"id":"r","type":"Computer","name":"DESK","is_restricted":true}]);
        assert_eq!(pick_device(&v, "DESK").as_deref(), Some("c"));
        assert_eq!(pick_device(&v, "OTHER").as_deref(), Some("p"));
        assert_eq!(pick_device(&json!([]), "DESK"), None);
    }
}
