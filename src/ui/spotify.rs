//! The Spotify corner of the app: its pages, its player bar and what they do.
//! Songs play in Soloist, Spotify's background player, and never enter
//! Slipcurrent's own queue, playlists or library.

use super::*;
use crate::soloist::{self, Cmd, Now, Stage};
use crate::spotify::{self, Client, Fault, Found, List, Page, Play, Song, Who};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Albums or singles of an artist, as far as they are here.
#[derive(Clone, Default)]
struct Shelved {
    items: Vec<List>,
    next: Option<u32>,
    busy: bool,
    error: Option<String>,
}

/// What an artist's page shows besides songs.
#[derive(Clone, Default)]
struct Profile {
    id: String,
    about: Option<List>,
    /// Albums, then singles and EPs.
    parts: [Shelved; 2],
}

pub(in crate::ui) struct Sp {
    pub field: Entity<TextInput>,
    pub key: Entity<TextInput>,
    login: Fetch<()>,
    cancel: Arc<AtomicBool>,
    client: Option<Arc<Client>>,
    /// Starts songs, one after another.
    starter: Option<Sender<Play>>,
    stage: Stage,
    player: Option<Sender<Cmd>>,
    /// Tells messages of the running player from those of an earlier one.
    round: u32,
    /// What was started last, to start it again after the player restarts.
    last: Option<Play>,
    /// The player has nothing loaded, so resuming means starting again.
    cold: bool,
    /// Start `last` as soon as the player is ready.
    pending: bool,
    /// A new song was asked for; until it arrives, news about this older one is ignored.
    awaiting: Option<(Option<String>, Instant)>,
    left: Option<Instant>,
    queue: Vec<Song>,
    details: Option<Song>,
    /// What the account has saved. Older contents stay while newer ones load.
    pub lib: spotify::Library,
    lists: Fetch<()>,
    lists_at: Instant,
    /// Asks for a Client ID although this build has one.
    own_id: bool,
    open: Option<String>,
    shown: Option<List>,
    /// The list that plays.
    source: Option<String>,
    songs: Fetch<Vec<Song>>,
    /// Beginnings of lists seen or about to be opened.
    known: Recent<Page>,
    warming: Option<String>,
    /// Play this list as soon as its songs are here.
    eager: Option<String>,
    /// On the way to a song that was picked in the queue.
    jump: Option<Jump>,
    total: u32,
    next: Option<u32>,
    more: bool,
    found: Fetch<Found>,
    asked: Option<String>,
    recent: Recent<Found>,
    /// More of this sort of results is on its way.
    widening: Option<usize>,
    profile: Profile,
    profiles: Recent<Profile>,
    /// Pictures of artists seen so far.
    faces: HashMap<String, String>,
    now: Option<Now>,
    now_at: Instant,
    liked: Option<(String, bool)>,
    /// Spotify is what the player bar and the keys control.
    pub front: bool,
}

/// Spotify cannot be sent to a song in its queue. Starting the list again from that song would
/// shuffle everything once more, so the songs before it are skipped, and the order stays.
struct Jump {
    /// What played when it began.
    from: Option<String>,
    /// The songs up to the one that is wanted, and how many of them were reached.
    path: Vec<String>,
    at: usize,
    since: Instant,
    again: bool,
    /// The last news from the way, for the case that it ends there.
    held: Option<Now>,
}

#[derive(PartialEq, Debug)]
enum Step {
    OnTheWay,
    There,
    /// Something else plays: the person did something, or Spotify knows better.
    Elsewhere,
}

impl Jump {
    fn step(&mut self, uri: Option<&str>) -> Step {
        let Some(uri) = uri else { return Step::OnTheWay };
        match (self.at..self.path.len()).find(|i| self.path[*i] == uri) {
            Some(i) if i + 1 == self.path.len() => Step::There,
            Some(i) => {
                (self.at, self.since) = (i + 1, Instant::now());
                Step::OnTheWay
            }
            None if self.from.as_deref() == Some(uri) || self.path[..self.at].iter().any(|p| p == uri) => Step::OnTheWay,
            None => Step::Elsewhere,
        }
    }
}

/// What to ask for to play one of these songs and then the others. With shuffle Spotify deals
/// them itself: it gets all of them, and which one is first.
fn play_of(songs: &[Song], from: usize, shuffle: bool) -> Play {
    // Spotify takes a hundred at once.
    let start = if shuffle { from.min(songs.len().saturating_sub(100)) } else { from };
    let uris = songs[start..].iter().take(100).map(|s| s.uri.clone()).collect();
    Play { context: None, uris, at: shuffle.then(|| songs[from].uri.clone()), position: 0.0 }
}

impl Sp {
    pub fn new(field: Entity<TextInput>, key: Entity<TextInput>) -> Self {
        Self {
            field,
            key,
            login: Fetch::Idle,
            cancel: Default::default(),
            client: None,
            starter: None,
            stage: Stage::Off,
            player: None,
            round: 0,
            last: None,
            cold: true,
            pending: false,
            awaiting: None,
            left: None,
            queue: vec![],
            details: None,
            lib: Default::default(),
            lists: Fetch::Idle,
            lists_at: Instant::now(),
            own_id: false,
            open: None,
            shown: None,
            songs: Fetch::Idle,
            known: Recent(vec![]),
            source: None,
            warming: None,
            eager: None,
            jump: None,
            total: 0,
            next: None,
            more: false,
            found: Fetch::Idle,
            asked: None,
            recent: Recent(vec![]),
            widening: None,
            profile: Default::default(),
            profiles: Recent(vec![]),
            faces: HashMap::new(),
            now: None,
            now_at: Instant::now(),
            liked: None,
            front: false,
        }
    }

    pub fn connected(&self) -> bool {
        self.client.is_some()
    }

    fn send(&self, c: Cmd) {
        if let Some(tx) = &self.player {
            let _ = tx.send(c);
        }
    }

    pub fn duration(&self) -> f64 {
        self.now.as_ref().and_then(|n| n.song.as_ref()).map_or(0.0, |s| s.secs)
    }

    pub fn position(&self) -> f64 {
        let Some(n) = &self.now else { return 0.0 };
        // Time stands still until the song that was asked for really starts.
        let runs = n.playing && self.awaiting.is_none();
        (n.position + if runs { self.now_at.elapsed().as_secs_f64() } else { 0.0 }).min(self.duration())
    }

    pub fn can_seek(&self) -> bool {
        self.now.as_ref().is_some_and(|n| n.can_seek && n.song.is_some())
    }

    /// Shuffle, repeat, and whether next and previous work.
    pub fn modes(&self) -> (bool, Repeat, bool, bool) {
        self.now.as_ref().map_or((false, Repeat::Off, false, false), |n| (n.shuffle, n.repeat, n.can_next, n.can_prev))
    }

    /// What Spotify says it delivers, and whether that is lossless.
    pub fn quality(&self) -> Option<(String, bool)> {
        self.now.as_ref().filter(|n| !n.quality.is_empty()).map(|n| (n.quality.clone(), n.lossless))
    }

    /// The current song and whether it is liked.
    pub fn song(&self) -> Option<(Song, bool)> {
        let s = self.now.as_ref()?.song.clone()?;
        let liked = self.liked.as_ref().is_some_and(|l| l.0 == s.uri && l.1);
        Some((s, liked))
    }

    /// Signed in, but songs can't play yet.
    pub fn unfinished(&self, set_up: bool) -> bool {
        self.connected() && !(self.stage == Stage::Ready || self.stage == Stage::Starting && set_up)
    }

    /// The picture of an artist, if one has been seen.
    pub fn face(&self, l: &List) -> Option<String> {
        l.cover.clone().or_else(|| self.faces.get(&l.uri).cloned())
    }

    fn remember_faces(&mut self, l: &[List]) {
        self.faces.extend(l.iter().filter_map(|a| Some((a.uri.clone(), a.cover.clone()?))));
    }

    fn uri(&self) -> Option<String> {
        Some(self.now.as_ref()?.song.as_ref()?.uri.clone())
    }

    /// The Web API knows more about a song than the player tells.
    fn known(&self, uri: &str) -> Option<Song> {
        let open = if let Fetch::Ready(l) = &self.songs { &l[..] } else { &[] };
        let found = if let Fetch::Ready(f) = &self.found { &f.songs[..] } else { &[] };
        open.iter().chain(found).chain(&self.details).find(|s| s.uri == uri).cloned()
    }
}

impl Shell {
    // ---- behaviour -------------------------------------------------------

    pub(in crate::ui) fn sp_restore(&mut self) {
        // Cover art from Spotify is only kept while the app runs.
        std::fs::remove_dir_all(paths::cache("spotify")).ok();
        if !self.state.spotify_id.is_empty()
            && let Some(c) = Client::restore(&self.state.spotify_id)
        {
            self.sp_attach(Arc::new(c));
            self.sp_home();
        }
    }

    fn sp_attach(&mut self, c: Arc<Client>) {
        let (tx, rx) = unbounded();
        let (client, out) = (c.clone(), self.tx.clone());
        std::thread::spawn(move || {
            spotify::starter(&client, &soloist::device_name(), &rx, |e| {
                let _ = out.send(Msg::Spotify(e));
            })
        });
        self.sp.starter = Some(tx);
        if self.state.spotify_player && self.sp.player.is_none() {
            self.sp_boot(None);
        }
        self.sp.client = Some(c);
        self.sp.lists = Fetch::Idle;
    }

    /// Starts the background player. A running one is closed first.
    fn sp_boot(&mut self, key: Option<String>) {
        let (tx, rx) = unbounded();
        self.sp.round += 1;
        self.sp.player = Some(tx);
        self.sp.stage = Stage::Starting;
        self.sp.cold = true;
        let (round, out) = (self.sp.round, self.tx.clone());
        let o = &self.state.output;
        let setup = soloist::Setup { device: o.device.clone(), exclusive: o.exclusive, volume: self.state.dsp.volume, quality: self.state.spotify_quality, loudness: self.state.spotify_loudness };
        std::thread::spawn(move || {
            soloist::run(key, setup, &rx, |e| {
                let _ = out.send(Msg::Spotify(spotify::Event::Player(round, e)));
            })
        });
    }

    pub(in crate::ui) fn sp_set_key(&mut self, cx: &mut Context<Self>) {
        let key = self.sp.key.read(cx).text().trim().to_string();
        if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            self.say("Paste the key from Spotify's Soloist page first");
        } else {
            self.sp.key.update(cx, |i, cx| i.set_text("", cx));
            self.sp_boot(Some(key));
        }
        cx.notify();
    }

    /// The sound card or its mode changed, and Soloist only takes those when it starts.
    pub(in crate::ui) fn sp_restart(&mut self) {
        if self.sp.player.is_none() || !self.state.spotify_player {
            return;
        }
        let again = self.sp.front && self.sp_playing();
        self.sp.last = self.sp_again();
        self.sp_boot(None);
        self.sp.pending = again;
    }

    /// What to start to carry on from the current song and position.
    fn sp_again(&self) -> Option<Play> {
        let Some(uri) = self.sp.uri() else { return self.sp.last.clone() };
        let position = self.sp.position();
        Some(match &self.sp.last {
            Some(p) if p.context.is_some() => Play { at: Some(uri), position, ..p.clone() },
            // Songs that were not played yet may stand before this one.
            Some(p) if p.uris.contains(&uri) && self.sp.modes().0 => Play { at: Some(uri), position, ..p.clone() },
            Some(p) if p.uris.contains(&uri) => Play { uris: p.uris.iter().skip_while(|u| **u != uri).cloned().collect(), position, ..p.clone() },
            _ => Play { context: None, uris: vec![uri], at: None, position },
        })
    }

    pub(in crate::ui) fn sp_volume(&self) {
        self.sp.send(Cmd::Volume(self.state.dsp.volume));
    }

    pub(in crate::ui) fn sp_seek(&mut self, secs: f64) {
        if !self.sp.can_seek() {
            return;
        }
        let to = secs.clamp(0.0, (self.sp.duration() - 0.5).max(0.0));
        if let Some(n) = &mut self.sp.now {
            n.position = to;
        }
        self.sp.now_at = Instant::now();
        self.sp.send(Cmd::Seek(to));
    }

    pub(in crate::ui) fn sp_media(&mut self) {
        let Some(s) = self.sp.now.as_ref().and_then(|n| n.song.clone()) else { return };
        let cover = self.local_cover(s.cover.as_deref()).map(|c| format!("file://{c}"));
        let progress = Some(MediaPosition(Duration::from_secs_f64(self.sp.position())));
        let playing = self.sp_playing();
        let Some(m) = &mut self.media else { return };
        let _ = m.set_metadata(MediaMetadata {
            title: Some(&s.title),
            artist: Some(&s.artist),
            album: Some(&s.album),
            cover_url: cover.as_deref(),
            duration: (s.secs > 0.0).then(|| Duration::from_secs_f64(s.secs)),
        });
        let _ = m.set_playback(if playing { MediaPlayback::Playing { progress } } else { MediaPlayback::Paused { progress } });
    }

    /// Runs a request in the background, if there is a sign-in to use.
    fn sp_ask(&self, f: impl FnOnce(&Client) -> spotify::Event + Send + 'static) {
        if let Some(c) = self.sp.client.clone() {
            self.work(move || Msg::Spotify(f(&c)));
        }
    }

    pub(in crate::ui) fn sp_connect(&mut self, cx: &mut Context<Self>) {
        let id = match spotify::BUILT_IN {
            Some(id) if !self.sp.own_id => id.to_string(),
            _ => self.sp.field.read(cx).text().trim().to_string(),
        };
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            self.sp.login = Fetch::Failed("A Client ID has 32 letters and digits. Copy it from your app's page in the Spotify dashboard.".into());
            return cx.notify();
        }
        self.state.spotify_id = id.clone();
        self.dirty = true;
        self.sp.login = Fetch::Loading;
        self.sp.cancel = Default::default();
        let (cancel, tx) = (self.sp.cancel.clone(), self.tx.clone());
        self.work(move || {
            let r = spotify::sign_in(&id, &cancel, |url| {
                let _ = tx.send(Msg::Spotify(spotify::Event::Open(url)));
            });
            Msg::Spotify(spotify::Event::SignIn(r.map(Arc::new)))
        });
        cx.notify();
    }

    /// Forgets the sign-in and everything that came from the account.
    fn sp_disconnect(&mut self, cx: &mut Context<Self>) {
        self.sp_drop(cx);
        self.state.spotify_player = false;
        self.dirty = true;
        std::thread::spawn(soloist::forget);
    }

    fn sp_drop(&mut self, cx: &mut Context<Self>) {
        self.sp_leave();
        Client::forget(&self.state.spotify_id);
        std::fs::remove_dir_all(paths::cache("spotify")).ok();
        self.covers.retain(|k, _| !k.starts_with(spotify::COVER));
        let round = self.sp.round + 1;
        self.sp = Sp::new(self.sp.field.clone(), self.sp.key.clone());
        self.sp.round = round;
        if self.tab == Tab::Spotify {
            self.tab = self.first_tab();
        }
        self.history.retain(|v| !matches!(v, View::SpotifyList(_)));
        self.view = View::Spotify;
        cx.notify();
    }

    fn sp_fault(&mut self, f: Fault, cx: &mut Context<Self>) {
        if f == Fault::SignedOut && self.sp.connected() {
            self.sp_drop(cx);
            self.sp.login = Fetch::Failed(f.to_string());
        }
        self.say(f.to_string());
    }

    pub(in crate::ui) fn sp_event(&mut self, e: spotify::Event, cx: &mut Context<Self>) {
        use spotify::Event::*;
        match e {
            Open(url) => cx.open_url(&url),
            SignIn(Ok(c)) if matches!(self.sp.login, Fetch::Loading) => {
                self.sp.login = Fetch::Idle;
                self.sp_attach(c);
                self.sp_home();
            }
            SignIn(Err(e)) if e != Fault::Cancelled => self.sp.login = Fetch::Failed(e.to_string()),
            SignIn(_) => {}
            Home(Ok(l)) => {
                self.sp.lib = l;
                self.sp.lists = Fetch::Ready(());
                self.sp.lists_at = Instant::now();
            }
            Home(Err(e)) => {
                // Something older to show is better than an error.
                self.sp.lists = if self.sp.lib.name.is_empty() { Fetch::Failed(e.to_string()) } else { Fetch::Idle };
                if e == Fault::SignedOut {
                    self.sp_fault(e, cx);
                }
            }
            Songs(id, from, r) => {
                if self.sp.warming.as_ref() == Some(&id) {
                    self.sp.warming = None;
                }
                if let Ok(p) = &r
                    && from == 0
                {
                    self.sp.known.put(&id, p.clone());
                }
                if self.sp.eager.as_ref() == Some(&id) {
                    self.sp.eager = None;
                    match &r {
                        Ok(p) if from == 0 => {
                            self.sp_play_songs(&p.songs.clone(), 0, cx);
                            self.sp.source = Some(id.clone());
                        }
                        Ok(_) => {}
                        Err(e) => self.say(e.to_string()),
                    }
                }
                if let Ok(p) = &r
                    && from == 0
                    && self.sp.front
                    && self.sp.source.as_ref() == Some(&id)
                    && let Some(n) = self.sp.now.as_mut().filter(|n| n.song.is_none() && !n.shuffle)
                {
                    // Started before its songs were known: this is what it began with.
                    n.song = p.songs.first().cloned();
                    self.sp_visuals();
                }
                if self.sp.open.as_ref() != Some(&id) {
                    return;
                }
                self.sp.more = false;
                match r {
                    Ok(Page { songs, total, next, about }) => {
                        if about.is_some() {
                            self.sp.shown = about;
                        }
                        self.sp.total = total;
                        self.sp.next = next;
                        match &mut self.sp.songs {
                            Fetch::Ready(l) if from > 0 => l.extend(songs),
                            s => *s = Fetch::Ready(songs),
                        }
                    }
                    Err(e) if from > 0 => self.sp_fault(e, cx),
                    Err(e) => self.sp.songs = Fetch::Failed(e.to_string()),
                }
            }
            Found(q, None, r) => {
                if let Ok(l) = &r {
                    self.sp.recent.put(&q, l.clone());
                    self.sp.remember_faces(&l.artists);
                }
                if self.sp.asked.as_ref() == Some(&q) {
                    self.sp.found = r.map_or_else(|e| Fetch::Failed(e.to_string()), Fetch::Ready);
                }
            }
            Found(q, Some(k), r) => {
                self.sp.widening = None;
                match (r, &mut self.sp.found) {
                    (Ok(new), Fetch::Ready(l)) if self.sp.asked.as_ref() == Some(&q) => {
                        // Spotify repeats itself now and then.
                        l.songs.extend(new.songs);
                        for (to, from) in [(&mut l.artists, &new.artists), (&mut l.albums, &new.albums)] {
                            from.iter().for_each(|x| if !to.iter().any(|y| y.uri == x.uri) { to.push(x.clone()) });
                        }
                        l.more[k] = new.more[k];
                        self.sp.recent.put(&q, l.clone());
                        self.sp.remember_faces(&new.artists);
                    }
                    (Err(e), _) => self.sp_fault(e, cx),
                    _ => {}
                }
            }
            About(id, r) => {
                if let Ok(l) = r {
                    self.sp.remember_faces(std::slice::from_ref(&l));
                    if self.sp.profile.id == id {
                        self.sp.profile.about = Some(l);
                        self.sp_keep_profile();
                    }
                }
            }
            Releases(id, k, from, r) => {
                if self.sp.profile.id != id {
                    return;
                }
                let part = &mut self.sp.profile.parts[k];
                part.busy = false;
                match r {
                    Ok((items, next)) => {
                        part.error = None;
                        part.next = next;
                        if from == 0 {
                            part.items.clear();
                        }
                        items.into_iter().for_each(|x| if !part.items.iter().any(|y| y.uri == x.uri) { part.items.push(x) });
                    }
                    Err(e) => part.error = Some(e.to_string()),
                }
                self.sp_keep_profile();
            }
            Liked(uri, Ok(on)) => self.sp.liked = Some((uri, on)),
            Liked(_, Err(e)) | Saved(_, Err(e)) => self.sp_fault(e, cx),
            Saved(uri, Ok(on)) => {
                self.sp.liked = Some((uri, on));
                let n = &mut self.sp.lib.liked;
                *n = if on { *n + 1 } else { n.saturating_sub(1) };
                self.sp.known.0.retain(|k| !k.0.is_empty());
                if self.sp.open.as_deref() == Some("") {
                    // The list on screen, or the one opened next, has to show it.
                    self.sp.open = None;
                    if self.view == View::SpotifyList(List::liked()) {
                        self.sp_open(&List::liked());
                    }
                }
            }
            Details(s) => {
                if let Some(n) = &mut self.sp.now
                    && n.song.as_ref().is_some_and(|x| x.uri == s.uri)
                {
                    n.song = Some(s.clone());
                }
                self.sp.details = Some(s);
            }
            Player(round, e) if round == self.sp.round => match e {
                soloist::Event::Stage(s) => self.sp_stage(s),
                soloist::Event::Now(n) => self.sp_now(n),
                soloist::Event::Queue(q) => {
                    let q: Vec<Song> = q.into_iter().map(|s| self.sp.known(&s.uri).unwrap_or(s)).collect();
                    // On the way to a song the ones before it still count as waiting.
                    let gone = self.sp.jump.as_ref().and_then(|j| j.path.last()).and_then(|t| q.iter().position(|s| s.uri == *t)).map_or(0, |i| i + 1);
                    self.sp.queue = q.into_iter().skip(gone).collect();
                }
                soloist::Event::Error(e) => self.say(e),
            },
            Player(..) => {}
            Failed(e) => {
                self.sp.awaiting = None;
                self.sp.cold = true;
                if let Some(n) = &mut self.sp.now {
                    n.playing = false;
                }
                self.sp_fault(e, cx);
            }
        }
    }

    fn sp_stage(&mut self, s: Stage) {
        if s == Stage::Ready {
            self.state.spotify_player = true;
            self.dirty = true;
            if let Some(c) = self.sp.client.clone() {
                // Known beforehand, the first song starts one request sooner.
                std::thread::spawn(move || c.find(&soloist::device_name()));
            }
            if std::mem::take(&mut self.sp.pending)
                && let Some(p) = self.sp.last.clone()
            {
                self.sp_ask_for(p);
            }
        } else {
            let at = self.sp.position();
            if s == Stage::Starting && self.sp.stage == Stage::Ready && self.sp.front && self.sp_playing() {
                // It stopped by itself: carry on from here once it is back.
                self.sp.last = self.sp_again();
                self.sp.pending = true;
            }
            self.sp.cold = true;
            if let Some(n) = &mut self.sp.now {
                n.position = at;
                n.playing = self.sp.pending && !matches!(s, Stage::Failed(_));
                n.active = false;
            }
            self.sp.now_at = Instant::now();
        }
        if let Stage::Failed(e) = &s {
            self.sp.pending = false;
            self.sp.player = None;
            self.say(e.clone());
        }
        self.sp.stage = s;
    }

    fn sp_now(&mut self, mut n: Now) {
        let uri = n.song.as_ref().map(|s| s.uri.clone());
        if let Some(j) = &mut self.sp.jump {
            if j.step(uri.as_deref()) == Step::OnTheWay {
                j.held = Some(n);
                return;
            }
            self.sp.jump = None;
        }
        if let Some((old, since)) = &self.sp.awaiting
            && since.elapsed() < Duration::from_secs(12)
            && (uri.is_none() || uri == *old)
        {
            return;
        }
        if uri.is_none() && self.sp.cold && self.sp.uri().is_some() {
            // A player that has just started has nothing to say about the song on screen.
            return;
        }
        self.sp.awaiting = None;
        if !self.sp.front {
            // Someone picked this player in a Spotify app. Right after leaving it's only an echo.
            let echo = self.sp.left.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
            if !n.playing || !n.active || echo {
                return;
            }
            self.sp_front();
        }
        self.sp.cold = !n.active;
        let mut lookup = None;
        if let (Some(uri), Some(s)) = (&uri, &mut n.song) {
            if let Some(full) = self.sp.known(uri) {
                *s = full;
            } else if s.by.iter().all(|w| w.uri.is_empty())
                && let Some(id) = uri.strip_prefix("spotify:track:").map(String::from)
            {
                lookup = Some(id);
            }
        }
        let same = self.sp.uri() == uri;
        self.sp.now = Some(n);
        self.sp_visuals();
        self.sp.now_at = Instant::now();
        if let (Some(id), false, Some(c)) = (lookup, same, self.sp.client.clone()) {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                if let Ok(s) = c.song(&id) {
                    let _ = tx.send(Msg::Spotify(spotify::Event::Details(s)));
                }
            });
        }
        if let Some(uri) = uri.filter(|u| u.starts_with("spotify:track:"))
            && self.sp.liked.as_ref().is_none_or(|l| l.0 != uri)
        {
            self.sp.liked = Some((uri.clone(), false));
            self.sp_ask(move |c| spotify::Event::Liked(uri.clone(), c.is_liked(&uri)));
        }
    }

    pub(in crate::ui) fn sp_home(&mut self) {
        let fresh = match self.sp.lists {
            Fetch::Loading => true,
            Fetch::Ready(_) => self.sp.lists_at.elapsed() < Duration::from_secs(180),
            _ => false,
        };
        if self.sp.connected() && !fresh {
            self.sp.lists = Fetch::Loading;
            self.sp_ask(|c| spotify::Event::Home(c.home()));
        }
    }

    /// Asks for the picture, albums and singles of an artist.
    fn sp_profile(&mut self, l: &List) {
        if self.sp.profile.id != l.id {
            self.sp.profile = self.sp.profiles.get(&l.id).unwrap_or(Profile { id: l.id.clone(), ..Default::default() });
        }
        if self.sp.profile.about.is_none() {
            let id = l.id.clone();
            self.sp_ask(move |c| {
                let r = c.about(&id);
                spotify::Event::About(id, r)
            });
        }
        for k in 0..2 {
            let p = &self.sp.profile.parts[k];
            if p.items.is_empty() && (p.error.is_some() || self.sp.profile.about.is_none()) {
                self.sp_releases(k);
            }
        }
    }

    /// The next albums (0) or singles (1) of the artist on screen.
    fn sp_releases(&mut self, k: usize) {
        let id = self.sp.profile.id.clone();
        let part = &mut self.sp.profile.parts[k];
        if part.busy {
            return;
        }
        (part.busy, part.error) = (true, None);
        let from = part.next.unwrap_or(0);
        self.sp_ask(move |c| {
            let r = c.releases(&id, k == 1, from);
            spotify::Event::Releases(id, k, from, r)
        });
    }

    /// Keeps a finished profile, so that coming back to it costs nothing.
    fn sp_keep_profile(&mut self) {
        let p = &self.sp.profile;
        if p.about.is_some() && p.parts.iter().all(|x| !x.busy && x.error.is_none()) {
            self.sp.profiles.put(&p.id.clone(), p.clone());
        }
    }

    pub(in crate::ui) fn sp_open(&mut self, l: &List) {
        if l.is_artist() {
            self.sp_profile(l);
        }
        if self.sp.open.as_ref() == Some(&l.id) && matches!(self.sp.songs, Fetch::Ready(_) | Fetch::Loading) {
            return;
        }
        self.sp.open = Some(l.id.clone());
        self.sp.shown = Some(l.clone());
        self.sp.more = false;
        if let Some(p) = self.sp.known.get(&l.id) {
            (self.sp.songs, self.sp.next, self.sp.total) = (Fetch::Ready(p.songs), p.next, p.total);
            self.sp.shown = p.about.or(self.sp.shown.take());
            return;
        }
        self.sp.songs = Fetch::Loading;
        self.sp.next = None;
        self.sp.total = 0;
        if self.sp.warming.as_ref() == Some(&l.id) {
            // Already on its way.
            return;
        }
        let l = l.clone();
        self.sp_ask(move |c| {
            let r = c.songs(&l, 0);
            spotify::Event::Songs(l.id, 0, r)
        });
    }

    /// Fetches the first songs of a list before it is opened.
    pub(in crate::ui) fn sp_warm(&mut self, l: &List) {
        if self.sp.connected() && self.sp.open.as_ref() != Some(&l.id) && self.sp.warming.is_none() && self.sp.known.get(&l.id).is_none() {
            self.sp.warming = Some(l.id.clone());
            let l = l.clone();
            self.sp_ask(move |c| {
                let r = c.songs(&l, 0);
                spotify::Event::Songs(l.id, 0, r)
            });
        }
    }

    /// Plays a list from wherever it is shown, without opening it.
    pub(in crate::ui) fn sp_play_now(&mut self, l: &List, cx: &mut Context<Self>) {
        let songs = match &self.sp.songs {
            Fetch::Ready(s) if self.sp.open.as_ref() == Some(&l.id) => Some(s.clone()),
            _ => self.sp.known.get(&l.id).map(|p| p.songs),
        };
        let single = l.uri.is_empty() || l.is_artist();
        match songs {
            // Liked songs and artists can only be played song by song.
            None if single => {
                self.sp.eager = Some(l.id.clone());
                let coming = self.sp.warming.as_ref() == Some(&l.id) || self.sp.open.as_ref() == Some(&l.id) && matches!(self.sp.songs, Fetch::Loading);
                if !coming {
                    let l = l.clone();
                    self.sp_ask(move |c| {
                        let r = c.songs(&l, 0);
                        spotify::Event::Songs(l.id, 0, r)
                    });
                }
                return;
            }
            Some(s) if single => self.sp_play_songs(&s, 0, cx),
            s => {
                self.sp_start(Play { context: Some(l.uri.clone()), uris: vec![], at: None, position: 0.0 }, s.and_then(|s| s.into_iter().next()), cx);
                self.sp_warm(l);
            }
        }
        self.sp.source = Some(l.id.clone());
        cx.notify();
    }

    fn sp_more(&mut self) {
        let (Some(from), Some(l), false) = (self.sp.next, self.sp.shown.clone(), self.sp.more) else { return };
        self.sp.more = true;
        self.sp_ask(move |c| {
            let r = c.songs(&l, from);
            spotify::Event::Songs(l.id, from, r)
        });
    }

    pub(in crate::ui) fn sp_search(&mut self, q: String) {
        if self.sp.asked.as_ref() == Some(&q) && !matches!(self.sp.found, Fetch::Failed(_)) {
            return;
        }
        self.sp.asked = Some(q.clone());
        self.sp.widening = None;
        if q.is_empty() {
            self.sp.found = Fetch::Idle;
        } else if let Some(l) = self.sp.recent.get(&q) {
            self.sp.found = Fetch::Ready(l);
        } else {
            if !matches!(self.sp.found, Fetch::Ready(_)) {
                self.sp.found = Fetch::Loading;
            }
            self.sp_ask(move |c| {
                let r = c.search(&q, None, 0);
                spotify::Event::Found(q, None, r)
            });
        }
    }

    /// More songs (0), artists (1) or albums (2) for the search on screen.
    fn sp_widen(&mut self, k: usize) {
        let (Fetch::Ready(f), Some(q), None) = (&self.sp.found, self.sp.asked.clone(), self.sp.widening) else { return };
        // Results come in tens, some of which can't be shown.
        let from = [f.songs.len(), f.artists.len(), f.albums.len()][k].div_ceil(10) as u32 * 10;
        if !f.more[k] || from >= 990 {
            return;
        }
        self.sp.widening = Some(k);
        self.sp_ask(move |c| {
            let r = c.search(&q, Some(k), from);
            spotify::Event::Found(q, Some(k), r)
        });
    }

    /// Hands the player bar to Spotify and silences Slipcurrent.
    fn sp_front(&mut self) {
        self.engine.yield_device();
        self.sp.front = true;
    }

    /// Hands the player bar back. The two never play at once.
    pub(in crate::ui) fn sp_leave(&mut self) {
        self.sp.eager = None;
        if self.sp.front {
            self.sp.last = self.sp_again();
            self.sp.front = false;
            self.sp.pending = false;
            self.sp.left = Some(Instant::now());
            self.sp.send(Cmd::Release);
            self.track_visuals();
        }
    }

    fn sp_ask_for(&mut self, p: Play) {
        self.sp.awaiting.get_or_insert((None, Instant::now()));
        self.sp.cold = false;
        if let Some(tx) = &self.sp.starter {
            let _ = tx.send(p);
        }
    }

    /// Plays `p`; `song` is what it will begin with, if known.
    fn sp_start(&mut self, p: Play, song: Option<Song>, cx: &mut Context<Self>) {
        let ready = match self.sp.stage {
            Stage::Ready => true,
            Stage::Starting if self.state.spotify_player => false,
            _ => {
                self.say("Set up playback first. It takes a minute and is only needed once.");
                if self.view != View::Spotify {
                    self.go(View::Spotify, cx);
                }
                return;
            }
        };
        self.sp.eager = None;
        self.sp.jump = None;
        // The new order is only known once Spotify tells it.
        self.sp.queue.clear();
        let old = self.sp.uri();
        let (active, shuffle, repeat) = self.sp.now.as_ref().map_or((false, false, Repeat::Off), |n| (n.active, n.shuffle, n.repeat));
        self.sp_front();
        self.sp.awaiting = Some((old.filter(|o| song.as_ref().is_none_or(|s| s.uri != *o)), Instant::now()));
        self.sp.now = Some(Now { song, playing: true, position: p.position, active, shuffle, repeat, ..Default::default() });
        self.sp.now_at = Instant::now();
        self.sp.liked = None;
        self.sp.last = Some(p.clone());
        self.sp.pending = !ready;
        if ready {
            self.sp_ask_for(p);
        }
    }

    /// Plays a playlist from the start or from one of its songs.
    fn sp_play_list(&mut self, l: &List, from: Option<usize>, cx: &mut Context<Self>) {
        let songs = if let Fetch::Ready(s) = &self.sp.songs { s.clone() } else { vec![] };
        // Spotify can't start liked songs or an artist from a chosen song.
        if l.uri.is_empty() || l.is_artist() && (from.is_some() || !songs.is_empty()) {
            let any = if self.sp.modes().0 { super::rng() % songs.len().max(1) } else { 0 };
            self.sp_play_songs(&songs, from.unwrap_or(any), cx);
            self.sp.source = Some(l.id.clone());
            return;
        }
        // With shuffle any song may be the first one. Picked here, it is known right away.
        let from = from.or_else(|| (self.sp.modes().0 && !songs.is_empty()).then(|| super::rng() % songs.len()));
        let first = songs.get(from.unwrap_or(0)).cloned();
        let at = from.and(first.as_ref()).map(|s| s.uri.clone());
        self.sp_start(Play { context: Some(l.uri.clone()), uris: vec![], at, position: 0.0 }, first, cx);
        self.sp.source = Some(l.id.clone());
    }

    /// Whether Spotify plays this list.
    pub(in crate::ui) fn sp_from(&self, l: &List) -> bool {
        self.sp.front && self.sp.source.as_ref() == Some(&l.id)
    }

    fn sp_play_songs(&mut self, songs: &[Song], from: usize, cx: &mut Context<Self>) {
        let Some(first) = songs.get(from).cloned() else { return };
        self.sp.source = None;
        self.sp_start(play_of(songs, from, self.sp.modes().0), Some(first), cx);
    }

    pub(in crate::ui) fn sp_toggle(&mut self, cx: &mut Context<Self>) {
        let position = self.sp.position();
        if self.sp.cold
            && !self.sp_playing()
            && let Some(p) = self.sp_again()
        {
            let song = self.sp.now.as_ref().and_then(|n| n.song.clone());
            return self.sp_start(p, song, cx);
        }
        if let Some(n) = &mut self.sp.now {
            n.playing = !n.playing;
            n.position = position;
            let on = n.playing;
            self.sp.now_at = Instant::now();
            if self.sp.pending {
                self.sp.pending = on;
            } else {
                self.sp.send(if on { Cmd::Resume } else { Cmd::Pause });
            }
        }
        cx.notify();
    }

    pub(in crate::ui) fn sp_playing(&self) -> bool {
        self.sp.now.as_ref().is_some_and(|n| n.playing)
    }

    pub(in crate::ui) fn sp_skip(&mut self, forward: bool) {
        let ok = self.sp.now.as_ref().is_some_and(|n| if forward { n.can_next } else { n.can_prev });
        if ok {
            self.sp.send(if forward { Cmd::Next } else { Cmd::Previous });
        }
    }

    pub(in crate::ui) fn sp_like(&mut self, cx: &mut Context<Self>) {
        let Some(uri) = self.sp.now.as_ref().and_then(|n| n.song.as_ref()).map(|s| s.uri.clone()) else { return };
        let on = !self.sp.liked.as_ref().is_some_and(|l| l.0 == uri && l.1);
        self.sp_ask(move |c| {
            let r = c.set_liked(&uri, on);
            spotify::Event::Saved(uri, r)
        });
        cx.notify();
    }

    pub(in crate::ui) fn sp_shuffle(&mut self) {
        if let Some(n) = &mut self.sp.now {
            n.shuffle = !n.shuffle;
            let on = n.shuffle;
            self.sp.send(Cmd::Shuffle(on));
        }
    }

    pub(in crate::ui) fn sp_repeat(&mut self) {
        if let Some(n) = &mut self.sp.now {
            n.repeat = match n.repeat {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            };
            let r = n.repeat;
            self.sp.send(Cmd::Repeat(r));
        }
    }

    /// Plays something that is waiting in the queue, and what follows it.
    fn sp_jump(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(song) = self.sp.queue.get(ix).cloned() else { return };
        let shuffle = self.sp.modes().0;
        let live = self.sp.front && self.sp.stage == Stage::Ready && !self.sp.cold && self.sp.awaiting.is_none();
        let from = self.sp.uri();
        if live && let Some(n) = self.sp.now.as_mut().filter(|n| n.active && n.can_next) {
            let paused = !std::mem::replace(&mut n.playing, true);
            (n.song, n.position) = (Some(song), 0.0);
            let path: Vec<String> = self.sp.queue.drain(..=ix).map(|s| s.uri).collect();
            for _ in &path {
                self.sp.send(Cmd::Next);
            }
            if paused {
                self.sp.send(Cmd::Resume);
            }
            match &mut self.sp.jump {
                Some(j) => { j.path.extend(path); (j.since, j.again) = (Instant::now(), false) }
                None => self.sp.jump = Some(Jump { from, path, at: 0, since: Instant::now(), again: false, held: None }),
            }
            self.sp.now_at = Instant::now();
            self.sp.liked = None;
            self.sp_visuals();
            return cx.notify();
        }
        let p = match self.sp.last.clone() {
            Some(p) if p.context.is_some() || shuffle && p.uris.contains(&song.uri) => Play { at: Some(song.uri.clone()), position: 0.0, ..p },
            _ => Play { context: None, uris: self.sp.queue[ix..].iter().map(|s| s.uri.clone()).collect(), at: None, position: 0.0 },
        };
        self.sp_start(p, Some(song), cx);
        cx.notify();
    }

    /// Looks after a jump that does not get on. Returns whether something changed.
    pub(in crate::ui) fn sp_watch(&mut self) -> bool {
        let Some(j) = self.sp.jump.as_mut().filter(|j| j.since.elapsed() > Duration::from_millis(2500)) else { return false };
        if !j.again {
            // Some of the steps were lost.
            (j.again, j.since) = (true, Instant::now());
            for _ in j.at..j.path.len() {
                self.sp.send(Cmd::Next);
            }
            return false;
        }
        let held = self.sp.jump.take().and_then(|j| j.held);
        if let Some(n) = held {
            self.sp_now(n);
        }
        true
    }

    /// Colours the window after the song Spotify plays.
    pub(in crate::ui) fn sp_visuals(&mut self) {
        let Some(s) = self.sp.now.as_ref().and_then(|n| n.song.clone()) else { return };
        let Some(cover) = self.cover(s.cover.as_deref()) else { return };
        if self.sp.front && cover != self.tint {
            self.tint = cover.clone();
            self.work(move || Msg::Scene(cover.clone(), Arc::new(Scene::new(Some(&cover), ""))));
        }
    }

    // ---- drawing ---------------------------------------------------------

    /// Spotify asks for a link to its page wherever its content is shown.
    fn sp_link(id: impl Into<ElementId>, url: String, cx: &mut Cx) -> Stateful<Div> {
        pill(id, None, "View on Spotify", false).on_click(cx.listener(move |_, _, _, cx| {
            cx.stop_propagation();
            cx.open_url(&url)
        }))
    }

    pub(super) fn sp_page(&mut self, cx: &mut Cx) -> AnyElement {
        if !self.sp.connected() {
            return self.sp_setup(cx);
        }
        let name = self.sp.lib.name.clone();
        let setup = self.sp_player_setup(cx);
        let ready = setup.is_none();
        Self::scroll("sp-account")
            .child(div().child(heading("Spotify")).child(note(if name.is_empty() { "Connected".to_string() } else { format!("Connected as {name}") })))
            .children(setup)
            .when(ready, |d| d.child(note("Everything is set up. Your playlists, albums and artists are in the library on the left.")))
            .children(if let Fetch::Failed(e) = &self.sp.lists { Some(self.retry("re-sp", &e.clone(), cx, |s, _| s.sp_home())) } else { None })
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(Self::sp_link("sp-open", "https://open.spotify.com".into(), cx))
                    .child(pill("sp-out", None, "Disconnect", false).on_click(cx.listener(|this, _, _, cx| this.sp_disconnect(cx)))),
            )
            .into_any_element()
    }

    /// Spotify on the Home page: liked songs, playlists and albums.
    pub(super) fn sp_shelves(&mut self, cx: &mut Cx) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = self.sp_player_setup(cx).map(IntoElement::into_any_element).into_iter().collect();
        if self.sp.lib.name.is_empty() {
            out.push(match &self.sp.lists {
                Fetch::Failed(e) => self.retry("re-sp-home", &e.clone(), cx, |s, _| s.sp_home()).into_any_element(),
                _ => self.blanks(1).into_any_element(),
            });
            return out;
        }
        let cols = if self.page_w > 760.0 { 4 } else { 2 };
        let w = ((self.page_w - 10.0 * (cols as f32 - 1.0)) / cols as f32).floor();
        let lists: Vec<List> = std::iter::once(List::liked()).chain(self.sp.lib.lists.iter().cloned()).take(cols * 2).collect();
        let tiles: Vec<_> = lists
            .into_iter()
            .enumerate()
            .map(|(i, l)| {
                let pic = if i == 0 {
                    mark("heart-on", 42., 8., self.accent())
                } else {
                    art(self.cover(l.cover.as_deref()), &l.id, 42., 4., false)
                };
                div()
                    .rounded(px(10.))
                    .bg(ink(0.055))
                    .pl(px(7.))
                    .id(("sp-tile", i))
                    .w(px(w))
                    .h(px(56.))
                    .pr(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(0.10)))
                    .child(pic)
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(l.title.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(View::SpotifyList(l.clone()), cx)))
            })
            .collect();
        out.push(div().flex().flex_none().flex_wrap().gap(px(10.)).children(tiles).into_any_element());
        let (n, _) = self.fit();
        let more: Vec<List> = self.sp.lib.lists.iter().skip(cols * 2 - 1).take(n).cloned().collect();
        let albums: Vec<List> = self.sp.lib.albums.iter().take(n).cloned().collect();
        for (title, tag, l) in [("Your albums", "sp-alb", albums), ("More playlists", "sp-more", more)] {
            if !l.is_empty() {
                let (head, all) = Self::shelf_head(title, "sp-all-alb");
                let head = head.when(tag == "sp-alb" && self.sp.lib.albums.len() > n, |d| d.child(all.on_click(cx.listener(|this, _, _, cx| this.go(View::SpotifyAlbums, cx)))));
                let cards = self.sp_cards(tag, l, cx);
                out.push(div().flex().flex_col().flex_none().gap(px(14.)).child(head).child(cards).into_any_element());
            }
        }
        out
    }

    fn sp_cards(&mut self, tag: impl Into<SharedString>, lists: Vec<List>, cx: &mut Cx) -> Div {
        let (w, tag) = (self.fit().1, tag.into());
        // On an artist's page everyone knows whose albums these are.
        let own = matches!(&self.view, View::SpotifyList(l) if l.is_artist());
        let cards = lists
            .into_iter()
            .enumerate()
            .map(|(i, l)| {
                let year = |s: &str| if l.year.is_empty() { s.to_string() } else { format!("{}{}{s}", l.year, if s.is_empty() { "" } else { " · " }) };
                let sub = match () {
                    _ if own => div().truncate().child(year(l.sort)),
                    _ if !l.by.is_empty() => {
                        let names = self.names("card-by", Self::sp_by(&l.by, &l.owner), cx);
                        div().flex().min_w_0().child(names).when(!l.year.is_empty(), |d| d.child(div().flex_none().child(format!(" · {}", l.year))))
                    }
                    _ if l.owner.is_empty() => div().truncate().child(songs(l.total as usize)),
                    _ => div().truncate().child(l.owner.clone()),
                };
                div()
                    .id((tag.clone(), i))
                    .w(px(w))
                    .flex_none()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.86))
                    .child(art(self.cover(l.cover.as_deref()), &l.id, w, 8., true))
                    .child(div().mt(px(10.)).truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(l.title.clone()))
                    .child(sub.text_size(px(12.5)).text_color(ink(SOFT)))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(View::SpotifyList(l.clone()), cx)))
            })
            .collect();
        Self::row_of(cards)
    }

    /// Names of a song's artists, each leading to their page.
    pub(super) fn sp_by(by: &[Who], all: &str) -> Vec<(String, Option<Way>)> {
        if by.is_empty() {
            return vec![(all.to_string(), None)];
        }
        by.iter().map(|w| (w.name.clone(), List::artist(w).map(Way::Spotify))).collect()
    }

    /// Every album saved on Spotify.
    pub(super) fn sp_albums_page(&mut self, cx: &mut Cx) -> AnyElement {
        let n = self.sp.lib.albums.len();
        let (cols, w) = self.fit();
        let head = div().flex_none().child(heading("Your albums")).child(note(format!("{n} saved on Spotify")));
        let grid = uniform_list(
            "sp-albums",
            n.div_ceil(cols),
            cx.processor(move |this, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|r| {
                    let part = this.sp.lib.albums.iter().skip(r * cols).take(cols).cloned().collect();
                    div().h(px(w + 72.)).child(this.sp_cards(SharedString::from(format!("spa-{r}")), part, cx))
                })
                .collect::<Vec<_>>()
            }),
        );
        div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(head).child(grid.flex_1().min_h_0()).into_any_element()
    }

    pub(super) fn sp_link_now(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        Some(Self::sp_link("sp-now-open", self.sp.song()?.0.url, cx))
    }


    /// What is still missing before songs can play, if anything.
    fn sp_player_setup(&mut self, cx: &mut Cx) -> Option<Div> {
        let failed = matches!(self.sp.stage, Stage::Failed(_));
        let body = match &self.sp.stage {
            Stage::Ready => return None,
            Stage::Starting if self.state.spotify_player => return None,
            Stage::Downloading(n) => div().child(note(format!("Downloading Spotify's player… {n}%"))),
            Stage::Starting => div().child(note("Starting Spotify's player…")),
            Stage::Pairing => div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).child("One last step, only this once"))
                .child(note(format!(
                    "Open Spotify on this computer or on a phone in the same network, play any song, and pick “{}” from its list of devices. After that you can close Spotify.",
                    soloist::device_name()
                ))),
            Stage::Off | Stage::Failed(_) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).child("Play songs here"))
                .child(note(match &self.sp.stage {
                    Stage::Failed(e) => e.clone(),
                    _ => "Songs play in Soloist, Spotify's own background player. It has no window, supports lossless and uses your exclusive mode setting. You need Premium and a personal key.".into(),
                }))
                .child(field(&self.sp.key).w_full().max_w(px(420.)))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(pill("sp-set-key", None, "Download and start", true).on_click(cx.listener(|this, _, _, cx| this.sp_set_key(cx))))
                        .child(pill("sp-get-key", None, "Get a key", false).on_click(cx.listener(|_, _, _, cx| cx.open_url(soloist::KEY_PAGE))))
                        .when(failed && self.state.spotify_player, |d| {
                            d.child(pill("sp-again", None, "Try again", false).on_click(cx.listener(|this, _, _, cx| {
                                this.sp_boot(None);
                                cx.notify();
                            })))
                        }),
                )
                .child(note("Downloads about 10 MB straight from Spotify. By using it you accept Spotify's terms.")),
        };
        Some(sheet().flex_none().child(body.relative().p(px(18.))))
    }

    fn sp_queue_row(&mut self, s: &Song, ix: Option<usize>, cx: &mut Cx) -> Stateful<Div> {
        let (cover, accent, playing) = (self.cover(s.cover.as_deref()), self.accent(), self.sp_playing());
        div()
            .id(("sp-q", ix.map_or(0, |i| i + 1)))
            .group("row")
            .w_full()
            .h(px(54.))
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(CORNER))
            .cursor_pointer()
            .relative()
            
            .hover(|s| s.bg(ink(0.06)))
            .child(lead(100_000 + ix.unwrap_or(0), ix.map_or(String::new(), |i| (i + 1).to_string()), ix.is_none(), playing, accent))
            .child(art(cover, &s.album, 40., 4., false))
            .child(title_by(s.title.clone(), self.names("sq-by", Self::sp_by(&s.by, &s.artist), cx), if ix.is_none() { accent } else { ink(TEXT) }))
            .child(div().flex_none().text_size(px(12.5)).text_color(ink(SOFT)).child(clock(s.secs)))
            .on_click(cx.listener(move |this, _, _, cx| match ix {
                Some(i) => this.sp_jump(i, cx),
                None => this.sp_toggle(cx),
            }))
    }

    /// What comes next on Spotify.
    pub(super) fn sp_next(&mut self, cx: &mut Cx) -> AnyElement {
        let next = self.sp.queue.clone();
        let rows: Vec<_> = next.iter().enumerate().map(|(i, s)| self.sp_queue_row(s, Some(i), cx)).collect();
        div()
            .id("sp-next")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .when(rows.is_empty(), |d| d.child(div().px(px(6.)).child(note(if self.sp.awaiting.is_some() { "One moment\u{2026}" } else { "Nothing is waiting." }))))
            .children(rows)
            .into_any_element()
    }

    /// What Spotify plays now and next.
    pub(super) fn sp_queue(&mut self, cx: &mut Cx) -> AnyElement {
        let title = |t: &'static str| div().h(px(34.)).pl(px(6.)).flex().flex_none().items_center().child(section(t));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(self.now_tile(cx))
            .child(title("Up next").mt(px(8.)))
            .child(self.sp_next(cx))
            .into_any_element()
    }

    /// Connects with a Client ID that was just copied.
    fn sp_paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        self.sp.field.update(cx, |i, cx| i.set_text(text.trim().get(..64).unwrap_or(text.trim()), cx));
        self.sp_connect(cx);
    }

    fn sp_setup(&mut self, cx: &mut Cx) -> AnyElement {
        let waiting = matches!(self.sp.login, Fetch::Loading);
        let status = match &self.sp.login {
            Fetch::Loading => Some("Finish signing in on the Spotify page that opened in your browser.".to_string()),
            Fetch::Failed(e) => Some(e.clone()),
            _ => None,
        };
        let cancel = pill("sp-cancel", None, "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
            this.sp.cancel.store(true, Relaxed);
            this.sp.login = Fetch::Idle;
            cx.notify();
        }));
        let page = Self::scroll("sp-setup")
            .gap(px(24.))
            .child(div().child(heading("Spotify")).child(note("Your playlists, liked songs and search, played right here in lossless. You need Spotify Premium.")));
        if spotify::BUILT_IN.is_some() && !self.sp.own_id {
            return page
                .children(status.map(note))
                .child(div().flex().gap(px(8.)).map(|d| {
                    if waiting {
                        return d.child(cancel);
                    }
                    d.child(pill("sp-connect", None, "Connect Spotify", true).on_click(cx.listener(|this, _, _, cx| this.sp_connect(cx)))).child(
                        pill("sp-own", None, "Use my own Client ID", false).on_click(cx.listener(|this, _, _, cx| {
                            this.sp.own_id = true;
                            cx.notify();
                        })),
                    )
                }))
                .into_any_element();
        }
        let step = |n: &'static str, body: Div| {
            div()
                .flex()
                .gap(px(14.))
                .child(div().size(px(26.)).flex_none().flex().items_center().justify_center().rounded_full().bg(ink(0.10)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(n))
                .child(body.flex_1().min_w_0().flex().flex_col().items_start().gap(px(10.)))
        };
        page.child(step(
            "1",
            div()
                .child(note(format!("Create an app in the Spotify dashboard and choose Web API. Its redirect URI is {}, copied for you when the page opens.", spotify::REDIRECT)))
                .child(pill("sp-dash", None, "Open dashboard", false).on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(spotify::REDIRECT.into()));
                    this.say("The redirect URI is copied. Paste it on the Spotify page.");
                    cx.open_url("https://developer.spotify.com/dashboard");
                    cx.notify();
                }))),
        ))
        .child(step(
            "2",
            div()
                .child(note("Copy the app's Client ID and come back. The Client Secret isn't needed, so never enter it."))
                .child(field(&self.sp.field).w_full().max_w(px(420.)))
                .children(status.map(note))
                .child(if waiting {
                    div().child(cancel)
                } else {
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(pill("sp-paste", None, "Paste and connect", true).on_click(cx.listener(|this, _, _, cx| this.sp_paste(cx))))
                        .child(pill("sp-connect", None, "Connect", false).on_click(cx.listener(|this, _, _, cx| this.sp_connect(cx))))
                }),
        ))
        .into_any_element()
    }

    pub(super) fn sp_list_page(&mut self, l: List, cx: &mut Cx) -> AnyElement {
        // Spotify may have told more about it since it was opened.
        let l = self.sp.shown.clone().filter(|s| s.uri == l.uri).unwrap_or(l);
        if l.is_artist() {
            return self.sp_artist_page(l, cx);
        }
        let cover = self.cover(l.cover.as_deref());
        let count = if self.sp.total > 0 { songs(self.sp.total as usize) } else { String::new() };
        let kind = match () {
            _ if !l.is_album() => "Playlist",
            _ if l.sort.is_empty() => "Album",
            _ => l.sort,
        };
        let dot = || div().flex_none().mx(px(7.)).child("·");
        let by = if l.is_album() { Self::sp_by(&l.by, &l.owner) } else { vec![(l.owner.clone(), None)] };
        let by = self.names("list-by", by, cx).when(l.is_album(), |d| d.text_color(ink(TEXT)).font_weight(FontWeight::MEDIUM));
        let facts = note("")
            .flex()
            .min_w_0()
            .child(div().flex_none().child(kind))
            .when(!l.owner.is_empty(), |d| d.child(dot()).child(by))
            .children([l.year.clone(), count].into_iter().filter(|s| !s.is_empty()).map(|s| div().flex().flex_none().child(dot()).child(s)));
        let (to_play, url) = (l.clone(), l.url.clone());
        let head = div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(22.))
            .when(l.id.is_empty(), |d| {
                d.child(mark("heart-on", 132., 20., self.accent()))
            })
            .when(l.cover.is_some(), |d| d.child(art(cover, &l.id, 132., 8., true)))
            .child(
                div().flex_1().min_w_0().flex().flex_col().gap(px(10.)).child(div().child(heading(l.title.clone())).child(facts)).child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(pill("sp-play", Some("play"), "Play", true).on_click(cx.listener(move |this, _, _, cx| {
                            this.sp_play_list(&to_play, None, cx);
                            cx.notify();
                        })))
                        .child(Self::sp_link("sp-list-open", url, cx)),
                ),
            );
        let page = div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(head);
        self.sp_song_list(page, l, cx)
    }

    /// All songs of a list below `page`. More come in on the way down.
    fn sp_song_list(&mut self, page: Div, l: List, cx: &mut Cx) -> AnyElement {
        let n = match &self.sp.songs {
            Fetch::Failed(e) => return page.child(note(e.clone())).into_any_element(),
            Fetch::Ready(s) if s.is_empty() => return page.child(note("There are no songs here.")).into_any_element(),
            Fetch::Ready(s) => s.len(),
            _ => return page.child(note("Loading songs…")).into_any_element(),
        };
        let rows = n + self.sp.next.is_some() as usize;
        page.child(columns(self.page_w > 640.0 && !l.is_album(), 0.)).child(
            uniform_list(
                "sp-songs",
                rows,
                cx.processor(move |this, r: std::ops::Range<usize>, _, cx| {
                    let songs = if let Fetch::Ready(s) = &this.sp.songs { s[r.start.min(s.len())..r.end.min(s.len())].to_vec() } else { vec![] };
                    let mut out: Vec<AnyElement> = songs
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            let (ix, l) = (r.start + i, l.clone());
                            this.sp_song_row(ix, s, cx, move |this, cx| this.sp_play_list(&l, Some(ix), cx))
                        })
                        .collect();
                    // The next part is on its way before the end comes into view.
                    if r.end + 25 > n && rows > n {
                        this.sp_more();
                    }
                    if r.end > n && rows > n {
                        out.push(div().h(px(ROW)).px(px(10.)).flex().items_center().child(note("Loading more…")).into_any_element());
                    }
                    out
                }),
            )
            .flex_1()
            .min_h_0()
            .pb(px(28.)),
        )
        .into_any_element()
    }

    /// "Show all" or "Show less" at the end of a section's heading.
    fn sp_section(&self, title: &'static str, id: &'static str, more: bool, cx: &mut Cx) -> Div {
        let open = self.whole == Some(id);
        div().flex().flex_none().items_center().justify_between().child(section(title)).when(more || open, |d| {
            d.child(quiet(SharedString::from(format!("all-{id}")), if open { "Show less" } else { "Show all" }).on_click(cx.listener(move |this, _, _, cx| {
                this.whole = if open { None } else { Some(id) };
                cx.notify();
            })))
        })
    }

    /// An artist: their picture, songs, albums and singles.
    fn sp_artist_page(&mut self, l: List, cx: &mut Cx) -> AnyElement {
        let Profile { about, parts, .. } = if self.sp.profile.id == l.id { self.sp.profile.clone() } else { Profile::default() };
        let l = about.unwrap_or(l);
        let face = self.sp.face(&l);
        let (cover, to_play, url) = (self.cover(face.as_deref()), l.clone(), l.url.clone());
        let head = div().flex().flex_none().items_center().gap(px(24.)).child(portrait(cover, &l.title, self.portrait_size())).child(
            div().flex_1().min_w_0().flex().flex_col().gap(px(14.)).child(div().child(note("Artist")).child(heading(l.title.clone()))).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(pill("sp-play", Some("play"), "Play", true).on_click(cx.listener(move |this, _, _, cx| {
                        this.sp_play_list(&to_play, None, cx);
                        cx.notify();
                    })))
                    .child(Self::sp_link("sp-list-open", url, cx)),
            ),
        );
        if self.whole == Some("songs") {
            let page = div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(head).child(self.sp_section("Songs", "songs", false, cx));
            return self.sp_song_list(page, l, cx);
        }
        let mut page = Self::scroll("sp-artist").child(head);
        if self.whole.is_none() {
            const FIRST: usize = 5;
            let body = match &self.sp.songs {
                Fetch::Ready(s) if s.is_empty() => None,
                Fetch::Ready(s) => {
                    let (few, more) = (s.iter().take(FIRST).cloned().collect::<Vec<_>>(), s.len() > FIRST || self.sp.next.is_some());
                    let rows: Vec<_> = few
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            let l = l.clone();
                            self.sp_song_row(i, s, cx, move |this, cx| this.sp_play_list(&l, Some(i), cx))
                        })
                        .collect();
                    Some((div().children(rows), more))
                }
                Fetch::Failed(e) => Some((div().child(note(e.clone())), false)),
                _ => Some((div().h(px(ROW * FIRST as f32)).child(note("Loading songs…")), false)),
            };
            if let Some((body, more)) = body {
                page = page.child(div().flex().flex_col().flex_none().gap(px(8.)).child(self.sp_section("Songs", "songs", more, cx)).child(body));
            }
        }
        let n = self.fit().0;
        let bare = parts.iter().all(|p| p.items.is_empty() && !p.busy && p.error.is_none());
        for (k, (p, (title, id))) in parts.into_iter().zip([("Albums", "albums"), ("Singles and EPs", "singles")]).enumerate() {
            if self.whole.is_some_and(|w| w != id) {
                continue;
            }
            let open = self.whole == Some(id);
            let more = p.items.len() > n || p.next.is_some();
            let body = match (&p.error, p.items.is_empty()) {
                (Some(e), _) => self.retry(["re-albums", "re-singles"][k], e, cx, move |s, _| s.sp_releases(k)).into_any_element(),
                (None, true) if p.busy => self.blanks(1).into_any_element(),
                (None, true) => continue,
                _ => self.sp_cards(["ar-albums", "ar-singles"][k], p.items.into_iter().take(if open { usize::MAX } else { n }).collect(), cx).into_any_element(),
            };
            page = page.child(
                div().flex().flex_col().flex_none().gap(px(14.)).child(self.sp_section(title, id, more, cx)).child(body).when(open && p.next.is_some(), |d| {
                    d.child(div().mt(px(8.)).flex().child(self.sp_show_more(p.busy, cx, move |s| s.sp_releases(k))))
                }),
            );
        }
        if bare && matches!(&self.sp.songs, Fetch::Ready(s) if s.is_empty()) {
            page = page.child(note("Spotify has nothing by this artist."));
        }
        page.into_any_element()
    }

    fn sp_show_more(&self, busy: bool, cx: &mut Cx, f: impl Fn(&mut Shell) + 'static) -> Stateful<Div> {
        pill("sp-wider", None, if busy { "Loading…" } else { "Show more" }, false).on_click(cx.listener(move |this, _, _, cx| {
            f(this);
            cx.notify();
        }))
    }

    pub(super) fn sp_results(&mut self, cx: &mut Cx) -> AnyElement {
        let found = match &self.sp.found {
            Fetch::Ready(f) => f.clone(),
            Fetch::Failed(e) => return self.retry("re-sps", &e.clone(), cx, |s, cx| s.run_search(cx)).into_any_element(),
            Fetch::Loading => return note("Searching Spotify…").into_any_element(),
            Fetch::Idle => return note("Start typing to search Spotify.").into_any_element(),
        };
        let (kind, n) = (self.kind, self.fit().0);
        let Found { songs: list, artists, albums, more } = found;
        let nothing = [list.is_empty() && artists.is_empty() && albums.is_empty(), list.is_empty(), artists.is_empty(), albums.is_empty()][kind.min(3)];
        let head = |title: &'static str, to: usize, more: bool, cx: &mut Cx| {
            div().flex().flex_none().items_center().justify_between().child(section(title)).when(kind == 0 && more, |d| {
                d.child(quiet(("sp-kind", to), "Show all").on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = to;
                    cx.notify();
                })))
            })
        };
        let block = || div().flex().flex_col().flex_none().gap(px(14.));
        // Each choice scrolls on its own.
        let mut page = Self::scroll(["sp-found", "sp-found-songs", "sp-found-artists", "sp-found-albums"][kind.min(3)]);
        if nothing {
            page = page.child(note("No results on Spotify."));
        }
        if matches!(kind, 0 | 2) && !artists.is_empty() {
            let n = self.fit_faces().0;
            let more = artists.len() > n || more[1];
            let faces = artists
                .into_iter()
                .take(if kind == 0 { n } else { usize::MAX })
                .enumerate()
                .map(|(i, a)| self.face(("sp-face", i), a.cover.clone().as_deref(), &a.title.clone(), "Artist", View::SpotifyList(a), cx))
                .collect();
            page = page.child(block().child(head("Artists", 2, more, cx)).child(Self::row_of(faces)));
        }
        if matches!(kind, 0 | 1) && !list.is_empty() {
            const FIRST: usize = 4;
            let rows: Vec<_> = list
                .iter()
                .take(if kind == 0 { FIRST } else { usize::MAX })
                .enumerate()
                .map(|(i, s)| {
                    let all = list.clone();
                    self.sp_song_row(i, s, cx, move |this, cx| this.sp_play_songs(&all, i, cx))
                })
                .collect();
            page = page.child(block().gap(px(8.)).child(head("Songs", 1, list.len() > FIRST || more[0], cx)).child(div().children(rows)));
        }
        if matches!(kind, 0 | 3) && !albums.is_empty() {
            let more = albums.len() > n || more[2];
            let cards = self.sp_cards("sp-found-al", albums.into_iter().take(if kind == 0 { n } else { usize::MAX }).collect(), cx);
            page = page.child(block().child(head("Albums", 3, more, cx)).child(cards));
        }
        let q = self.sp.asked.clone().unwrap_or_default();
        page.child(
            div()
                .flex()
                .flex_none()
                .gap(px(8.))
                .when(kind > 0 && more[kind.min(3) - 1], |d| d.child(self.sp_show_more(self.sp.widening.is_some(), cx, move |s| s.sp_widen(kind - 1))))
                .child(Self::sp_link("sp-found-open", format!("https://open.spotify.com/search/{}", net::enc(&q)), cx)),
        )
        .into_any_element()
    }

    fn sp_song_row(&mut self, ix: usize, s: &Song, cx: &mut Cx, play: impl Fn(&mut Shell, &mut Cx) + 'static) -> AnyElement {
        let now = self.sp.front && self.sp.now.as_ref().and_then(|n| n.song.as_ref()).is_some_and(|n| n.uri == s.uri);
        let cover = self.cover(s.cover.as_deref());
        let color = if now { self.accent() } else { ink(TEXT) };
        let in_album = matches!(&self.view, View::SpotifyList(l) if l.is_album());
        let by = self.names("ss-by", Self::sp_by(&s.by, &s.artist), cx);
        let on = self.names("ss-on", vec![(s.album.clone(), List::album_of(s).map(Way::Spotify))], cx);
        div()
            .id(("sp-song", ix))
            .group("row")
            .h(px(ROW))
            .w_full()
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(CORNER))
            .cursor_pointer()
            .relative()
            .child(rule(100.))
            .hover(|s| s.bg(ink(0.05)))
            .child(lead(ix, (ix + 1).to_string(), now, self.sp_playing(), self.accent()))
            .child(art(cover, &s.album, 42., 4., false))
            .child(title_by(s.title.clone(), by, color))
            .when(self.page_w > 640.0 && !in_album, |d| d.child(div().w(relative(0.26)).min_w_0().text_size(px(13.)).text_color(ink(SOFT)).child(on)))
            .child(div().w(px(46.)).flex_none().flex().justify_end().text_size(px(13.)).text_color(ink(SOFT)).child(clock(s.secs)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if now { this.sp_toggle(cx) } else { play(this, cx) }
                cx.notify();
            }))
            .into_any_element()
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn songs(n: usize) -> Vec<Song> {
        (0..n).map(|i| Song { uri: i.to_string(), ..Default::default() }).collect()
    }

    #[test]
    fn a_jump_goes_through_the_queue_and_ends_at_its_song() {
        let jump = |path: &[&str]| Jump { from: Some("a".into()), path: path.iter().map(|s| s.to_string()).collect(), at: 0, since: Instant::now(), again: false, held: None };
        let mut j = jump(&["b", "c", "d"]);
        // The old song may be told once more, and steps may be left out.
        assert_eq!(["a", "b", "b", "c"].map(|u| j.step(Some(u))), [Step::OnTheWay, Step::OnTheWay, Step::OnTheWay, Step::OnTheWay]);
        assert_eq!((j.step(None), j.at), (Step::OnTheWay, 2));
        assert_eq!(j.step(Some("d")), Step::There);
        assert_eq!(jump(&["b", "c", "d"]).step(Some("d")), Step::There);
        assert_eq!(jump(&["b"]).step(Some("x")), Step::Elsewhere);
        // The same song twice: only the second one is the end.
        let mut j = jump(&["b", "c", "b"]);
        assert_eq!([j.step(Some("b")), j.step(Some("c")), j.step(Some("b"))], [Step::OnTheWay, Step::OnTheWay, Step::There]);
    }

    #[test]
    fn the_song_that_was_clicked_is_the_first_one() {
        let all = songs(250);
        let p = play_of(&all, 7, false);
        assert_eq!((p.uris.len(), p.uris[0].as_str(), p.at), (100, "7", None));
        // Spotify deals them, so it has to know the first one, and gets the ones before it too.
        for (n, from) in [(20, 7), (250, 7), (250, 249), (1, 0), (100, 99)] {
            let p = play_of(&all[..n], from, true);
            assert_eq!(p.at.as_deref(), Some(from.to_string().as_str()));
            assert!(p.uris.contains(&from.to_string()) && p.uris.len() == n.min(100), "{n} {from}");
        }
    }
}
