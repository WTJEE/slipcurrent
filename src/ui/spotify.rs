//! The Spotify corner of the app: its pages, its player bar and what they do.
//! Songs play in Soloist, Spotify's background player, and never enter
//! Slipcurrent's own queue, playlists or library.

use super::*;
use crate::soloist::{self, Cmd, Now, Stage};
use crate::spotify::{self, Client, Fault, List, Page, Play, Song};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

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
    name: String,
    lists: Fetch<Vec<List>>,
    open: Option<String>,
    songs: Fetch<Vec<Song>>,
    total: u32,
    next: Option<u32>,
    more: bool,
    found: Fetch<Vec<Song>>,
    asked: Option<String>,
    recent: Recent<Vec<Song>>,
    now: Option<Now>,
    now_at: Instant,
    liked: Option<(String, bool)>,
    /// Spotify is what the player bar and the keys control.
    pub front: bool,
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
            name: String::new(),
            lists: Fetch::Idle,
            open: None,
            songs: Fetch::Idle,
            total: 0,
            next: None,
            more: false,
            found: Fetch::Idle,
            asked: None,
            recent: Recent(vec![]),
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

    fn uri(&self) -> Option<String> {
        Some(self.now.as_ref()?.song.as_ref()?.uri.clone())
    }

    /// The Web API knows more about a song than the player tells.
    fn known(&self, uri: &str) -> Option<Song> {
        let lists = [&self.songs, &self.found].into_iter().filter_map(|f| if let Fetch::Ready(l) = f { Some(l) } else { None });
        lists.flatten().chain(&self.details).find(|s| s.uri == uri).cloned()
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
        let setup = soloist::Setup { device: o.device.clone(), exclusive: o.exclusive, volume: self.state.dsp.volume };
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
        let id = self.sp.field.read(cx).text().trim().to_string();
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
            Home(Ok((name, lists))) => {
                self.sp.name = name;
                self.sp.lists = Fetch::Ready(lists);
            }
            Home(Err(e)) => {
                self.sp.lists = Fetch::Failed(e.to_string());
                if e == Fault::SignedOut {
                    self.sp_fault(e, cx);
                }
            }
            Songs(id, from, r) if self.sp.open.as_ref() == Some(&id) => {
                self.sp.more = false;
                match r {
                    Ok(Page { songs, total, next }) => {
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
            Songs(..) => {}
            Found(q, r) => {
                if let Ok(l) = &r {
                    self.sp.recent.put(&q, l.clone());
                }
                if self.sp.asked.as_ref() == Some(&q) {
                    self.sp.found = r.map_or_else(|e| Fetch::Failed(e.to_string()), Fetch::Ready);
                }
            }
            Liked(uri, Ok(on)) => self.sp.liked = Some((uri, on)),
            Liked(_, Err(e)) => self.sp_fault(e, cx),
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
                    self.sp.queue = q.into_iter().map(|s| self.sp.known(&s.uri).unwrap_or(s)).collect();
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
            } else if s.artist.is_empty()
                && let Some(id) = uri.strip_prefix("spotify:track:").map(String::from)
            {
                lookup = Some(id);
            }
        }
        let same = self.sp.uri() == uri;
        self.sp.now = Some(n);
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
        if self.sp.connected() && !matches!(self.sp.lists, Fetch::Ready(_) | Fetch::Loading) {
            self.sp.lists = Fetch::Loading;
            self.sp_ask(|c| spotify::Event::Home(c.home()));
        }
    }

    pub(in crate::ui) fn sp_open(&mut self, l: &List) {
        if self.sp.open.as_ref() == Some(&l.id) && matches!(self.sp.songs, Fetch::Ready(_) | Fetch::Loading) {
            return;
        }
        self.sp.open = Some(l.id.clone());
        self.sp.songs = Fetch::Loading;
        self.sp.next = None;
        self.sp.total = 0;
        let id = l.id.clone();
        self.sp_ask(move |c| {
            let r = c.songs(&id, 0);
            spotify::Event::Songs(id, 0, r)
        });
    }

    fn sp_more(&mut self) {
        let (Some(from), Some(id), false) = (self.sp.next, self.sp.open.clone(), self.sp.more) else { return };
        self.sp.more = true;
        self.sp_ask(move |c| {
            let r = c.songs(&id, from);
            spotify::Event::Songs(id, from, r)
        });
    }

    pub(in crate::ui) fn sp_search(&mut self, q: String) {
        if self.sp.asked.as_ref() == Some(&q) && !matches!(self.sp.found, Fetch::Failed(_)) {
            return;
        }
        self.sp.asked = Some(q.clone());
        if q.is_empty() {
            self.sp.found = Fetch::Idle;
        } else if let Some(l) = self.sp.recent.get(&q) {
            self.sp.found = Fetch::Ready(l);
        } else {
            if !matches!(self.sp.found, Fetch::Ready(_)) {
                self.sp.found = Fetch::Loading;
            }
            self.sp_ask(move |c| {
                let r = c.search(&q);
                spotify::Event::Found(q, r)
            });
        }
    }

    /// Hands the player bar to Spotify and silences Slipcurrent.
    fn sp_front(&mut self) {
        self.engine.yield_device();
        self.sp.front = true;
    }

    /// Hands the player bar back. The two never play at once.
    pub(in crate::ui) fn sp_leave(&mut self) {
        if self.sp.front {
            self.sp.last = self.sp_again();
            self.sp.front = false;
            self.sp.pending = false;
            self.sp.left = Some(Instant::now());
            self.sp.send(Cmd::Release);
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
        let old = self.sp.uri();
        let active = self.sp.now.as_ref().is_some_and(|n| n.active);
        self.sp_front();
        self.sp.awaiting = Some((old.filter(|o| song.as_ref().is_none_or(|s| s.uri != *o)), Instant::now()));
        self.sp.now = Some(Now { song, playing: true, position: p.position, active, ..Default::default() });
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
        if l.uri.is_empty() {
            return self.sp_play_songs(&songs, from.unwrap_or(0), cx);
        }
        let first = songs.get(from.unwrap_or(0)).cloned();
        let at = from.and(first.as_ref()).map(|s| s.uri.clone());
        self.sp_start(Play { context: Some(l.uri.clone()), uris: vec![], at, position: 0.0 }, first, cx);
    }

    fn sp_play_songs(&mut self, songs: &[Song], from: usize, cx: &mut Context<Self>) {
        let Some(first) = songs.get(from).cloned() else { return };
        let uris = songs[from..].iter().take(100).map(|s| s.uri.clone()).collect();
        self.sp_start(Play { context: None, uris, at: None, position: 0.0 }, Some(first), cx);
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
            spotify::Event::Liked(uri, r)
        });
        cx.notify();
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
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(heading("Spotify")).child(note(if self.sp.name.is_empty() {
                "Your playlists and liked songs".to_string()
            } else {
                self.sp.name.clone()
            })))
            .child(Self::sp_link("sp-open", "https://open.spotify.com".into(), cx))
            .child(pill("sp-out", None, "Disconnect", false).on_click(cx.listener(|this, _, _, cx| this.sp_disconnect(cx))));
        let page = div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(head).children(self.sp_player_setup(cx));
        let n = match &self.sp.lists {
            Fetch::Ready(l) => l.len() + 1,
            Fetch::Failed(e) => return page.child(self.retry("re-sp", &e.clone(), cx, |s, _| s.sp_home())).into_any_element(),
            _ => return page.child(note("Loading your playlists…")).into_any_element(),
        };
        page.child(
            uniform_list("sp-lists", n, cx.processor(|this, r: std::ops::Range<usize>, _, cx| r.filter_map(|i| this.sp_list_row(i, cx)).collect::<Vec<_>>()))
                .flex_1()
                .min_h_0()
                .pb(px(28.)),
        )
        .into_any_element()
    }

    fn sp_list_row(&mut self, i: usize, cx: &mut Cx) -> Option<AnyElement> {
        let l = match (i, &self.sp.lists) {
            (0, _) => List::liked(),
            (_, Fetch::Ready(l)) => l.get(i - 1)?.clone(),
            _ => return None,
        };
        let pic = if i == 0 {
            div().size(px(46.)).flex_none().flex().items_center().justify_center().rounded(px(4.)).bg(ink(0.10)).child(icon("heart-on", 20., ink(0.9)))
        } else {
            art(self.cover(l.cover.as_deref()), &l.id, 46., 4., false)
        };
        let sub = match (i, l.total) {
            (0, _) => "Playlist".to_string(),
            (_, 0) => l.owner.clone(),
            (_, n) => format!("{} · {}", l.owner, songs(n as usize)),
        };
        Some(
            div()
                .id(("sp-list", i))
                .h(px(ROW))
                .w_full()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(CORNER))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.05)))
                .child(pic)
                .child(two_lines(l.title.clone(), sub, ink(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| this.go(View::SpotifyList(l.clone()), cx)))
                .into_any_element(),
        )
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
        Some(surface().flex_none().child(body.relative().p(px(18.))))
    }

    /// What Spotify plays now and next.
    pub(super) fn sp_queue(&mut self) -> AnyElement {
        let now = self.sp.now.as_ref().and_then(|n| n.song.clone());
        let next = self.sp.queue.clone();
        let accent = self.accent();
        let title = |t: &'static str| div().h(px(34.)).pl(px(6.)).flex().flex_none().items_center().child(section(t));
        let mut row = |s: &Song, on: bool| {
            let cover = self.cover(s.cover.as_deref());
            div()
                .w_full()
                .h(px(56.))
                .flex_none()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(art(cover, &s.album, 42., 4., false))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(if on { accent } else { ink(TEXT) }).child(s.title.clone()))
                        .child(div().truncate().text_size(px(12.)).text_color(ink(SOFT)).child(s.artist.clone())),
                )
                .child(div().flex_none().text_size(px(12.5)).text_color(ink(SOFT)).child(clock(s.secs)))
        };
        let current = now.map(|s| row(&s, true));
        let rows: Vec<_> = next.iter().map(|s| row(s, false)).collect();
        div()
            .id("sp-queue")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(title("Now playing"))
            .children(current)
            .when(!rows.is_empty(), |d| d.child(title("Next up").mt(px(8.))))
            .children(rows)
            .into_any_element()
    }

    fn sp_setup(&mut self, cx: &mut Cx) -> AnyElement {
        let step = |n: &'static str, body: Div| {
            div()
                .flex()
                .gap(px(14.))
                .child(div().size(px(26.)).flex_none().flex().items_center().justify_center().rounded_full().bg(ink(0.10)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(n))
                .child(body.flex_1().min_w_0().flex().flex_col().items_start().gap(px(10.)))
        };
        let waiting = matches!(self.sp.login, Fetch::Loading);
        let status = match &self.sp.login {
            Fetch::Loading => Some("Finish signing in on the Spotify page that opened in your browser.".to_string()),
            Fetch::Failed(e) => Some(e.clone()),
            _ => None,
        };
        Self::scroll("sp-setup")
            .gap(px(24.))
            .child(div().child(heading("Spotify")).child(note("Your playlists, liked songs and search, played right here without the Spotify app. You need Spotify Premium.")))
            .child(step(
                "1",
                div().child(note("Create an app in the Spotify developer dashboard and choose Web API.")).child(
                    pill("sp-dash", None, "Open dashboard", false).on_click(cx.listener(|_, _, _, cx| cx.open_url("https://developer.spotify.com/dashboard"))),
                ),
            ))
            .child(step(
                "2",
                div().child(note("Add this redirect URI to it.")).child(
                    div().flex().items_center().gap(px(10.)).child(div().text_size(px(14.)).child(spotify::REDIRECT)).child(pill("sp-copy", None, "Copy", false).on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(spotify::REDIRECT.into()));
                        this.say("Copied");
                        cx.notify();
                    }))),
                ),
            ))
            .child(step(
                "3",
                div()
                    .child(note("Paste the app's Client ID. Never enter the Client Secret, it isn't needed."))
                    .child(field(&self.sp.field).w_full().max_w(px(420.)))
                    .children(status.map(note))
                    .child(if waiting {
                        pill("sp-cancel", None, "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                            this.sp.cancel.store(true, Relaxed);
                            this.sp.login = Fetch::Idle;
                            cx.notify();
                        }))
                    } else {
                        pill("sp-connect", None, "Connect", true).on_click(cx.listener(|this, _, _, cx| this.sp_connect(cx)))
                    }),
            ))
            .into_any_element()
    }

    pub(super) fn sp_list_page(&mut self, l: List, cx: &mut Cx) -> AnyElement {
        let cover = self.cover(l.cover.as_deref());
        let count = if self.sp.total > 0 { songs(self.sp.total as usize) } else { String::new() };
        let facts = [l.owner.clone(), count].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let (to_play, url) = (l.clone(), l.url.clone());
        let head = div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(22.))
            .when(l.cover.is_some(), |d| d.child(art(cover, &l.id, 132., 4., true)))
            .child(
                div().flex_1().min_w_0().flex().flex_col().gap(px(10.)).child(div().child(heading(l.title.clone())).child(note(facts))).child(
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
        let n = match &self.sp.songs {
            Fetch::Failed(e) => return page.child(note(e.clone())).into_any_element(),
            Fetch::Ready(s) if s.is_empty() => return page.child(note("There are no songs here.")).into_any_element(),
            Fetch::Ready(s) => s.len(),
            _ => return page.child(note("Loading songs…")).into_any_element(),
        };
        let rows = n + self.sp.next.is_some() as usize;
        page.child(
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
                    if r.end > n && rows > n {
                        // Reaching the end of the list brings the next part.
                        this.sp_more();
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

    pub(super) fn sp_results(&mut self, cx: &mut Cx) -> AnyElement {
        let list = match &self.sp.found {
            Fetch::Ready(l) if l.is_empty() => return note("No results on Spotify.").into_any_element(),
            Fetch::Ready(l) => l.clone(),
            Fetch::Failed(e) => return self.retry("re-sps", &e.clone(), cx, |s, cx| s.run_search(cx)).into_any_element(),
            Fetch::Loading => return note("Searching Spotify…").into_any_element(),
            Fetch::Idle => return note("Start typing to search Spotify.").into_any_element(),
        };
        let rows: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let all = list.clone();
                self.sp_song_row(i, s, cx, move |this, cx| this.sp_play_songs(&all, i, cx))
            })
            .collect();
        let q = self.sp.asked.clone().unwrap_or_default();
        Self::scroll("sp-found")
            .gap(px(0.))
            .children(rows)
            .child(div().mt(px(14.)).flex().child(Self::sp_link("sp-found-open", format!("https://open.spotify.com/search/{}", net::enc(&q)), cx)))
            .into_any_element()
    }

    fn sp_song_row(&mut self, ix: usize, s: &Song, cx: &mut Cx, play: impl Fn(&mut Shell, &mut Cx) + 'static) -> AnyElement {
        let now = self.sp.front && self.sp.now.as_ref().and_then(|n| n.song.as_ref()).is_some_and(|n| n.uri == s.uri);
        let cover = self.cover(s.cover.as_deref());
        let color = if now { self.accent() } else { ink(TEXT) };
        div()
            .id(("sp-song", ix))
            .h(px(ROW))
            .w_full()
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(CORNER))
            .cursor_pointer()
            .map(|d| if now { d.bg(ink(0.05)) } else { d.hover(|s| s.bg(ink(0.05))) })
            .child(art(cover, &s.album, 44., 4., false))
            .child(two_lines(s.title.clone(), s.artist.clone(), color))
            .when(self.page_w > 640.0, |d| d.child(div().w(relative(0.3)).truncate().text_size(px(13.)).text_color(ink(SOFT)).child(s.album.clone())))
            .child(div().w(px(46.)).flex_none().flex().justify_end().text_size(px(13.)).text_color(ink(SOFT)).child(clock(s.secs)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if now { this.sp_toggle(cx) } else { play(this, cx) }
                cx.notify();
            }))
            .into_any_element()
    }

    /// The player bar while Spotify plays.
    pub(super) fn sp_capsule(&mut self, wide: bool, cx: &mut Cx) -> Div {
        let now = self.sp.now.clone();
        let song = now.as_ref().and_then(|n| n.song.clone());
        let accent = self.accent();
        let liked = song.as_ref().is_some_and(|s| self.sp.liked.as_ref().is_some_and(|l| l.0 == s.uri && l.1));
        let left = match &song {
            Some(s) => {
                let cover = self.cover(s.cover.as_deref());
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(13.))
                            .child(art(cover, &s.album, 56., 4., false))
                            .child(two_lines(s.title.clone(), s.artist.clone(), ink(TEXT)).max_w(px(if wide { 210. } else { 120. }))),
                    )
                    .child(
                        icon_btn("sp-like", if liked { "heart-on" } else { "heart" }, "Save to Liked Songs on Spotify", if liked { accent } else { ink(0.8) })
                            .on_click(cx.listener(|this, _, _, cx| this.sp_like(cx))),
                    )
            }
            None => note("Nothing is playing on Spotify").flex().items_center(),
        };
        let playing = self.sp_playing();
        let (next, prev) = now.as_ref().map_or((false, false), |n| (n.can_next, n.can_prev));
        let skip = |id: &'static str, label: &'static str, on: bool, forward: bool, cx: &mut Cx| {
            icon_btn(id, id, label, ink(if on { 0.85 } else { 0.25 })).on_click(cx.listener(move |this, _, _, _| this.sp_skip(forward)))
        };
        let (at, end) = self.times();
        let time = |s: String| div().w(px(44.)).flex_none().flex().child(s);
        let center = div()
            .w(relative(0.42))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(skip("prev", "Previous", prev, false, cx))
                    .child(
                        div()
                            .id("sp-toggle")
                            .size(px(38.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(ink(0.95))
                            .hover(|s| s.bg(white()))
                            .child(icon(if playing { "pause" } else { "play" }, 17.5, black().opacity(0.88)))
                            .on_click(cx.listener(|this, _, _, cx| this.sp_toggle(cx))),
                    )
                    .child(skip("next", "Next", next, true, cx)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(ink(SOFT))
                    .child(time(at).justify_end())
                    .child(self.wave_bar(Drag::Seek, cx))
                    .child(time(end)),
            );
        let url = song.map_or("https://open.spotify.com".into(), |s| s.url);
        let (label, color) = match &now {
            Some(n) if !n.quality.is_empty() => (n.quality.clone(), ink(if n.lossless { TEXT } else { SOFT })),
            _ => (String::new(), ink(SOFT)),
        };
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(10.))
            .child(
                div()
                    .id("sp-now-open")
                    .min_w_0()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(0.1)))
                    .tooltip(tip("View on Spotify"))
                    .text_size(px(13.))
                    .line_height(px(17.))
                    .when(!label.is_empty(), |d| d.child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_color(color).child(label)))
                    .child(div().text_size(px(12.)).text_color(ink(SOFT)).child("Spotify"))
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            )
            .child(self.side_btn("b-queue", "queue", "Queue", Side::Queue, cx))
            .child(self.volume(cx));
        surface().h(px(88.)).flex_none().child(
            div()
                .relative()
                .size_full()
                .pl(px(16.))
                .pr(px(20.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(left.flex_1().min_w_0())
                .child(center)
                .child(right.flex_1().min_w_0()),
        )
    }
}
