//! The Spotify corner of the app: its pages, its player bar and what they do.
//! Its songs never enter Slipcurrent's own queue, playlists or library.

use super::*;
use crate::spotify::{self, Client, Cmd, Fault, List, Page, Playback, Song};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(in crate::ui) struct Sp {
    pub field: Entity<TextInput>,
    login: Fetch<()>,
    cancel: Arc<AtomicBool>,
    client: Option<Arc<Client>>,
    cmd: Option<Sender<Cmd>>,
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
    now: Option<Playback>,
    now_at: Instant,
    liked: Option<(String, bool)>,
    /// Spotify is what the player bar and the keys control.
    pub front: bool,
}

impl Sp {
    pub fn new(field: Entity<TextInput>) -> Self {
        Self {
            field,
            login: Fetch::Idle,
            cancel: Default::default(),
            client: None,
            cmd: None,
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
        if let Some(tx) = &self.cmd {
            let _ = tx.send(c);
        }
    }

    fn position(&self) -> f64 {
        let Some(n) = &self.now else { return 0.0 };
        let end = n.song.as_ref().map_or(0.0, |s| s.secs);
        (n.position + if n.playing { self.now_at.elapsed().as_secs_f64() } else { 0.0 }).min(end)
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
            spotify::control(&client, &rx, |e| {
                let _ = out.send(Msg::Spotify(e));
            })
        });
        self.sp.cmd = Some(tx);
        self.sp.client = Some(c);
        self.sp.lists = Fetch::Idle;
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
        self.sp_leave();
        Client::forget(&self.state.spotify_id);
        std::fs::remove_dir_all(paths::cache("spotify")).ok();
        self.covers.retain(|k, _| !k.starts_with(spotify::COVER));
        self.sp = Sp::new(self.sp.field.clone());
        if self.tab == Tab::Spotify {
            self.tab = Tab::Online;
        }
        self.history.retain(|v| !matches!(v, View::SpotifyList(_)));
        self.view = View::Spotify;
        cx.notify();
    }

    fn sp_fault(&mut self, f: Fault, cx: &mut Context<Self>) {
        if f == Fault::SignedOut && self.sp.connected() {
            self.sp_disconnect(cx);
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
            Player(p) => {
                if !self.sp.front {
                    return;
                }
                let uri = p.as_ref().and_then(|p| p.song.as_ref()).map(|s| s.uri.clone());
                self.sp.now = p;
                self.sp.now_at = Instant::now();
                if let Some(uri) = uri
                    && self.sp.liked.as_ref().is_none_or(|l| l.0 != uri)
                {
                    self.sp.liked = Some((uri.clone(), false));
                    self.sp_ask(move |c| Liked(uri.clone(), c.is_liked(&uri)));
                }
            }
            Failed(e) => {
                if let Some(n) = &mut self.sp.now {
                    n.playing = false;
                }
                self.sp_fault(e, cx);
            }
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
        if !self.sp.front {
            self.sp.front = true;
            self.sp.send(Cmd::Watch(true));
        }
    }

    /// Hands the player bar back. The two never play at once.
    pub(in crate::ui) fn sp_leave(&mut self) {
        if self.sp.front {
            self.sp.front = false;
            self.sp.send(Cmd::Watch(false));
            if self.sp.now.as_ref().is_some_and(|n| n.playing) {
                self.sp.send(Cmd::Pause);
            }
        }
    }

    fn sp_show(&mut self, song: Option<Song>) {
        self.sp.now = Some(Playback { song, playing: true, position: 0.0, device: String::new(), can_next: true, can_prev: true });
        self.sp.now_at = Instant::now();
        self.sp.liked = None;
    }

    /// Plays a playlist from the start or from one of its songs.
    fn sp_play_list(&mut self, l: &List, from: Option<usize>) {
        let songs = if let Fetch::Ready(s) = &self.sp.songs { s.clone() } else { vec![] };
        if l.uri.is_empty() {
            return self.sp_play_songs(&songs, from.unwrap_or(0));
        }
        let first = songs.get(from.unwrap_or(0)).cloned();
        self.sp_front();
        self.sp.send(Cmd::Play { context: Some(l.uri.clone()), uris: vec![], at: from.and(first.as_ref()).map(|s| s.uri.clone()) });
        self.sp_show(first);
    }

    fn sp_play_songs(&mut self, songs: &[Song], from: usize) {
        let Some(first) = songs.get(from).cloned() else { return };
        self.sp_front();
        self.sp.send(Cmd::Play { context: None, uris: songs[from..].iter().take(100).map(|s| s.uri.clone()).collect(), at: None });
        self.sp_show(Some(first));
    }

    pub(in crate::ui) fn sp_toggle(&mut self, cx: &mut Context<Self>) {
        let position = self.sp.position();
        if let Some(n) = &mut self.sp.now {
            n.playing = !n.playing;
            n.position = position;
            let on = n.playing;
            self.sp.now_at = Instant::now();
            self.sp.send(if on { Cmd::Resume } else { Cmd::Pause });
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
        pill(id, None, "Open Spotify", false).on_click(cx.listener(move |_, _, _, cx| {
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
                "Songs play in your Spotify app".to_string()
            } else {
                format!("{} · songs play in your Spotify app", self.sp.name)
            })))
            .child(Self::sp_link("sp-open", "https://open.spotify.com".into(), cx))
            .child(pill("sp-out", None, "Disconnect", false).on_click(cx.listener(|this, _, _, cx| this.sp_disconnect(cx))));
        let page = div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(head);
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
            .child(div().child(heading("Spotify")).child(note("See your playlists, search, and control the Spotify app from here. Playback needs Spotify Premium, and the sound comes from the Spotify app, not from Slipcurrent's lossless output.")))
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
                            this.sp_play_list(&to_play, None);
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
                            this.sp_song_row(ix, s, cx, move |this| this.sp_play_list(&l, Some(ix)))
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
                self.sp_song_row(i, s, cx, move |this| this.sp_play_songs(&all, i))
            })
            .collect();
        let q = self.sp.asked.clone().unwrap_or_default();
        Self::scroll("sp-found")
            .gap(px(0.))
            .children(rows)
            .child(div().mt(px(14.)).flex().child(Self::sp_link("sp-found-open", format!("https://open.spotify.com/search/{}", net::enc(&q)), cx)))
            .into_any_element()
    }

    fn sp_song_row(&mut self, ix: usize, s: &Song, cx: &mut Cx, play: impl Fn(&mut Shell) + 'static) -> AnyElement {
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
                if now { this.sp_toggle(cx) } else { play(this) }
                cx.notify();
            }))
            .into_any_element()
    }

    /// The player bar while Spotify plays. Position is shown but not draggable.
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
        let (at, end) = (self.sp.position(), song.as_ref().map_or(0.0, |s| s.secs));
        let part = if end > 0.0 { (at / end) as f32 } else { 0.0 };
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
                    .child(time(clock(at)).justify_end())
                    .child(div().flex_1().h(px(4.)).rounded_full().bg(ink(0.14)).child(div().h_full().w(relative(part)).rounded_full().bg(ink(0.7))))
                    .child(time(clock(end))),
            );
        let device = now.map(|n| n.device).filter(|d| !d.is_empty()).map_or("Spotify".into(), |d| format!("Spotify · {d}"));
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(10.))
            .when(wide, |d| d.child(note(device).min_w_0().truncate()))
            .child(Self::sp_link("sp-now-open", song.map_or("https://open.spotify.com".into(), |s| s.url), cx));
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
