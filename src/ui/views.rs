//! Everything that is drawn.

#[path = "spotify.rs"]
mod spotify;
pub(super) use spotify::Sp;

use super::icons::icon;
use super::*;
use crate::audio::dsp::EQ_FREQS;
use crate::downloads::JobState;
use crate::glass::{MENU, slab};

const TEXT: f32 = 0.95;
const SOFT: f32 = 0.62;
const FAINT: f32 = 0.46;
const CORNER: f32 = 10.0;
const GAP: f32 = 18.0;
const ROW: f32 = 58.0;

fn ink(a: f32) -> Hsla {
    white().opacity(a)
}

struct Tip(SharedString);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().rounded(px(8.)).bg(black().opacity(0.82)).text_size(px(12.)).text_color(ink(TEXT)).child(self.0.clone())
    }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let t = text.into();
    move |_, cx| cx.new(|_| Tip(t.clone())).into()
}

fn icon_btn(id: impl Into<ElementId>, name: &str, label: &'static str, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(34.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(ink(0.12)))
        .active(|s| s.bg(ink(0.2)))
        .tooltip(tip(label))
        .child(icon(name, 19., color))
}

fn pill(id: impl Into<ElementId>, name: Option<&str>, label: impl Into<SharedString>, strong: bool) -> Stateful<Div> {
    let fg = if strong { black().opacity(0.88) } else { ink(TEXT) };
    div()
        .id(id)
        .h(px(36.))
        .px(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .rounded_full()
        .cursor_pointer()
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .map(|d| if strong { d.bg(rgb(0xe9ebf0)).hover(|s| s.bg(white())) } else { d.bg(ink(0.10)).hover(|s| s.bg(ink(0.17))) })
        .children(name.map(|n| icon(n, 16., fg)))
        .child(label.into())
}

fn art(path: Option<String>, name: &str, size_px: f32, radius: f32, large: bool) -> Div {
    let base = div().size(px(size_px)).flex_none().rounded(px(radius)).overflow_hidden();
    match path {
        Some(p) => {
            let p = if large { p } else { library::thumb(&p) };
            base.child(img(PathBuf::from(p)).size_full().rounded(px(radius)).object_fit(ObjectFit::Cover))
        }
        None => {
            // No artwork: a tone of its own per album, stable between runs.
            let h = md5::compute(name).0;
            let hue = h[0] as f32 / 255.0;
            base.bg(linear_gradient(
                120. + h[1] as f32 / 2.0,
                linear_color_stop(hsla(hue, 0.42, 0.46, 1.), 0.),
                linear_color_stop(hsla(hue + 0.1, 0.5, 0.2, 1.), 1.),
            ))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("wave", size_px * 0.42, ink(0.6)))
        }
    }
}

fn two_lines(title: String, sub: String, color: Hsla) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(color).child(title))
        .child(div().truncate().text_size(px(12.5)).text_color(ink(SOFT)).child(sub))
}

/// A quiet flat surface. Only things that float over content are glass.
fn surface() -> Div {
    div().relative().rounded(px(16.)).bg(ink(0.038))
}

fn heading(s: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(px(30.)).line_height(px(40.)).font_weight(FontWeight::BOLD).text_color(ink(TEXT)).truncate().child(s.into())
}

fn section(s: impl Into<SharedString>) -> Div {
    div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(ink(TEXT)).child(s.into())
}

fn note(s: impl Into<SharedString>) -> Div {
    div().text_size(px(13.5)).line_height(px(20.)).text_color(ink(SOFT)).child(s.into())
}

fn field(input: &Entity<TextInput>) -> Div {
    div()
        .h(px(42.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded_full()
        .bg(ink(0.05))
        .border_1()
        .border_color(ink(0.14))
        .text_size(px(14.5))
        .text_color(ink(TEXT))
        .child(div().flex_1().min_w_0().child(input.clone()))
}

fn switch(id: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(44.))
        .h(px(26.))
        .p(px(3.))
        .flex_none()
        .flex()
        .rounded_full()
        .cursor_pointer()
        .bg(if on { rgb(0x2fc658).into() } else { ink(0.16) })
        .when(on, |d| d.justify_end())
        .child(div().w(px(24.)).h(px(20.)).rounded_full().bg(white()).shadow_sm())
}

/// Hour of the day where the user is.
fn local_hour() -> u16 {
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    t.wHour
}

type Cx<'a> = Context<'a, Shell>;

impl Shell {
    /// Remembers where a draggable control is, for pointer maths.
    fn measure(&self, d: Drag) -> impl IntoElement + use<> {
        let map = self.tracks_bounds.clone();
        canvas(move |b, _, _| { map.borrow_mut().insert(d, b); }, |_, _, _, _| ()).absolute().inset_0().size_full()
    }

    fn window_buttons(&self) -> Div {
        let b = |id: &'static str, name: &str, area| {
            div()
                .id(id)
                .w(px(44.))
                .h(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .hover(|s| s.bg(if id == "w-close" { rgb(0xc8412f).into() } else { ink(0.12) }))
                .window_control_area(area)
                .child(icon(name, 16., ink(0.8)))
        };
        div()
            .flex()
            .flex_none()
            .child(b("w-min", "min", WindowControlArea::Min))
            .child(b("w-max", "max", WindowControlArea::Max))
            .child(b("w-close", "close", WindowControlArea::Close))
    }

    // ---- top bar -------------------------------------------------------------

    /// A rounded holder for a few controls.
    fn chip() -> Div {
        div().relative().h(px(42.)).flex_none().rounded_full().bg(ink(0.06))
    }

    fn top_bar(&self, cx: &mut Cx) -> Div {
        let (soft, accent) = (ink(0.82), self.accent());
        let tint = |v: &View| if self.view == *v { accent } else { soft };
        let busy = self.downloads.active();
        let typed = !self.search.read(cx).text().is_empty();
        let focus = self.search.read(cx).focus.clone();
        div()
            .h(px(42.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .w(px(self.side_w.0 - 12.0 + GAP))
                    .h_full()
                    .pl(px(12.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(icon("wave", 22., accent))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child("Slipcurrent")),
            )
            .child(Self::chip().w(px(42.)).child(
                div().relative().size_full().flex().items_center().justify_center().child(
                    icon_btn("back", "back", "Back", ink(if self.history.is_empty() { 0.3 } else { 0.9 })).on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                ),
            ))
            .child(
                Self::chip().w(px(400.)).flex_shrink(1.).min_w(px(160.)).child(
                    div()
                        .id("search-box")
                        .relative()
                        .size_full()
                        .pl(px(15.))
                        .pr(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(14.))
                        .cursor_text()
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| w.focus(&focus, cx))
                        .child(icon("search", 17., ink(SOFT)))
                        .child(div().flex_1().min_w_0().child(self.search.clone()))
                        .when(typed, |d| {
                            d.child(icon_btn("clear-search", "close", "Clear", ink(SOFT)).on_click(cx.listener(|this, _, _, cx| {
                                this.search.update(cx, |i, cx| i.set_text("", cx));
                                this.run_search(cx);
                                this.refresh_list(cx);
                            })))
                        }),
                ),
            )
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            .child(
                Self::chip().child(
                    div()
                        .relative()
                        .h_full()
                        .px(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .relative()
                                .child(icon_btn("n-down", "download", "Downloads", tint(&View::Downloads)).on_click(cx.listener(|this, _, _, cx| this.go(View::Downloads, cx))))
                                .when(busy > 0, |d| d.child(div().absolute().top(px(5.)).right(px(5.)).size(px(8.)).rounded_full().bg(accent))),
                        )
                        .child(icon_btn("n-sound", "sound", "Sound", tint(&View::Sound)).on_click(cx.listener(|this, _, _, cx| this.go(View::Sound, cx))))
                        .child(icon_btn("n-set", "settings", "Settings", tint(&View::Settings)).on_click(cx.listener(|this, _, _, cx| this.go(View::Settings, cx)))),
                ),
            )
            .child(self.window_buttons())
    }

    // ---- sidebar ---------------------------------------------------------

    fn nav_item(&self, id: usize, name: &str, label: &'static str, to: View, cx: &mut Cx) -> Stateful<Div> {
        let on = self.view == to || to == View::Spotify && matches!(self.view, View::SpotifyList(_));
        div()
            .id(("nav", id))
            .h(px(40.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(13.))
            .rounded(px(14.))
            .cursor_pointer()
            .text_size(px(14.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink(if on { TEXT } else { 0.74 }))
            .map(|d| if on { d.bg(ink(0.10)) } else { d.hover(|s| s.bg(ink(0.06))) })
            .child(icon(name, 20., if on { self.accent() } else { ink(0.74) }))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
    }

    /// One of a set of choices.
    fn segment(id: (&'static str, usize), label: &'static str, on: bool) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(32.))
            .px(px(14.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if on { black().opacity(0.88) } else { ink(0.86) })
            .map(|d| if on { d.bg(rgb(0xe9ebf0)) } else { d.bg(ink(0.07)).hover(|s| s.bg(ink(0.12))) })
            .child(label)
    }

    fn choices() -> Div {
        div().flex().flex_none().gap(px(8.))
    }

    fn sidebar(&self, cx: &mut Cx) -> Div {
        let shelf = |id: usize, label: &'static str, s: Shelf, cx: &mut Cx| {
            Self::segment(("shelf", id), label, self.shelf == s).when(self.side_w.0 < 240.0, |d| d.px(px(9.)).text_size(px(12.))).on_click(cx.listener(move |this, _, _, cx| {
                this.shelf = s;
                cx.notify();
            }))
        };
        let n = match self.shelf {
            Shelf::Playlists => self.state.playlists.len() + 2,
            Shelf::Albums => self.albums.len(),
            Shelf::Artists => self.artists.len(),
        };
        surface().w(px(self.side_w.0)).flex_none().h_full().child(
            div()
                .relative()
                .size_full()
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(self.nav_item(0, "home", "Home", View::Home, cx))
                .child(self.nav_item(1, "search", "Search", View::Search, cx))
                .child(self.nav_item(2, "songs", "Spotify", View::Spotify, cx))
                .child(
                    div()
                        .mt(px(14.))
                        .mb(px(6.))
                        .pl(px(12.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child("Library"))
                        .child(icon_btn("new-pl", "plus", "New playlist", ink(0.8)).on_click(cx.listener(|this, _, w, cx| this.open_dialog(Dialog::NewPlaylist(vec![]), w, cx)))),
                )
                .child(
                    Self::choices()
                        .px(px(6.))
                        .mb(px(10.))
                        .child(shelf(0, "Playlists", Shelf::Playlists, cx))
                        .child(shelf(1, "Albums", Shelf::Albums, cx))
                        .child(shelf(2, "Artists", Shelf::Artists, cx)),
                )
                .when(n == 0, |d| {
                    d.child(
                        div().px(px(10.)).pt(px(6.)).flex().flex_col().items_start().gap(px(12.)).child(note("Music from your computer will show up here.")).child(
                            pill("side-add", Some("folder"), "Add folder", false).on_click(cx.listener(|this, _, _, cx| this.pick_folder(false, cx))),
                        ),
                    )
                })
                .child(
                    uniform_list("shelf", n, cx.processor(|this, r: std::ops::Range<usize>, _, cx| r.filter_map(|i| this.shelf_row(i, cx)).collect::<Vec<_>>()))
                        .flex_1()
                        .min_h_0(),
                ),
        )
    }

    fn shelf_row(&mut self, i: usize, cx: &mut Cx) -> Option<AnyElement> {
        let symbol = |name: &str, a: u32, b: u32| {
            div()
                .size(px(46.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(linear_gradient(145., linear_color_stop(rgb(a), 0.), linear_color_stop(rgb(b), 1.)))
                .child(icon(name, 21., white()))
        };
        let (pic, title, sub, to) = match self.shelf {
            Shelf::Playlists if i == 0 => (symbol("heart-on", 0x6b5cff, 0x9fd0ff), "Liked songs".to_string(), format!("Playlist · {}", songs(self.state.liked.len())), View::Liked),
            Shelf::Playlists if i == 1 => (symbol("songs", 0x1f6fe5, 0x3cc3d8), "Local files".into(), songs(self.lib.len()), View::Songs),
            Shelf::Playlists => {
                let p = self.state.playlists.get(i - 2)?;
                let (id, name, n) = (p.id, p.name.clone(), p.tracks.len());
                let first = p.tracks.first().map(|t| (t.cover.clone(), t.album_key()));
                let pic = match first {
                    Some((c, key)) => art(self.cover(c.as_deref()), &key, 46., 8., false),
                    None => symbol("list", 0x4a5264, 0x333a48),
                };
                (pic, name, format!("Playlist · {}", songs(n)), View::Playlist(id))
            }
            Shelf::Albums => {
                let a = self.albums.get(i)?.clone();
                (art(self.cover(a.cover.as_deref()), &a.key, 46., 8., false), a.title, a.artist, View::Album(a.key))
            }
            Shelf::Artists => {
                let (name, n, c) = self.artists.get(i)?.clone();
                (art(self.cover(c.as_deref()), &name, 46., 23., false), name.clone(), songs(n), View::Artist(name))
            }
        };
        let on = self.view == to;
        Some(
            div()
                .id(("sh", i))
                .h(px(58.))
                .w_full()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(14.))
                .cursor_pointer()
                .map(|d| if on { d.bg(ink(0.10)) } else { d.hover(|s| s.bg(ink(0.06))) })
                .child(pic)
                .child(two_lines(title, sub, if on { self.accent() } else { ink(TEXT) }))
                .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
                .into_any_element(),
        )
    }

    // ---- track rows ------------------------------------------------------

    fn state_mark(&self, t: &Track, cx: &mut Cx) -> AnyElement {
        if !t.can_download() {
            return div().w(px(34.)).into_any_element();
        }
        if self.downloaded(t).is_some() {
            return div().w(px(34.)).flex().justify_center().child(icon("check", 17., self.accent())).into_any_element();
        }
        let t2 = t.clone();
        match self.downloads.state(&t.id) {
            Some(JobState::Waiting) => div().w(px(34.)).text_size(px(12.)).text_color(ink(SOFT)).child("wait").into_any_element(),
            Some(JobState::Running(p)) => {
                div().w(px(34.)).text_size(px(12.)).text_color(self.accent()).child(format!("{:.0}%", p * 100.0)).into_any_element()
            }
            _ => icon_btn(SharedString::from(format!("dl-{}", t.id)), "download", "Download", ink(0.75))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.download(vec![t2.clone()], cx)
                }))
                .into_any_element(),
        }
    }

    fn track_row(&mut self, ix: usize, t: &Track, numbered: bool, cx: &mut Cx) -> AnyElement {
        let current = self.current.as_ref().is_some_and(|c| c.id == t.id);
        let accent = self.accent();
        let cover = self.cover(t.cover.as_deref());
        let liked = self.is_liked(&t.id);
        let (t1, t2, t3) = (t.clone(), t.clone(), t.clone());
        let album = t.album.clone();
        // A finished or running download stays in view, the button for starting one does not.
        let quiet = t.can_download() && self.downloaded(t).is_none() && !matches!(self.downloads.state(&t.id), Some(JobState::Waiting | JobState::Running(_)));
        let mark = self.state_mark(t, cx);
        div()
            .id(("row", ix))
            .group("row")
            .h(px(ROW))
            .w_full()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(CORNER))
            .cursor_pointer()
            .map(|d| if current { d.bg(ink(0.05)) } else { d.hover(|s| s.bg(ink(0.05))) })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.current.as_ref().is_some_and(|c| c.id == t1.id) && !this.restored {
                    this.sp_leave();
                    this.toggle(cx);
                } else {
                    let l = (*this.list).clone();
                    let ix = l.iter().position(|x| x.id == t1.id).unwrap_or(0).max(if l.get(ix).is_some_and(|x| x.id == t1.id) { ix } else { 0 });
                    this.play_list(l, ix, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.menu = Some(Menu { track: t2.clone(), at: e.position, queue_ix: None });
                cx.notify();
            }))
            .map(|d| {
                if numbered {
                    d.child(
                        div().w(px(28.)).flex().justify_center().text_size(px(13.5)).text_color(if current { accent } else { ink(SOFT) }).child(
                            if current && self.status.playing { icon("wave", 18., accent).into_any_element() } else { t.no.to_string().into_any_element() },
                        ),
                    )
                } else {
                    d.child(art(cover, &t.album_key(), 44., 7., false))
                }
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if current { accent } else { ink(TEXT) })
                            .child(t.title.clone()),
                    )
                    .child(div().truncate().text_size(px(12.5)).text_color(ink(SOFT)).child(t.artist.clone())),
            )
            .when(!numbered && self.page_w > 780.0, |d| d.child(div().w(relative(0.24)).truncate().text_size(px(13.)).text_color(ink(SOFT)).child(album)))
            .when(self.page_w > 560.0, |d| {
                d.child(div().w(px(86.)).flex_none().truncate().text_size(px(12.)).text_color(ink(FAINT)).child(if t.lossless() { t.quality() } else { String::new() }))
            })
            .child(div().w(px(34.)).flex_none().when(quiet, |d| d.invisible().group_hover("row", |s| s.visible())).child(mark))
            .child(
                icon_btn(("like", ix), if liked { "heart-on" } else { "heart" }, if liked { "Remove from liked" } else { "Like" }, if liked { accent } else { ink(FAINT) })
                    .when(!liked, |d| d.invisible().group_hover("row", |s| s.visible()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.like(&t3, cx)
                    })),
            )
            .child(div().w(px(46.)).flex().justify_end().text_size(px(13.)).text_color(ink(SOFT)).child(if t.secs > 0.0 { clock(t.secs) } else { "-".into() }))
            .child({
                let t = t.clone();
                icon_btn(("more", ix), "dots", "More", ink(0.8)).invisible().group_hover("row", |s| s.visible()).on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.menu = Some(Menu { track: t.clone(), at: e.position(), queue_ix: None });
                    cx.notify();
                }))
            })
            .into_any_element()
    }

    fn track_list(&mut self, numbered: bool, cx: &mut Cx) -> AnyElement {
        uniform_list(
            "tracks",
            self.list.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let list = this.list.clone();
                range.map(|i| this.track_row(i, &list[i], numbered, cx)).collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .pb(px(28.))
        .into_any_element()
    }

    fn list_actions(&self, cx: &mut Cx) -> Div {
        let (a, b, c) = (self.list.clone(), self.list.clone(), self.list.clone());
        let remote = self.list.iter().any(|t| t.can_download());
        div()
            .flex()
            .flex_wrap()
            .gap(px(10.))
            .child(pill("play-all", Some("play"), "Play", true).on_click(cx.listener(move |this, _, _, cx| {
                this.state.shuffle = false;
                this.play_list((*a).clone(), 0, cx)
            })))
            .child(pill("shuffle-all", Some("shuffle"), "Shuffle", false).on_click(cx.listener(move |this, _, _, cx| this.play_shuffled((*b).clone(), cx))))
            .when(remote, |d| {
                d.child(pill("dl-all", Some("download"), "Download all", false).on_click(cx.listener(move |this, _, _, cx| this.download((*c).clone(), cx))))
            })
    }

    fn list_page(&mut self, title: &str, empty: &str, cx: &mut Cx) -> AnyElement {
        let secs: f64 = self.list.iter().map(|t| t.secs).sum();
        let page = div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(
            div().child(heading(title.to_string())).child(note(if self.list.is_empty() {
                empty.to_string()
            } else {
                format!("{}, {}", songs(self.list.len()), clock(secs))
            })),
        );
        if self.list.is_empty() {
            return page.into_any_element();
        }
        page.child(self.list_actions(cx)).child(self.track_list(false, cx)).into_any_element()
    }

    // ---- cards -----------------------------------------------------------

    /// How many cards fit in a row, and how wide each one is.
    fn fit(&self) -> (usize, f32) {
        let n = ((self.page_w + GAP) / (158.0 + GAP)).floor().max(2.0);
        (n as usize, ((self.page_w - GAP * (n - 1.0)) / n).floor())
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, id: (&'static str, usize), cover: Option<&str>, key: &str, title: &str, sub: &str, on: bool, cx: &mut Cx, f: impl Fn(&mut Shell, &mut Cx) + 'static) -> Stateful<Div> {
        let cover = self.cover(cover);
        let w = self.fit().1;
        let group = SharedString::from(format!("{}{}", id.0, id.1));
        let accent = self.accent();
        div()
            .id(id)
            .group(group.clone())
            .w(px(w))
            .flex_none()
            .cursor_pointer()
            .child(
                div().relative().child(art(cover, key, w, CORNER, true)).child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(CORNER))
                        .group_hover(group.clone(), |s| s.bg(ink(0.06))),
                )
                .when(id.0 == "pop", |d| {
                    let pause = on && self.status.playing;
                    d.child(
                        div()
                            .absolute()
                            .right(px(10.))
                            .bottom(px(10.))
                            .size(px(42.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(0xe9ebf0))
                            .shadow_lg()
                            .when(!on, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                            .child(icon(if pause { "pause" } else { "play" }, 19., black().opacity(0.88))),
                    )
                }),
            )
            .child(div().mt(px(10.)).truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(if on { accent } else { ink(TEXT) }).child(title.to_string()))
            .child(div().truncate().text_size(px(12.5)).text_color(ink(SOFT)).child(sub.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| f(this, cx)))
    }

    fn row_of(cards: Vec<Stateful<Div>>) -> Div {
        div().flex().flex_none().flex_wrap().gap_x(px(GAP)).gap_y(px(20.)).children(cards)
    }

    fn album_cards(&mut self, tag: &'static str, ix: Vec<usize>, cx: &mut Cx) -> Div {
        let cards = ix
            .into_iter()
            .map(|i| {
                let a = self.albums[i].clone();
                let key = a.key.clone();
                self.card((tag, i), a.cover.as_deref(), &a.key, &a.title, &a.artist, false, cx, move |s, cx| s.go(View::Album(key.clone()), cx))
            })
            .collect();
        Self::row_of(cards)
    }

    fn remote_cards(&mut self, tag: &'static str, list: &[RemoteAlbum], cx: &mut Cx) -> Div {
        let cards = list
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let to = a.clone();
                self.card((tag, i), a.cover.as_deref(), &a.id, &a.artist, &a.title, false, cx, move |s, cx| s.go(View::Remote(to.clone()), cx))
            })
            .collect();
        Self::row_of(cards)
    }

    /// Album grid drawn row by row, so that thousands of covers stay cheap.
    fn album_grid(&mut self, cx: &mut Cx) -> AnyElement {
        let (cols, w) = self.fit();
        uniform_list(
            "albums",
            self.albums.len().div_ceil(cols),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|r| {
                        let ix = (r * cols..((r + 1) * cols).min(this.albums.len())).collect();
                        div().h(px(w + 72.)).child(this.album_cards("al", ix, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    // ---- pages -----------------------------------------------------------

    fn page(&mut self, cx: &mut Cx) -> AnyElement {
        match self.view.clone() {
            View::Home => self.home(cx),
            View::Search => self.search_page(cx),
            View::Songs => self.list_page("Local files", "Your library is empty. Add a folder in Settings, or drop one on this window.", cx),
            View::Liked => self.list_page("Liked songs", "Songs you like will show up here.", cx),
            View::Albums => {
                let sub = if self.albums.is_empty() { "Your library is empty. Add a folder in Settings.".to_string() } else { format!("{} in your library", self.albums.len()) };
                let grid = self.album_grid(cx);
                div().flex_1().min_h_0().flex().flex_col().gap(px(16.)).child(div().child(heading("Albums")).child(note(sub))).child(grid).into_any_element()
            }
            View::Popular => self.popular_page(cx),
            View::Playlist(id) => self.playlist_page(id, cx),
            View::Artist(a) => self.list_page(&a, "No songs in your library.", cx),
            View::Album(k) => {
                let Some(a) = self.albums.iter().find(|a| a.key == k).cloned() else {
                    return note("This album is no longer in your library.").into_any_element();
                };
                self.album_page(&a.title, &a.artist, a.year, a.cover.as_deref(), &a.key, None, cx)
            }
            View::Remote(a) => {
                let status = match &self.remote {
                    Fetch::Loading | Fetch::Idle => Some("Loading songs…".to_string()),
                    Fetch::Failed(e) => Some(e.clone()),
                    Fetch::Ready(_) => None,
                };
                self.album_page(&a.title, &a.artist, a.year, a.cover.as_deref(), &a.id, status, cx)
            }
            View::Downloads => self.downloads_page(cx),
            View::Sound => self.sound_page(cx),
            View::Settings => self.settings_page(cx),
            View::Spotify => self.sp_page(cx),
            View::SpotifyList(l) => self.sp_list_page(l, cx),
            View::NowPlaying => div().into_any_element(),
        }
    }

    fn scroll(id: &'static str) -> Stateful<Div> {
        div().id(id).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(22.)).pb(px(30.))
    }

    fn genres(&self, cx: &mut Cx) -> Div {
        div().flex().flex_none().child(Self::choices().flex_shrink(1.).min_w_0().flex_wrap().children(sources::GENRES.iter().enumerate().map(|(i, g)| {
            Self::segment(("genre", i), g.0, self.genre == i).on_click(cx.listener(move |this, _, _, cx| {
                this.load_popular(i);
                this.refresh_list(cx);
            }))
        })))
    }

    fn shelf_head(title: &'static str, id: &'static str) -> (Div, Stateful<Div>) {
        (
            div().flex().flex_none().items_center().justify_between().child(section(title)),
            div().id(id).px(px(10.)).py(px(4.)).rounded_full().cursor_pointer().text_size(px(13.)).text_color(ink(SOFT)).hover(|s| s.bg(ink(0.08)).text_color(ink(TEXT))).child("Show all"),
        )
    }

    /// Grey shapes in place of cards that are still on their way.
    fn blanks(&self, rows: usize) -> Div {
        let (n, w) = self.fit();
        div().flex().flex_none().flex_wrap().gap_x(px(GAP)).gap_y(px(20.)).children((0..n * rows).map(|_| {
            div()
                .w(px(w))
                .child(div().size(px(w)).rounded(px(CORNER)).bg(ink(0.06)))
                .child(div().mt(px(12.)).h(px(12.)).w(relative(0.7)).rounded_full().bg(ink(0.06)))
                .child(div().mt(px(9.)).mb(px(5.)).h(px(10.)).w(relative(0.45)).rounded_full().bg(ink(0.045)))
        }))
    }

    fn retry(&self, id: &'static str, e: &str, cx: &mut Cx, f: impl Fn(&mut Shell, &mut Cx) + 'static) -> Div {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(12.))
            .child(note(format!("Couldn't load this: {e}")))
            .child(pill(id, None, "Try again", false).on_click(cx.listener(move |this, _, _, cx| {
                f(this, cx);
                cx.notify();
            })))
    }

    fn popular_cards(&mut self, cx: &mut Cx) -> AnyElement {
        let list = match &self.popular {
            Fetch::Failed(e) => return self.retry("re-pop", &e.clone(), cx, |s, _| s.load_popular(s.genre)).into_any_element(),
            Fetch::Ready(l) => l.clone(),
            _ => return self.blanks(2).into_any_element(),
        };
        if list.is_empty() {
            return note("Nothing here right now. Try another genre.").into_any_element();
        }
        let n = self.fit().0 * 2;
        let cards = list
            .iter()
            .take(n)
            .enumerate()
            .map(|(i, t)| {
                let on = self.current.as_ref().is_some_and(|c| c.id == t.id);
                let id = t.id.clone();
                let menu = t.clone();
                self.card(("pop", i), t.cover.as_deref(), &t.id, &t.title, &t.artist, on, cx, move |s, cx| {
                    if s.current.as_ref().is_some_and(|c| c.id == id) && !s.restored {
                        s.toggle(cx)
                    } else if let Fetch::Ready(l) = &s.popular {
                        let l = l.clone();
                        s.play_list(l, i, cx)
                    }
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        this.menu = Some(Menu { track: menu.clone(), at: e.position, queue_ix: None });
                        cx.notify();
                    }),
                )
            })
            .collect();
        Self::row_of(cards).into_any_element()
    }

    fn popular_page(&mut self, cx: &mut Cx) -> AnyElement {
        let body = match &self.popular {
            Fetch::Failed(e) => self.retry("re-pop2", &e.clone(), cx, |s, _| s.load_popular(s.genre)).into_any_element(),
            Fetch::Ready(_) => self.track_list(false, cx),
            _ => note("Loading…").into_any_element(),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Popular this week"))
            .child(self.genres(cx))
            .when(!self.list.is_empty(), |d| d.child(self.list_actions(cx)))
            .child(body)
            .into_any_element()
    }

    fn home(&mut self, cx: &mut Cx) -> AnyElement {
        let mut page = Self::scroll("home").child(heading(match local_hour() {
            5..18 => "Good morning",
            _ => "Good evening",
        }));

        let mp3 = self.state.show_mp3;
        let recent: Vec<Track> = self.state.recent.iter().filter(|t| mp3 || !t.mp3_only()).take(if self.page_w > 760.0 { 8 } else { 4 }).cloned().collect();
        if recent.len() > 1 {
            let cols = if self.page_w > 760.0 { 4.0 } else { 2.0 };
            let w = ((self.page_w - 10.0 * (cols - 1.0)) / cols).floor();
            let tiles: Vec<_> = recent
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let cover = self.cover(t.cover.as_deref());
                    let on = self.current.as_ref().is_some_and(|c| c.id == t.id);
                    let color = if on { self.accent() } else { ink(TEXT) };
                    div()
                        .id(("recent", i))
                        .w(px(w))
                        .h(px(56.))
                        .pr(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(13.))
                        .rounded(px(CORNER))
                        .overflow_hidden()
                        .bg(ink(0.065))
                        .cursor_pointer()
                        .hover(|s| s.bg(ink(0.13)))
                        .child(art(cover, &t.album_key(), 56., CORNER, false))
                        .child(two_lines(t.title.clone(), t.artist.clone(), color))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mp3 = this.state.show_mp3;
                            let r: Vec<Track> = this.state.recent.iter().filter(|t| mp3 || !t.mp3_only()).cloned().collect();
                            this.play_list(r, i, cx)
                        }))
                })
                .collect();
            page = page.child(div().flex().flex_none().flex_wrap().gap(px(10.)).children(tiles));
        }

        if mp3 {
            let (head, all) = Self::shelf_head("Popular this week", "all-pop");
            let cards = self.popular_cards(cx);
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(14.))
                    .child(head.child(all.on_click(cx.listener(|this, _, _, cx| this.go(View::Popular, cx)))))
                    .child(self.genres(cx))
                    .child(cards),
            );
        }

        if !self.albums.is_empty() {
            let mut new: Vec<usize> = (0..self.albums.len()).collect();
            new.sort_by_key(|i| std::cmp::Reverse(self.albums[*i].added));
            new.truncate(self.fit().0);
            let cards = self.album_cards("new", new, cx);
            let (head, all) = Self::shelf_head("Your albums", "all-alb");
            page = page.child(
                div().flex().flex_col().flex_none().gap(px(14.)).child(head.child(all.on_click(cx.listener(|this, _, _, cx| this.go(View::Albums, cx))))).child(cards),
            );
        }

        let shows = match &self.concerts {
            Fetch::Ready(l) => {
                let l: Vec<_> = l.iter().take(self.fit().0).cloned().collect();
                Some(self.remote_cards("live", &l, cx))
            }
            Fetch::Failed(_) => None,
            _ => Some(self.blanks(1)),
        };
        if let Some(shows) = shows {
            let (head, all) = Self::shelf_head("Live concerts in FLAC", "all-live");
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(14.))
                    .child(head.child(all.on_click(cx.listener(|this, _, _, cx| {
                        this.tab = Tab::Concerts;
                        this.go(View::Search, cx)
                    }))))
                    .child(shows),
            );
        }
        page.into_any_element()
    }



    fn search_page(&mut self, cx: &mut Cx) -> AnyElement {
        let empty = self.search.read(cx).text().trim().is_empty();
        let mut tabs = vec![("Concerts", Tab::Concerts), ("Local files", Tab::Mine), ("My server", Tab::Server)];
        if self.state.show_mp3 {
            tabs.insert(0, ("Audius", Tab::Online));
        }
        if self.sp.connected() {
            tabs.insert(0, ("Spotify", Tab::Spotify));
        }
        let head = div().flex().flex_none().child(Self::choices().children(tabs.into_iter().enumerate().map(|(i, (label, tab))| {
            Self::segment(("tab", i), label, self.tab == tab).on_click(cx.listener(move |this, _, _, cx| {
                this.tab = tab;
                this.run_search(cx);
                this.refresh_list(cx);
            }))
        })));
        let body = match self.tab {
            Tab::Online => match &self.online {
                Fetch::Failed(e) => self.retry("re-search", &e.clone(), cx, |s, cx| s.run_search(cx)).into_any_element(),
                Fetch::Ready(_) if self.list.is_empty() => note("No results. This searches independent artists on Audius, so major-label songs may be missing.").into_any_element(),
                _ if !self.list.is_empty() => self.track_list(false, cx),
                _ => note("Searching…").into_any_element(),
            },
            Tab::Spotify => self.sp_results(cx),
            Tab::Mine if empty => note("Start typing to search your files.").into_any_element(),
            Tab::Mine if self.list.is_empty() => note("No results in your files.").into_any_element(),
            Tab::Mine => self.track_list(false, cx),
            Tab::Concerts => match std::mem::replace(&mut self.archive, Fetch::Idle) {
                Fetch::Ready(l) => {
                    let el = Self::scroll("archive")
                        .child(note(if l.is_empty() {
                            "No results. Try the name of a band or a venue."
                        } else {
                            "Recordings from the Internet Archive, shared with the bands' permission for personal listening. All in FLAC."
                        }))
                        .child(self.remote_cards("ia", &l, cx))
                        .into_any_element();
                    self.archive = Fetch::Ready(l);
                    el
                }
                Fetch::Failed(e) => {
                    let el = note(e.clone()).into_any_element();
                    self.archive = Fetch::Failed(e);
                    el
                }
                f => {
                    self.archive = f;
                    note("Searching…").into_any_element()
                }
            },
            Tab::Server => match std::mem::replace(&mut self.server, Fetch::Idle) {
                Fetch::Ready((albums, tracks)) => {
                    let rows: Vec<_> = {
                        // Clicking a row plays the visible results.
                        let shown = Rc::new(tracks.clone());
                        let old = std::mem::replace(&mut self.list, shown);
                        let rows = tracks.iter().enumerate().map(|(i, t)| self.track_row(i, t, false, cx)).collect();
                        if tracks.is_empty() {
                            self.list = old;
                        }
                        rows
                    };
                    let el = Self::scroll("server")
                        .when(albums.is_empty() && tracks.is_empty(), |d| d.child(note("No results.")))
                        .child(self.remote_cards("ss", &albums, cx))
                        .child(div().children(rows))
                        .into_any_element();
                    self.server = Fetch::Ready((albums, tracks));
                    el
                }
                Fetch::Failed(e) => {
                    let el = note(e.clone()).into_any_element();
                    self.server = Fetch::Failed(e);
                    el
                }
                Fetch::Loading => {
                    self.server = Fetch::Loading;
                    note("Searching…").into_any_element()
                }
                Fetch::Idle => div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(14.))
                    .child(note("Connect Navidrome, Gonic or another Subsonic-compatible server to play your own collection."))
                    .child(pill("to-settings", None, "Connect a server", true).on_click(cx.listener(|this, _, _, cx| this.go(View::Settings, cx))))
                    .into_any_element(),
            },
        };
        div().flex_1().min_h_0().flex().flex_col().gap(px(18.)).child(head).child(body).into_any_element()
    }



    fn playlist_page(&mut self, id: u64, cx: &mut Cx) -> AnyElement {
        let name = self.state.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        let list = self.list_page(&name, "This playlist is empty. Right-click a song to add it.", cx);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .flex()
                    .gap(px(8.))
                    .child(pill("pl-rename", None, "Rename", false).on_click(cx.listener(move |this, _, w, cx| this.open_dialog(Dialog::Rename(id), w, cx))))
                    .child(icon_btn("pl-del", "trash", "Delete playlist", ink(0.8)).on_click(cx.listener(move |this, _, w, cx| this.open_dialog(Dialog::Delete(id), w, cx)))),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn album_page(&mut self, title: &str, artist: &str, year: Option<u32>, cover: Option<&str>, key: &str, status: Option<String>, cx: &mut Cx) -> AnyElement {
        let cover = self.cover(cover);
        let secs: f64 = self.list.iter().map(|t| t.secs).sum();
        let mut facts = vec![artist.to_string()];
        facts.extend(year.map(|y| y.to_string()));
        if !self.list.is_empty() {
            facts.push(songs(self.list.len()));
            facts.push(clock(secs));
        }
        let loaded = status.is_none();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(22.))
                    .items_end()
                    .child(art(cover, key, 176., CORNER, true).shadow_lg())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(div().text_size(px(34.)).line_height(px(42.)).font_weight(FontWeight::BOLD).text_color(ink(TEXT)).line_clamp(2).child(title.to_string()))
                            .child(note(facts.join(" · ")))
                            .when(loaded, |d| d.child(self.list_actions(cx).mt(px(4.)))),
                    ),
            )
            .children(status.map(note))
            .when(loaded, |d| d.child(self.track_list(true, cx)))
            .into_any_element()
    }

    fn downloads_page(&mut self, cx: &mut Cx) -> AnyElement {
        let jobs = self.downloads.jobs.lock().clone();
        let accent = self.accent();
        let done = jobs.iter().any(|j| matches!(j.state, JobState::Done(_) | JobState::Failed(_)));
        let rows: Vec<_> = jobs
            .iter()
            .enumerate()
            .map(|(i, j)| {
                let cover = self.cover(j.track.cover.as_deref());
                let (text, frac) = match &j.state {
                    JobState::Waiting => ("Waiting".to_string(), None),
                    JobState::Running(p) => (format!("{:.0}%", p * 100.0), Some(*p)),
                    JobState::Done(_) => ("Downloaded and verified".into(), None),
                    JobState::Failed(e) => (e.clone(), None),
                };
                let (id, t) = (j.track.id.clone(), j.track.clone());
                let failed = matches!(j.state, JobState::Failed(_));
                let path = if let JobState::Done(p) = &j.state { Some(p.clone()) } else { None };
                div()
                    .h(px(64.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(art(cover, &j.track.album_key(), 46., 10., false))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).text_color(ink(TEXT)).child(j.track.title.clone()))
                            .child(div().truncate().text_size(px(12.5)).text_color(ink(SOFT)).child(text))
                            .children(frac.map(|p| div().mt(px(5.)).h(px(4.)).rounded_full().bg(ink(0.16)).child(div().h_full().w(relative(p)).rounded_full().bg(accent)))),
                    )
                    .when(failed, |d| {
                        d.child(pill(("retry", i), None, "Retry", false).on_click(cx.listener(move |this, _, _, cx| this.download(vec![t.clone()], cx))))
                    })
                    .children(path.map(|p| icon_btn(("reveal", i), "folder", "Show in folder", ink(0.75)).on_click(move |_, _, cx| cx.reveal_path(&p))))
                    .child(icon_btn(("cancel", i), "close", "Remove from list", ink(0.75)).on_click(cx.listener(move |this, _, _, cx| {
                        this.downloads.cancel(&id);
                        cx.notify();
                    })))
            })
            .collect();
        let empty = rows.is_empty();
        Self::scroll("downloads")
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .gap(px(16.))
                    .child(div().flex_1().min_w_0().child(heading("Downloads")).child(note(format!("Saved to {}", self.download_dir().display()))))
                    .when(done, |d| {
                        d.child(pill("dl-clear", None, "Clear finished", false).on_click(cx.listener(|this, _, _, cx| {
                            this.downloads.clear_finished();
                            cx.notify();
                        })))
                    }),
            )
            .when(empty, |d| d.child(note("Nothing is downloading. You can download concerts, songs from your server and songs the artist allows.")))
            .child(div().children(rows))
            .into_any_element()
    }

    // ---- sound -----------------------------------------------------------

    fn option(&self, title: &'static str, text: &'static str, sw: impl IntoElement) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).text_color(ink(TEXT)).child(title))
                    .child(note(text)),
            )
            .child(sw)
    }

    fn sound_page(&mut self, cx: &mut Cx) -> AnyElement {
        let accent = self.accent();
        let (dsp, out) = (self.state.dsp.clone(), self.state.output.clone());
        let step = |label: &'static str, value: String| {
            div()
                .flex_1()
                .min_w_0()
                .p(px(14.))
                .rounded(px(16.))
                .bg(ink(0.05))
                .child(div().text_size(px(12.5)).text_color(ink(SOFT)).child(label))
                .child(div().mt(px(3.)).text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(ink(TEXT)).child(value))
        };
        let path = match (&self.status.path, self.current.is_some() && !self.restored && !self.sp.front) {
            (Some(p), true) => {
                let s = &self.status.source;
                let khz = |r: u32| format!("{} kHz", r as f64 / 1000.0);
                let mut work = vec![];
                if p.resampled {
                    work.push(format!("Converted to {}", khz(p.rate)));
                }
                if dsp.eq_active() {
                    work.push("equalizer".into());
                }
                if dsp.crossfeed {
                    work.push("crossfeed".into());
                }
                if dsp.replay_gain {
                    work.push("ReplayGain".into());
                }
                if dsp.volume_gain() != 1.0 {
                    work.push("volume".into());
                }
                let bits = s.bits.map(|b| format!("{b} bit, ")).unwrap_or_else(|| "lossy, ".into());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(step("Source", format!("{} {bits}{}", s.codec.to_uppercase(), khz(s.rate))))
                            .child(step("Processing", if work.is_empty() { "None".into() } else { format!("{}, 64 bit", work.join(", ")) }))
                            .child(step("Output", format!("{}, {}, {}", if p.exclusive { "Exclusive" } else { "Shared" }, p.bits, khz(p.rate)))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.5))
                            .text_color(if p.bit_perfect { accent } else { ink(SOFT) })
                            .when(p.bit_perfect, |d| d.child(icon("check", 17., accent)))
                            .child(if p.bit_perfect {
                                "Bit-perfect: your DAC gets exactly the samples in the file."
                            } else if !p.exclusive {
                                "Sound goes through the Windows mixer. Turn on exclusive mode to bypass it."
                            } else if s.bits.is_none() {
                                "This file is lossy. Look for a FLAC version for full quality."
                            } else if p.resampled && !out.upsample {
                                "Your device doesn't accept this file's sample rate, so it's converted to the closest one it supports."
                            } else {
                                "Sound is being processed. For bit-perfect output, set full volume and turn off effects."
                            }),
                    )
            }
            _ if self.sp.front => note("Spotify's player sends this song to your sound card itself, with the output settings below. The effects don't apply to it."),
            _ => note("Play something to see what happens to the sound on its way out."),
        };

        let mut devices = vec![(None, "Windows default device".to_string())];
        devices.extend(self.devices.iter().map(|d| (Some(d.id.clone()), d.name.clone())));
        let devices: Vec<_> = devices
            .into_iter()
            .enumerate()
            .map(|(i, (id, name))| {
                let on = out.device == id;
                div()
                    .id(("dev", i))
                    .h(px(40.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(13.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .text_color(ink(if on { TEXT } else { 0.76 }))
                    .map(|d| if on { d.bg(ink(0.13)) } else { d.hover(|s| s.bg(ink(0.07))) })
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(on, |d| d.child(icon("check", 17., accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.output.device = id.clone();
                        this.push_output();
                        cx.notify();
                    }))
            })
            .collect();

        let bands: Vec<_> = EQ_FREQS
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let g = dsp.eq[i];
                let frac = (g / 24.0) as f32;
                let color = if dsp.eq_on { accent } else { ink(0.4) };
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(ink(SOFT)).child(if g == 0.0 { "0".into() } else { format!("{g:+.1}") }))
                    .child(
                        div()
                            .id(("eq", i))
                            .relative()
                            .w(px(34.))
                            .h(px(150.))
                            .cursor_pointer()
                            .child(self.measure(Drag::Eq(i)))
                            .child(div().absolute().left(px(15.)).top_0().w(px(4.)).h_full().rounded_full().bg(ink(0.15)))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(15.))
                                    .w(px(4.))
                                    .rounded_full()
                                    .bg(color)
                                    .top(relative(if frac > 0.0 { 0.5 - frac } else { 0.5 }))
                                    .h(relative(frac.abs())),
                            )
                            .child(div().absolute().left(px(9.)).top(relative(0.5 - frac)).mt(px(-8.)).size(px(16.)).rounded_full().bg(white()).shadow_md())
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.start_drag(Drag::Eq(i), e.position, cx))),
                    )
                    .child(div().text_size(px(12.)).text_color(ink(SOFT)).child(if *f >= 1000.0 { format!("{:.0}k", f / 1000.0) } else { format!("{f:.0}") }))
            })
            .collect();
        const PRESETS: [(&str, [f64; 10]); 5] = [
            ("Flat", [0.0; 10]),
            ("Bass boost", [6.0, 5.0, 3.5, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            ("Vocals", [-2.0, -1.5, -1.0, 0.5, 2.0, 3.0, 3.0, 2.0, 0.5, 0.0]),
            ("Bright", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 1.5, 2.5, 3.5, 4.0]),
            ("Low volume", [5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.5, 1.5, 3.0, 4.0]),
        ];
        let presets: Vec<_> = PRESETS
            .iter()
            .enumerate()
            .map(|(i, (n, v))| {
                pill(("preset", i), None, *n, false).on_click(cx.listener(move |this, _, _, cx| {
                    this.state.dsp.eq = *v;
                    this.state.dsp.eq_on = i != 0;
                    this.push_dsp();
                    cx.notify();
                }))
            })
            .collect();

        Self::scroll("sound")
            .gap(px(26.))
            .child(div().flex().flex_col().gap(px(14.)).child(heading("Sound")).child(path))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(section("Output"))
                    .child(self.option(
                        "Exclusive mode",
                        "Bypasses the Windows mixer and matches your DAC to the song. Other apps go silent while music plays.",
                        switch("sw-ex", out.exclusive).on_click(cx.listener(|this, _, _, cx| {
                            this.state.output.exclusive ^= true;
                            this.push_output();
                            cx.notify();
                        })),
                    ))
                    .children(out.exclusive.then(|| self.option(
                        "Upsampling",
                        "Converts to the highest multiple your DAC accepts (64-bit sinc filter). Helps some DACs, but output is no longer bit-perfect.",
                        switch("sw-up", out.upsample).on_click(cx.listener(|this, _, _, cx| {
                            this.state.output.upsample ^= true;
                            this.push_output();
                            cx.notify();
                        })),
                    )))
                    .child(div().flex().flex_col().gap(px(2.)).children(devices)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(section("Effects"))
                    .child(self.option(
                        "Volume levelling",
                        "Uses ReplayGain tags in your files, without compressing dynamics.",
                        switch("sw-rg", dsp.replay_gain).on_click(cx.listener(|this, _, _, cx| {
                            this.state.dsp.replay_gain ^= true;
                            this.push_dsp();
                            cx.notify();
                        })),
                    ))
                    .child(self.option(
                        "Headphone crossfeed",
                        "Blends a little of each channel into the other, as with speakers. Easier on the ears with wide old recordings.",
                        switch("sw-cf", dsp.crossfeed).on_click(cx.listener(|this, _, _, cx| {
                            this.state.dsp.crossfeed ^= true;
                            this.push_dsp();
                            cx.notify();
                        })),
                    ))
                    .child(self.option(
                        "Equalizer",
                        "Ten bands, ±12 dB each. Headroom is set automatically to avoid clipping.",
                        switch("sw-eq", dsp.eq_on).on_click(cx.listener(|this, _, _, cx| {
                            this.state.dsp.eq_on ^= true;
                            this.push_dsp();
                            cx.notify();
                        })),
                    ))
                    .child(div().flex().max_w(px(680.)).children(bands))
                    .child(div().flex().flex_wrap().gap(px(8.)).children(presets)),
            )
            .into_any_element()
    }

    fn settings_page(&mut self, cx: &mut Cx) -> AnyElement {
        let folders: Vec<_> = self
            .state
            .folders
            .iter()
            .enumerate()
            .map(|(i, f)| {
                div()
                    .h(px(42.))
                    .pl(px(14.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(13.))
                    .bg(ink(0.06))
                    .text_size(px(14.))
                    .text_color(ink(TEXT))
                    .child(icon("folder", 17., ink(SOFT)))
                    .child(div().flex_1().min_w_0().truncate().child(f.display().to_string()))
                    .child(icon_btn(("rm-folder", i), "close", "Remove from library (files stay)", ink(0.75)).on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.state.folders.len() {
                            this.state.folders.remove(i);
                            this.dirty = true;
                            this.rescan(cx);
                        }
                    })))
            })
            .collect();
        let connected = self.state.server.is_some();
        let login_note = match &self.login_state {
            Fetch::Loading => "Connecting…".to_string(),
            Fetch::Failed(e) => e.clone(),
            _ if connected => "Connected. Search it under My server.".into(),
            _ => "Navidrome, Gonic, Airsonic and other Subsonic-compatible servers. Your password is kept in Windows Credential Manager.".into(),
        };
        let sleeping = self.sleep_at.map(|t| t.saturating_duration_since(Instant::now()).as_secs().div_ceil(60));
        let timers: Vec<_> = [15u64, 30, 60, 90]
            .iter()
            .map(|m| {
                let m = *m;
                pill(("sleep", m as usize), None, format!("{m} min"), false).on_click(cx.listener(move |this, _, _, cx| {
                    this.sleep_at = Some(Instant::now() + Duration::from_secs(m * 60));
                    cx.notify();
                }))
            })
            .collect();
        let keys = [
            ("Space", "play or pause"),
            ("← →", "skip 5 seconds"),
            ("Ctrl + ← →", "previous or next song"),
            ("↑ ↓, M", "volume, mute"),
            ("S, R, L", "shuffle, repeat, like"),
            ("Ctrl + F", "search"),
        ];
        Self::scroll("settings")
            .gap(px(28.))
            .child(heading("Settings"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(section("Music folders"))
                    .children(folders)
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(pill("add-folder", Some("plus"), "Add folder", true).on_click(cx.listener(|this, _, _, cx| this.pick_folder(false, cx))))
                            .child(pill("rescan", None, if self.scanning { "Scanning…" } else { "Rescan library" }, false).on_click(cx.listener(|this, _, _, cx| {
                                if !this.scanning {
                                    this.rescan(cx)
                                }
                            }))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .items_start()
                    .child(section("Download folder"))
                    .child(note(self.download_dir().display().to_string()))
                    .child(pill("dl-dir", Some("folder"), "Change folder", false).on_click(cx.listener(|this, _, _, cx| this.pick_folder(true, cx)))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .max_w(px(520.))
                    .child(section("Your server"))
                    .child(note(login_note))
                    .children(self.login.iter().map(field))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(pill("connect", None, "Connect", true).on_click(cx.listener(|this, _, _, cx| this.connect(cx))))
                            .when(connected, |d| d.child(pill("disconnect", None, "Disconnect", false).on_click(cx.listener(|this, _, _, cx| this.disconnect(cx))))),
                    ),
            )
            .child(self.option(
                "Show MP3 songs from Audius",
                "Independent artists, at 320 kbps at most. Off keeps Slipcurrent to lossless sources and your own files.",
                switch("sw-mp3", self.state.show_mp3).on_click(cx.listener(|this, _, _, cx| this.set_show_mp3(!this.state.show_mp3, cx))),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(section("Sleep timer"))
                    .child(note(match sleeping {
                        Some(m) => format!("Music stops in {m} min."),
                        None => "Stops the music after a while.".into(),
                    }))
                    .child(div().flex().gap(px(8.)).children(timers).when(sleeping.is_some(), |d| {
                        d.child(pill("sleep-off", None, "Turn off", false).on_click(cx.listener(|this, _, _, cx| {
                            this.sleep_at = None;
                            cx.notify();
                        })))
                    })),
            )
            .child(
                div().flex().flex_col().gap(px(8.)).child(section("Shortcuts")).children(keys.map(|(k, v)| {
                    div()
                        .flex()
                        .text_size(px(13.5))
                        .child(div().w(px(130.)).text_color(ink(TEXT)).child(k))
                        .child(div().text_color(ink(SOFT)).child(v))
                })),
            )
            .child(note(concat!("Slipcurrent ", env!("CARGO_PKG_VERSION"))))
            .into_any_element()
    }

    // ---- side panel ------------------------------------------------------

    fn side_panel(&mut self, side: Side, cx: &mut Cx) -> Div {
        let body = match side {
            Side::Queue if self.sp.front => self.sp_queue(),
            Side::Queue => {
                let pos = self.state.queue_pos;
                let n = self.state.queue.len().saturating_sub(pos);
                let more = self.state.queue.len() > pos + 1;
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div().h(px(34.)).pl(px(6.)).flex().flex_none().items_center().child(section("Now playing")),
                    )
                    .when(n == 0, |d| d.child(note("Your queue is empty. Play something and what's next will show up here.")))
                    .children(self.queue_row(pos, cx))
                    .when(more, |d| 
                        d.child(
                            div().mt(px(8.)).h(px(34.)).pl(px(6.)).flex().flex_none().items_center().justify_between().child(section("Next up")).child(
                                icon_btn("clear-q", "trash", "Clear next up", ink(0.75)).on_click(cx.listener(|this, _, _, cx| this.clear_upcoming(cx))),
                            ),
                        )
                    )
                    .child(
                        uniform_list(
                            "queue",
                            n.saturating_sub(1),
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range.filter_map(|i| this.queue_row(pos + 1 + i, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .flex_1()
                        .min_h_0(),
                    )
                    .into_any_element()
            }
            Side::Lyrics => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().h(px(34.)).px(px(6.)).flex().items_center().child(section("Lyrics")))
                .child(self.lyrics_view(16., cx))
                .into_any_element(),
        };
        surface()
            .w(px(self.side_w.1))
            .flex_none()
            .h_full()
            .child(
                div()
                    .relative()
                    .size_full()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }

    fn queue_row(&mut self, ix: usize, cx: &mut Cx) -> Option<AnyElement> {
        let t = self.state.queue.get(ix)?.clone();
        let now = ix == self.state.queue_pos;
        let accent = self.accent();
        let cover = self.cover(t.cover.as_deref());
        let menu = t.clone();
        Some(
            div()
                .id(("q", ix))
                .group("queue-row")
                .w_full()
                .h(px(56.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(CORNER))
                .cursor_pointer()
                .map(|d| if now { d } else { d.hover(|s| s.bg(ink(0.07))) })
                .child(art(cover, &t.album_key(), 42., 7., false))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(if now { accent } else { ink(TEXT) }).child(t.title.clone()))
                        .child(div().truncate().text_size(px(12.)).text_color(ink(SOFT)).child(t.artist.clone())),
                )
                .child(
                    div()
                        .relative()
                        .w(px(42.))
                        .h(px(34.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(ink(SOFT))
                                .when(!now, |d| d.group_hover("queue-row", |s| s.invisible()))
                                .child(if t.secs > 0.0 { clock(t.secs) } else { "-".into() }),
                        )
                        .when(!now, |d| {
                            d.child(
                                icon_btn(("unq", ix), "close", "Remove from queue", ink(0.8))
                                    .absolute()
                                    .right(px(-6.))
                                    .invisible()
                                    .group_hover("queue-row", |s| s.visible())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.unqueue(ix, cx)
                                    })),
                            )
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| if now {
                    this.sp_leave();
                    this.toggle(cx)
                } else {
                    this.play_at(ix, cx)
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.menu = Some(Menu { track: menu.clone(), at: e.position, queue_ix: Some(ix) });
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    fn lyrics_view(&self, text: f32, cx: &mut Cx) -> AnyElement {
        let Some(l) = &self.lyrics else {
            return note("No lyrics for this song. Slipcurrent reads them from an .lrc file next to the song, or from its tags.").into_any_element();
        };
        let pos = self.status.position;
        let now = l.lines.iter().rposition(|x| x.0.is_some_and(|t| t <= pos + 0.15));
        let timed = l.lines.first().is_some_and(|x| x.0.is_some());
        // Timed text keeps the current line near the top; plain text just scrolls.
        let from = if timed { now.unwrap_or(0).saturating_sub(2) } else { 0 };
        div()
            .id("lyrics")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(text * 0.55))
            .children(l.lines.iter().enumerate().skip(from).map(|(i, (at, line))| {
                let on = !timed || Some(i) == now;
                let at = *at;
                div()
                    .id(("ly", i))
                    .text_size(px(text))
                    .line_height(px(text * 1.35))
                    .font_weight(if on && timed { FontWeight::BOLD } else { FontWeight::MEDIUM })
                    .text_color(ink(if on { TEXT } else { FAINT }))
                    .child(if line.is_empty() { " ".to_string() } else { line.clone() })
                    .when_some(at, |d, t| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            this.seek(t);
                            cx.notify();
                        }))
                    })
            }))
            .into_any_element()
    }

    // ---- player ----------------------------------------------------------

    fn wave_bar(&self, d: Drag, cx: &mut Cx) -> Stateful<Div> {
        let peaks = self.wave.clone();
        let (p, accent, big) = (self.progress(), self.accent(), d == Drag::BigSeek);
        let group = if big { "seek-big" } else { "seek" };
        div()
            .id(group)
            .group(group)
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .cursor_pointer()
            .child(self.measure(d))
            .child(canvas(|_, _, _| (), move |b, _, window, _| {
                if big { viz::paint_wave(b, peaks.as_deref(), p, accent, window) } else { viz::paint_line(b, p, ink(0.95), window) }
            }).absolute().inset_0().size_full())
            .when(!big, |d| {
                d.child(div().absolute().top(px(6.)).left(relative(p)).ml(px(-6.)).size(px(12.)).rounded_full().bg(white()).invisible().group_hover(group, |s| s.visible()))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.start_drag(d, e.position, cx)))
    }

    fn times(&self) -> (String, String) {
        let d = self.duration();
        (clock(self.progress() as f64 * d), clock(d))
    }

    fn transport(&self, big: bool, cx: &mut Cx) -> Div {
        let accent = self.accent();
        let st = &self.state;
        let dim = ink(0.85);
        let size_px = if big { 56. } else { 38. };
        let playing = self.status.playing;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if big { 14. } else { 8. }))
            .child(icon_btn("shuffle", "shuffle", "Shuffle (S)", if st.shuffle { accent } else { ink(FAINT) }).on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))))
            .child(icon_btn("prev", "prev", "Previous", dim).on_click(cx.listener(|this, _, _, cx| this.previous(cx))))
            .child(
                div()
                    .id("play")
                    .size(px(size_px))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(ink(0.95))
                    .hover(|s| s.bg(white()))
                    .active(|s| s.bg(ink(0.8)))
                    .shadow_md()
                    .child(icon(if playing { "pause" } else { "play" }, size_px * 0.46, black().opacity(if playing && self.status.buffering { 0.4 } else { 0.88 })))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .child(icon_btn("next", "next", "Next", dim).on_click(cx.listener(|this, _, _, cx| this.skip(cx))))
            .child(
                icon_btn(
                    "repeat",
                    if st.repeat == Repeat::One { "repeat-one" } else { "repeat" },
                    "Repeat (R)",
                    if st.repeat == Repeat::Off { ink(FAINT) } else { accent },
                )
                .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat(cx))),
            )
    }

    fn quality_badge(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let p = self.status.path.as_ref().filter(|_| self.current.is_some() && !self.restored)?;
        let s = &self.status.source;
        let khz = s.rate as f64 / 1000.0;
        let label = match s.bits {
            Some(b) => format!("{b}/{khz}"),
            None => match self.current.as_ref().and_then(|t| t.kbps) {
                Some(k) => format!("{} {k}", s.codec.to_uppercase()),
                None => s.codec.to_uppercase(),
            },
        };
        let accent = self.accent();
        let (sub, color) = match (p.bit_perfect, p.exclusive) {
            (true, _) => ("bit-perfect", accent),
            (_, true) => ("exclusive", ink(SOFT)),
            _ => ("shared", ink(SOFT)),
        };
        Some(
            div()
                .id("badge")
                .flex_none()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(12.))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.1)))
                .tooltip(tip("Signal path"))
                .text_size(px(13.))
                .line_height(px(17.))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(ink(TEXT)).child(label))
                .child(div().text_size(px(12.)).text_color(color).child(sub))
                .on_click(cx.listener(|this, _, _, cx| this.go(View::Sound, cx))),
        )
    }

    fn volume(&self, cx: &mut Cx) -> Div {
        let v = self.state.dsp.volume as f32;
        div()
            .flex()
            .flex_none()
            .items_center()
            .child(icon_btn("mute", if v == 0.0 { "mute" } else { "volume" }, "Mute (M)", ink(0.8)).on_click(cx.listener(|this, _, _, cx| {
                this.mute();
                cx.notify();
            })))
            .child(
                div()
                    .id("vol")
                    .group("vol")
                    .relative()
                    .w(px(84.))
                    .h(px(28.))
                    .cursor_pointer()
                    .child(self.measure(Drag::Volume))
                    .child(div().absolute().top(px(12.)).w_full().h(px(4.)).rounded_full().bg(ink(0.14)))
                    .child(div().absolute().top(px(12.)).w(relative(v)).h(px(4.)).rounded_full().bg(ink(0.9)))
                    .child(div().absolute().top(px(8.)).left(relative(v)).ml(px(-6.)).size(px(12.)).rounded_full().bg(white()).invisible().group_hover("vol", |s| s.visible()))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.start_drag(Drag::Volume, e.position, cx)))
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                        let up = f32::from(e.delta.pixel_delta(px(20.)).y) > 0.0;
                        this.set_volume(this.state.dsp.volume + if up { 0.05 } else { -0.05 });
                        cx.notify();
                    })),
            )
    }

    fn side_btn(&self, id: &'static str, name: &str, label: &'static str, side: Side, cx: &mut Cx) -> Stateful<Div> {
        icon_btn(id, name, label, if self.side == Some(side) { self.accent() } else { ink(0.8) }).on_click(cx.listener(move |this, _, _, cx| {
            this.side = if this.side == Some(side) { None } else { Some(side) };
            cx.notify();
        }))
    }

    fn capsule(&mut self, wide: bool, cx: &mut Cx) -> Div {
        let left = match self.current.clone() {
            Some(t) => {
                let cover = self.cover(t.cover.as_deref());
                let liked = self.is_liked(&t.id);
                let accent = self.accent();
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("now")
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(13.))
                            .cursor_pointer()
                            .tooltip(tip("Open full view"))
                            .child(art(cover, &t.album_key(), 56., 8., false))
                            .child(two_lines(t.title.clone(), t.artist.clone(), ink(TEXT)).max_w(px(if wide { 210. } else { 120. })))
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::NowPlaying, cx))),
                    )
                    .child(
                        icon_btn("like-now", if liked { "heart-on" } else { "heart" }, "Like (L)", if liked { accent } else { ink(0.8) })
                            .on_click(cx.listener(move |this, _, _, cx| this.like(&t, cx))),
                    )
            }
            None => note("Pick something to play").flex().items_center(),
        };
        let (a, b) = self.times();
        let time = |s: String| div().w(px(44.)).flex_none().flex().child(s);
        let center = div()
            .w(relative(0.42))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .child(self.transport(false, cx))
            .child(
                div()
                    .w_full()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(ink(SOFT))
                    .child(time(a).justify_end())
                    .child(self.wave_bar(Drag::Seek, cx))
                    .child(time(b)),
            );
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(4.))
            .when(wide, |d| d.children(self.quality_badge(cx)))
            .child(self.side_btn("b-lyrics", "lyrics", "Lyrics", Side::Lyrics, cx))
            .child(self.side_btn("b-queue", "queue", "Queue", Side::Queue, cx))
            .child(self.volume(cx));
        surface().h(px(88.)).flex_none().child(
            div()
                .relative()
                .size_full()
                .pl(px(16.))
                .pr(px(26.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(left.flex_1().min_w_0())
                .child(center)
                .child(right.flex_1().min_w_0()),
        )
    }

    fn now_playing(&mut self, width: f32, height: f32, cx: &mut Cx) -> AnyElement {
        let Some(t) = self.current.clone() else {
            return div().flex_1().flex().items_center().justify_center().child(note("Nothing is playing.")).into_any_element();
        };
        let cover = self.cover(t.cover.as_deref());
        let accent = self.accent();
        let (a, b) = self.times();
        let bands = self.bands.clone();
        let side = (height - 440.0).clamp(170.0, 420.0);
        let liked = self.is_liked(&t.id);
        let (like, get, artist, key) = (t.clone(), t.clone(), t.album_artist.clone(), t.album_key());
        let long = t.title.chars().count() > 20;
        let can_get = t.can_download() && self.downloaded(&t).is_none();
        let facts = if t.album.is_empty() { t.artist.clone() } else { format!("{}  ·  {}", t.artist, t.album) };

        let hero = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(26.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .justify_end()
            .child(art(cover, &key, side, 14., true).shadow_xl().mb(px(24.)))
            .child(
                div()
                    .flex_none()
                    .text_size(px(if long { 36. } else { 52. }))
                    .line_height(px(if long { 46. } else { 66. }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(white())
                    .line_clamp(2)
                    .child(t.title.clone()),
            )
            .child(div().flex_none().mt(px(2.)).text_size(px(18.)).text_color(ink(0.84)).truncate().child(facts))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .mt(px(16.))
                    .gap(px(10.))
                    .child(
                        pill("np-like", Some(if liked { "heart-on" } else { "heart" }), if liked { "Liked songs" } else { "Like" }, true)
                            .on_click(cx.listener(move |this, _, _, cx| this.like(&like, cx))),
                    )
                    .when(can_get, |d| {
                        d.child(pill("np-get", Some("download"), "Download", false).on_click(cx.listener(move |this, _, _, cx| this.download(vec![get.clone()], cx))))
                    })
                    .when(t.is_local(), |d| {
                        d.child(pill("np-artist", None, "More from this artist", false).on_click(cx.listener(move |this, _, _, cx| this.go(View::Artist(artist.clone()), cx))))
                    })
                    .children(self.quality_badge(cx)),
            );

        let pos = self.state.queue_pos;
        let left = self.state.queue.len().saturating_sub(pos + 1);
        let tab = |id: usize, label: &'static str, lyrics: bool, cx: &mut Cx| {
            Self::segment(("stage", id), label, self.stage_lyrics == lyrics).flex_1().on_click(cx.listener(move |this, _, _, cx| {
                this.stage_lyrics = lyrics;
                cx.notify();
            }))
        };
        let tabs = Self::choices().mb(px(12.)).child(tab(0, "Next up", false, cx)).child(tab(1, "Lyrics", true, cx));
        let body = if self.stage_lyrics {
            div().flex_1().min_h_0().px(px(10.)).pt(px(6.)).flex().flex_col().child(self.lyrics_view(21., cx)).into_any_element()
        } else if left == 0 {
            div().px(px(10.)).child(note("This is the last song in the queue.")).into_any_element()
        } else {
            uniform_list(
                "stage-queue",
                left,
                cx.processor(move |this, r: std::ops::Range<usize>, _, cx| r.filter_map(|i| this.queue_row(pos + 1 + i, cx)).collect::<Vec<_>>()),
            )
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        let panel = div().relative().w(px(if width > 1250.0 { 360. } else { 300. })).flex_none().h_full().rounded(px(18.)).bg(black().opacity(0.20)).child(
            div().relative().size_full().p(px(14.)).flex().flex_col().child(tabs).child(body),
        );

        let time = |s: String| div().w(px(44.)).flex_none().flex().child(s);
        let bar = div().relative().h(px(104.)).flex_none().w_full().rounded(px(18.)).bg(black().opacity(0.20)).child(
            div()
                .relative()
                .size_full()
                .px(px(26.))
                .flex()
                .items_center()
                .gap(px(26.))
                .child(self.transport(true, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(52.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_size(px(13.))
                        .text_color(ink(0.8))
                        .child(time(a).justify_end())
                        .child(self.wave_bar(Drag::BigSeek, cx))
                        .child(time(b)),
                )
                .child(self.volume(cx)),
        );
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                canvas(|_, _, _| (), move |b, _, window, _| viz::paint_current(b, &bands, accent, window))
                    .absolute()
                    .bottom(px(-14.))
                    .left(px(-14.))
                    .right(px(-14.))
                    .h(relative(0.55)),
            )
            .child(div().relative().flex_1().min_h_0().pt(px(12.)).flex().gap(px(24.)).child(hero).child(panel))
            .child(bar)
            .into_any_element()
    }

    // ---- overlays --------------------------------------------------------

    fn menu_view(&self, m: Menu, cx: &mut Cx) -> AnyElement {
        let t = m.track.clone();
        let mut n = 0usize;
        let mut item = |name: &str, label: String, f: Box<dyn Fn(&mut Shell, &mut Window, &mut Cx)>, cx: &mut Cx| {
            n += 1;
            div()
                .id(("menu", n))
                .h(px(36.))
                .px(px(12.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(11.))
                .rounded(px(11.))
                .cursor_pointer()
                .text_size(px(13.5))
                .text_color(ink(TEXT))
                .hover(|s| s.bg(ink(0.14)))
                .child(icon(name, 17., ink(0.75)))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.menu = None;
                    f(this, w, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let mut items = vec![];
        let c = t.clone();
        items.push(item("next", "Play next".into(), Box::new(move |s, _, cx| s.enqueue(vec![c.clone()], true, cx)), cx));
        let c = t.clone();
        items.push(item("queue", "Add to queue".into(), Box::new(move |s, _, cx| s.enqueue(vec![c.clone()], false, cx)), cx));
        let c = t.clone();
        let liked = self.is_liked(&t.id);
        items.push(item(if liked { "heart-on" } else { "heart" }, if liked { "Remove from liked" } else { "Like" }.into(), Box::new(move |s, _, cx| s.like(&c, cx)), cx));
        if t.can_download() && self.downloaded(&t).is_none() {
            let c = t.clone();
            items.push(item("download", "Download".into(), Box::new(move |s, _, cx| s.download(vec![c.clone()], cx)), cx));
        }
        let key = t.album_key();
        if self.albums.iter().any(|a| a.key == key) {
            items.push(item("albums", "Go to album".into(), Box::new(move |s, _, cx| s.go(View::Album(key.clone()), cx)), cx));
            let a = t.album_artist.clone();
            items.push(item("artists", "Go to artist".into(), Box::new(move |s, _, cx| s.go(View::Artist(a.clone()), cx)), cx));
        }
        if let Source::Local(p) = &t.source {
            let p = p.clone();
            items.push(item("folder", "Show in folder".into(), Box::new(move |_, _, cx| cx.reveal_path(&p)), cx));
        }
        if let Some(ix) = m.queue_ix.filter(|i| *i != self.state.queue_pos) {
            items.push(item("close", "Remove from queue".into(), Box::new(move |s, _, cx| s.unqueue(ix, cx)), cx));
        } else if let View::Playlist(id) = self.view {
            let c = t.id.clone();
            items.push(item("close", "Remove from playlist".into(), Box::new(move |s, _, cx| s.remove_from_playlist(id, &c, cx)), cx));
        }
        items.push(div().h(px(1.)).mx(px(12.)).my(px(5.)).flex_none().bg(ink(0.13)).into_any_element());
        for p in &self.state.playlists {
            let (id, c) = (p.id, t.clone());
            items.push(item("plus", p.name.clone(), Box::new(move |s, _, cx| s.add_to_playlist(id, vec![c.clone()], cx)), cx));
        }
        let c = t.clone();
        items.push(item("list", "New playlist with this song".into(), Box::new(move |s, w, cx| s.open_dialog(Dialog::NewPlaylist(vec![c.clone()]), w, cx)), cx));

        deferred(
            anchored().position(m.at).snap_to_window_with_margin(px(14.)).child(
                div()
                    .id("menu-box")
                    .relative()
                    .occlude()
                    .w(px(264.))
                    .rounded(px(18.))
                    .shadow_lg()
                    .child(slab(&self.glass, "menu", MENU))
                    .child(div().id("menu-scroll").relative().p(px(7.)).max_h(px(440.)).overflow_y_scroll().flex().flex_col().children(items))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    })),
            ),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn dialog_view(&self, d: Dialog, cx: &mut Cx) -> AnyElement {
        let (title, ok, ask) = match &d {
            Dialog::NewPlaylist(_) => ("New playlist".to_string(), "Create", true),
            Dialog::Rename(_) => ("Rename".into(), "Save", true),
            Dialog::Delete(id) => {
                let n = self.state.playlists.iter().find(|p| p.id == *id).map(|p| p.name.clone()).unwrap_or_default();
                (format!("Delete {n}?"), "Delete", false)
            }
        };
        deferred(
            div()
                .id("shade")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(black().opacity(0.45))
                .child(
                    div().relative().w(px(400.)).child(slab(&self.glass, "dialog", MENU)).child(
                        div()
                            .relative()
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(18.))
                            .child(section(title))
                            .map(|d| if ask { d.child(field(&self.name)) } else { d.child(note("The songs stay in your library.")) })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(10.))
                                    .child(pill("d-no", None, "Cancel", false).on_click(cx.listener(|this, _, w, cx| {
                                        this.dialog = None;
                                        w.focus(&this.focus, cx);
                                        cx.notify();
                                    })))
                                    .child(pill("d-ok", None, ok, true).on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_dialog(cx);
                                        w.focus(&this.focus, cx);
                                    }))),
                            ),
                    ),
                ),
        )
        .with_priority(2)
        .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = window.viewport_size();
        let (vw, vh) = (f32::from(view.width), f32::from(view.height));
        let full = self.view == View::NowPlaying;
        let side = self.side.filter(|_| !full);
        self.side_w = if vw < 1200.0 { (216.0, 250.0) } else { (270.0, 300.0) };
        self.page_w = vw - 14.0 * 2.0 - self.side_w.0 - GAP * 2.0 - if side.is_some() { self.side_w.1 } else { 0.0 };
        self.glass.borrow_mut().show_stage(full);
        let backdrop = self.glass.borrow().backdrop().image.clone();
        let floor = self.glass.borrow().floor();

        let body = if full {
            let np = self.now_playing(vw, vh, cx);
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(42.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(Self::chip().w(px(42.)).child(div().relative().size_full().flex().items_center().justify_center().child(
                            icon_btn("back", "down", "Close full view", ink(0.9)).on_click(cx.listener(|this, _, _, cx| if this.history.is_empty() { this.go(View::Home, cx) } else { this.back(cx) })),
                        )))
                        .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
                        .child(self.window_buttons()),
                )
                .child(np)
        } else {
            let page = self.page(cx);
            let panel = side.map(|s| self.side_panel(s, cx));
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.top_bar(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.sidebar(cx))
                        // The content lies on the background itself; only what floats above it is glass.
                        .child(div().w(px(self.page_w)).mx(px(GAP)).flex_none().h_full().pt(px(6.)).relative().flex().flex_col().child(page).child(
                            div().absolute().bottom_0().left_0().w_full().h(px(28.)).bg(linear_gradient(0., linear_color_stop(floor, 0.), linear_color_stop(floor.opacity(0.), 1.))),
                        ))
                        .children(panel),
                )
                .child(if self.sp.front { self.sp_capsule(vw > 1180.0, cx) } else { self.capsule(vw > 1180.0, cx) })
        };

        div()
            .id("root")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x08080a))
            .font_family("Inter")
            .text_color(ink(TEXT))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some(d) = this.drag {
                    if e.dragging() { this.drag_to(d, e.position, cx) } else { this.end_drag(cx) }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| this.add_paths(p.paths(), cx)))
            .child(img(backdrop).absolute().inset_0().size_full().object_fit(ObjectFit::Fill))
            .child(div().relative().size_full().p(px(14.)).child(body))
            .children(self.toast.clone().map(|(t, _)| {
                deferred(
                    div().absolute().bottom(px(120.)).left_0().w_full().flex().justify_center().child(
                        div().max_w(px(620.)).px(px(18.)).py(px(11.)).rounded(px(16.)).bg(rgba(0x1b1d22f7)).border_1().border_color(ink(0.16)).shadow_lg().text_size(px(13.5)).child(t),
                    ),
                )
                .with_priority(3)
            }))
            .children(self.menu.clone().map(|m| self.menu_view(m, cx)))
            .children(self.dialog.clone().map(|d| self.dialog_view(d, cx)))
    }
}
