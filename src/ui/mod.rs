//! Application state and behaviour. Drawing lives in `views`.

pub mod icons;
mod input;
mod views;
mod viz;
pub mod waves;

pub use views::Frame;

use crate::audio::decode::waveform;
use crate::audio::output::{DeviceInfo, devices};
use crate::audio::{Engine, Event, Status};
use crate::downloads::Downloads;
use crate::glass::{Glass, GlassRef, Scene};
use crate::library::{self, Album, Lyrics};
use crate::model::*;
use crate::sources::{self, Origin, RemoteAlbum};
use crate::{net, paths};
use crossbeam_channel::{Receiver, Sender, unbounded};
use gpui::prelude::*;
use gpui::*;
use input::{InputEvent, TextInput};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Home,
    Search,
    Popular,
    Songs,
    Albums,
    Liked,
    Playlist(u64),
    Album(String),
    Artist(String),
    Remote(RemoteAlbum),
    Downloads,
    Sound,
    Settings,
    NowPlaying,
    Spotify,
    SpotifyList(crate::spotify::List),
    /// All albums saved on Spotify.
    SpotifyAlbums,
}

impl View {
    /// Whether both show the same thing, even if one knows more about it.
    fn same(&self, other: &View) -> bool {
        match (self, other) {
            (View::SpotifyList(a), View::SpotifyList(b)) => a.uri == b.uri,
            (a, b) => a == b,
        }
    }
}

/// Where the name of an artist or album leads.
#[derive(Clone)]
enum Way {
    Spotify(crate::spotify::List),
    Artist(Box<Track>),
    Album(Box<Track>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Drag {
    Seek,
    BigSeek,
    /// Only measured: where the lens in the player is.
    Lens,
    /// The width of the library and of the queue.
    Library,
    Queue,
    /// Only measured: where the record in the empty panel lies.
    Disc,
    Volume,
    Balance,
    Eq(usize),
    Tone(usize),
}

/// Something that may be played next.
#[derive(Clone)]
enum Eyed {
    Song(Box<Track>),
    List(crate::spotify::List),
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Queue,
    Lyrics,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Online,
    Mine,
    Concerts,
    Server,
    Spotify,
}

#[derive(Clone, Copy, PartialEq)]
enum Shelf {
    Playlists,
    Albums,
    Artists,
}

#[derive(Clone)]
struct Menu {
    track: Track,
    at: Point<Pixels>,
    /// Position in the queue, when opened from there.
    queue_ix: Option<usize>,
}

#[derive(Clone)]
enum Dialog {
    NewPlaylist(Vec<Track>),
    Rename(u64),
    Delete(u64),
}

/// Results of background work.
enum Msg {
    Library(Vec<Track>),
    Scene(String, Arc<Scene>),
    /// Gain and peak of some files, and whether these were the last.
    Loudness(Vec<(String, Option<(f64, f64)>)>, bool),
    Cover(String, Option<String>),
    Wave(String, Option<Vec<f32>>),
    Lyrics(String, Option<Lyrics>),
    Popular(usize, Result<Vec<Track>, String>),
    Concerts(Result<Vec<RemoteAlbum>, String>),
    Online(u64, String, Result<Vec<Track>, String>),
    Archive(u64, String, Result<Vec<RemoteAlbum>, String>),
    Server(u64, String, Result<(Vec<RemoteAlbum>, Vec<Track>), String>),
    Remote(String, Result<Vec<Track>, String>),
    Login(ServerLogin, Result<(), String>),
    Devices(Vec<DeviceInfo>),
    Spotify(crate::spotify::Event),
}

/// Answers of the online searches, kept for a few minutes so repeated searches are instant.
struct Recent<T>(Vec<(String, Instant, T)>);

impl<T: Clone> Recent<T> {
    const KEEP: Duration = Duration::from_secs(600);

    fn get(&self, q: &str) -> Option<T> {
        self.0.iter().find(|e| e.0 == q && e.1.elapsed() < Self::KEEP).map(|e| e.2.clone())
    }

    fn put(&mut self, q: &str, v: T) {
        self.0.retain(|e| e.0 != q && e.1.elapsed() < Self::KEEP);
        if self.0.len() >= 40 {
            self.0.remove(0);
        }
        self.0.push((q.into(), Instant::now(), v));
    }
}

enum Fetch<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

/// Height of the wave on the progress line, in the bar and in the full player.
const SURF: f32 = 54.0;
const SURF_BIG: f32 = 92.0;

pub struct Shell {
    focus: FocusHandle,
    glass: GlassRef,
    engine: Engine,
    downloads: Downloads,
    state: State,
    dirty: bool,
    saved: Instant,

    lib: Vec<Track>,
    lib_ids: HashSet<String>,
    albums: Vec<Album>,
    artists: Vec<(String, usize, Option<String>)>,
    scanning: bool,

    view: View,
    history: Vec<View>,
    list: Rc<Vec<Track>>,
    remote: Fetch<Vec<Track>>,

    /// Queue order before shuffling.
    unshuffled: Option<Vec<Track>>,
    token: u64,
    current_token: u64,
    next: Option<(u64, usize, String)>,
    failed: HashSet<String>,
    current: Option<Track>,
    /// The place in the library the queue came from.
    from: Option<View>,
    restored: bool,
    status: Status,

    wave: Option<Vec<f32>>,
    wave_for: String,
    lyrics: Option<Lyrics>,
    lyrics_roll: ScrollHandle,
    /// When the words were last drawn, and when the user last scrolled them.
    lyrics_at: Instant,
    lyrics_held: Option<Instant>,
    /// Something in the interface is still gliding.
    flowing: bool,
    bands: Vec<f32>,
    tint: String,
    waves: waves::Waves,
    window_w: Pixels,
    /// Pictures of the background that are no longer needed.
    spent: Vec<Arc<RenderImage>>,
    /// The window as it was last drawn, and whether it was drawn since the last tick.
    room: waves::Room,
    /// Where the background lies in the window.
    stage: Bounds<Pixels>,
    seen: bool,
    /// Whether other windows leave any of this one to be seen.
    shown: bool,
    home_scroll: ScrollHandle,
    /// The view around this one, which draws what moves.
    frame: EntityId,
    stepped: Instant,
    /// Counts page changes, each of which is animated.
    visits: usize,

    side: Option<Side>,
    /// What the playback screen shows next to the artwork.
    stage_lyrics: bool,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    toast: Option<(String, Instant)>,
    drag: Option<Drag>,
    /// What the pointer rests on, and since when. After a moment it starts loading.
    eyed: Option<(Eyed, Instant)>,
    drag_value: f32,
    tracks_bounds: Rc<RefCell<HashMap<Drag, Bounds<Pixels>>>>,
    muted_from: Option<f64>,
    sleep_at: Option<Instant>,
    /// Files are being measured for volume levelling.
    measuring: bool,

    search: Entity<TextInput>,
    name: Entity<TextInput>,
    login: [Entity<TextInput>; 3],
    sp: views::Sp,
    login_state: Fetch<()>,
    tab: Tab,
    /// What the search shows: 0 everything, 1 songs, 2 artists, 3 albums.
    kind: usize,
    /// The section of a page that is shown in full.
    whole: Option<&'static str>,
    shelf: Shelf,
    /// Width available to the current page.
    page_w: f32,
    /// Widths of the library and the queue.
    side_w: (f32, f32),
    genre: usize,
    popular: Fetch<Vec<Track>>,
    concerts: Fetch<Vec<RemoteAlbum>>,
    online: Fetch<Vec<Track>>,
    query_id: u64,
    /// What was last asked for on each search tab, so hidden tabs cost no requests.
    asked: [Option<String>; 3],
    recent_online: Recent<Vec<Track>>,
    recent_archive: Recent<Vec<RemoteAlbum>>,
    /// Searches up to this one went to a previous server.
    server_since: u64,
    recent_server: Recent<(Vec<RemoteAlbum>, Vec<Track>)>,
    query_due: Option<Instant>,
    archive: Fetch<Vec<RemoteAlbum>>,
    server: Fetch<(Vec<RemoteAlbum>, Vec<Track>)>,
    devices: Vec<DeviceInfo>,

    covers: HashMap<String, Option<String>>,
    cover_tx: Sender<(String, Option<ServerLogin>)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    media: Option<MediaControls>,
    media_rx: Receiver<MediaControlEvent>,
    ticks: u64,
}

fn rng() -> usize {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish() as usize
}

/// Art that has to be fetched before it can be shown.
fn remote_cover(c: &str) -> bool {
    ["https://", "server-cover:", crate::spotify::COVER].iter().any(|p| c.starts_with(p))
}

impl Shell {
    fn new(frame: EntityId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut state: State = paths::load_json("state.json");
        if let Some(s) = &mut state.server {
            sources::load_password(s);
        }
        let lib: Vec<Track> = paths::load_json("library.json");
        let (tx, rx) = unbounded();

        let (cover_tx, cover_rx) = unbounded::<(String, Option<ServerLogin>)>();
        for _ in 0..4 {
            let (rx, tx) = (cover_rx.clone(), tx.clone());
            std::thread::spawn(move || {
                for (c, server) in rx {
                    let r = sources::fetch_cover(&c, server.as_ref());
                    let _ = tx.send(Msg::Cover(c, r));
                }
            });
        }

        let (media_tx, media_rx) = unbounded();
        let media = media_controls(window, media_tx);
        #[cfg(windows)]
        if let Some(h) = handle(window) {
            crate::sight::watch(h as isize);
        }

        let search = cx.new(|cx| TextInput::new("What do you want to hear?", false, cx));
        let name = cx.new(|cx| TextInput::new("Playlist name", false, cx));
        let login = [
            cx.new(|cx| TextInput::new("https://music.example.com", false, cx)),
            cx.new(|cx| TextInput::new("Username", false, cx)),
            cx.new(|cx| TextInput::new("Password", true, cx)),
        ];
        let client_id = cx.new(|cx| TextInput::new("Client ID", false, cx));
        client_id.update(cx, |i, cx| i.set_text(&state.spotify_id, cx));
        let player_key = cx.new(|cx| TextInput::new("Soloist API key", true, cx));
        cx.subscribe(&player_key, |this: &mut Self, _, e: &InputEvent, cx| {
            if let InputEvent::Enter = e {
                this.sp_set_key(cx);
            }
        })
        .detach();
        cx.subscribe(&client_id, |this: &mut Self, _, e: &InputEvent, cx| {
            if let InputEvent::Enter = e {
                this.sp_connect(cx);
            }
        })
        .detach();
        if let Some(s) = &state.server {
            login[0].update(cx, |i, cx| i.set_text(&s.url, cx));
            login[1].update(cx, |i, cx| i.set_text(&s.user, cx));
        }
        cx.subscribe(&search, |this: &mut Self, _, e: &InputEvent, cx| match e {
            InputEvent::Changed => {
                if this.view != View::Search {
                    let old = std::mem::replace(&mut this.view, View::Search);
                    this.history.push(old);
                    this.menu = None;
                }
                this.query_due = Some(Instant::now() + Duration::from_millis(if this.tab == Tab::Spotify { 350 } else { 200 }));
                this.refresh_list(cx);
            }
            InputEvent::Enter => {
                this.go(View::Search, cx);
                this.run_search(cx)
            }
            InputEvent::Escape => {}
        })
        .detach();
        cx.subscribe(&name, |this: &mut Self, _, e: &InputEvent, cx| match e {
            InputEvent::Enter => this.confirm_dialog(cx),
            InputEvent::Escape => {
                this.dialog = None;
                cx.notify();
            }
            InputEvent::Changed => {}
        })
        .detach();
        for i in &login {
            cx.subscribe(i, |this: &mut Self, _, e: &InputEvent, cx| {
                if let InputEvent::Enter = e {
                    this.connect(cx);
                }
            })
            .detach();
        }

        let glass: GlassRef = Rc::new(RefCell::new(Glass::new(Scene::new(None, ""))));

        if !state.show_mp3 {
            let playing = state.queue.get(state.queue_pos).map(|t| t.id.clone());
            state.queue.retain(|t| !t.mp3_only());
            state.queue_pos = state.queue.iter().position(|t| Some(&t.id) == playing.as_ref()).unwrap_or(0);
        }
        let current = state.queue.get(state.queue_pos).cloned();
        let mut this = Self {
            focus: cx.focus_handle(),
            glass,
            engine: Engine::new(state.dsp.clone(), state.output.clone()),
            downloads: Downloads::new(),
            state,
            dirty: false,
            saved: Instant::now(),
            lib: vec![],
            lib_ids: HashSet::new(),
            albums: vec![],
            artists: vec![],
            scanning: false,
            view: View::Home,
            history: vec![],
            list: Default::default(),
            remote: Fetch::Idle,
            unshuffled: None,
            token: 0,
            current_token: 0,
            next: None,
            failed: HashSet::new(),
            from: None,
            restored: current.is_some(),
            current,
            status: Status::default(),
            wave: None,
            wave_for: String::new(),
            lyrics: None,
            lyrics_roll: ScrollHandle::new(),
            lyrics_at: Instant::now(),
            lyrics_held: None,
            flowing: false,
            bands: vec![],
            tint: String::new(),
            waves: waves::Waves::new(waves::BLUE),
            spent: vec![],
            room: waves::Room::default(),
            window_w: px(0.),
            stage: Bounds::default(),
            shown: true,
            seen: false,
            home_scroll: ScrollHandle::new(),
            frame,
            stepped: Instant::now(),
            visits: 0,
            side: Some(Side::Queue),
            stage_lyrics: false,
            menu: None,
            dialog: None,
            toast: None,
            drag: None,
            eyed: None,
            drag_value: 0.0,
            tracks_bounds: Default::default(),
            muted_from: None,
            sleep_at: None,
            measuring: false,
            search,
            name,
            login,
            login_state: Fetch::Idle,
            sp: views::Sp::new(client_id, player_key),
            tab: Tab::Concerts,
            kind: 0,
            whole: None,
            shelf: Shelf::Playlists,
            page_w: 600.0,
            side_w: (270.0, 300.0),
            genre: 0,
            popular: Fetch::Loading,
            concerts: Fetch::Loading,
            online: Fetch::Idle,
            query_id: 0,
            asked: [None, None, None],
            recent_online: Recent(vec![]),
            recent_archive: Recent(vec![]),
            server_since: 0,
            recent_server: Recent(vec![]),
            query_due: None,
            archive: Fetch::Idle,
            server: Fetch::Idle,
            devices: vec![],
            covers: HashMap::new(),
            cover_tx,
            tx,
            rx,
            media,
            media_rx,
            ticks: 0,
        };
        this.set_library(lib, cx);
        this.sp_restore();
        this.rescan(cx);
        this.load_devices();
        if this.state.show_mp3 {
            this.load_popular(0);
        }
        this.tab = this.first_tab();
        this.work(|| Msg::Concerts(sources::archive_search("").map_err(|e| e.to_string())));
        this.track_visuals();
        window.focus(&this.focus, cx);
        cx.on_app_quit(|this: &mut Self, _| {
            this.save();
            async {}
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                // The music does not wait for this loop, only the window does.
                cx.background_executor().timer(Duration::from_millis(if crate::sight::seen() { 33 } else { 100 })).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        std::thread::spawn(|| net::trim_cache(3 << 30));
        this
    }

    fn work(&self, f: impl FnOnce() -> Msg + Send + 'static) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
    }

    fn save(&mut self) {
        self.dirty = false;
        self.saved = Instant::now();
        if let Err(e) = paths::save_json("state.json", &self.state) {
            self.say(format!("Couldn't save settings: {e}"));
        }
    }

    fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    // ---- main loop -------------------------------------------------------

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticks += 1;
        let shown = crate::sight::seen();
        // What was left out behind other windows is drawn as soon as it can be seen again.
        let mut changed = shown && !self.shown;
        self.shown = shown;
        while let Ok(e) = self.engine.events.try_recv() {
            self.on_engine(e, cx);
            changed = true;
        }
        while let Ok(e) = self.media_rx.try_recv() {
            self.on_media(e, cx);
            changed = true;
        }
        while let Ok(m) = self.rx.try_recv() {
            self.on_msg(m, cx);
            changed = true;
        }
        changed |= self.sp_watch();
        while let Ok(t) = self.downloads.finished.try_recv() {
            self.lib.retain(|x| x.source != t.source);
            self.lib.push(t);
            let mut lib = std::mem::take(&mut self.lib);
            library::sort(&mut lib);
            self.set_library(lib, cx);
            self.save_library();
            changed = true;
        }
        if self.query_due.is_some_and(|t| t <= Instant::now()) {
            self.run_search(cx);
        }
        if self.eyed.as_ref().is_some_and(|e| e.1.elapsed() > Duration::from_millis(120))
            && let Some((e, _)) = self.eyed.take()
        {
            match e {
                Eyed::Song(t) => self.warm(&t, 6 << 20, 25),
                Eyed::List(l) => self.sp_warm(&l),
            }
        }
        if self.sleep_at.is_some_and(|t| t <= Instant::now()) {
            self.sleep_at = None;
            self.engine.set_playing(false);
            if self.sp_playing() {
                self.sp_toggle(cx);
            }
            self.say("The sleep timer stopped the music");
            changed = true;
        }
        if self.toast.as_ref().is_some_and(|t| t.1.elapsed() > Duration::from_secs(5)) {
            self.toast = None;
            changed = true;
        }
        if self.dirty && self.saved.elapsed() > Duration::from_secs(2) {
            self.save();
        }

        let was = (self.status.playing, self.status.buffering, self.status.path.clone());
        self.status = self.engine.status();
        if (self.status.playing, self.status.buffering, self.status.path.clone()) != was {
            self.update_media();
            changed = true;
        }
        if shown && self.seen && !self.state.still && !self.sp.front {
            let playing = self.status.playing && !self.status.buffering;
            let rate = self.status.path.as_ref().map_or(48_000, |p| p.rate) as f32;
            let target = if playing { {
                // Drawn as recorded, not as loud as it happens to be played.
                let gain = self.state.dsp.volume_gain().max(1e-3) as f32;
                let scope: Vec<f32> = self.engine.scope().iter().map(|x| x / gain).collect();
                viz::spectrum(&scope, rate, 40)
            } } else { vec![0.0; 40] };
            self.bands.resize(40, 0.0);
            for (b, t) in self.bands.iter_mut().zip(target) {
                let k = if t > *b { 0.45 } else { 0.12 };
                *b += (t - *b) * k;
            }
        }
        if shown && self.move_waves() {
            // The interface itself stays as it is.
            App::notify(cx, self.frame);
        }
        let progress = (self.status.playing || self.sp.front && self.sp_playing()) && self.ticks.is_multiple_of(6);
        let downloading = self.ticks.is_multiple_of(8) && self.downloads.active() > 0;
        if changed || shown && (progress || downloading) {
            cx.notify();
        }
    }

    /// Moves the background on, if it is in sight and has a reason to move.
    fn move_waves(&mut self) -> bool {
        if !std::mem::take(&mut self.seen) {
            // Nothing is drawn while the window is minimized.
            return self.ticks.is_multiple_of(15);
        }
        let place = match self.view {
            View::NowPlaying => waves::Place::Stage,
            View::Home if f32::from(self.home_scroll.offset().y) > -self.room.head.1 - 70.0 => waves::Place::Hero,
            _ => waves::Place::Quiet,
        };
        let playing = !self.state.still && if self.sp.front { self.sp_playing() } else { self.status.playing && !self.status.buffering };
        // Spotify's sound is neither heard nor measured here; its waves follow the clock alone.
        let known = !self.sp.front && !self.bands.is_empty();
        let beat = known.then(|| self.bands.iter().take(8).sum::<f32>() / 8.0);
        let tones = if self.tinted() { self.glass.borrow().palette().tones } else { waves::BLUE };
        self.waves.colour(tones);
        let dt = self.stepped.elapsed().as_secs_f32().min(0.1);
        self.stepped = Instant::now();
        self.waves.hear(if known { &self.bands } else { &[] });
        if place == waves::Place::Stage
            && let Some(b) = self.tracks_bounds.borrow().get(&Drag::Lens)
        {
            let verse = (self.stage_lyrics && !self.sp.front).then(|| self.sung()).flatten();
            self.waves.aim((b.center().x.into(), b.center().y.into(), f32::from(b.size.width) / 2.0), verse);
        }
        let mut moved = self.waves.advance(dt, place, self.room, playing, beat, &mut self.spent);
        if self.waves.swell > 0.0 || self.waves.line().is_some() {
            let big = self.view == View::NowPlaying;
            let track = self.tracks_bounds.borrow().get(if big { &Drag::BigSeek } else { &Drag::Seek }).copied();
            if let Some(b) = track {
                let bands = if known { self.bands.clone() } else { vec![] };
                // The waveform belongs to Slipcurrent's own song.
                let shape = self.wave.clone().filter(|_| known);
                let h = if big { SURF_BIG } else { SURF };
                self.waves.draw_line(b.size.width.into(), h, self.room.scale, self.progress(), &bands, shape.as_ref().map(|s| &s[..]), &mut self.spent);
                moved = true;
            }
        }
        if place != waves::Place::Stage {
            let bands = if known { self.bands.clone() } else { vec![] };
            let wide = f32::from(self.window_w);
            moved |= self.waves.draw_dock(wide, views::DOCK, self.room.scale, &bands, &mut self.spent);
        }
        let disc = self.tracks_bounds.borrow().get(&Drag::Disc).copied();
        match disc {
            Some(b) => moved |= self.waves.draw_disc(b.size.width.into(), b.size.height.into(), self.room.scale, &mut self.spent),
            None => self.waves.drop_disc(&mut self.spent),
        }
        match views::FIELD.with_borrow(|f| f.as_ref().map(|f| f.0)) {
            Some(b) => {
                let curve = self.eq_shape();
                moved |= self.waves.draw_field(b.size.width.into(), b.size.height.into(), self.room.scale, &curve, &mut self.spent);
            }
            None => self.waves.drop_field(&mut self.spent),
        }
        let mut sizes: Vec<u32> = views::TILES.with_borrow(|v| v.iter().map(|t| f32::from(t.0.size.width).round() as u32).collect());
        sizes.sort_unstable();
        sizes.dedup();
        moved |= self.waves.draw_tiles(&sizes, self.room.scale, &mut self.spent);
        let lens = self.tracks_bounds.borrow().get(&Drag::Lens).copied().filter(|_| place == waves::Place::Stage);
        match lens {
            Some(b) => {
                let was = self.waves.ring();
                let bands = if known { self.bands.clone() } else { vec![] };
                self.waves.draw_ring(f32::from(b.size.width) * waves::HALO, self.room.scale, self.progress(), &bands, &mut self.spent);
                moved |= was.map(|r| r.id) != self.waves.ring().map(|r| r.id);
            }
            None => self.waves.drop_ring(&mut self.spent),
        }
        if !moved {
            // Without a new picture the next tick has to look again by itself.
            self.seen = true;
        }
        moved
    }

    /// The curve of the equalizer as heights, 0.5 where it changes nothing.
    fn eq_shape(&self) -> Vec<f32> {
        self.state.dsp.response(120).iter().map(|db| (0.5 + db / 28.0).clamp(0.02, 0.98)).collect()
    }

    /// Height of the line being sung in the window.
    fn sung(&self) -> Option<f32> {
        let l = self.lyrics.as_ref()?;
        let now = l.lines.iter().rposition(|x| x.0.is_some_and(|t| t <= self.status.position + 0.15))?;
        let line = self.lyrics_roll.bounds_for_item(now)?;
        let (y, b) = (line.center().y + self.lyrics_roll.offset().y, self.lyrics_roll.bounds());
        (y > b.top() && y < b.bottom()).then_some(y.into())
    }

    fn on_engine(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Started(tok) => {
                if let Some((t, ix, id)) = self.next.clone()
                    && t == tok
                {
                    self.next = None;
                    self.current_token = tok;
                    // The queue may have been reordered since; find the song again.
                    let q = &self.state.queue;
                    let ix = if q.get(ix).is_some_and(|t| t.id == id) { Some(ix) } else { q.iter().position(|t| t.id == id) };
                    if let Some(ix) = ix {
                        self.state.queue_pos = ix;
                        self.set_current(ix);
                    }
                } else if tok != self.current_token {
                    // Decoded ahead before the queue changed. Play what is really next.
                    self.advance(cx);
                    return;
                }
                if let Some(t) = self.current.clone() {
                    self.failed.remove(&t.id);
                    *self.state.plays.entry(t.id.clone()).or_default() += 1;
                    self.state.recent.retain(|r| r.id != t.id);
                    self.state.recent.insert(0, t);
                    self.state.recent.truncate(60);
                    self.dirty = true;
                }
                self.queue_next();
                self.track_visuals();
                self.update_media();
            }
            Event::Finished => {
                if self.next_index().is_some() {
                    self.advance(cx);
                }
                self.update_media();
            }
            Event::Failed(tok, why) => {
                let bad = match &self.next {
                    Some((t, ix, _)) if *t == tok => self.state.queue.get(*ix).cloned(),
                    _ if tok == self.current_token => self.current.clone(),
                    _ => return,
                };
                let Some(bad) = bad else { return };
                self.say(format!("{}: {why}", bad.title));
                self.failed.insert(bad.id);
                if tok == self.current_token {
                    if self.next_index().is_some() {
                        self.advance(cx);
                    } else {
                        self.engine.stop();
                    }
                } else {
                    self.next = None;
                    self.queue_next();
                }
            }
            Event::Notice(s) => self.say(s),
        }
    }

    fn on_media(&mut self, e: MediaControlEvent, cx: &mut Context<Self>) {
        let playing = if self.sp.front { self.sp_playing() } else { self.status.playing };
        match e {
            MediaControlEvent::Play if !playing => self.toggle(cx),
            MediaControlEvent::Pause | MediaControlEvent::Stop if playing => self.toggle(cx),
            MediaControlEvent::Toggle => self.toggle(cx),
            MediaControlEvent::Next => self.skip(cx),
            MediaControlEvent::Previous => self.previous(cx),
            MediaControlEvent::SetPosition(p) => self.seek(p.0.as_secs_f64()),
            _ => {}
        }
    }

    fn update_media(&mut self) {
        if self.sp.front {
            return self.sp_media();
        }
        let cover = self
            .current
            .as_ref()
            .and_then(|t| self.local_cover(t.cover.as_deref()))
            .map(|c| format!("file://{c}"));
        let (Some(m), Some(t)) = (&mut self.media, &self.current) else { return };
        let _ = m.set_metadata(MediaMetadata {
            title: Some(&t.title),
            artist: Some(&t.artist),
            album: Some(&t.album),
            cover_url: cover.as_deref(),
            duration: (t.secs > 0.0).then(|| Duration::from_secs_f64(t.secs)),
        });
        let progress = Some(MediaPosition(Duration::from_secs_f64(self.status.position.max(0.0))));
        let _ = m.set_playback(if self.status.playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        });
    }

    fn on_msg(&mut self, m: Msg, cx: &mut Context<Self>) {
        match m {
            Msg::Library(l) => {
                self.scanning = false;
                self.set_library(l, cx);
                self.save_library();
            }
            Msg::Scene(key, b) => {
                if key == self.tint {
                    self.glass.borrow_mut().set_scene(b);
                }
            }
            Msg::Cover(key, path) => {
                let mine = self.current.as_ref().is_some_and(|t| t.cover.as_deref() == Some(&key));
                self.covers.insert(key, path);
                if self.sp.front {
                    self.sp_visuals();
                } else if mine {
                    self.track_visuals();
                    self.update_media();
                }
            }
            Msg::Wave(id, w) => {
                if id == self.wave_for {
                    self.wave = w;
                }
            }
            Msg::Lyrics(id, l) => {
                if self.current.as_ref().is_some_and(|t| t.id == id) {
                    self.lyrics = l;
                }
            }
            Msg::Popular(g, r) if g == self.genre => {
                self.popular = r.map_or_else(Fetch::Failed, Fetch::Ready);
                self.refresh_list(cx);
            }
            Msg::Popular(..) => {}
            Msg::Concerts(r) => self.concerts = r.map_or_else(Fetch::Failed, Fetch::Ready),
            Msg::Online(id, q, r) => {
                if let Ok(v) = &r {
                    self.recent_online.put(&q, v.clone());
                }
                if self.asked[0].as_ref() == Some(&q) && id <= self.query_id {
                    self.online = r.map_or_else(Fetch::Failed, Fetch::Ready);
                    self.refresh_list(cx);
                }
            }
            Msg::Archive(id, q, r) => {
                if let Ok(v) = &r {
                    self.recent_archive.put(&q, v.clone());
                }
                if self.asked[1].as_ref() == Some(&q) && id <= self.query_id {
                    self.archive = r.map_or_else(Fetch::Failed, Fetch::Ready);
                }
            }
            Msg::Server(id, q, r) => {
                // Answers from a server that has been changed since are dropped.
                if id > self.server_since {
                    if let Ok(v) = &r {
                        self.recent_server.put(&q, v.clone());
                    }
                    if self.asked[2].as_ref() == Some(&q) {
                        self.server = r.map_or_else(Fetch::Failed, Fetch::Ready);
                    }
                }
            }
            Msg::Remote(id, r) => {
                if matches!(&self.view, View::Remote(a) if a.id == id) {
                    match r {
                        Ok(t) => {
                            self.list = Rc::new(t.clone());
                            self.remote = Fetch::Ready(t);
                        }
                        Err(e) => self.remote = Fetch::Failed(e),
                    }
                }
            }
            Msg::Login(l, r) => match r {
                Ok(()) => {
                    if let Err(e) = sources::save_password(&l) {
                        self.say(format!("Couldn't save the password: {e}"));
                    }
                    self.state.server = Some(l);
                    self.forget_server_results();
                    self.login_state = Fetch::Ready(());
                    self.dirty = true;
                }
                Err(e) => self.login_state = Fetch::Failed(e),
            },
            Msg::Loudness(found, done) => {
                let found: HashMap<_, _> = found.into_iter().collect();
                for t in &mut self.lib {
                    if let Some(l) = found.get(&t.id) {
                        (t.gain_db, t.peak) = l.map_or((Some(0.0), None), |(g, p)| (Some(g), Some(p)));
                    }
                }
                if !found.is_empty() {
                    self.save_library();
                }
                if done {
                    self.measuring = false;
                }
            }
            Msg::Devices(d) => self.devices = d,
            Msg::Spotify(e) => self.sp_event(e, cx),
        }
        cx.notify();
    }

    // ---- library ---------------------------------------------------------

    fn set_library(&mut self, lib: Vec<Track>, cx: &mut Context<Self>) {
        self.lib_ids = lib.iter().map(|t| t.id.clone()).collect();
        self.albums = library::albums(&lib);
        let mut artists: HashMap<String, (usize, Option<String>)> = HashMap::new();
        for t in &lib {
            let a = artists.entry(t.album_artist.clone()).or_default();
            a.0 += 1;
            a.1 = a.1.take().or_else(|| t.cover.clone());
        }
        self.artists = artists.into_iter().map(|(n, (c, i))| (n, c, i)).collect();
        self.artists.sort_by_cached_key(|a| fold(&a.0));
        self.lib = lib;
        self.measure_loudness();
        self.refresh_list(cx);
    }

    fn save_library(&self) {
        paths::save_json("library.json", &self.lib).ok();
    }

    fn download_dir(&self) -> PathBuf {
        self.state.download_dir.clone().unwrap_or_else(paths::default_downloads)
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        let mut roots = self.state.folders.clone();
        roots.push(self.download_dir());
        let known = self.lib.clone();
        self.scanning = true;
        self.work(move || Msg::Library(library::scan(&roots, &known)));
        cx.notify();
    }

    fn add_paths(&mut self, dropped: &[PathBuf], cx: &mut Context<Self>) {
        let mut files = vec![];
        for p in dropped {
            if p.is_dir() {
                if !self.state.folders.contains(p) {
                    self.state.folders.push(p.clone());
                }
            } else if library::is_audio(p) {
                files.push(library::read_track(p));
            }
        }
        self.dirty = true;
        if dropped.iter().any(|p| p.is_dir()) {
            self.rescan(cx);
        }
        if !files.is_empty() {
            // Loose files are played right away, without entering the library.
            self.play_list(files, 0, cx);
        }
    }

    /// Loads a headphone correction exported by AutoEq.
    fn pick_phones(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await
                && let Some(p) = p.first().cloned()
            {
                this.update(cx, |this, cx| {
                    this.load_phones(&p);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn load_phones(&mut self, p: &std::path::Path) {
        use crate::audio::dsp::Phones;
        let small = std::fs::metadata(p).is_ok_and(|m| m.len() < 100_000);
        let name = p.file_stem().map(|s| s.to_string_lossy().replace("ParametricEQ", "").replace("ParametricEq", "").trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "My headphones".into());
        match small.then(|| std::fs::read(p).ok()).flatten().and_then(|b| Phones::parse(&name, &String::from_utf8_lossy(&b))) {
            Some(phones) => {
                self.say(format!("Correction for {name} is on"));
                (self.state.dsp.phones, self.state.dsp.phones_on) = (Some(phones), true);
                self.push_dsp();
            }
            None => self.say("There are no filters in this file. Choose Equalizer APO parametric EQ on autoeq.app."),
        }
    }

    /// Finds out how loud files without ReplayGain tags are, one after another.
    fn measure_loudness(&mut self) {
        if !self.state.dsp.replay_gain || self.measuring {
            return;
        }
        let mut files: Vec<(String, PathBuf)> = self.lib.iter().filter(|t| t.gain_db.is_none()).filter_map(|t| match &t.source { Source::Local(p) => Some((t.id.clone(), p.clone())), _ => None }).collect();
        if files.is_empty() {
            return;
        }
        // What is about to play comes first.
        let soon: HashSet<&str> = self.state.queue.iter().skip(self.state.queue_pos).take(50).map(|t| t.id.as_str()).collect();
        files.sort_by_key(|f| !soon.contains(f.0.as_str()));
        self.measuring = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for part in files.chunks(8) {
                // A file that can't be measured is played as it is.
                let found = part.iter().map(|(id, p)| (id.clone(), crate::audio::loudness::measure(p).ok().flatten())).collect();
                if tx.send(Msg::Loudness(found, false)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Msg::Loudness(vec![], true));
        });
    }

    fn pick_folder(&mut self, for_downloads: bool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: !for_downloads, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                this.update(cx, |this, cx| {
                    if for_downloads {
                        this.state.download_dir = p.first().cloned();
                        this.dirty = true;
                        this.rescan(cx);
                    } else {
                        this.add_paths(&p, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn go(&mut self, v: View, cx: &mut Context<Self>) {
        if v.same(&self.view) {
            return;
        }
        let old = std::mem::replace(&mut self.view, v);
        self.history.push(old);
        if self.history.len() > 50 {
            self.history.remove(0);
        }
        self.entered(cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.history.pop() {
            self.view = v;
            self.entered(cx);
        }
    }

    fn entered(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.whole = None;
        self.visits += 1;
        match self.view.clone() {
            View::Remote(a) => self.open_remote(a),
            View::Sound => self.load_devices(),
            View::Home => self.sp_home(),
            View::Search => self.run_search(cx),
            View::Spotify => self.sp_home(),
            View::SpotifyList(l) => self.sp_open(&l),
            _ => {}
        }
        self.refresh_list(cx);
    }

    /// Follows the name of an artist or album.
    fn follow(&mut self, w: Way, cx: &mut Context<Self>) {
        match w {
            Way::Spotify(l) => self.go(View::SpotifyList(l), cx),
            Way::Artist(t) => match [&t.artist, &t.album_artist].into_iter().find(|n| self.artists.iter().any(|a| a.0 == **n)) {
                Some(n) => self.go(View::Artist(n.clone()), cx),
                None => self.look_for(&t.artist, &t, cx),
            },
            Way::Album(t) => {
                let key = t.album_key();
                if self.albums.iter().any(|a| a.key == key) { self.go(View::Album(key), cx) } else { self.look_for(&t.album, &t, cx) }
            }
        }
    }

    /// Searches the place `t` came from.
    fn look_for(&mut self, q: &str, t: &Track, cx: &mut Context<Self>) {
        self.search.update(cx, |i, cx| i.set_text(q, cx));
        self.kind = 0;
        self.tab = match t.source {
            Source::Audius { .. } if self.state.show_mp3 => Tab::Online,
            Source::Server { .. } => Tab::Server,
            Source::Archive { .. } => Tab::Concerts,
            Source::Local(_) => Tab::Mine,
            _ => self.first_tab(),
        };
        if self.view == View::Search { self.entered(cx) } else { self.go(View::Search, cx) }
    }

    fn first_tab(&self) -> Tab {
        match () {
            _ if self.sp.connected() => Tab::Spotify,
            _ if self.state.show_mp3 => Tab::Online,
            _ => Tab::Concerts,
        }
    }

    fn set_show_mp3(&mut self, on: bool, cx: &mut Context<Self>) {
        self.state.show_mp3 = on;
        self.dirty = true;
        if on {
            self.load_popular(self.genre);
        } else if self.tab == Tab::Online {
            self.tab = self.first_tab();
        }
        cx.notify();
    }

    fn load_popular(&mut self, genre: usize) {
        self.genre = genre;
        self.popular = Fetch::Loading;
        self.work(move || Msg::Popular(genre, sources::audius_popular(sources::GENRES[genre].1).map_err(|e| e.to_string())));
    }

    fn open_remote(&mut self, a: RemoteAlbum) {
        self.remote = Fetch::Loading;
        self.list = Default::default();
        let server = self.state.server.clone();
        self.work(move || {
            let r = match a.from {
                Origin::Archive => sources::archive_album(&a),
                Origin::Server => server.ok_or_else(|| anyhow::anyhow!("Can't connect to the server")).and_then(|s| s.album(&a.id)),
            };
            Msg::Remote(a.id, r.map_err(|e| e.to_string()))
        });
    }

    /// Rebuilds the track list shown by the current view.
    fn refresh_list(&mut self, cx: &mut Context<Self>) {
        let pick = |f: &dyn Fn(&Track) -> bool| self.lib.iter().filter(|t| f(t)).cloned().collect::<Vec<_>>();
        let ready = |f: &Fetch<Vec<Track>>| if let Fetch::Ready(t) = f { t.clone() } else { vec![] };
        let list = match &self.view {
            View::Popular => ready(&self.popular),
            View::Search => {
                let words: Vec<String> = fold(self.search.read(cx).text()).split_whitespace().map(String::from).collect();
                let mut own = if words.is_empty() { vec![] } else { pick(&|t| library::matches(t, &words)) };
                if self.tab == Tab::Online {
                    // The user's own files need no network, so they are there at once.
                    own.sort_by_key(|t| !words.iter().all(|w| fold(&t.title).contains(w.as_str())));
                    own.truncate(4);
                    own.extend(ready(&self.online));
                }
                own
            }
            View::Remote(_) => return,
            v => self.songs_of(v),
        };
        self.list = Rc::new(list);
        cx.notify();
    }

    /// Asks only the source whose tab is open. Older results stay on screen until new ones arrive.
    fn run_search(&mut self, cx: &mut Context<Self>) {
        self.query_due = None;
        let q = self.search.read(cx).text().split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        let slot = match self.tab {
            Tab::Online => 0,
            Tab::Concerts => 1,
            Tab::Server => 2,
            Tab::Mine => return,
            Tab::Spotify => {
                self.sp_search(q);
                return cx.notify();
            }
        };
        let failed = [matches!(self.online, Fetch::Failed(_)), matches!(self.archive, Fetch::Failed(_)), matches!(self.server, Fetch::Failed(_))][slot];
        if self.asked[slot].as_ref() == Some(&q) && !failed {
            return;
        }
        self.query_id += 1;
        let id = self.query_id;
        self.asked[slot] = Some(q.clone());
        match self.tab {
            Tab::Online => {
                if let Some(v) = self.recent_online.get(&q) {
                    self.online = Fetch::Ready(v);
                    self.refresh_list(cx);
                    return;
                }
                if !matches!(self.online, Fetch::Ready(_)) {
                    self.online = Fetch::Loading;
                }
                self.work(move || {
                    let r = if q.is_empty() { sources::audius_popular("") } else { sources::audius_search(&q) };
                    Msg::Online(id, q, r.map_err(|e| e.to_string()))
                });
            }
            Tab::Concerts => {
                if let Some(v) = self.recent_archive.get(&q) {
                    self.archive = Fetch::Ready(v);
                } else {
                    if !matches!(self.archive, Fetch::Ready(_)) {
                        self.archive = Fetch::Loading;
                    }
                    self.work(move || {
                        let r = sources::archive_search(&q).map_err(|e| e.to_string());
                        Msg::Archive(id, q, r)
                    });
                }
            }
            _ => match self.state.server.clone() {
                None => {
                    self.server = Fetch::Idle;
                    self.asked[2] = None;
                }
                Some(s) => {
                    if let Some(v) = self.recent_server.get(&q) {
                        self.server = Fetch::Ready(v);
                    } else {
                        if !matches!(self.server, Fetch::Ready(_)) {
                            self.server = Fetch::Loading;
                        }
                        self.work(move || {
                            let r = if q.is_empty() { s.newest().map(|a| (a, vec![])) } else { s.search(&q) };
                            Msg::Server(id, q, r.map_err(|e| e.to_string()))
                        });
                    }
                }
            },
        }
        cx.notify();
    }

    fn forget_server_results(&mut self) {
        self.server = Fetch::Idle;
        self.asked[2] = None;
        self.recent_server.0.clear();
        self.server_since = self.query_id;
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let [url, user, password] = self.login.each_ref().map(|i| i.read(cx).text().trim().to_string());
        let password = match (&self.state.server, password.is_empty()) {
            (Some(s), true) if s.user == user => s.password.clone(),
            _ => password,
        };
        if url.is_empty() || user.is_empty() || password.is_empty() {
            self.login_state = Fetch::Failed("Fill in the address, username and password".into());
            cx.notify();
            return;
        }
        let url = if url.contains("://") { url } else { format!("https://{url}") };
        let l = ServerLogin { url, user, password };
        self.login_state = Fetch::Loading;
        self.work(move || {
            let r = l.ping().map_err(|e| e.to_string());
            Msg::Login(l, r)
        });
        cx.notify();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.state.server.take() {
            sources::forget_password(&s);
        }
        self.login[2].update(cx, |i, cx| i.set_text("", cx));
        self.login_state = Fetch::Idle;
        self.forget_server_results();
        self.dirty = true;
        cx.notify();
    }

    // ---- playback --------------------------------------------------------

    fn play_list(&mut self, tracks: Vec<Track>, ix: usize, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        self.failed.clear();
        self.from = None;
        self.state.queue = tracks;
        self.unshuffled = None;
        let mut ix = ix.min(self.state.queue.len() - 1);
        if self.state.shuffle {
            self.unshuffled = Some(self.state.queue.clone());
            self.state.queue.swap(0, ix);
            ix = 0;
            shuffle(&mut self.state.queue[1..]);
        }
        self.play_at(ix, cx);
    }

    fn play_shuffled(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        self.state.shuffle = true;
        let ix = rng() % tracks.len().max(1);
        self.play_list(tracks, ix, cx);
    }

    fn play_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.play_from(ix, 0.0, cx);
    }

    fn play_from(&mut self, ix: usize, start: f64, cx: &mut Context<Self>) {
        let Some(t) = self.state.queue.get(ix).cloned() else { return };
        self.sp_leave();
        self.restored = false;
        self.token += 1;
        self.current_token = self.token;
        self.next = None;
        self.state.queue_pos = ix;
        self.dirty = true;
        self.set_current(ix);
        match self.playable(&t).request(self.token, start, self.state.server.as_ref()) {
            Ok(r) => self.engine.play(r),
            Err(e) => {
                self.engine.stop();
                self.say(e.to_string());
            }
        }
        self.track_visuals();
        cx.notify();
    }

    fn set_current(&mut self, ix: usize) {
        self.current = self.state.queue.get(ix).cloned();
        self.lyrics = None;
        self.lyrics_held = None;
        self.waves.kick();
    }

    /// Prefers the downloaded copy of a remote track.
    fn playable(&self, t: &Track) -> Track {
        let mut t = self.downloaded(t).cloned().unwrap_or_else(|| t.clone());
        if t.gain_db.is_none() && t.is_local() && let Some(l) = self.lib.iter().find(|l| l.id == t.id) {
            // Measured since the song was put in the queue.
            (t.gain_db, t.peak) = (l.gain_db, l.peak);
        }
        t
    }

    fn downloaded(&self, t: &Track) -> Option<&Track> {
        if t.is_local() {
            return None;
        }
        if let Some(crate::downloads::JobState::Done(p)) = self.downloads.state(&t.id) {
            return self.lib.iter().find(|l| l.source == Source::Local(p.clone()));
        }
        self.lib.iter().find(|l| {
            l.no == t.no && l.title == t.title && l.album == t.album && matches!(&l.source, Source::Local(p) if p.starts_with(self.download_dir()))
        })
    }

    /// Starts fetching a song before it is asked for.
    fn warm(&self, t: &Track, most: u64, secs: u64) {
        let t = self.playable(t);
        if !t.is_local()
            && let Ok(url) = t.url(self.state.server.as_ref())
        {
            net::warm(&url, &t.ext, most, secs);
        }
    }

    fn next_index(&self) -> Option<usize> {
        let (pos, len) = (self.state.queue_pos, self.state.queue.len());
        let ok = |i: &usize| self.state.queue.get(*i).is_some_and(|t| !self.failed.contains(&t.id));
        if self.state.repeat == Repeat::One && ok(&pos) {
            return Some(pos);
        }
        (pos + 1..len).find(ok).or_else(|| {
            if self.state.repeat == Repeat::Off { None } else { (0..len.min(pos + 1)).find(ok) }
        })
    }

    fn queue_next(&mut self) {
        let want = self.next_index().map(|i| (i, self.state.queue[i].id.clone()));
        if self.next.as_ref().map(|n| (n.1, n.2.clone())) == want {
            return;
        }
        match want {
            Some((ix, id)) => {
                self.token += 1;
                let t = self.playable(&self.state.queue[ix]);
                match t.request(self.token, 0.0, self.state.server.as_ref()) {
                    Ok(mut r) => {
                        let joined = self.current.as_ref().is_some_and(|c| c.album_key() == t.album_key() && t.no == c.no + 1);
                        r.blend = if joined { 0.0 } else { self.state.dsp.crossfade };
                        self.next = Some((self.token, ix, id));
                        self.engine.set_next(Some(r));
                        self.warm(&t, u64::MAX, 900);
                    }
                    Err(_) => {
                        self.next = None;
                        self.engine.set_next(None);
                    }
                }
            }
            None => {
                self.next = None;
                self.engine.set_next(None);
            }
        }
    }

    /// After any edit of the queue.
    fn queue_changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.queue_next();
        cx.notify();
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        match self.next_index() {
            Some(i) => self.play_at(i, cx),
            None => self.engine.stop(),
        }
    }

    fn skip(&mut self, cx: &mut Context<Self>) {
        if self.sp.front {
            return self.sp_skip(true);
        }
        let (pos, len) = (self.state.queue_pos, self.state.queue.len());
        if pos + 1 < len {
            self.play_at(pos + 1, cx);
        } else if self.state.repeat != Repeat::Off && len > 0 {
            self.play_at(0, cx);
        }
    }

    fn previous(&mut self, cx: &mut Context<Self>) {
        if self.sp.front {
            return self.sp_skip(false);
        }
        if self.status.position > 3.0 || self.state.queue_pos == 0 {
            if self.restored { self.play_at(self.state.queue_pos, cx) } else { self.seek(0.0) }
        } else {
            self.play_at(self.state.queue_pos - 1, cx);
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.sp.front {
            return self.sp_toggle(cx);
        }
        if self.current.is_none() {
            if !self.lib.is_empty() {
                self.play_shuffled(self.lib.clone(), cx);
            }
        } else if self.restored || (!self.status.playing && self.at_end()) {
            self.play_at(self.state.queue_pos, cx);
        } else {
            self.engine.set_playing(!self.status.playing);
        }
        cx.notify();
    }

    fn duration(&self) -> f64 {
        if self.sp.front {
            return self.sp.duration();
        }
        self.status.source.duration.filter(|d| *d > 0.0 && !self.restored).or(self.current.as_ref().map(|t| t.secs)).unwrap_or(0.0)
    }

    fn at(&self) -> f64 {
        if self.sp.front { self.sp.position() } else { self.status.position }
    }

    fn at_end(&self) -> bool {
        self.duration() > 0.0 && self.status.position >= self.duration() - 0.3
    }

    fn seek(&mut self, secs: f64) {
        if self.sp.front {
            return self.sp_seek(secs);
        }
        if self.restored || self.current.is_none() {
            return;
        }
        let end = self.duration();
        self.engine.seek(if end > 0.0 { secs.clamp(0.0, (end - 0.5).max(0.0)) } else { secs.max(0.0) });
        self.status.position = secs;
    }

    fn set_volume(&mut self, v: f64) {
        // The end of the slider means full scale, otherwise bit-perfect would be a matter of aim.
        let v = if v > 0.97 { 1.0 } else { v };
        self.state.dsp.volume = v.clamp(0.0, 1.0);
        self.push_dsp();
        self.sp_volume();
    }

    fn mute(&mut self) {
        match self.muted_from.take() {
            Some(v) if self.state.dsp.volume == 0.0 => self.set_volume(v),
            _ => {
                self.muted_from = Some(self.state.dsp.volume.max(0.05));
                self.set_volume(0.0);
            }
        }
    }

    fn push_dsp(&mut self) {
        self.engine.set_dsp(self.state.dsp.clone());
        self.dirty = true;
    }

    fn push_output(&mut self) {
        self.engine.set_output(self.state.output.clone());
        self.dirty = true;
        self.sp_restart();
    }

    fn load_devices(&self) {
        self.work(|| Msg::Devices(devices().unwrap_or_default()));
    }

    fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        if self.sp.front {
            return self.sp_shuffle();
        }
        self.state.shuffle = !self.state.shuffle;
        let pos = self.state.queue_pos;
        if self.state.shuffle {
            self.unshuffled = Some(self.state.queue.clone());
            if pos + 1 < self.state.queue.len() {
                shuffle(&mut self.state.queue[pos + 1..]);
            }
        } else if let Some(mut q) = self.unshuffled.take() {
            // Keep songs that were queued or removed in the meantime.
            let have: HashSet<&String> = self.state.queue.iter().map(|t| &t.id).collect();
            q.retain(|t| have.contains(&t.id));
            let had: HashSet<String> = q.iter().map(|t| t.id.clone()).collect();
            q.extend(self.state.queue.iter().filter(|t| !had.contains(&t.id)).cloned());
            let id = self.current.as_ref().map(|t| t.id.clone());
            self.state.queue_pos = q.iter().position(|t| Some(&t.id) == id.as_ref()).unwrap_or(0);
            self.state.queue = q;
        }
        self.queue_changed(cx);
    }

    fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        if self.sp.front {
            return self.sp_repeat();
        }
        self.state.repeat = match self.state.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
        self.queue_changed(cx);
    }

    fn enqueue(&mut self, tracks: Vec<Track>, next: bool, cx: &mut Context<Self>) {
        if self.current.is_none() {
            return self.play_list(tracks, 0, cx);
        }
        let n = tracks.len();
        let at = if next { self.state.queue_pos + 1 } else { self.state.queue.len() };
        self.state.queue.splice(at..at, tracks);
        self.say(if n == 1 { "Added to queue".into() } else { format!("Added to queue: {n}") });
        self.queue_changed(cx);
    }

    fn unqueue(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.state.queue.len() || ix == self.state.queue_pos {
            return;
        }
        self.state.queue.remove(ix);
        if ix < self.state.queue_pos {
            self.state.queue_pos -= 1;
        }
        self.queue_changed(cx);
    }

    fn clear_upcoming(&mut self, cx: &mut Context<Self>) {
        self.state.queue.truncate(self.state.queue_pos + 1);
        self.queue_changed(cx);
    }

    // ---- collections -----------------------------------------------------

    fn is_liked(&self, id: &str) -> bool {
        self.state.liked.iter().any(|t| t.id == id)
    }

    fn like(&mut self, t: &Track, cx: &mut Context<Self>) {
        if self.is_liked(&t.id) {
            self.state.liked.retain(|x| x.id != t.id);
        } else {
            self.state.liked.insert(0, t.clone());
        }
        self.dirty = true;
        self.refresh_list(cx);
    }

    fn download(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        let dir = self.download_dir();
        let todo: Vec<Track> = tracks.into_iter().filter(|t| t.can_download() && self.downloaded(t).is_none()).collect();
        self.say(match todo.len() {
            0 => "There's nothing new to download here".into(),
            1 => format!("Downloading {}", todo[0].title),
            n => format!("Downloading {}", songs(n)),
        });
        for t in todo {
            self.downloads.add(t, self.state.server.clone(), dir.clone());
        }
        cx.notify();
    }

    fn add_to_playlist(&mut self, id: u64, tracks: Vec<Track>, cx: &mut Context<Self>) {
        if let Some(p) = self.state.playlists.iter_mut().find(|p| p.id == id) {
            p.tracks.extend(tracks);
            let name = p.name.clone();
            self.say(format!("Added to {name}"));
            self.dirty = true;
            self.refresh_list(cx);
        }
    }

    fn remove_from_playlist(&mut self, id: u64, track: &str, cx: &mut Context<Self>) {
        if let Some(p) = self.state.playlists.iter_mut().find(|p| p.id == id)
            && let Some(i) = p.tracks.iter().position(|t| t.id == track)
        {
            p.tracks.remove(i);
            self.dirty = true;
            self.refresh_list(cx);
        }
    }

    fn open_dialog(&mut self, d: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &d {
            Dialog::Rename(id) => self.state.playlists.iter().find(|p| p.id == *id).map(|p| p.name.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        self.menu = None;
        self.name.update(cx, |i, cx| i.set_text(&text, cx));
        let focus = self.name.read(cx).focus.clone();
        window.focus(&focus, cx);
        self.dialog = Some(d);
        cx.notify();
    }

    fn confirm_dialog(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        match self.dialog.take() {
            Some(Dialog::NewPlaylist(tracks)) => {
                let name = if name.is_empty() { format!("Playlist {}", self.state.playlists.len() + 1) } else { name };
                let id = self.state.playlists.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                let stay = !tracks.is_empty();
                self.state.playlists.push(Playlist { id, name, tracks });
                if !stay {
                    self.go(View::Playlist(id), cx);
                }
            }
            Some(Dialog::Rename(id)) if !name.is_empty() => {
                if let Some(p) = self.state.playlists.iter_mut().find(|p| p.id == id) {
                    p.name = name;
                }
            }
            Some(Dialog::Delete(id)) => {
                self.state.playlists.retain(|p| p.id != id);
                self.history.retain(|v| *v != View::Playlist(id));
                if self.view == View::Playlist(id) {
                    self.view = View::Home;
                    self.entered(cx);
                }
            }
            _ => {}
        }
        self.dirty = true;
        cx.notify();
    }

    // ---- visuals ---------------------------------------------------------

    fn local_cover(&self, cover: Option<&str>) -> Option<String> {
        let c = cover?;
        if remote_cover(c) {
            self.covers.get(c).cloned().flatten()
        } else {
            Some(c.into())
        }
    }

    /// Path to show now; starts fetching remote art the first time it is needed.
    fn cover(&mut self, cover: Option<&str>) -> Option<String> {
        let c = cover?;
        if !remote_cover(c) {
            return Some(c.into());
        }
        if let Some(p) = self.covers.get(c) {
            return p.clone();
        }
        self.covers.insert(c.into(), None);
        let _ = self.cover_tx.send((c.into(), self.state.server.clone()));
        None
    }

    /// Recolours the room and loads the waveform and lyrics of the current track.
    fn track_visuals(&mut self) {
        let Some(t) = self.current.clone() else { return };
        let cover = self.cover(t.cover.as_deref());
        let key = cover.clone().unwrap_or_else(|| t.album_key());
        if key != self.tint {
            self.tint = key.clone();
            self.work(move || {
                let scene = Scene::new(cover.as_deref(), &key);
                Msg::Scene(key, Arc::new(scene))
            });
        }
        let t = self.playable(&t);
        let file = match &t.source {
            Source::Local(p) => Some(p.clone()),
            _ => t.url(self.state.server.as_ref()).ok().map(|u| net::cached_path(&u, &t.ext)),
        };
        if self.wave_for != t.id {
            self.wave_for = t.id.clone();
            self.wave = None;
            if let Some(f) = file.clone() {
                let id = t.id.clone();
                self.work(move || {
                    // A stream is complete once it has moved into the cache.
                    for _ in 0..600 {
                        if f.is_file() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Msg::Wave(id, waveform(&f, 600).ok())
                });
            }
        }
        if let (Source::Local(p), Some(cur)) = (t.source, &self.current) {
            let id = cur.id.clone();
            self.work(move || Msg::Lyrics(id, library::lyrics(&p)));
        }
    }

    fn accent(&self) -> Hsla {
        if self.tinted() { self.glass.borrow().accent() } else { rgb(0x6cb4ff).into() }
    }

    /// Whether what is on screen wears the colours of the cover.
    fn tinted(&self) -> bool {
        self.state.tinted || self.view == View::NowPlaying
    }

    // ---- pointer and keyboard --------------------------------------------

    fn drag_to(&mut self, d: Drag, at: Point<Pixels>, cx: &mut Context<Self>) {
        match d {
            Drag::Library => self.state.panels.0 = (f32::from(at.x) - 12.0).clamp(200.0, 420.0),
            Drag::Queue => self.state.panels.1 = (f32::from(self.window_w - at.x) - 12.0).clamp(230.0, 480.0),
            _ => {}
        }
        if matches!(d, Drag::Library | Drag::Queue) {
            self.dirty = true;
            return cx.notify();
        }
        let Some(b) = self.tracks_bounds.borrow().get(&d).copied() else { return };
        let x = ((at.x - b.left()) / b.size.width).clamp(0.0, 1.0);
        let y = ((at.y - b.top()) / b.size.height).clamp(0.0, 1.0);
        match d {
            Drag::Seek | Drag::BigSeek => self.drag_value = x,
            Drag::Lens | Drag::Library | Drag::Queue | Drag::Disc => {}
            Drag::Balance => {
                // The middle is easy to hit.
                let b = ((x as f64 * 2.0 - 1.0) * 20.0).round() / 20.0;
                self.state.dsp.balance = if b.abs() < 0.08 { 0.0 } else { b };
                self.push_dsp();
            }
            Drag::Volume => self.set_volume(x as f64),
            Drag::Eq(i) => {
                let db = ((0.5 - y as f64) * 28.0 * 2.0).round() / 2.0;
                self.state.dsp.eq[i] = db.clamp(-12.0, 12.0);
                self.state.dsp.eq_on = true;
                self.push_dsp();
            }
            Drag::Tone(i) => {
                let d = &mut self.state.dsp;
                let up = 1.0 - y as f64;
                match i {
                    // The middle is easy to hit.
                    0..3 => d.tone[i] = Some(((up * 2.0 - 1.0) * 8.0 * 2.0).round() / 2.0).filter(|v| v.abs() > 0.5).unwrap_or(0.0),
                    3 => d.width = (up * 20.0).round() / 20.0,
                    4 => d.boost = (up * 20.0).round() / 20.0,
                    _ => d.depth = (up * 20.0).round() / 20.0,
                }
                self.push_dsp();
            }
        }
        cx.notify();
    }

    fn start_drag(&mut self, d: Drag, at: Point<Pixels>, cx: &mut Context<Self>) {
        if matches!(d, Drag::Seek | Drag::BigSeek) && if self.sp.front { !self.sp.can_seek() } else { self.restored || self.current.is_none() } {
            return;
        }
        self.drag = Some(d);
        self.drag_to(d, at, cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(Drag::Seek | Drag::BigSeek) = self.drag.take() {
            self.seek(self.drag_value as f64 * self.duration());
            cx.notify();
        }
    }

    fn progress(&self) -> f32 {
        if let Some(Drag::Seek | Drag::BigSeek) = self.drag {
            return self.drag_value;
        }
        let d = self.duration();
        match d > 0.0 {
            true if self.sp.front => (self.sp.position() / d) as f32,
            true if !self.restored => (self.status.position / d) as f32,
            _ => 0.0,
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if key == "escape" {
            if self.dialog.take().is_some() || self.menu.take().is_some() {
            } else if self.view == View::NowPlaying {
                self.back(cx);
            }
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let ctrl = command_key(&m);
        match key {
            "f" | "k" if ctrl => {
                self.go(View::Search, cx);
                let f = self.search.read(cx).focus.clone();
                window.focus(&f, cx);
                return;
            }
            "m" if ctrl && cfg!(target_os = "macos") => return window.minimize_window(),
            "right" if ctrl => return self.skip(cx),
            "left" if ctrl => return self.previous(cx),
            _ => {}
        }
        let typing = std::iter::once(&self.search)
            .chain([&self.name])
            .chain(&self.login)
            .chain([&self.sp.field, &self.sp.key])
            .any(|i| i.read(cx).focus.is_focused(window));
        if typing || m.platform {
            return;
        }
        match key {
            "space" => self.toggle(cx),
            "right" => self.seek(self.at() + 5.0),
            "left" => self.seek(self.at() - 5.0),
            "up" => self.set_volume(self.state.dsp.volume + 0.05),
            "down" => self.set_volume(self.state.dsp.volume - 0.05),
            "m" => self.mute(),
            "s" => self.toggle_shuffle(cx),
            "r" => self.cycle_repeat(cx),
            "l" if self.sp.front => self.sp_like(cx),
            "l" => {
                if let Some(t) = self.current.clone() {
                    self.like(&t, cx);
                }
            }
            "backspace" => self.back(cx),
            _ => return,
        }
        cx.notify();
        cx.stop_propagation();
    }
}

fn shuffle<T>(v: &mut [T]) {
    for i in (1..v.len()).rev() {
        v.swap(i, rng() % (i + 1));
    }
}

pub fn songs(n: usize) -> String {
    format!("{n} {}", if n == 1 { "song" } else { "songs" })
}

/// Whether the key for shortcuts is held: Command on a Mac, Ctrl elsewhere.
fn command_key(m: &Modifiers) -> bool {
    // Ctrl+Alt is AltGr, which types Polish letters.
    if cfg!(target_os = "macos") { m.platform } else { m.control && !m.alt }
}

/// The window as Windows knows it.
fn handle(window: &Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

fn media_controls(window: &Window, tx: Sender<MediaControlEvent>) -> Option<MediaControls> {
    let mut m = MediaControls::new(PlatformConfig { display_name: "Slipcurrent", dbus_name: "slipcurrent", hwnd: handle(window) }).ok()?;
    m.attach(move |e| {
        let _ = tx.send(e);
    })
    .ok()?;
    Some(m)
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn repeated_searches_come_from_memory() {
        let mut r = super::Recent(vec![]);
        for i in 0..50 {
            r.put(&i.to_string(), i);
        }
        r.put("49", 7);
        assert_eq!((r.get("49"), r.get("0"), r.0.len()), (Some(7), None, 40));
    }

    #[test]
    fn plurals() {
        assert_eq!([0, 1, 2].map(super::songs), ["0 songs", "1 song", "2 songs"]);
    }
}
