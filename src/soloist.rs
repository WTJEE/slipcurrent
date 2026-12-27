//! Spotify's own background player, Soloist. It has no window: Slipcurrent
//! downloads it from Spotify when the user asks for it, runs it as a child
//! process and talks to it over its local WebSocket. The sound goes from Soloist
//! straight to the sound card; Slipcurrent never sees it.

use crate::model::Repeat;
use crate::paths;
use crate::spotify::{COVER, MOCK, Song, Who, names};
use crossbeam_channel::{Receiver, RecvTimeoutError, TryRecvError};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Cursor, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};

#[cfg(windows)]
const PACKAGE: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
#[cfg(target_os = "macos")]
const PACKAGE: &str = "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz";
/// Spotify has no player for Macs with an Intel chip.
const EXISTS: bool = cfg!(any(windows, target_arch = "aarch64"));
#[cfg(windows)]
const PROGRAM: &str = "soloist.exe";
#[cfg(not(windows))]
const PROGRAM: &str = "soloist";
/// Where the user makes their own key.
pub const KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";
/// Builds stop working 90 days after they were made, so they are replaced well before that.
const MAX_AGE: Duration = Duration::from_secs(21 * 24 * 3600);
const EXPIRED: i32 = 10;
/// Soloist tells by itself what the next ten songs are. More have to be asked for.
const TOLD: usize = 10;
const ASKED: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Off,
    Downloading(u8),
    Starting,
    /// Runs, but has to be picked once in a Spotify app.
    Pairing,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Now {
    pub song: Option<Song>,
    pub playing: bool,
    pub position: f64,
    /// Soloist is the device that is playing on this account.
    pub active: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    pub lossless: bool,
    /// What Spotify reports to be delivering, such as "Lossless 24-bit".
    pub quality: String,
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl Default for Now {
    fn default() -> Self {
        Self { song: None, playing: false, position: 0.0, active: false, can_next: true, can_prev: true, can_seek: true, lossless: false, quality: String::new(), shuffle: false, repeat: Repeat::Off }
    }
}

pub enum Event {
    Stage(Stage),
    Now(Now),
    Queue(Vec<Song>),
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Resume,
    Pause,
    Next,
    Previous,
    Seek(f64),
    Volume(f64),
    Shuffle(bool),
    Repeat(Repeat),
    /// Stop and let go of the sound card.
    Release,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub device: Option<String>,
    pub exclusive: bool,
    pub volume: f64,
    /// Index into `QUALITY`.
    pub quality: usize,
    /// Index into `LOUDNESS`.
    pub loudness: usize,
}

/// Best first. The numbers are what Spotify's own settings file uses.
pub const QUALITY: [(&str, u8); 4] = [("Lossless", 5), ("Very high", 4), ("High", 3), ("Normal", 2)];
/// Evening out how loud songs are, done by Spotify's player.
pub const LOUDNESS: [(&str, &str); 4] = [("Off", "off"), ("Quiet", "quiet"), ("Normal", "normal"), ("Loud", "loud")];

/// Name shown in Spotify's list of devices.
pub fn device_name() -> String {
    static NAME: LazyLock<String> = LazyLock::new(|| {
        #[cfg(windows)]
        let name = std::env::var("COMPUTERNAME").ok();
        #[cfg(not(windows))]
        let name = Command::new("scutil").args(["--get", "ComputerName"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|n| !n.is_empty());
        format!("Slipcurrent ({})", name.as_deref().unwrap_or(if cfg!(windows) { "PC" } else { "Mac" }))
    });
    NAME.clone()
}

fn home() -> PathBuf {
    paths::data("soloist")
}

fn exe() -> PathBuf {
    home().join(PROGRAM)
}

/// Deletes the player with its key and its pairing.
pub fn forget() {
    // Waits until a running player has really ended.
    let _one = RUNNING.lock();
    std::fs::remove_dir_all(home()).ok();
    std::fs::remove_dir_all(paths::cache("spotify-player")).ok();
}

/// Only one Soloist may use the data folder at a time.
static RUNNING: LazyLock<Mutex<()>> = LazyLock::new(Default::default);

const DAMAGED: &str = "Spotify's download was damaged. Try again.";
/// More than the program will ever need.
const LIMIT: u64 = 256 << 20;

#[cfg(windows)]
fn unpack(package: &[u8]) -> Result<Vec<u8>, String> {
    let bad = |_| DAMAGED.to_string();
    let mut a = zip::ZipArchive::new(Cursor::new(package)).map_err(bad)?;
    let f = a.by_name(PROGRAM).map_err(bad)?;
    let mut out = vec![];
    f.take(LIMIT).read_to_end(&mut out).map_err(|_| DAMAGED.to_string())?;
    if out.starts_with(b"MZ") { Ok(out) } else { Err(DAMAGED.into()) }
}

#[cfg(not(windows))]
fn unpack(package: &[u8]) -> Result<Vec<u8>, String> {
    let bad = |_| DAMAGED.to_string();
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(package)).take(2 * LIMIT));
    for f in a.entries().map_err(bad)? {
        let f = f.map_err(bad)?;
        let ours = f.header().entry_type().is_file() && f.path().is_ok_and(|p| p.file_name().is_some_and(|n| n == PROGRAM));
        if ours {
            let mut out = vec![];
            f.take(LIMIT).read_to_end(&mut out).map_err(bad)?;
            // A program for one kind of chip, or for several.
            let program = out.starts_with(&[0xCF, 0xFA, 0xED, 0xFE]) || out.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE]);
            return if program { Ok(out) } else { Err(DAMAGED.into()) };
        }
    }
    Err(DAMAGED.into())
}

fn download(tell: &dyn Fn(Event)) -> Result<(), String> {
    if !EXISTS {
        return Err("Spotify's player only runs on Macs with an Apple chip. Everything else in Slipcurrent works on this one.".into());
    }
    let url = MOCK.map_or(PACKAGE.to_string(), |m| format!("{m}/soloist.zip"));
    let failed = |_| "Couldn't download Spotify's player. Check your connection.".to_string();
    let mut r = ureq::get(&url).call().map_err(failed)?;
    let total = r.body().content_length().unwrap_or(0).max(1);
    let mut body = r.body_mut().with_config().limit(128 << 20).reader();
    let (mut data, mut part, mut shown) = (vec![], vec![0; 256 << 10], 0);
    tell(Event::Stage(Stage::Downloading(0)));
    loop {
        let n = body.read(&mut part).map_err(|_| "The download was interrupted. Try again.".to_string())?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&part[..n]);
        let done = (data.len() as u64 * 100 / total).min(100) as u8;
        if done != shown {
            shown = done;
            tell(Event::Stage(Stage::Downloading(done)));
        }
    }
    let tmp = home().join("soloist.new");
    let write = || {
        std::fs::create_dir_all(home())?;
        std::fs::write(&tmp, unpack(&data).map_err(std::io::Error::other)?)?;
        #[cfg(unix)]
        std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        crate::paths::settle(&tmp, &exe())
    };
    write().map_err(|e| format!("Couldn't save Spotify's player: {e}"))
}

fn stale(p: &Path) -> bool {
    p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > MAX_AGE)
}

fn command() -> Command {
    let mut c = Command::new(exe());
    c.current_dir(home());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // no console window
    }
    c
}

fn data_dir() -> PathBuf {
    home().join("data")
}

/// Soloist keeps the key itself. It goes through a pipe, so it never shows up in a process list.
fn save_key(key: &str) -> Result<(), String> {
    let run = || {
        let mut c = command().arg("setup-api-key").arg("-D").arg(data_dir()).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let sent = c.stdin.take().map_or(Ok(()), |mut i| writeln!(i, "{key}"));
        let status = c.wait()?;
        sent.map(|_| status)
    };
    match run() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) if s.code() == Some(EXPIRED) => Err("Spotify's player has expired. Try again later.".into()),
        Ok(_) => Err("Spotify's player didn't accept this key".into()),
        Err(e) => Err(format!("Couldn't start Spotify's player: {e}")),
    }
}

/// Spotify's client settings, with this quality asked for. Other lines stay as they are.
fn with_quality(old: &str, level: u8) -> String {
    const KEYS: [&str; 2] = ["audio.play_bitrate_enumeration", "audio.play_bitrate_non_metered_enumeration"];
    let mut out: String = old.lines().filter(|l| !KEYS.iter().any(|k| l.split('=').next() == Some(k))).map(|l| format!("{l}\n")).collect();
    for k in KEYS {
        out += &format!("{k}={level}\n");
    }
    out
}

fn ask_for(level: u8) {
    let root = data_dir().join("settings");
    let users = std::fs::read_dir(root.join("Users")).into_iter().flatten().flatten().map(|u| u.path());
    for dir in users.chain([root.clone()]) {
        let file = dir.join("prefs");
        let old = std::fs::read_to_string(&file).unwrap_or_default();
        let new = with_quality(&old, level);
        if new != old {
            std::fs::create_dir_all(&dir).ok();
            std::fs::write(file, new).ok();
        }
    }
}

/// Ends the player together with Slipcurrent, even after a crash.
#[cfg(windows)]
fn tie_to_us(c: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::*;
    static JOB: LazyLock<usize> = LazyLock::new(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32);
        job as usize
    });
    unsafe { AssignProcessToJobObject(*JOB as _, c.as_raw_handle() as _) };
}

/// Without job objects a crash can leave the player behind, so an old one is ended before
/// the next starts.
#[cfg(not(windows))]
fn tie_to_us(c: &Child) {
    std::fs::write(home().join("running.pid"), c.id().to_string()).ok();
}

#[cfg(not(windows))]
fn end_leftover() {
    let file = home().join("running.pid");
    let Some(pid) = std::fs::read_to_string(&file).ok().and_then(|p| p.trim().parse::<u32>().ok()) else { return };
    // The number may belong to another program by now.
    let path = Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    if path.is_ok_and(|p| Path::new(&p) == exe()) {
        Command::new("kill").arg(pid.to_string()).status().ok();
        std::thread::sleep(Duration::from_millis(500));
    }
    std::fs::remove_file(file).ok();
}

fn launch(s: &Setup) -> Result<Child, String> {
    #[cfg(not(windows))]
    end_leftover();
    for f in ["ws.port", "ws.addr"] {
        std::fs::remove_file(data_dir().join(f)).ok();
    }
    ask_for(QUALITY[s.quality.min(QUALITY.len() - 1)].1);
    let mut c = command();
    c.args(["--device-name", &device_name(), "--integrator-name", "slipcurrent", "--ws", "127.0.0.1:0", "--volume-normalization", LOUDNESS[s.loudness.min(LOUDNESS.len() - 1)].1, "--cache-size", "2048"]);
    c.args(["--initial-volume", &percent(s.volume).to_string()]);
    c.arg("--data-dir").arg(data_dir()).arg("--cache-dir").arg(paths::cache("spotify-player"));
    if s.exclusive {
        c.arg("--exclusive");
    }
    if let Some(d) = &s.device {
        c.args(["--audio-device", d]);
    }
    let log = std::fs::File::create(home().join("log.txt")).ok();
    let out = |f: Option<std::fs::File>| f.map_or_else(Stdio::null, Stdio::from);
    c.stdin(Stdio::null()).stderr(out(log.as_ref().and_then(|l| l.try_clone().ok()))).stdout(out(log));
    let child = c.spawn().map_err(|e| format!("Couldn't start Spotify's player: {e}"))?;
    tie_to_us(&child);
    Ok(child)
}

fn percent(v: f64) -> u32 {
    (v.clamp(0.0, 1.0) * 100.0).round() as u32
}

enum End {
    /// Slipcurrent doesn't need the player any more.
    Done,
    Exited(Option<i32>),
}

/// Runs the player until `cmds` is closed. A new `key` replaces the saved one.
pub fn run(key: Option<String>, setup: Setup, cmds: &Receiver<Cmd>, tell: impl Fn(Event)) {
    let _one = RUNNING.lock();
    // It may have been cancelled while the previous player was closing.
    if matches!(cmds.try_recv(), Err(TryRecvError::Disconnected)) {
        return;
    }
    if let Err(e) = attend(key, setup, cmds, &tell) {
        tell(Event::Stage(Stage::Failed(e)));
    }
}

fn attend(key: Option<String>, mut setup: Setup, cmds: &Receiver<Cmd>, tell: &dyn Fn(Event)) -> Result<(), String> {
    if !exe().is_file() {
        download(tell)?;
    } else if stale(&exe()) {
        // The old build may still work when there is no connection.
        download(tell).ok();
    }
    tell(Event::Stage(Stage::Starting));
    if let Some(k) = key {
        save_key(&k)?;
    }
    let (mut renewed, mut crashes) = (false, 0);
    loop {
        let started = Instant::now();
        let mut child = launch(&setup)?;
        let end = follow(&mut child, &mut setup, cmds, tell);
        child.kill().ok();
        child.wait().ok();
        match end {
            End::Done => return Ok(()),
            End::Exited(Some(EXPIRED)) if !renewed => {
                renewed = true;
                download(tell)?;
            }
            End::Exited(Some(EXPIRED)) => return Err("Spotify's player has expired and there is no newer one yet".into()),
            End::Exited(code) => {
                crashes = if started.elapsed() > Duration::from_secs(300) { 1 } else { crashes + 1 };
                if crashes > 3 {
                    if std::fs::read_to_string(home().join("log.txt")).is_ok_and(|l| l.contains("another session is running")) {
                        return Err("Another copy of Slipcurrent is using Spotify's player. Close it and try again.".into());
                    }
                    let code = code.map(|c| format!(" (code {c})")).unwrap_or_default();
                    return Err(format!("Spotify's player keeps stopping{code}"));
                }
                match cmds.recv_timeout(Duration::from_secs(crashes * 2)) {
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                    Ok(Cmd::Volume(v)) => setup.volume = v,
                    _ => {}
                }
            }
        }
        tell(Event::Stage(Stage::Starting));
    }
}

fn connect(child: &mut Child, cmds: &Receiver<Cmd>) -> Result<WebSocket<TcpStream>, End> {
    let until = Instant::now() + Duration::from_secs(25);
    loop {
        if let Ok(Some(s)) = child.try_wait() {
            return Err(End::Exited(s.code()));
        }
        if matches!(cmds.try_recv(), Err(TryRecvError::Disconnected)) {
            return Err(End::Done);
        }
        let port = std::fs::read_to_string(data_dir().join("ws.port")).ok().and_then(|p| p.trim().parse::<u16>().ok());
        if let Some(port) = port
            && let Ok(s) = TcpStream::connect(("127.0.0.1", port))
        {
            s.set_nodelay(true).ok();
            s.set_read_timeout(Some(Duration::from_secs(5))).ok();
            if let Ok((ws, _)) = tungstenite::client(format!("ws://127.0.0.1:{port}"), s) {
                // Short waits, so that a click is passed on right away.
                ws.get_ref().set_read_timeout(Some(Duration::from_millis(30))).ok();
                return Ok(ws);
            }
        }
        if Instant::now() > until {
            return Err(End::Exited(None));
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn follow(child: &mut Child, setup: &mut Setup, cmds: &Receiver<Cmd>, tell: &dyn Fn(Event)) -> End {
    let mut ws = match connect(child, cmds) {
        Ok(w) => w,
        Err(e) => return e,
    };
    let mut state = State::default();
    loop {
        loop {
            let c = match cmds.try_recv() {
                Ok(c) => c,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return End::Done,
            };
            if let Cmd::Volume(v) = c {
                setup.volume = v;
            }
            for m in frames(&c) {
                if ws.send(Message::text(m.to_string())).is_err() {
                    return End::Exited(None);
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                if let Ok(v) = serde_json::from_str(&t) {
                    for e in state.take(&v, unix_ms()) {
                        tell(e);
                    }
                    if std::mem::take(&mut state.ask) {
                        let m = json!({ "type": "command", "command": "get_queue", "limit": ASKED });
                        if ws.send(Message::text(m.to_string())).is_err() {
                            return End::Exited(None);
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => {
                std::thread::sleep(Duration::from_millis(300));
                return End::Exited(child.try_wait().ok().flatten().and_then(|s| s.code()));
            }
        }
    }
}

fn frames(c: &Cmd) -> Vec<Value> {
    let cmd = |name: &str| json!({ "type": "command", "command": name });
    match c {
        Cmd::Resume => vec![cmd("play")],
        Cmd::Pause => vec![cmd("pause")],
        Cmd::Next => vec![cmd("skip_next")],
        Cmd::Previous => vec![cmd("skip_prev")],
        Cmd::Release => vec![cmd("pause"), cmd("deactivate")],
        Cmd::Seek(s) => vec![json!({ "type": "command", "command": "seek", "position_ms": (s.max(0.0) * 1000.0) as u64 })],
        Cmd::Shuffle(on) => vec![json!({ "type": "command", "command": "set_shuffle", "enabled": on })],
        Cmd::Repeat(r) => {
            let set = |name: &str, on: bool| json!({ "type": "command", "command": name, "enabled": on });
            let (one, all) = (set("set_repeat_track", *r == Repeat::One), set("set_repeat_context", *r == Repeat::All));
            // The one to turn off goes first.
            if *r == Repeat::One { vec![all, one] } else { vec![one, all] }
        }
        Cmd::Volume(v) => vec![json!({ "type": "command", "command": "set_volume", "volume": percent(*v) })],
    }
}

fn unix_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Puts Soloist's separate messages together into one picture.
#[derive(Default)]
struct State {
    paired: Option<bool>,
    now: Now,
    /// What comes next, in the order in which it will play.
    queue: Vec<Song>,
    /// The first songs that were told last.
    told: Vec<String>,
    /// The queue has to be asked for again.
    ask: bool,
}

/// A short message about the queue does not make a longer one forgotten that says the same.
fn joined(old: &[Song], new: Vec<Song>) -> Vec<Song> {
    if new.len() != TOLD {
        return new;
    }
    let same = |k: &usize| old[*k..].iter().zip(&new).all(|(a, b)| a.uri == b.uri);
    match (0..old.len().saturating_sub(TOLD)).find(same) {
        Some(k) => old[k..].to_vec(),
        None => new,
    }
}

impl State {
    /// Takes the song that plays. One that was waiting for its turn waits no longer.
    fn begins(&mut self, s: Option<Song>) -> Option<Event> {
        let uri = |s: &Option<Song>| s.as_ref().map(|s| s.uri.clone());
        let other = uri(&self.now.song) != uri(&s);
        self.now.song = s;
        if !other {
            return None;
        }
        self.ask = self.now.song.is_some();
        if self.queue.first().map(|q| q.uri.clone()) != uri(&self.now.song) || self.queue.is_empty() {
            return None;
        }
        self.queue.remove(0);
        Some(Event::Queue(self.queue.clone()))
    }

    fn position(&mut self, p: &Value, unix: f64) {
        let Some(at) = p["position_ms"].as_f64() else { return };
        let speed = p["speed"].as_f64().unwrap_or(0.0);
        let since = p["timestamp_ms"].as_f64().map_or(0.0, |t| (unix - t).clamp(0.0, 600_000.0));
        self.now.position = (at + since * speed) / 1000.0;
    }

    fn status(&mut self, s: &Value) {
        if let Some(s) = s.as_str() {
            self.now.playing = matches!(s, "playing" | "buffering");
        }
    }

    fn options(&mut self, o: &Value) {
        if let Some(on) = o["shuffle"].as_bool() {
            self.now.shuffle = on;
        }
        match o["repeat"].as_str() {
            Some("track") => self.now.repeat = Repeat::One,
            Some("context") => self.now.repeat = Repeat::All,
            Some("off") => self.now.repeat = Repeat::Off,
            _ => {}
        }
    }

    fn take(&mut self, v: &Value, unix: f64) -> Vec<Event> {
        let mut also = None;
        match v["type"].as_str().unwrap_or_default() {
            "auth_state" => {
                let on = v["logged_in"].as_bool() == Some(true);
                self.now.active = v["is_active"].as_bool() == Some(true);
                if self.paired.replace(on) == Some(on) {
                    return vec![];
                }
                return vec![Event::Stage(if on { Stage::Ready } else { Stage::Pairing })];
            }
            "playback_state" => {
                also = self.begins(song(&v["item"]));
                self.status(&v["status"]);
                self.position(&v["position"], unix);
                self.now.active = v["is_active"].as_bool().unwrap_or(self.now.active);
                (self.now.quality, self.now.lossless) = quality(&v["audio_quality"]);
                self.options(&v["options"]);
                if let Some(a) = v["available_actions"].as_object() {
                    self.now.can_next = a.contains_key("skip_next");
                    self.now.can_prev = a.contains_key("skip_prev");
                    self.now.can_seek = a.contains_key("seek");
                }
            }
            "track_changed" => {
                also = self.begins(song(&v["item"]));
                self.now.position = 0.0;
            }
            "options_changed" => {
                self.options(&v["options"]);
                self.ask = true;
            }
            "playback_changed" => self.status(&v["status"]),
            "position_sync" => self.position(&v["position"], unix),
            "device_changed" => self.now.active = v["is_active"].as_bool() == Some(true),
            "queue_changed" => {
                let new: Vec<Song> = v["upcoming"].as_array().into_iter().flatten().filter_map(|e| song(&e["item"])).collect();
                let told: Vec<String> = new.iter().take(TOLD).map(|s| s.uri.clone()).collect();
                // The answer begins with the same songs, so it is not asked for twice.
                self.ask |= told != self.told && new.len() == TOLD;
                self.told = told;
                self.queue = joined(&self.queue, new);
                return vec![Event::Queue(self.queue.clone())];
            }
            "error" => return vec![Event::Error(format!("Spotify: {}", v["message"].as_str().unwrap_or("something went wrong")))],
            _ => return vec![],
        }
        also.into_iter().chain([Event::Now(self.now.clone())]).collect()
    }
}

fn quality(q: &Value) -> (String, bool) {
    let name = match q["tier"].as_str().unwrap_or_default() {
        "lossless" => return (q["source_bit_depth"].as_u64().map_or("Lossless".into(), |b| format!("Lossless {b}-bit")), true),
        "very_high" => "Very high",
        "high" => "High",
        "normal" => "Normal",
        "low" => "Low",
        _ => "",
    };
    (name.into(), false)
}

fn name(entity: &Value) -> Option<String> {
    entity["decorations"]["identity"]["name"].as_str().filter(|s| !s.is_empty()).map(String::from)
}

fn song(e: &Value) -> Option<Song> {
    let uri = e["uri"].as_str().filter(|u| !u.is_empty())?;
    let d = &e["decorations"];
    let link = |v: &Value| v["uri"].as_str().unwrap_or_default().to_string();
    let by: Vec<Who> = d["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let e = if name(&c["entity"]).is_some() { &c["entity"] } else { c };
            Some(Who { name: name(e)?, uri: link(e) })
        })
        .collect();
    let covers = d["visual_identity"]["cover"].as_array();
    let cover = ["default", "large", "xlarge", "small"]
        .iter()
        .find_map(|size| covers?.iter().find(|c| c["size"].as_str() == Some(size))?["url"].as_str())
        .filter(|u| u.starts_with("https://") || MOCK.is_some());
    let mut page = uri.split(':').skip(1);
    Some(Song {
        uri: uri.into(),
        url: match (page.next(), page.next()) {
            (Some(kind), Some(id)) => format!("https://open.spotify.com/{}/{}", crate::net::enc(kind), crate::net::enc(id)),
            _ => "https://open.spotify.com".into(),
        },
        title: name(e).unwrap_or_default(),
        artist: names(&by),
        by,
        album: name(&d["parent"]["entity"]).unwrap_or_default(),
        album_uri: link(&d["parent"]["entity"]),
        cover: cover.map(|u| format!("{COVER}{u}")),
        secs: d["playback"]["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Value {
        json!({"uri":"spotify:track:7","entity_type":"track","decorations":{
            "identity":{"name":"Song"},
            "visual_identity":{"cover":[{"url":"https://i/s","size":"small"},{"url":"https://i/d","size":"default"}]},
            "parent":{"entity":{"uri":"spotify:album:1","decorations":{"identity":{"name":"Album"}}}},
            "creators":[{"entity":{"uri":"spotify:artist:1","decorations":{"identity":{"name":"A"}}}},{"entity":{"decorations":{"identity":{"name":"B"}}}}],
            "playback":{"duration_ms":200000}}})
    }

    #[test]
    fn full_state_is_understood() {
        let mut s = State::default();
        let v = json!({"type":"playback_state","status":"playing","audio_quality":{"tier":"lossless","source_bit_depth":24},"item":item(),
            "position":{"position_ms":45000,"timestamp_ms":1000,"speed":1.0},"is_active":true,"available_actions":{"pause":{},"seek":{},"skip_next":{}}});
        let Some(Event::Now(n)) = s.take(&v, 3000.0).pop() else { panic!() };
        let t = n.song.unwrap();
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.album.as_str(), t.secs), ("Song", "A, B", "Album", 200.0));
        assert_eq!((t.by[0].uri.as_str(), t.by[1].uri.as_str(), t.album_uri.as_str()), ("spotify:artist:1", "", "spotify:album:1"));
        assert_eq!((t.cover.as_deref(), t.url.as_str()), (Some("spotify-cover:https://i/d"), "https://open.spotify.com/track/7"));
        assert_eq!((n.playing, n.position, n.active, n.can_next, n.can_prev, n.can_seek), (true, 47.0, true, true, false, true));
        assert_eq!((n.quality.as_str(), n.lossless), ("Lossless 24-bit", true));
    }

    #[test]
    fn shuffle_and_repeat_go_both_ways() {
        let mut s = State::default();
        let Some(Event::Now(n)) = s.take(&json!({"type":"options_changed","options":{"shuffle":true,"repeat":"track"}}), 0.0).pop() else { panic!() };
        assert_eq!((n.shuffle, n.repeat), (true, Repeat::One));
        let names = |r| frames(&Cmd::Repeat(r)).iter().map(|f| format!("{} {}", f["command"].as_str().unwrap(), f["enabled"])).collect::<Vec<_>>();
        assert_eq!(names(Repeat::One), ["set_repeat_context false", "set_repeat_track true"]);
        assert_eq!(names(Repeat::All), ["set_repeat_track false", "set_repeat_context true"]);
        assert_eq!(names(Repeat::Off), ["set_repeat_track false", "set_repeat_context false"]);
    }

    #[test]
    fn the_queue_keeps_its_order() {
        let list = |r: std::ops::Range<u32>| json!({"type":"queue_changed","upcoming": r.map(|i| json!({"uid":i.to_string(),"source":"context","item":{"uri":format!("spotify:track:{i}")}})).collect::<Vec<_>>()});
        let mut s = State::default();
        let mut hear = |v: Value| {
            let got: Vec<_> = s.take(&v, 0.0).into_iter().filter_map(|e| if let Event::Queue(q) = e { Some(q.iter().map(|s| s.uri[14..].parse::<u32>().unwrap()).collect::<Vec<_>>()) } else { None }).collect();
            (got, std::mem::take(&mut s.ask))
        };
        // Ten are told, so there may be more. The answer has them and is not followed by another question.
        assert_eq!(hear(list(1..11)), (vec![(1..11).collect()], true));
        assert_eq!(hear(list(1..51)), (vec![(1..51).collect()], false));
        // The first one begins: it is taken off at once, and the short list that follows cuts nothing off.
        assert_eq!(hear(json!({"type":"track_changed","item":{"uri":"spotify:track:1"}})), (vec![(2..51).collect()], true));
        assert_eq!(hear(list(2..12)), (vec![(2..51).collect()], true));
        assert_eq!(hear(list(2..52)), (vec![(2..52).collect()], false));
        // Another order replaces everything, and the end of a list is short.
        assert_eq!(hear(list(60..70)), (vec![(60..70).collect()], true));
        assert_eq!(hear(list(60..70)), (vec![(60..70).collect()], false));
        assert_eq!(hear(list(68..70)), (vec![vec![68, 69]], false));
        // Shuffle was turned on.
        assert!(hear(json!({"type":"options_changed","options":{"shuffle":true}})).1);
    }

    #[test]
    fn small_messages_update_the_same_picture() {
        let mut s = State::default();
        s.take(&json!({"type":"track_changed","item":item()}), 0.0);
        s.take(&json!({"type":"playback_changed","status":"paused"}), 0.0);
        let Some(Event::Now(n)) = s.take(&json!({"type":"position_sync","position":{"position_ms":9000,"timestamp_ms":0,"speed":0.0}}), 5000.0).pop() else { panic!() };
        assert_eq!((n.song.unwrap().title.as_str(), n.playing, n.position), ("Song", false, 9.0));
        assert!(s.take(&json!({"type":"command_result","command":"pause"}), 0.0).is_empty());
    }

    #[test]
    fn pairing_is_reported_once() {
        let mut s = State::default();
        let on = |b: bool| json!({"type":"auth_state","logged_in":b,"is_active":false});
        assert!(matches!(s.take(&on(false), 0.0)[..], [Event::Stage(Stage::Pairing)]));
        assert!(s.take(&on(false), 0.0).is_empty());
        assert!(matches!(s.take(&on(true), 0.0)[..], [Event::Stage(Stage::Ready)]));
    }

    #[test]
    fn commands_use_the_documented_shape() {
        assert_eq!(frames(&Cmd::Seek(1.5)), [json!({"type":"command","command":"seek","position_ms":1500})]);
        assert_eq!(frames(&Cmd::Volume(0.426)), [json!({"type":"command","command":"set_volume","volume":43})]);
        assert_eq!(frames(&Cmd::Release).len(), 2);
    }

    #[test]
    fn quality_setting_keeps_the_other_lines() {
        let new = with_quality("app.locale=\"en\"\naudio.play_bitrate_enumeration=2\n", 5);
        assert_eq!(new, "app.locale=\"en\"\naudio.play_bitrate_enumeration=5\naudio.play_bitrate_non_metered_enumeration=5\n");
        assert_eq!(with_quality(&new, 5), new);
        assert!(with_quality(&new, 3).ends_with("audio.play_bitrate_enumeration=3\naudio.play_bitrate_non_metered_enumeration=3\n"));
    }

    #[cfg(windows)]
    fn pack(name: &str, body: &[u8]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(body).unwrap();
        z.finish().unwrap().into_inner()
    }

    #[cfg(not(windows))]
    fn pack(name: &str, body: &[u8]) -> Vec<u8> {
        let mut t = tar::Builder::new(flate2::write::GzEncoder::new(vec![], Default::default()));
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o755);
        t.append_data(&mut h, format!("package/{name}"), body).unwrap();
        t.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn only_a_program_comes_out_of_the_package() {
        let good: &[u8] = if cfg!(windows) { b"MZ123" } else { &[0xCF, 0xFA, 0xED, 0xFE, 1] };
        assert_eq!(unpack(&pack(PROGRAM, good)), Ok(good.to_vec()));
        assert!(unpack(&pack(PROGRAM, b"<html>")).is_err());
        assert!(unpack(&pack("other", good)).is_err());
        assert!(unpack(b"nope").is_err());
    }

    /// Set `SLIPCURRENT_HOME` to a throwaway folder for this one.
    #[test]
    #[ignore = "downloads Spotify's player"]
    fn the_real_player_starts() {
        assert!(std::env::var_os("SLIPCURRENT_HOME").is_some(), "would touch the real profile");
        download(&|_| ()).unwrap();
        let o = command().arg("--version").output().unwrap();
        println!("{}", String::from_utf8_lossy(&o.stdout));
        assert!(o.status.success(), "{o:?}");
    }
}
