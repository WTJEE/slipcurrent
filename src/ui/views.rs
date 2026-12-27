//! Everything that is drawn.

#[path = "spotify.rs"]
mod spotify;
pub(super) use spotify::Sp;

use super::icons::icon;
use super::*;
use crate::audio::dsp::{EQ_FREQS, EQ_PRESETS};
use crate::audio::space::Space;
use crate::downloads::JobState;
use crate::glass::{MENU, Pane, pane, slab};

const TEXT: f32 = 0.95;
const SOFT: f32 = 0.66;
const FAINT: f32 = 0.50;
const CORNER: f32 = 12.0;
/// Height of the player bar.
pub(super) const DOCK: f32 = 88.0;
const GAP: f32 = 18.0;
/// Between the panels, and from them to the edge of the window.
const SEAM: f32 = 12.0;
/// From the edge of the middle panel to what is in it.
const PAD: f32 = 28.0;
const ROW: f32 = 58.0;
const SPACES: [(&str, Space); 4] = [("Off", Space::Off), ("Studio", Space::Studio), ("Room", Space::Room), ("Hall", Space::Hall)];
const FADES: [(&str, f64); 4] = [("Off", 0.0), ("3 s", 3.0), ("6 s", 6.0), ("12 s", 12.0)];

fn ink(a: f32) -> Hsla {
    white().opacity(a)
}

/// A quick, slightly elastic movement.
fn spring() -> SpringAnimation {
    SpringAnimation::new(SpringConfig::new(380., 32., 1.))
}

/// Lets something appear: it fades in while rising by `rise`.
fn arrive<E: Styled + IntoElement + 'static>(e: E, id: impl Into<ElementId>, ms: u64, rise: f32) -> AnimationElement<E> {
    e.with_animation(id, Animation::new(Duration::from_millis(ms)).with_easing(ease_out_quint()), move |e, t| e.opacity(t).top(px(rise * (1.0 - t))))
}

/// The little moving bars that mark the song being played.
fn bars(_id: impl Into<ElementId>, color: Hsla, on: bool) -> AnyElement {
    canvas(|_, _, _| (), move |b, _, window, _| {
        if on {
            // Moving ones are drawn by the frame, so that nothing else has to be.
            BARS.with_borrow_mut(|v| v.push((b, window.content_mask(), color)));
        } else {
            paint_bars(b, color, None, window);
        }
    })
    .w(px(18.))
    .h(px(16.))
    .flex_none()
    .into_any_element()
}

thread_local! {
    /// Where the interface wants moving bars, renewed whenever it is drawn.
    static BARS: RefCell<Vec<(Bounds<Pixels>, ContentMask<Pixels>, Hsla)>> = const { RefCell::new(vec![]) };
}

thread_local! {
    /// Where the equalizer is, and what of it can be seen.
    pub(super) static FIELD: RefCell<Option<(Bounds<Pixels>, ContentMask<Pixels>)>> = const { RefCell::new(None) };
}

thread_local! {
    /// Tiles with a symbol, around which the frame lets dust fly.
    pub(super) static TILES: RefCell<Vec<(Bounds<Pixels>, ContentMask<Pixels>)>> = const { RefCell::new(vec![]) };
}

thread_local! {
    /// Where the window can be grabbed and which buttons it has, renewed whenever it is drawn.
    static GRIPS: RefCell<Vec<(WindowControlArea, Bounds<Pixels>)>> = const { RefCell::new(vec![]) };
}

/// Makes its parent a part of the window's frame. GPUI forgets such places in every picture
/// that reuses the interface as it was, so the frame around the interface registers them.
fn grip(area: WindowControlArea) -> impl IntoElement {
    canvas(move |b, _, _| GRIPS.with_borrow_mut(|v| v.push((area, b))), |_, _, _, _| ()).absolute().inset_0().size_full()
}

/// Four small bars, dancing by the clock or lying low.
fn paint_bars(b: Bounds<Pixels>, color: Hsla, time: Option<f32>, window: &mut Window) {
    for i in 0..4 {
        let k = i as f32;
        let high = time.map_or(4.0, |t| 3.0 + 13.0 * (0.5 + 0.5 * (t * (5.2 + 1.3 * ((k * 1.7) % 2.0)) + k * 2.1).sin()) * (0.65 + 0.35 * (t * 2.3 + k).sin().abs()));
        let at = Bounds::new(point(b.left() + px(k * 5.0), b.bottom() - px(high)), size(px(3.), px(high)));
        window.paint_quad(fill(at, color).corner_radii(px(1.5)));
    }
}

const MAC: bool = cfg!(target_os = "macos");
/// Room for the three buttons a Mac puts into the corner of a window.
const LIGHTS: f32 = if MAC { 70.0 } else { 0.0 };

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
        .map(|d| if strong { d.bg(rgb(0xf2f2f4)).hover(|s| s.bg(white())) } else { d.bg(ink(0.09)).hover(|s| s.bg(ink(0.15))) })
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

/// Stands in for a portrait.
fn monogram(name: &str, size_px: f32) -> Div {
    let hue = md5::compute(name).0[0] as f32 / 255.0;
    div()
        .size(px(size_px))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(hsla(hue, 0.30, 0.30, 1.))
        .text_size(px(size_px * 0.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink(0.88))
        .child(name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default())
}

fn two_lines(title: String, sub: String, color: Hsla) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(color).child(title))
        .child(div().truncate().text_size(px(12.5)).text_color(ink(SOFT)).child(sub))
}

/// A round picture of someone, or their first letter.
fn portrait(path: Option<String>, name: &str, size_px: f32) -> Div {
    match path {
        Some(_) => art(path, name, size_px, size_px / 2.0, true),
        None => monogram(name, size_px),
    }
}

/// Like `two_lines`, with names in the second one that lead somewhere.
fn title_by(title: String, by: Div, color: Hsla) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(color).child(title))
        .child(by.text_size(px(12.5)).text_color(ink(SOFT)))
}

/// Text that is an action of its own, at the end of a heading.
fn quiet(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div().id(id).flex_none().px(px(10.)).py(px(4.)).rounded_full().cursor_pointer().text_size(px(13.)).text_color(ink(SOFT)).hover(|s| s.bg(ink(0.08)).text_color(ink(TEXT))).child(label)
}

/// What everything lies on: nearly black, with a breath of blue.
pub(super) fn ground() -> Hsla {
    rgb(0x0c0d10).into()
}

/// A quiet field for the few things that need one.
pub(super) fn sheet() -> Div {
    div().relative().rounded(px(14.)).bg(ink(0.055))
}

/// Stands in for a cover where there is a list but no artwork: a symbol in the dark, with a
/// ring of light around it.
pub(super) fn mark(name: &str, size_px: f32, radius: f32, accent: Hsla) -> Div {
    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(radius))
        .bg(linear_gradient(155., linear_color_stop(rgb(0x111a28), 0.), linear_color_stop(rgb(0x06080c), 1.)))
        .child(div().absolute().inset_0().rounded(px(radius)).border_1().border_color(accent.opacity(0.13)))
        .child(icon(name, size_px * 0.36, accent))
        .child(canvas(|_, _, _| (), |b, _, window, _| TILES.with_borrow_mut(|v| v.push((b, window.content_mask())))).absolute().inset_0().size_full())
}

/// Colour at the lower end of the panels.
const PANEL_FOOT: Rgba = Rgba { r: 0.053, g: 0.060, b: 0.073, a: 1.0 };

/// The ground of the panels on both sides: a little light from above that sinks into the dark.
fn panel() -> Div {
    div().relative().rounded(px(16.)).bg(linear_gradient(180., linear_color_stop(rgb(0x171b22), 0.), linear_color_stop(PANEL_FOOT, 1.)))
}

/// The line below a row, starting where its text does.
pub(super) fn rule(left: f32) -> Div {
    div().absolute().bottom_0().left(px(left)).right(px(10.)).h(px(1.)).bg(ink(0.055))
}

/// Lets content go under before it reaches the edge.
fn shade(over: Hsla, top: bool, high: f32) -> Div {
    let d = div().absolute().left_0().w_full().h(px(high)).bg(linear_gradient(if top { 180. } else { 0. }, linear_color_stop(over, 0.), linear_color_stop(over.opacity(0.), 1.)));
    if top { d.top_0() } else { d.bottom_0() }
}

/// Names of the columns above a list of songs.
fn columns(album: bool, end: f32) -> Div {
    div()
        .h(px(28.))
        .flex_none()
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .text_size(px(12.))
        .text_color(ink(FAINT))
        .child(div().w(px(24.)).flex_none().flex().justify_center().child("#"))
        .child(div().flex_1().child("Title"))
        .when(album, |d| d.child(div().w(relative(0.26)).child("Album")))
        .child(div().w(px(46.)).flex_none().flex().justify_end().mr(px(end)).child("Time"))
}

/// Start of a song row: its number, the moving bars while it plays, a play button under the pointer.
fn lead(ix: usize, no: String, current: bool, playing: bool, accent: Hsla) -> Div {
    let still = div().text_size(px(13.)).text_color(ink(FAINT)).child(no);
    div()
        .relative()
        .w(px(24.))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(div().group_hover("row", |s| s.invisible()).child(if current { bars(("bars", ix), accent, playing) } else { still.into_any_element() }))
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .invisible()
                .group_hover("row", |s| s.visible())
                .child(icon(if current && playing { "pause" } else { "play" }, 14., ink(TEXT))),
        )
}

/// A picture that offers to play what it stands for when the pointer is over its row.
fn playable(pic: Div, size_px: f32, radius: f32, group: &'static str, on: bool, playing: bool, accent: Hsla) -> Div {
    let plate = || div().absolute().inset_0().rounded(px(radius)).bg(black().opacity(0.52)).flex().items_center().justify_center();
    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .child(pic)
        .when(on, |d| d.child(plate().group_hover(group, |s| s.invisible()).child(bars("", accent, playing))))
        .child(plate().invisible().group_hover(group, |s| s.visible()).child(icon(if on && playing { "pause" } else { "play" }, size_px * 0.42, white())))
}

/// What the player shows, wherever the song comes from.
struct NowCard {
    id: String,
    title: String,
    by: Vec<(String, Option<Way>)>,
    album: String,
    /// Where the album is shown.
    to: Option<Way>,
    cover: Option<String>,
    key: String,
    liked: bool,
}

/// One line of the library.
#[derive(Clone)]
enum Item {
    Head(&'static str),
    SpLiked,
    Sp(crate::spotify::List),
    Liked,
    Files,
    Playlist(usize),
    Album(usize),
    Artist(usize),
}

fn heading(s: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(px(40.)).line_height(px(50.)).font_weight(FontWeight::SEMIBOLD).text_color(ink(TEXT)).truncate().child(s.into())
}

fn section(s: impl Into<SharedString>) -> Div {
    div().text_size(px(18.)).line_height(px(26.)).font_weight(FontWeight::SEMIBOLD).text_color(ink(TEXT)).child(s.into())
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
        .bg(ink(0.07))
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
        .bg(ink(if on { 0.92 } else { 0.16 }))
        .child(div().w(px(24.)).h(px(20.)).rounded_full().bg(if on { black() } else { white() }).with_spring((id, 1usize), spring().to(on), |d, p| d.ml(px(14.0 * p.0))))
}

/// Hour of the day where the user is.
fn local_hour() -> u16 {
    #[cfg(windows)]
    {
        let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        t.wHour
    }
    #[cfg(not(windows))]
    // SAFETY: both structures are plain numbers that live through the calls.
    unsafe {
        let (now, mut t) = (libc::time(std::ptr::null_mut()), std::mem::zeroed());
        libc::localtime_r(&now, &mut t);
        t.tm_hour as u16
    }
}

type Cx<'a> = Context<'a, Shell>;

impl Shell {
    /// Remembers where a draggable control is, for pointer maths.
    fn measure(&self, d: Drag) -> impl IntoElement + use<> {
        let map = self.tracks_bounds.clone();
        canvas(move |b, _, _| { map.borrow_mut().insert(d, b); }, |_, _, _, _| ()).absolute().inset_0().size_full()
    }

    /// The edge of a panel, which can be pulled. A double click brings the usual width back.
    fn edge(&self, d: Drag, cx: &mut Cx) -> Stateful<Div> {
        let held = self.drag == Some(d);
        div()
            .id(if d == Drag::Library { "edge-left" } else { "edge-right" })
            .group("edge")
            .absolute()
            .top_0()
            .h_full()
            .w(px(14.))
            .flex()
            .justify_center()
            .items_center()
            .cursor_col_resize()
            .child(div().w(px(3.)).h(px(56.)).rounded_full().bg(if held { self.accent() } else { ink(0.0) }).group_hover("edge", |s| s.bg(ink(0.35))))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                if e.click_count == 2 {
                    if d == Drag::Library { this.state.panels.0 = 0.0 } else { this.state.panels.1 = 0.0 }
                    this.dirty = true;
                } else {
                    this.drag = Some(d);
                }
                cx.notify();
            }))
    }

    fn window_buttons(&self) -> Div {
        if MAC {
            // They are on the other side and drawn by the system.
            return div().flex_none();
        }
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
                .relative()
                .child(grip(area))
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

    fn top_bar(&self, middle: f32, cx: &mut Cx) -> Div {
        let (soft, accent) = (ink(0.72), self.accent());
        let tint = |v: &View| if self.view == *v { accent } else { soft };
        let busy = self.downloads.active();
        let typed = !self.search.read(cx).text().is_empty();
        let focus = self.search.read(cx).focus.clone();
        div()
            .h(px(46.))
            .flex_none()
            .flex()
            .items_center()
            .child(
                div()
                    .w(px(self.side_w.0 + SEAM))
                    .h_full()
                    .pl(px(12. + LIGHTS))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .relative()
                    .child(grip(WindowControlArea::Drag))
                    .child(icon("wave", 22., accent))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Slipcurrent")),
            )
            .child(
                div().relative().rounded(px(23.)).bg(ink(0.07)).w(px(middle)).flex_shrink(1.).min_w_0().h_full().child(
                    div()
                        .relative()
                        .size_full()
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(icon_btn("back", "back", "Back", ink(if self.history.is_empty() { 0.22 } else { 0.9 })).on_click(cx.listener(|this, _, _, cx| this.back(cx))))
                        .child(
                            div()
                                .id("search-box")
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .pl(px(8.))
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
                        )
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
            .child(div().relative().flex_1().h_full().child(grip(WindowControlArea::Drag)))
            .child(self.window_buttons())
    }

    // ---- sidebar ---------------------------------------------------------

    fn nav_item(&self, id: usize, name: &str, label: &'static str, to: View, cx: &mut Cx) -> Stateful<Div> {
        let on = self.view == to;
        div()
            .id(("nav", id))
            .h(px(38.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .rounded(px(12.))
            .cursor_pointer()
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink(if on { TEXT } else { 0.60 }))
            .map(|d| if on { d.bg(ink(0.08)) } else { d.hover(|s| s.text_color(ink(TEXT))) })
            .child(icon(name, 19., if on { self.accent() } else { ink(0.60) }))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
    }

    /// A row of choices of equal width. The highlight slides to the chosen one.
    fn segmented(accent: Hsla, id: &'static str, w: f32, items: Vec<&'static str>, on: Option<usize>, cx: &mut Cx, f: impl Fn(&mut Shell, usize, &mut Cx) + Clone + 'static) -> Div {
        const H: f32 = 34.0;
        const LIGHT: f32 = 18.0;
        div()
            .relative()
            .flex_none()
            .w(px(w * items.len() as f32))
            .h(px(H))
            .child(div().flex().children(items.into_iter().enumerate().map(|(i, label)| {
                let f = f.clone();
                div()
                    .id((id, i))
                    .w(px(w))
                    .h(px(H))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .map(|d| if on == Some(i) { d.text_color(ink(TEXT)) } else { d.text_color(ink(0.52)).hover(|s| s.text_color(ink(0.85))) })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        f(this, i, cx);
                        cx.notify();
                    }))
            })))
            // A small light below the choice, sliding along to the next one.
            .children(on.map(|on| {
                div()
                    .absolute()
                    .bottom_0()
                    .w(px(LIGHT))
                    .h(px(3.))
                    .rounded_full()
                    .bg(accent)
                    .shadow(vec![BoxShadow { color: accent.opacity(0.75), offset: point(px(0.), px(0.)), blur_radius: px(10.), spread_radius: px(1.), inset: false }])
                    .with_spring((id, 1000usize), spring().to(px(w * on as f32 + (w - LIGHT) / 2.0)), |d, x| d.left(x))
            }))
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
            .text_color(ink(if on { TEXT } else { 0.62 }))
            .map(|d| if on { d.bg(ink(0.16)) } else { d.bg(ink(0.05)).hover(|s| s.bg(ink(0.10))) })
            .child(label)
    }

    fn choices() -> Div {
        div().flex().flex_none().gap(px(8.))
    }

    /// Everything on the open shelf. What Spotify has comes first, then what is on this computer.
    fn shelf_items(&self) -> Vec<Item> {
        let sp = self.sp.connected();
        let lib = &self.sp.lib;
        let (mut out, own): (Vec<Item>, Vec<Item>) = match self.shelf {
            Shelf::Playlists => {
                let mut own = vec![];
                if !sp || !self.state.liked.is_empty() {
                    own.push(Item::Liked);
                }
                if !sp || !self.lib.is_empty() {
                    own.push(Item::Files);
                }
                own.extend((0..self.state.playlists.len()).map(Item::Playlist));
                let online = if sp { std::iter::once(Item::SpLiked).chain(lib.lists.iter().cloned().map(Item::Sp)).collect() } else { vec![] };
                (online, own)
            }
            Shelf::Albums => (lib.albums.iter().cloned().map(Item::Sp).collect(), (0..self.albums.len()).map(Item::Album).collect()),
            Shelf::Artists => (lib.artists.iter().cloned().map(Item::Sp).collect(), (0..self.artists.len()).map(Item::Artist).collect()),
        };
        if !out.is_empty() && !own.is_empty() {
            out.push(Item::Head("On this computer"));
        }
        out.extend(own);
        out
    }

    fn sidebar(&self, cx: &mut Cx) -> Div {
        let items = Rc::new(self.shelf_items());
        let w = ((self.side_w.0 - 20.0) / 3.0).floor();
        let on = match self.shelf {
            Shelf::Playlists => 0,
            Shelf::Albums => 1,
            Shelf::Artists => 2,
        };
        let empty = if self.sp.connected() { "Albums you save on Spotify and music from your computer show up here." } else { "Music from your computer will show up here." };
        panel().w(px(self.side_w.0)).flex_none().h_full().px(px(10.)).pt(px(10.)).flex().flex_col().gap(px(2.)).child(self.edge(Drag::Library, cx).right(px(-13.)))
            .child(self.nav_item(0, "home", "Home", View::Home, cx))
            .child(self.nav_item(1, "search", "Search", View::Search, cx))
            .when(!self.sp.connected() || self.sp.unfinished(self.state.spotify_player), |d| {
                d.child(self.nav_item(2, "songs", if self.sp.connected() { "Finish Spotify setup" } else { "Connect Spotify" }, View::Spotify, cx))
            })
            .child(
                div()
                    .mt(px(14.))
                    .mb(px(4.))
                    .pl(px(12.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(ink(SOFT)).child("Library"))
                    .child(icon_btn("new-pl", "plus", "New playlist on this computer", ink(0.7)).on_click(cx.listener(|this, _, w, cx| this.open_dialog(Dialog::NewPlaylist(vec![]), w, cx)))),
            )
            .child(Self::segmented(self.accent(), "shelf", w, vec!["Playlists", "Albums", "Artists"], Some(on), cx, |this, i, _| {
                this.shelf = [Shelf::Playlists, Shelf::Albums, Shelf::Artists][i];
            }).mb(px(8.)))
            .when(items.is_empty(), |d| {
                d.child(
                    div().px(px(12.)).pt(px(6.)).flex().flex_col().items_start().gap(px(12.)).child(note(empty)).child(
                        pill("side-add", Some("folder"), "Add folder", false).on_click(cx.listener(|this, _, _, cx| this.pick_folder(false, cx))),
                    ),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            ("shelf-list", on),
                            items.len(),
                            cx.processor(move |this, r: std::ops::Range<usize>, _, cx| r.filter_map(|i| this.shelf_row(i, items.get(i)?.clone(), false, cx)).collect::<Vec<_>>()),
                        )
                        .size_full()
                        .pb(px(20.)),
                    )
                    .child(shade(PANEL_FOOT.into(), false, 34.)),
            )
    }

    /// `quick` rows play at once, the others open their page.
    fn shelf_row(&mut self, i: usize, item: Item, quick: bool, cx: &mut Cx) -> Option<AnyElement> {
        let accent = self.accent();
        let symbol = |name: &str| mark(name, 42., 8., accent);
        let (pic, title, sub, to) = match item {
            Item::Head(t) => {
                return Some(div().h(px(54.)).px(px(12.)).pb(px(8.)).flex().items_end().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(ink(SOFT)).child(t).into_any_element());
            }
            Item::SpLiked => {
                let n = self.sp.lib.liked as usize;
                (symbol("heart-on"), "Liked songs".to_string(), if n > 0 { songs(n) } else { "Spotify".into() }, View::SpotifyList(crate::spotify::List::liked()))
            }
            Item::Sp(l) if l.is_artist() => {
                let face = self.sp.face(&l);
                (portrait(self.cover(face.as_deref()), &l.title, 42.), l.title.clone(), "Artist".into(), View::SpotifyList(l))
            }
            Item::Sp(l) => {
                let sub = match l.total {
                    _ if l.is_album() => l.owner.clone(),
                    0 => l.owner.clone(),
                    n => songs(n as usize),
                };
                (art(self.cover(l.cover.as_deref()), &l.id, 42., 4., false), l.title.clone(), sub, View::SpotifyList(l))
            }
            Item::Liked => (symbol("heart-on"), "Liked songs".to_string(), songs(self.state.liked.len()), View::Liked),
            Item::Files => (symbol("songs"), "Local files".into(), songs(self.lib.len()), View::Songs),
            Item::Playlist(i) => {
                let p = self.state.playlists.get(i)?;
                let (id, name, n) = (p.id, p.name.clone(), p.tracks.len());
                let first = p.tracks.first().map(|t| (t.cover.clone(), t.album_key()));
                let pic = match first {
                    Some((c, key)) => art(self.cover(c.as_deref()), &key, 42., 8., false),
                    None => symbol("list"),
                };
                (pic, name, songs(n), View::Playlist(id))
            }
            Item::Album(i) => {
                let a = self.albums.get(i)?.clone();
                (art(self.cover(a.cover.as_deref()), &a.key, 42., 8., false), a.title, a.artist, View::Album(a.key))
            }
            Item::Artist(i) => {
                let (name, n, c) = self.artists.get(i)?.clone();
                (art(self.cover(c.as_deref()), &name, 42., 21., false), name.clone(), songs(n), View::Artist(name))
            }
        };
        let on = self.view.same(&to);
        let (now, playing) = (self.is_on(&to), if self.sp.front { self.sp_playing() } else { self.status.playing });
        let round = if matches!(to, View::Artist(_)) || matches!(&to, View::SpotifyList(l) if l.is_artist()) { 21.0 } else { 8.0 };
        let (start, eyed) = (to.clone(), if let View::SpotifyList(l) = &to { Some(l.clone()) } else { None });
        let pic = div()
            .id(("sh-play", i))
            .child(playable(pic, 42., round, "shelf", now, playing, accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.play_view(&start, cx)
            }));
        Some(
            div()
                .id(("sh", i))
                .group("shelf")
                .on_hover(cx.listener(move |this, over: &bool, _, _| {
                    this.eyed = eyed.clone().filter(|_| *over).map(|l| (Eyed::List(l), Instant::now()));
                }))
                .active(|s| s.bg(ink(0.10)))
                .h(px(54.))
                .w_full()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(11.))
                .rounded(px(12.))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.07)))
                .when(on && !quick, |d| d.bg(linear_gradient(90., linear_color_stop(accent.opacity(0.17), 0.), linear_color_stop(accent.opacity(0.03), 1.))))
                .child(pic)
                .child(two_lines(title, sub, if on || now { accent } else { ink(TEXT) }))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| if quick || e.click_count() == 2 { this.play_view(&to, cx) } else { this.go(to.clone(), cx) }))
                .into_any_element(),
        )
    }

    /// The songs behind a place in the library.
    pub(super) fn songs_of(&self, v: &View) -> Vec<Track> {
        match v {
            View::Liked => self.state.liked.clone(),
            View::Songs => self.lib.clone(),
            View::Playlist(id) => self.state.playlists.iter().find(|p| p.id == *id).map(|p| p.tracks.clone()).unwrap_or_default(),
            View::Album(key) => self.lib.iter().filter(|t| t.album_key() == *key).cloned().collect(),
            View::Artist(name) => self.lib.iter().filter(|t| t.artist == *name || t.album_artist == *name).cloned().collect(),
            _ => vec![],
        }
    }

    /// Whether what plays was started from there.
    fn is_on(&self, v: &View) -> bool {
        match v {
            View::SpotifyList(l) => self.sp_from(l),
            _ if self.sp.front || self.restored || self.current.is_none() => false,
            v => self.from.as_ref() == Some(v),
        }
    }

    /// Plays a list straight from the library. The one that plays already is paused.
    fn play_view(&mut self, v: &View, cx: &mut Cx) {
        if self.is_on(v) {
            return self.toggle(cx);
        }
        if let View::SpotifyList(l) = v {
            return self.sp_play_now(l, cx);
        }
        let all = self.songs_of(v);
        if all.is_empty() {
            return self.go(v.clone(), cx);
        }
        self.play_list(all, 0, cx);
        self.from = Some(v.clone());
    }

    // ---- names that lead somewhere ---------------------------------------

    /// Names side by side. Each goes to its page and leaves the row it lies in alone.
    fn names(&self, tag: &'static str, all: Vec<(String, Option<Way>)>, cx: &mut Cx) -> Div {
        const MOST: usize = 4;
        let n = all.len();
        div().flex().min_w_0().overflow_hidden().children(all.into_iter().take(MOST).enumerate().map(|(i, (name, to))| {
            let end = if i + 1 == n { "" } else if i + 1 == MOST { "…" } else { "," };
            let d = div().id((tag, i)).min_w_0().truncate().child(name);
            // The first name stays whole for as long as it fits.
            div().flex().min_w_0().max_w_full().when(i == 0, |d| d.flex_none()).mr(px(if i + 1 < n { 4. } else { 0. })).child(match to {
                Some(to) => d.cursor_pointer().hover(|s| s.underline().text_color(ink(TEXT))).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.follow(to.clone(), cx)
                })),
                None => d,
            }).when(!end.is_empty(), |d| d.child(div().flex_none().child(end)))
        }))
    }

    fn artist_of(t: &Track) -> Vec<(String, Option<Way>)> {
        vec![(t.artist.clone(), Some(Way::Artist(Box::new(t.clone()))).filter(|_| t.artist != "Unknown artist"))]
    }

    fn album_of(&self, t: &Track) -> Option<Way> {
        let key = t.album_key();
        // Audius puts the genre there if a song is on no album.
        let known = matches!(t.source, Source::Server { .. }) || self.albums.iter().any(|a| a.key == key);
        (known && !t.album.is_empty()).then(|| Way::Album(Box::new(t.clone())))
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
        let current = !self.sp.front && self.current.as_ref().is_some_and(|c| c.id == t.id);
        let accent = self.accent();
        let cover = self.cover(t.cover.as_deref());
        let liked = self.is_liked(&t.id);
        let (t1, t2, t3) = (t.clone(), t.clone(), t.clone());
        let by = self.names("by", Self::artist_of(t), cx).text_size(px(12.5)).text_color(ink(SOFT));
        let album = self.names("on", vec![(t.album.clone(), self.album_of(t))], cx);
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
            .relative()
            .child(rule(if numbered { 46. } else { 100. }))
            .hover(|s| s.bg(ink(0.05)))
            .active(|s| s.bg(ink(0.10)))
            .on_hover(cx.listener({
                let t = t.clone();
                move |this, over: &bool, _, _| this.eyed = over.then(|| (Eyed::Song(Box::new(t.clone())), Instant::now()))
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.current.as_ref().is_some_and(|c| c.id == t1.id) && !this.restored {
                    this.sp_leave();
                    this.toggle(cx);
                } else {
                    let l = (*this.list).clone();
                    let ix = l.iter().position(|x| x.id == t1.id).unwrap_or(0).max(if l.get(ix).is_some_and(|x| x.id == t1.id) { ix } else { 0 });
                    this.play_list(l, ix, cx);
                    this.from = Some(this.view.clone());
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.menu = Some(Menu { track: t2.clone(), at: e.position, queue_ix: None });
                cx.notify();
            }))
            .child(lead(ix, if numbered { t.no.to_string() } else { (ix + 1).to_string() }, current, self.status.playing && !self.sp.front, accent))
            .when(!numbered, |d| d.child(art(cover, &t.album_key(), 42., 6., false)))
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
                    .child(by),
            )
            .when(!numbered && self.page_w > 780.0, |d| d.child(div().w(relative(0.26)).min_w_0().text_size(px(13.)).text_color(ink(SOFT)).child(album)))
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
        let list = uniform_list(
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
        .pt(px(6.))
        .pb(px(28.));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!self.list.is_empty(), |d| d.child(columns(!numbered && self.page_w > 780.0, 46.)))
            .child(list)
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
        let n = ((self.page_w + GAP) / (146.0 + GAP)).floor().max(2.0);
        (n as usize, ((self.page_w - GAP * (n - 1.0)) / n).floor())
    }

    /// Of the picture at the top of an artist's page.
    fn portrait_size(&self) -> f32 {
        if self.page_w < 520.0 { 104.0 } else { 148.0 }
    }

    /// Like `fit`, for portraits, which are smaller.
    fn fit_faces(&self) -> (usize, f32) {
        let n = ((self.page_w + GAP) / (118.0 + GAP)).floor().max(2.0);
        (n as usize, ((self.page_w - GAP * (n - 1.0)) / n).floor())
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, id: (&'static str, usize), cover: Option<&str>, key: &str, title: &str, sub: &str, on: bool, cx: &mut Cx, f: impl Fn(&mut Shell, &mut Cx) + 'static) -> Stateful<Div> {
        let cover = self.cover(cover);
        let w = self.fit().1;
        let group = SharedString::from(format!("{}{}", id.0, id.1));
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
            .child(div().mt(px(10.)).truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(if on { self.accent() } else { ink(TEXT) }).child(title.to_string()))
            .child(div().truncate().text_size(px(12.5)).text_color(ink(SOFT)).child(sub.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| f(this, cx)))
    }

    fn row_of(cards: Vec<Stateful<Div>>) -> Div {
        div().flex().flex_none().flex_wrap().gap_x(px(GAP)).gap_y(px(20.)).children(cards)
    }

    /// Someone's picture with their name below.
    fn face(&mut self, id: (&'static str, usize), cover: Option<&str>, name: &str, sub: &str, to: View, cx: &mut Cx) -> Stateful<Div> {
        let (cover, w) = (self.cover(cover), self.fit_faces().1);
        let pic = (w - 18.0).min(124.0).round();
        div()
            .id(id)
            .w(px(w))
            .flex_none()
            .cursor_pointer()
            .hover(|s| s.opacity(0.86))
            .flex()
            .flex_col()
            .items_center()
            .child(portrait(cover, name, pic))
            .child(div().mt(px(12.)).max_w_full().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(name.to_string()))
            .child(div().text_size(px(12.5)).text_color(ink(SOFT)).child(sub.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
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
            View::Artist(a) => self.artist_page(&a, cx),
            View::Album(k) => {
                let Some(a) = self.albums.iter().find(|a| a.key == k).cloned() else {
                    return note("This album is no longer in your library.").into_any_element();
                };
                let by = View::Artist(a.artist.clone());
                self.album_page(&a.title, &a.artist, Some(by), a.year, a.cover.as_deref(), &a.key, None, cx)
            }
            View::Remote(a) => {
                let status = match &self.remote {
                    Fetch::Loading | Fetch::Idle => Some("Loading songs…".to_string()),
                    Fetch::Failed(e) => Some(e.clone()),
                    Fetch::Ready(_) => None,
                };
                self.album_page(&a.title, &a.artist, None, a.year, a.cover.as_deref(), &a.id, status, cx)
            }
            View::Downloads => self.downloads_page(cx),
            View::Sound => self.sound_page(cx),
            View::Settings => self.settings_page(cx),
            View::Spotify => self.sp_page(cx),
            View::SpotifyList(l) => self.sp_list_page(l, cx),
            View::SpotifyAlbums => self.sp_albums_page(cx),
            View::NowPlaying => div().into_any_element(),
        }
    }

    fn scroll(id: &'static str) -> Stateful<Div> {
        div().id(id).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(30.)).pb(px(36.))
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
            quiet(id, "Show all"),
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
        let hello = match local_hour() {
            5..18 => "Good morning",
            _ => "Good evening",
        };
        let mut page = Self::scroll("home").track_scroll(&self.home_scroll).child(
            div()
                .h(px(self.room.head.1 * 0.86))
                .flex_none()
                .flex()
                .items_end()
                .child(div().text_size(px((self.page_w / 13.).clamp(40., 60.))).line_height(relative(1.0)).font_weight(FontWeight::SEMIBOLD).text_color(white()).child(hello)),
        );

        if self.sp.connected() {
            page = page.children(self.sp_shelves(cx));
        }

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
                        .rounded(px(10.))
                        .bg(ink(0.055))
                        .pl(px(7.))
                        .id(("recent", i))
                        .w(px(w))
                        .h(px(56.))
                        .pr(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .cursor_pointer()
                        .hover(|s| s.bg(ink(0.10)))
                        .child(art(cover, &t.album_key(), 42., 6., false))
                        .child(two_lines(t.title.clone(), t.artist.clone(), color))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mp3 = this.state.show_mp3;
                            let r: Vec<Track> = this.state.recent.iter().filter(|t| mp3 || !t.mp3_only()).cloned().collect();
                            this.play_list(r, i, cx)
                        }))
                })
                .collect();
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(14.))
                    .when(self.sp.connected(), |d| d.child(section("Recently played from other sources")))
                    .child(div().flex().flex_none().flex_wrap().gap(px(10.)).children(tiles)),
            );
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
        let on = tabs.iter().position(|t| t.1 == self.tab);
        let which: Vec<Tab> = tabs.iter().map(|t| t.1).collect();
        let head = div().flex().flex_none().child(Self::segmented(self.accent(), "tab", 96., tabs.iter().map(|t| t.0).collect(), on, cx, move |this, i, cx| {
            this.tab = which[i];
            this.run_search(cx);
            this.refresh_list(cx);
        }));
        // Only these know artists and albums apart from songs.
        let sorts = matches!(self.tab, Tab::Spotify | Tab::Mine) && !empty;
        let kinds = Self::choices().children(["All", "Songs", "Artists", "Albums"].into_iter().enumerate().map(|(i, label)| {
            Self::segment(("kind", i), label, self.kind == i).on_click(cx.listener(move |this, _, _, cx| {
                this.kind = i;
                cx.notify();
            }))
        }));
        let body = match self.tab {
            Tab::Online => match &self.online {
                Fetch::Failed(e) => self.retry("re-search", &e.clone(), cx, |s, cx| s.run_search(cx)).into_any_element(),
                Fetch::Ready(_) if self.list.is_empty() => note("No results. This searches independent artists on Audius, so major-label songs may be missing.").into_any_element(),
                _ if !self.list.is_empty() => self.track_list(false, cx),
                _ => note("Searching…").into_any_element(),
            },
            Tab::Spotify => self.sp_results(cx),
            Tab::Mine if empty => note("Start typing to search your files.").into_any_element(),
            Tab::Mine => self.own_results(cx),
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
        div().flex_1().min_h_0().flex().flex_col().gap(px(18.)).child(head).when(sorts, |d| d.child(kinds)).child(body).into_any_element()
    }

    /// The first songs of the list on screen. "Show all" turns them into the whole list.
    fn first_songs(&mut self, title: &'static str, n: usize, cx: &mut Cx, all: impl Fn(&mut Shell) + 'static) -> Div {
        let list = self.list.clone();
        let rows: Vec<_> = list.iter().take(n).enumerate().map(|(i, t)| self.track_row(i, t, false, cx)).collect();
        let (head, more) = Self::shelf_head(title, "all-songs");
        let head = head.when(list.len() > n, |d| {
            d.child(more.on_click(cx.listener(move |this, _, _, cx| {
                all(this);
                cx.notify();
            })))
        });
        div().flex().flex_col().flex_none().gap(px(8.)).child(head).child(div().children(rows))
    }

    /// Artists, albums and songs among the user's own files.
    fn own_results(&mut self, cx: &mut Cx) -> AnyElement {
        let words: Vec<String> = fold(self.search.read(cx).text()).split_whitespace().map(String::from).collect();
        let hit = |s: &str| {
            let s = fold(s);
            words.iter().all(|w| s.contains(w.as_str()))
        };
        let (n, all) = (self.fit().0, self.kind);
        let artists: Vec<_> = self.artists.iter().filter(|a| hit(&a.0)).take(if all == 2 { 200 } else { self.fit_faces().0 }).cloned().collect();
        let albums: Vec<usize> = (0..self.albums.len()).filter(|i| hit(&format!("{} {}", self.albums[*i].title, self.albums[*i].artist))).take(if all == 3 { 200 } else { n }).collect();
        let nothing = match all {
            0 => self.list.is_empty() && artists.is_empty() && albums.is_empty(),
            1 => self.list.is_empty(),
            2 => artists.is_empty(),
            _ => albums.is_empty(),
        };
        if nothing {
            return note("No results in your files.").into_any_element();
        }
        if all == 1 {
            return self.track_list(false, cx);
        }
        let mut page = Self::scroll("own");
        if matches!(all, 0 | 2) && !artists.is_empty() {
            let cards = artists.into_iter().enumerate().map(|(i, (name, n, c))| self.face(("own-ar", i), c.as_deref(), &name, &songs(n), View::Artist(name.clone()), cx)).collect();
            page = page.child(div().flex().flex_col().flex_none().gap(px(14.)).child(section("Artists")).child(Self::row_of(cards)));
        }
        if matches!(all, 0 | 3) && !albums.is_empty() {
            let cards = self.album_cards("own-al", albums, cx);
            page = page.child(div().flex().flex_col().flex_none().gap(px(14.)).child(section("Albums")).child(cards));
        }
        if all == 0 && !self.list.is_empty() {
            page = page.child(self.first_songs("Songs", 8, cx, |s| s.kind = 1));
        }
        page.into_any_element()
    }

    /// Everything the library has by someone.
    fn artist_page(&mut self, name: &str, cx: &mut Cx) -> AnyElement {
        let cover = self.artists.iter().find(|a| a.0 == name).and_then(|a| a.2.clone()).or_else(|| self.list.iter().find_map(|t| t.cover.clone()));
        let cover = self.cover(cover.as_deref());
        let keys: HashSet<String> = self.list.iter().map(|t| t.album_key()).collect();
        let mut albums: Vec<usize> = (0..self.albums.len()).filter(|i| keys.contains(&self.albums[*i].key)).collect();
        albums.sort_by_key(|i| std::cmp::Reverse(self.albums[*i].year));
        let facts = match (self.list.len(), albums.len()) {
            (0, _) => "No songs in your library.".to_string(),
            (n, 1) => format!("{}, 1 album", songs(n)),
            (n, a) => format!("{}, {a} albums", songs(n)),
        };
        let head = div().flex().flex_none().items_center().gap(px(24.)).child(portrait(cover, name, self.portrait_size())).child(
            div().flex_1().min_w_0().flex().flex_col().gap(px(12.)).child(div().child(note("Artist")).child(heading(name.to_string())).child(note(facts))).when(!self.list.is_empty(), |d| d.child(self.list_actions(cx))),
        );
        if self.whole.is_some() {
            let less = quiet("less", "Show less").on_click(cx.listener(|this, _, _, cx| {
                this.whole = None;
                cx.notify();
            }));
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(head)
                .child(div().flex().flex_none().items_center().justify_between().child(section("Songs")).child(less))
                .child(self.track_list(false, cx))
                .into_any_element();
        }
        let mut page = Self::scroll("artist").child(head);
        if !self.list.is_empty() {
            let cards = self.album_cards("by-al", albums, cx);
            page = page.child(div().flex().flex_col().flex_none().gap(px(14.)).child(section("Albums")).child(cards));
            page = page.child(self.first_songs("Songs", 8, cx, |s| s.whole = Some("songs")));
        }
        page.into_any_element()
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
    fn album_page(&mut self, title: &str, artist: &str, by: Option<View>, year: Option<u32>, cover: Option<&str>, key: &str, status: Option<String>, cx: &mut Cx) -> AnyElement {
        let cover = self.cover(cover);
        let secs: f64 = self.list.iter().map(|t| t.secs).sum();
        let mut facts: Vec<String> = year.map(|y| y.to_string()).into_iter().collect();
        if !self.list.is_empty() {
            facts.push(songs(self.list.len()));
            facts.push(clock(secs));
        }
        let loaded = status.is_none();
        // The artist of a recording from elsewhere is looked up where it came from.
        let first = self.list.first().cloned();
        let who = div().id("album-by").min_w_0().truncate().text_color(ink(TEXT)).font_weight(FontWeight::MEDIUM).child(artist.to_string()).when(by.is_some() || first.is_some(), |d| {
            d.cursor_pointer().hover(|s| s.underline()).on_click(cx.listener(move |this, _, _, cx| match (&by, &first) {
                (Some(v), _) => this.go(v.clone(), cx),
                (None, Some(t)) => this.follow(Way::Artist(Box::new(t.clone())), cx),
                _ => {}
            }))
        });
        let facts = facts.into_iter().map(|f| format!("  ·  {f}")).collect::<String>();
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
                            .child(note("").flex().min_w_0().child(who).child(div().flex_none().child(facts)))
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

    fn option(&self, title: impl Into<SharedString>, text: &'static str, sw: impl IntoElement) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).text_color(ink(TEXT)).child(title.into()))
                    .child(note(text)),
            )
            .child(sw)
    }

    /// What happens to the sound between the source and the sound card.
    fn signal_path(&self) -> Div {
        let accent = self.accent();
        let step = |label: &'static str, value: String| {
            div()
                .flex_1()
                .min_w_0()
                .pr(px(16.))
                .child(div().text_size(px(12.5)).text_color(ink(SOFT)).child(label))
                .child(div().mt(px(3.)).text_size(px(14.5)).font_weight(FontWeight::MEDIUM).text_color(ink(TEXT)).child(value))
        };
        let row = |steps: [Div; 3], good: bool, text: String| {
            div().flex().flex_col().gap(px(12.)).child(div().flex().gap(px(10.)).children(steps)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.5))
                    .text_color(if good { accent } else { ink(SOFT) })
                    .when(good, |d| d.child(icon("check", 17., accent)))
                    .child(text),
            )
        };
        let (dsp, out) = (&self.state.dsp, &self.state.output);
        if self.sp.front {
            let Some((label, lossless)) = self.sp.quality() else { return note("Waiting for Spotify to say what it plays.") };
            let even = self.state.spotify_loudness;
            let work = if even > 0 { format!("Volume levelling, {}", crate::soloist::LOUDNESS[even].0.to_lowercase()) } else { "None".into() };
            let text = match (lossless, out.exclusive) {
                (true, true) => "Lossless, straight to your sound card.",
                (true, false) => "Lossless from Spotify, then through the system's mixer. Exclusive mode skips the mixer.",
                _ if self.state.spotify_quality == 0 => "Spotify is sending less than lossless. Check that your plan includes it and that this song has it.",
                _ => "Choose Lossless below for full quality.",
            };
            return row([step("Source", label), step("Processing", work), step("Output", if out.exclusive { "Exclusive".into() } else { "Shared".into() })], lossless && out.exclusive, text.into());
        }
        let (Some(p), true) = (&self.status.path, self.current.is_some() && !self.restored) else {
            return note("Play something to see what happens to the sound on its way out.");
        };
        let s = &self.status.source;
        let khz = |r: u32| format!("{} kHz", r as f64 / 1000.0);
        let mut work = vec![];
        if p.resampled {
            work.push(format!("Converted to {}", khz(p.rate)));
        }
        for (on, name) in [
            (dsp.correction().is_some(), "headphones"),
            (dsp.eq_active(), "tone"),
            (dsp.depth > 0.0, "deep bass"),
            (dsp.space != Space::Off, "spatial audio"),
            (dsp.width > 0.0, "width"),
            (dsp.boost > 0.0, "loudness"),
            (dsp.crossfeed && dsp.space == Space::Off, "crossfeed"),
            (dsp.replay_gain, "levelling"),
            (dsp.crossfade > 0.0, "crossfade"),
            (dsp.full && dsp.volume_gain() != 1.0, "fuller quiet"),
            (dsp.balance != 0.0, "balance"),
            (dsp.volume_gain() != 1.0, "volume"),
        ] {
            if on {
                work.push(name.into());
            }
        }
        let bits = s.bits.map(|b| format!("{b} bit, ")).unwrap_or_else(|| "lossy, ".into());
        let text = if p.bit_perfect {
            "Bit-perfect: your DAC gets exactly the samples in the file."
        } else if !p.exclusive {
            "Sound goes through the system's mixer. Exclusive mode skips it."
        } else if s.bits.is_none() {
            "This file is lossy. Look for a FLAC version for full quality."
        } else if p.resampled && !out.upsample {
            "Your device doesn't accept this file's sample rate, so it's converted to the closest one it supports."
        } else {
            "Sound is being processed. For bit-perfect output, choose Purest sound and set full volume."
        };
        row(
            [
                step("Source", format!("{} {bits}{}", s.codec.to_uppercase(), khz(s.rate))),
                step("Processing", if work.is_empty() { "None".into() } else { format!("{}, 64 bit", work.join(", ")) }),
                step("Output", format!("{}, {}, {}", if p.exclusive { "Exclusive" } else { "Shared" }, p.bits, khz(p.rate))),
            ],
            p.bit_perfect,
            text.into(),
        )
    }

    /// Tall sliders that shape the sound, and ready-made mixes of them.
    fn tuning(&self, cx: &mut Cx) -> Div {
        let d = &self.state.dsp;
        let db = |v: f64| if v == 0.0 { "0 dB".to_string() } else { format!("{v:+.1} dB") };
        let pct = |v: f64| if v == 0.0 { "Off".to_string() } else { format!("{:.0}%", v * 100.0) };
        let knobs = [
            ("Bass", (d.tone[0] / 16.0 + 0.5) as f32, db(d.tone[0])),
            ("Vocals", (d.tone[1] / 16.0 + 0.5) as f32, db(d.tone[1])),
            ("Treble", (d.tone[2] / 16.0 + 0.5) as f32, db(d.tone[2])),
            ("Width", d.width as f32, pct(d.width)),
            ("Loudness", d.boost as f32, pct(d.boost)),
            ("Deep bass", d.depth as f32, pct(d.depth)),
        ];
        let accent = self.accent();
        const TALL: f32 = 168.0;
        let knobs = knobs.into_iter().enumerate().map(|(i, (name, level, value))| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(9.))
                .child(div().text_size(px(12.5)).text_color(ink(SOFT)).child(value))
                .child(
                    div()
                        .id(("tone", i))
                        .relative()
                        .w(px(72.))
                        .h(px(TALL))
                        .rounded(px(24.))
                        .overflow_hidden()
                        .bg(ink(0.07))
                        .cursor_pointer()
                        .hover(|s| s.bg(ink(0.10)))
                        .child(self.measure(Drag::Tone(i)))
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .rounded(px(24.))
                                .bg(linear_gradient(180., linear_color_stop(accent, 0.), linear_color_stop(accent.opacity(0.35), 1.)))
                                .with_spring(("tone-fill", i), spring().to(level.clamp(0.0, 1.0)).with_epsilon(0.001), |d, v| d.h(px(TALL * v.clamp(0.0, 1.0)))),
                        )
                        // Tone controls rest in the middle.
                        .when(i < 3, |d| d.child(div().absolute().top(px(TALL / 2.0 - 1.0)).left(px(26.)).w(px(20.)).h(px(2.)).rounded_full().bg(ink(0.55))))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 {
                                let d = &mut this.state.dsp;
                                match i {
                                    0..3 => d.tone[i] = 0.0,
                                    3 => d.width = 0.0,
                                    4 => d.boost = 0.0,
                                    _ => d.depth = 0.0,
                                }
                                this.push_dsp();
                                cx.notify();
                            } else {
                                this.start_drag(Drag::Tone(i), e.position, cx)
                            }
                        })),
                )
                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(name))
        });
        const MIXES: [(&str, [f64; 3], f64, f64, f64); 7] = [
            ("Off", [0.0; 3], 0.0, 0.0, 0.0),
            ("Heavy bass", [7.0, 0.0, 0.5], 0.0, 0.3, 0.5),
            ("Club", [6.0, -1.0, 3.0], 0.25, 0.6, 0.3),
            ("Vocals", [-2.0, 4.0, 1.0], 0.0, 0.2, 0.0),
            ("Bright", [0.0, 0.5, 5.0], 0.0, 0.2, 0.0),
            ("Wide", [1.5, 0.0, 1.5], 0.8, 0.3, 0.0),
            ("Quiet hours", [4.0, 1.5, 3.0], 0.0, 0.9, 0.4),
        ];
        let mixes = MIXES.iter().enumerate().map(|(i, (name, tone, width, boost, depth))| {
            let on = d.tone == *tone && d.width == *width && d.boost == *boost && d.depth == *depth;
            Self::segment(("mix", i), name, on).on_click(cx.listener(move |this, _, _, cx| {
                let d = &mut this.state.dsp;
                (d.tone, d.width, d.boost, d.depth) = (*tone, *width, *boost, *depth);
                this.push_dsp();
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(div().flex().flex_wrap().gap(px(8.)).children(mixes))
            .child(div().flex().gap(px(14.)).children(knobs))
    }

    /// Ten bands on one curve. Below it hangs dust that jumps where the music is loud.
    fn equalizer(&self, cx: &mut Cx) -> Div {
        const TALL: f32 = 210.0;
        let d = &self.state.dsp;
        let (accent, shape, on) = (self.accent(), self.eq_shape(), d.eq_on);
        let presets = EQ_PRESETS.iter().enumerate().map(|(i, (name, eq))| {
            let is = if i == 0 { !on || d.eq == [0.0; 10] } else { on && d.eq == *eq };
            Self::segment(("eq-set", i), name, is).on_click(cx.listener(move |this, _, _, cx| {
                (this.state.dsp.eq, this.state.dsp.eq_on) = (*eq, true);
                this.push_dsp();
                cx.notify();
            }))
        });
        let bands = EQ_FREQS.iter().enumerate().map(|(i, f)| {
            let g = d.eq[i];
            div()
                .id(("eq", i))
                .group("band")
                .relative()
                .flex_1()
                .h_full()
                .cursor_pointer()
                .child(self.measure(Drag::Eq(i)))
                .child(div().absolute().left(relative(0.5)).ml(px(-0.5)).top_0().w(px(1.)).h_full().bg(ink(0.05)).group_hover("band", |s| s.bg(ink(0.18))))
                .child(
                    div()
                        .absolute()
                        .left(relative(0.5))
                        .top(relative(0.5 - (g / 28.0) as f32))
                        .ml(px(-7.))
                        .mt(px(-7.))
                        .size(px(14.))
                        .rounded_full()
                        .bg(if on { white() } else { ink(0.45) })
                        .shadow_md(),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(6.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .text_size(px(11.5))
                        .text_color(ink(SOFT))
                        .child(if *f >= 1000.0 { format!("{:.0}k", f / 1000.0) } else { format!("{f:.0}") }),
                )
                .child(div().absolute().top(px(6.)).w_full().flex().justify_center().text_size(px(11.5)).text_color(ink(TEXT)).invisible().group_hover("band", |s| s.visible()).child(if g == 0.0 { "0".to_string() } else { format!("{g:+.1}") }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        this.state.dsp.eq[i] = 0.0;
                        this.push_dsp();
                        cx.notify();
                    } else {
                        this.start_drag(Drag::Eq(i), e.position, cx)
                    }
                }))
        });
        let line = canvas(|_, _, _| (), move |b, _, window, _| {
            FIELD.set(Some((b, window.content_mask())));
            let zero = b.center().y;
            window.paint_quad(fill(Bounds::from_corners(point(b.left(), zero), point(b.right(), zero + px(1.))), ink(0.10)));
            let mut path = PathBuilder::stroke(px(2.));
            for (i, y) in shape.iter().enumerate() {
                let at = point(b.left() + b.size.width * (i as f32 / (shape.len() - 1) as f32), b.top() + b.size.height * (1.0 - y));
                if i == 0 { path.move_to(at) } else { path.line_to(at) }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, accent);
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(div().flex().flex_wrap().gap(px(8.)).children(presets))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(TALL))
                    .rounded(px(16.))
                    .overflow_hidden()
                    .bg(linear_gradient(180., linear_color_stop(rgb(0x10151d), 0.), linear_color_stop(rgb(0x090b0f), 1.)))
                    .child(line.absolute().inset_0().size_full())
                    .child(div().absolute().inset_0().flex().children(bands)),
            )
            .child(note("Pull the points, double click to reset one. The line is what you hear, with Bass, Vocals and Treble from above included. Nothing clips."))
    }

    fn balance(&self, cx: &mut Cx) -> Div {
        let b = self.state.dsp.balance as f32;
        let text = if b == 0.0 { "Centre".to_string() } else { format!("{} {:.0}%", if b < 0.0 { "Left" } else { "Right" }, b.abs() * 100.0) };
        div().flex().flex_none().items_center().gap(px(14.)).child(div().w(px(74.)).flex().justify_end().text_size(px(12.5)).text_color(ink(SOFT)).child(text)).child(
            div()
                .id("balance")
                .relative()
                .w(px(170.))
                .h(px(28.))
                .cursor_pointer()
                .child(self.measure(Drag::Balance))
                .child(div().absolute().top(px(12.)).w_full().h(px(4.)).rounded_full().bg(ink(0.14)))
                .child(div().absolute().top(px(12.)).h(px(4.)).rounded_full().bg(self.accent()).left(relative(0.5 + b.min(0.0) / 2.0)).w(relative(b.abs() / 2.0)))
                .child(div().absolute().top(px(7.)).left(relative(0.5 + b / 2.0)).ml(px(-7.)).size(px(14.)).rounded_full().bg(white()))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        this.state.dsp.balance = 0.0;
                        this.push_dsp();
                        cx.notify();
                    } else {
                        this.start_drag(Drag::Balance, e.position, cx)
                    }
                })),
        )
    }

    fn sound_page(&mut self, cx: &mut Cx) -> AnyElement {
        let accent = self.accent();
        let (dsp, out) = (self.state.dsp.clone(), self.state.output.clone());
        let purest = out.exclusive && !out.upsample && !dsp.colours() && self.state.spotify_quality == 0 && self.state.spotify_loudness == 0;

        let mut devices = vec![(None, (if MAC { "Mac's default device" } else { "Windows default device" }).to_string())];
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
                    .map(|d| if on { d.bg(ink(0.09)) } else { d.hover(|s| s.bg(ink(0.05))) })
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(on, |d| d.child(icon("check", 17., accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.output.device = id.clone();
                        this.push_output();
                        cx.notify();
                    }))
            })
            .collect();

        let choice = |title: &'static str, text: &'static str, c: Div| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(14.))
                .child(div().flex_1().min_w(px(240.)).child(div().text_size(px(14.5)).font_weight(FontWeight::MEDIUM).child(title)).child(note(text)))
                .child(c)
        };
        let group = |title: &'static str| div().flex().flex_col().gap(px(16.)).child(section(title));

        Self::scroll("sound")
            .gap(px(30.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(div().flex().items_center().justify_between().child(heading("Sound")).child(if purest {
                        div().flex().items_center().gap(px(7.)).text_size(px(13.5)).text_color(accent).child(icon("check", 17., accent)).child("Purest sound is on").into_any_element()
                    } else {
                        pill("purest", None, "Purest sound", true)
                            .tooltip(tip("Lossless, exclusive mode, every effect off"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.dsp = this.state.dsp.pure();
                                (this.state.spotify_quality, this.state.spotify_loudness) = (0, 0);
                                (this.state.output.exclusive, this.state.output.upsample) = (true, false);
                                this.push_dsp();
                                this.push_output();
                                this.say("Lossless, exclusive mode, every effect off. Other apps are silent while music plays.");
                                cx.notify();
                            }))
                            .into_any_element()
                    }))
                    .child(self.signal_path()),
            )
            .when(self.sp.connected(), |d| {
                let (q, l) = (self.state.spotify_quality, self.state.spotify_loudness);
                d.child(
                    group("Spotify")
                        .child(choice(
                            "Quality",
                            "The most Spotify may send. A change interrupts the song for a moment.",
                            Self::segmented(self.accent(), "sp-quality", 86., crate::soloist::QUALITY.iter().map(|q| q.0).collect(), Some(q), cx, |this, i, _| {
                                if this.state.spotify_quality != i {
                                    this.state.spotify_quality = i;
                                    this.dirty = true;
                                    this.sp_restart();
                                }
                            }),
                        ))
                        .child(choice(
                            "Volume levelling",
                            "Plays every song about equally loud. Loud is the strongest, Off leaves songs as they are.",
                            Self::segmented(self.accent(), "sp-loud", 86., crate::soloist::LOUDNESS.iter().map(|l| l.0).collect(), Some(l), cx, |this, i, _| {
                                if this.state.spotify_loudness != i {
                                    this.state.spotify_loudness = i;
                                    this.dirty = true;
                                    this.sp_restart();
                                }
                            }),
                        )),
                )
            })
            .child(
                group("Tune your sound")
                    .child(note(if self.sp.connected() {
                        "For your files, concerts and server. Spotify doesn't allow apps to change its sound. Double-click a slider to reset it."
                    } else {
                        "Double-click a slider to reset it."
                    }))
                    .child(self.tuning(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(div().flex().items_center().justify_between().child(section("Equalizer")).child(switch("sw-eq", dsp.eq_on).on_click(cx.listener(|this, _, _, cx| {
                        this.state.dsp.eq_on ^= true;
                        this.push_dsp();
                        cx.notify();
                    }))))
                    .child(self.equalizer(cx)),
            )
            .child(group("Spatial audio").child(choice(
                "Speakers in front of you",
                "Made for headphones. The music leaves your head and plays from two speakers in a room. Voices stay clear in the middle.",
                Self::segmented(self.accent(), "space", 72., SPACES.iter().map(|s| s.0).collect(), SPACES.iter().position(|s| s.1 == dsp.space), cx, |this, i, _| {
                    this.state.dsp.space = SPACES[i].1;
                    this.push_dsp();
                }),
            )))
            .child(
                group("Output")
                    .child(self.option(
                        "Exclusive mode",
                        "Skips the system's mixer and matches your DAC to the song. Other apps are silent while music plays.",
                        switch("sw-ex", out.exclusive).on_click(cx.listener(|this, _, _, cx| {
                            this.state.output.exclusive ^= true;
                            this.push_output();
                            cx.notify();
                        })),
                    ))
                    .children(out.exclusive.then(|| {
                        self.option(
                            "Upsampling",
                            "Converts to the highest multiple your DAC accepts (64-bit sinc filter). Helps some DACs, but output is no longer bit-perfect. Doesn't affect Spotify.",
                            switch("sw-up", out.upsample).on_click(cx.listener(|this, _, _, cx| {
                                this.state.output.upsample ^= true;
                                this.push_output();
                                cx.notify();
                            })),
                        )
                    }))
                    .child(div().flex().flex_col().gap(px(2.)).children(devices)),
            )
            .child(
                group("Headphones")
                    .child(self.option(
                        dsp.phones.as_ref().map_or("Correction for your headphones".to_string(), |p| p.name.clone()),
                        "Evens out what your model gets wrong. Find it on autoeq.app, choose Equalizer APO parametric EQ, download the file and load it here.",
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .child(pill("hp-web", None, "autoeq.app", false).on_click(cx.listener(|_, _, _, cx| cx.open_url("https://autoeq.app"))))
                            .child(pill("hp-load", None, if dsp.phones.is_some() { "Change" } else { "Load file" }, false).on_click(cx.listener(|this, _, _, cx| this.pick_phones(cx))))
                            .when(dsp.phones.is_some(), |d| {
                                d.child(switch("sw-hp", dsp.phones_on).on_click(cx.listener(|this, _, _, cx| {
                                    this.state.dsp.phones_on ^= true;
                                    this.push_dsp();
                                    cx.notify();
                                })))
                            }),
                    ))
                    .child(self.option(
                        "Crossfeed",
                        if dsp.space == Space::Off { "Blends a little of each channel into the other, as with speakers. Easier on the ears with wide old recordings." } else { "Spatial audio already takes care of this." },
                        switch("sw-cf", dsp.crossfeed).on_click(cx.listener(|this, _, _, cx| {
                            this.state.dsp.crossfeed ^= true;
                            this.push_dsp();
                            cx.notify();
                        })),
                    )),
            )
            .child(
                group("Playback")
                    .child(choice(
                        "Crossfade",
                        "Lets songs overlap. Albums still play without a gap.",
                        Self::segmented(self.accent(), "xfade", 64., FADES.iter().map(|f| f.0).collect(), FADES.iter().position(|f| f.1 == dsp.crossfade), cx, |this, i, _| {
                            this.state.dsp.crossfade = FADES[i].1;
                            this.push_dsp();
                            this.next = None;
                            this.queue_next();
                        }),
                    ))
                    .child(self.option(
                        "Volume levelling for files",
                        "Plays every song about equally loud without squeezing its dynamics. Files without ReplayGain tags are measured in the background.",
                        switch("sw-rg", dsp.replay_gain).on_click(cx.listener(|this, _, _, cx| {
                            this.state.dsp.replay_gain ^= true;
                            this.push_dsp();
                            this.measure_loudness();
                            cx.notify();
                        })),
                    ))
                    .child(self.option(
                        "Fuller at low volume",
                        "Ears lose bass and treble when music is quiet. This gives them back, more the lower you turn it.",
                        switch("sw-full", dsp.full).on_click(cx.listener(|this, _, _, cx| {
                            this.state.dsp.full ^= true;
                            this.push_dsp();
                            cx.notify();
                        })),
                    ))
                    .child(self.option("Balance", "Double-click to centre.", self.balance(cx))),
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
            _ => format!("Navidrome, Gonic, Airsonic and other Subsonic-compatible servers. Your password is kept in {}.", if MAC { "your Mac's Keychain" } else { "Windows Credential Manager" }),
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
            (if MAC { "⌘ ← →" } else { "Ctrl + ← →" }, "previous or next song"),
            ("↑ ↓, M", "volume, mute"),
            ("S, R, L", "shuffle, repeat, like"),
            (if MAC { "⌘ F" } else { "Ctrl + F" }, "search"),
        ];
        Self::scroll("settings")
            .gap(px(28.))
            .child(heading("Settings"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(10.))
                    .child(section("Spotify"))
                    .child(note(match (self.sp.connected(), self.sp.lib.name.as_str()) {
                        (false, _) => "Not connected.".to_string(),
                        (_, "") => "Connected.".into(),
                        (_, name) => format!("Connected as {name}."),
                    }))
                    .child(pill("set-sp", None, if self.sp.connected() { "Account" } else { "Connect" }, false).on_click(cx.listener(|this, _, _, cx| this.go(View::Spotify, cx)))),
            )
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
                "Moving background",
                "Waves of light that move while music plays. Off keeps them still.",
                switch("sw-still", !self.state.still).on_click(cx.listener(|this, _, _, cx| {
                    this.state.still ^= true;
                    this.dirty = true;
                    cx.notify();
                })),
            ))
            .child(self.option(
                "Colours from the cover",
                "Paints the whole window in the colours of the song. Off keeps it blue; the full player always follows the cover.",
                switch("sw-tint", self.state.tinted).on_click(cx.listener(|this, _, _, cx| {
                    this.state.tinted ^= true;
                    this.dirty = true;
                    cx.notify();
                })),
            ))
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
            Side::Queue if self.sp.front => self.sp_queue(cx),
            Side::Queue if self.state.queue.is_empty() => self.nothing_yet(cx),
            Side::Queue => {
                let pos = self.state.queue_pos;
                let left = self.state.queue.len().saturating_sub(pos + 1);
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(self.now_tile(cx))
                    .child(
                        div().mt(px(4.)).h(px(34.)).pl(px(6.)).flex().flex_none().items_center().justify_between().child(section("Next up")).when(left > 0, |d| {
                            d.child(icon_btn("clear-q", "trash", "Clear next up", ink(0.75)).on_click(cx.listener(|this, _, _, cx| this.clear_upcoming(cx))))
                        }),
                    )
                    .when(left == 0, |d| d.child(div().px(px(6.)).child(note("This is the last song. Add more with a right-click on any song."))))
                    .child(
                        uniform_list(
                            "queue",
                            left,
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
        panel()
            .w(px(self.side_w.1))
            .flex_none()
            .h_full()
            .child(self.edge(Drag::Queue, cx).left(px(-13.)))
            .child(
                div()
                    .relative()
                    .size_full()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(shade(PANEL_FOOT.into(), false, 40.).rounded_b(px(16.))),
            )
    }

    /// The song that plays, with its cover as large as the panel allows.
    pub(super) fn now_tile(&mut self, cx: &mut Cx) -> Option<AnyElement> {
        let c = self.now_card()?;
        let side = (self.side_w.1 - 24.0).min(self.room.h * 0.40);
        let key = SharedString::from(format!("tile-{}", c.id));
        let cover = art(c.cover.clone(), &c.key, side, if self.sp.front { 8. } else { 12. }, true);
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .id("now-tile")
                        .group("now-tile")
                        .relative()
                        .mx_auto()
                        .size(px(side))
                        .cursor_pointer()
                        .child(arrive(cover, key.clone(), 360, 8.))
                        .child(
                            div()
                                .absolute()
                                .right(px(10.))
                                .bottom(px(10.))
                                .size(px(34.))
                                .rounded_full()
                                .bg(black().opacity(0.62))
                                .flex()
                                .items_center()
                                .justify_center()
                                .invisible()
                                .group_hover("now-tile", |s| s.visible())
                                .child(icon("expand", 18., white())),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.go(View::NowPlaying, cx))),
                )
                .child(
                    div()
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().text_size(px(17.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(ink(TEXT)).child(c.title))
                                .child(self.names("tile-by", c.by, cx).text_size(px(13.)).text_color(ink(SOFT))),
                        )
                        .child(self.like_btn("tile-like", c.liked, 19., cx)),
                )
                .into_any_element(),
        )
    }

    /// Before the first song: a record made of dust, and a few things that start with one click.
    fn nothing_yet(&mut self, cx: &mut Cx) -> AnyElement {
        let room = (((self.room.h - 330.0) / 54.0) as usize).clamp(2, 7);
        let mut quick: Vec<Item> = vec![];
        if self.sp.connected() {
            quick.push(Item::SpLiked);
            quick.extend(self.sp.lib.lists.iter().cloned().map(Item::Sp));
        }
        if !self.state.liked.is_empty() {
            quick.push(Item::Liked);
        }
        if !self.lib.is_empty() {
            quick.push(Item::Files);
        }
        quick.extend((0..self.state.playlists.len()).filter(|i| !self.state.playlists[*i].tracks.is_empty()).map(Item::Playlist));
        quick.extend((0..self.albums.len()).map(Item::Album));
        quick.truncate(room);
        let rows: Vec<_> = quick.into_iter().enumerate().filter_map(|(i, q)| self.shelf_row(10_000 + i, q, true, cx)).collect();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().relative().flex_none().w_full().h(px(170.)).child(self.measure(Drag::Disc)))
            .child(div().flex_none().flex().justify_center().child(section("Drop the needle")))
            .child(
                div().flex_none().mt(px(4.)).mb(px(16.)).px(px(12.)).flex().justify_center().text_center().child(note(if rows.is_empty() { "Your first song will show up here." } else { "One click and it plays." })),
            )
            .children(rows)
            .into_any_element()
    }

    fn queue_row(&mut self, ix: usize, cx: &mut Cx) -> Option<AnyElement> {
        let t = self.state.queue.get(ix)?.clone();
        let now = ix == self.state.queue_pos;
        let accent = self.accent();
        let cover = self.cover(t.cover.as_deref());
        let by = self.names("q-by", Self::artist_of(&t), cx).text_size(px(12.)).text_color(ink(SOFT));
        let menu = t.clone();
        Some(
            div()
                .id(("q", ix))
                .relative()
                .group("queue-row")
                .w_full()
                .h(px(56.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(CORNER))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.07)))
                .active(|s| s.bg(ink(0.13)))
                .on_hover(cx.listener({
                    let t = t.clone();
                    move |this, over: &bool, _, _| this.eyed = over.then(|| (Eyed::Song(Box::new(t.clone())), Instant::now()))
                }))
                .child(playable(art(cover, &t.album_key(), 42., 7., false), 42., 7., "queue-row", now && !self.sp.front, self.status.playing, accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(if now { accent } else { ink(TEXT) }).child(t.title.clone()))
                        .child(by),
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

    /// The words of the song. Timed ones glide along with the music and can be clicked.
    fn lyrics_view(&mut self, text: f32, cx: &mut Cx) -> AnyElement {
        let Some(l) = &self.lyrics else {
            return div().px(px(6.)).child(note("No lyrics for this song. Slipcurrent reads them from an .lrc file next to the song, or from its tags.")).into_any_element();
        };
        let pos = self.status.position;
        let now = l.lines.iter().rposition(|x| x.0.is_some_and(|t| t <= pos + 0.15));
        let timed = l.lines.first().is_some_and(|x| x.0.is_some());
        let lines = l.lines.clone();
        let roll = self.lyrics_roll.clone();
        let high = f32::from(roll.bounds().size.height);
        if timed && self.lyrics_held.is_none_or(|t| t.elapsed() > Duration::from_secs(4))
            && let Some(line) = roll.bounds_for_item(now.unwrap_or(0))
        {
            // The line being sung comes to rest in the upper third.
            let (most, was) = (f32::from(roll.max_offset().y), f32::from(roll.offset().y));
            let to = -(f32::from(line.center().y - roll.bounds().top()) - high * 0.32).clamp(0.0, most.max(0.0));
            let dt = self.lyrics_at.elapsed().as_secs_f32();
            // After a while out of sight it starts in the right place.
            let k = if dt > 1.0 { 1.0 } else { 1.0 - (-dt.min(0.05) * 7.0).exp() };
            let y = if (to - was).abs() < 0.5 { to } else { was + (to - was) * k };
            roll.set_offset(point(px(0.), px(y)));
            self.flowing |= y != to;
        }
        self.lyrics_at = Instant::now();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("lyrics")
                    .track_scroll(&roll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        this.lyrics_held = Some(Instant::now());
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(text * 0.62))
                    .py(px(26.))
                    .when(timed, |d| d.pb(px((high * 0.66).max(60.0))))
                    .children(lines.into_iter().enumerate().map(|(i, (at, line))| {
                        // Lines fade the further they are from the one being sung.
                        let far = now.map_or(i + 1, |n| i.abs_diff(n));
                        let light = match far {
                            _ if !timed => 0.88,
                            0 => 1.0,
                            1 => 0.50,
                            2 => 0.36,
                            _ => 0.24,
                        };
                        div()
                            .id(("ly", i))
                            .flex_none()
                            .rounded(px(8.))
                            .px(px(6.))
                            .text_size(px(text))
                            .line_height(px(text * 1.35))
                            .font_weight(if timed { FontWeight::BOLD } else { FontWeight::MEDIUM })
                            .child(if line.is_empty() { if timed { "♪".to_string() } else { " ".into() } } else { line })
                            .when_some(at, |d, t| {
                                d.cursor_pointer().hover(|s| s.bg(ink(0.06))).on_click(cx.listener(move |this, _, _, cx| {
                                    this.lyrics_held = None;
                                    this.seek(t);
                                    cx.notify();
                                }))
                            })
                            .with_spring(("ly-on", i), spring().to(light).with_epsilon(0.002), |d, v| d.text_color(ink(v.clamp(0.0, 1.0))).ml(px(16.0 * (v - 0.5).clamp(0.0, 0.5))))
                    })),
            )
            .into_any_element()
    }

    // ---- player ----------------------------------------------------------

    fn wave_bar(&self, d: Drag, cx: &mut Cx) -> Stateful<Div> {
        let (p, big) = (self.progress(), d == Drag::BigSeek);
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
                viz::paint_line(b, p, ink(0.95), window);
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
        let sp = self.sp.front;
        let playing = if sp { self.sp_playing() } else { self.status.playing };
        let waiting = !sp && playing && self.status.buffering;
        let (shuffle, repeat, can_next, can_prev) = if sp { self.sp.modes() } else { (self.state.shuffle, self.state.repeat, true, true) };
        let k = if big { 1.5 } else { 1.0 };
        let glyph = |id: &'static str, name: &'static str, tipped: &'static str, size_px: f32, color: Hsla| {
            div()
                .id(id)
                .size(px(38.0 * k))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.08)))
                .active(|s| s.bg(ink(0.16)).opacity(0.7))
                .tooltip(tip(tipped))
                .child(icon(name, size_px * k, color))
        };
        let mode = |on: bool| if on { accent } else { ink(FAINT) };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4. * k))
            .child(icon_btn("shuffle", "shuffle", "Shuffle (S)", mode(shuffle)).on_click(cx.listener(|this, _, _, cx| {
                this.toggle_shuffle(cx);
                cx.notify();
            })))
            .child(glyph("prev", "prev", "Previous", 21., ink(if can_prev { 0.92 } else { 0.25 })).on_click(cx.listener(|this, _, _, cx| this.previous(cx))))
            .child(
                glyph("play", if playing { "pause" } else { "play" }, if playing { "Pause (Space)" } else { "Play (Space)" }, 27., ink(if waiting { 0.45 } else { 1.0 }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .child(glyph("next", "next", "Next", 21., ink(if can_next { 0.92 } else { 0.25 })).on_click(cx.listener(|this, _, _, cx| this.skip(cx))))
            .child(icon_btn("repeat", if repeat == Repeat::One { "repeat-one" } else { "repeat" }, "Repeat (R)", mode(repeat != Repeat::Off)).on_click(cx.listener(|this, _, _, cx| {
                this.cycle_repeat(cx);
                cx.notify();
            })))
    }

    /// What reaches the sound card, as a way to the Sound page.
    fn quality_badge(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let accent = self.accent();
        let (label, sub, color) = if self.sp.front {
            let (label, lossless) = self.sp.quality()?;
            (label, if self.state.output.exclusive { "Spotify, exclusive" } else { "Spotify" }, if lossless { accent } else { ink(SOFT) })
        } else {
            let p = self.status.path.as_ref().filter(|_| self.current.is_some() && !self.restored)?;
            let s = &self.status.source;
            let label = match s.bits {
                Some(b) => format!("{b}/{}", s.rate as f64 / 1000.0),
                None => match self.current.as_ref().and_then(|t| t.kbps) {
                    Some(k) => format!("{} {k}", s.codec.to_uppercase()),
                    None => s.codec.to_uppercase(),
                },
            };
            match (p.bit_perfect, p.exclusive) {
                (true, _) => (label, "bit-perfect", accent),
                (_, true) => (label, "exclusive", ink(SOFT)),
                _ => (label, "shared", ink(SOFT)),
            }
        };
        Some(
            div()
                .id("badge")
                .flex_none()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(12.))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.08)))
                .tooltip(tip("Sound quality and tuning"))
                .text_size(px(12.5))
                .line_height(px(17.))
                .child(div().font_weight(FontWeight::MEDIUM).text_color(ink(TEXT)).child(label))
                .child(div().text_size(px(11.5)).text_color(color).child(sub))
                .on_click(cx.listener(|this, _, _, cx| this.go(View::Sound, cx))),
        )
    }

    fn now_card(&mut self) -> Option<NowCard> {
        if self.sp.front {
            let (s, liked) = self.sp.song()?;
            return Some(NowCard { by: Self::sp_by(&s.by, &s.artist), to: crate::spotify::List::album_of(&s).map(Way::Spotify), cover: self.cover(s.cover.as_deref()), id: s.uri, title: s.title, key: s.album.clone(), album: s.album, liked });
        }
        let t = self.current.clone()?;
        Some(NowCard { by: Self::artist_of(&t), to: self.album_of(&t), cover: self.cover(t.cover.as_deref()), liked: self.is_liked(&t.id), key: t.album_key(), id: t.id, title: t.title, album: t.album })
    }

    fn like_btn(&self, id: &'static str, liked: bool, size_px: f32, cx: &mut Cx) -> Stateful<Div> {
        let heart = icon(if liked { "heart-on" } else { "heart" }, size_px, if liked { self.accent() } else { ink(0.7) });
        icon_btn(id, "", if self.sp.front { "Save to Liked Songs on Spotify (L)" } else { "Like (L)" }, ink(0.))
            // The heart jumps a little when it fills.
            .child(div().absolute().child(heart.with_spring((id, 1usize), SpringAnimation::new(SpringConfig::new(420., 14., 1.)).to(liked), move |h, p| h.size(px(size_px * (1.0 + 0.10 * p.0))))))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.sp.front {
                    this.sp_like(cx)
                } else if let Some(t) = this.current.clone() {
                    this.like(&t, cx)
                }
            }))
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
        let sp = self.sp.front;
        let left = match self.now_card() {
            Some(c) => {
                let text = title_by(c.title, self.names("now-by", c.by, cx), ink(TEXT)).relative().max_w(px(if wide { 210. } else { 120. }));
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
                            .child(div().id("now-art").tooltip(tip("Open the player")).child(art(c.cover, &c.key, 52., if sp { 4. } else { 8. }, false)))
                            .child(arrive(text, SharedString::from(format!("song-{}", c.id)), 380, 6.))
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::NowPlaying, cx))),
                    )
                    .child(self.like_btn("like-now", c.liked, 18., cx))
            }
            None => note(if self.sp.front { "Starting…" } else { "Pick something to play" }).flex().items_center(),
        };
        let (a, b) = self.times();
        let time = |s: String| div().w(px(44.)).flex_none().flex().child(s);
        let center = div().w(relative(0.40)).flex_none().flex().flex_col().items_center().child(self.transport(false, cx)).child(
            div()
                .w_full()
                .h(px(22.))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(11.5))
                .text_color(ink(FAINT))
                .child(time(a).justify_end())
                .child(self.wave_bar(Drag::Seek, cx))
                .child(time(b)),
        );
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .when(wide, |d| d.children(self.quality_badge(cx)))
            .when(!wide, |d| d.child(icon_btn("b-sound", "sound", "Sound quality and tuning", ink(0.7)).on_click(cx.listener(|this, _, _, cx| this.go(View::Sound, cx)))))
            .when(!sp, |d| d.child(self.side_btn("b-lyrics", "lyrics", "Lyrics", Side::Lyrics, cx)))
            .child(self.side_btn("b-queue", "queue", "Up next", Side::Queue, cx))
            .child(self.volume(cx));
        // Reaches the edges of the window; its waves are drawn beneath it by `Frame`.
        div().h(px(DOCK)).mx(px(-SEAM)).mb(px(-SEAM)).flex_none().bg(ink(0.055)).border_t_1().border_color(ink(0.07)).child(
            div()
                .relative()
                .size_full()
                .pl(px(15.))
                .pr(px(24.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(left.flex_1().min_w_0())
                .child(center)
                .child(right.flex_1().min_w_0()),
        )
    }

    fn now_playing(&mut self, width: f32, height: f32, cx: &mut Cx) -> AnyElement {
        let Some(c) = self.now_card() else {
            return div().flex_1().flex().items_center().justify_center().child(note("Nothing is playing.")).into_any_element();
        };
        let sp = self.sp.front;
        let (a, b) = self.times();
        let playing = if sp { self.sp_playing() } else { self.status.playing };
        let side = (height - 340.0).min(width * 0.42).clamp(220.0, 620.0);
        let mut facts = div().flex().min_w_0().overflow_hidden().text_size(px(15.)).line_height(px(22.)).text_color(ink(0.72)).child(self.names("np-by", c.by.clone(), cx));
        if !c.album.is_empty() && c.album != c.title {
            facts = facts.child(div().flex_none().mx(px(8.)).child("·")).child(self.names("np-on", vec![(c.album.clone(), c.to.clone())], cx));
        }
        let track = self.current.clone().filter(|_| !sp);
        let get = track.as_ref().filter(|t| t.can_download() && self.downloaded(t).is_none()).cloned();
        let key = SharedString::from(format!("stage-{}", c.id));

        // A lens of glass around the cover. The light around it is drawn by the frame.
        let lens = (side / waves::HALO).round();
        let cover = if sp {
            // Spotify's artwork is shown whole and is never moved.
            let s = (lens * 0.58).round();
            art(c.cover.clone(), &c.key, s, 8., true).into_any_element()
        } else {
            // The cover leans back while the music is paused.
            let s = lens * 0.70;
            art(c.cover.clone(), &c.key, s, s / 2.0, true).with_spring("stage-art", spring().to(playing), move |d, p| d.size(px(s * (0.92 + 0.08 * p.0)))).into_any_element()
        };
        let picture = div().size(px(side)).flex_none().flex().items_center().justify_center().child(
            div().relative().size(px(lens)).flex_none().flex().items_center().justify_center().child(self.measure(Drag::Lens)).child(pane(Pane::Lens, lens / 2.0)).child(cover),
        );
        let words = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(div().text_size(px(26.)).line_height(px(34.)).font_weight(FontWeight::BOLD).text_color(white()).truncate().child(c.title.clone()))
            .child(facts);
        let time = |s: String| div().flex_none().child(s);
        let player = div()
            .w(px((side / waves::HALO).max(380.0)))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .child(picture)
            .child(
                div()
                    .w_full()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(arrive(words, key, 520, 10.))
                    .children(get.map(|t| {
                        icon_btn("np-get", "download", "Download", ink(0.8)).on_click(cx.listener(move |this, _, _, cx| this.download(vec![t.clone()], cx)))
                    }))
                    .child(self.like_btn("np-like", c.liked, 22., cx)),
            )
            .child(div().w_full().mt(px(12.)).h(px(if sp { 44. } else { 48. })).flex().child(self.wave_bar(Drag::BigSeek, cx)))
            .child(div().w_full().mt(px(2.)).flex().justify_between().text_size(px(12.)).text_color(ink(0.6)).child(time(a)).child(time(b)))
            .child(self.transport(true, cx).mt(px(4.)))
            .child(div().w_full().mt(px(8.)).h(px(40.)).flex().items_center().justify_between().child(div().ml(px(-10.)).children(self.quality_badge(cx))).child(self.volume(cx)));

        let words_on = self.stage_lyrics && !sp;
        let tabs = div().flex_none().mb(px(14.)).h(px(36.)).flex().items_center().map(|d| {
            if sp {
                return d.child(section("Up next")).child(div().flex_1()).children(self.sp_link_now(cx));
            }
            d.child(Self::segmented(self.accent(), "stage", 104., vec!["Up next", "Lyrics"], Some(words_on as usize), cx, |this, i, _| this.stage_lyrics = i == 1))
        });
        let pos = self.state.queue_pos;
        let left = self.state.queue.len().saturating_sub(pos + 1);
        let body = if sp {
            self.sp_next(cx)
        } else if words_on {
            div().flex_1().min_h_0().px(px(6.)).pt(px(6.)).flex().flex_col().child(self.lyrics_view(22., cx)).into_any_element()
        } else if left == 0 {
            div().px(px(6.)).child(note("This is the last song in the queue.")).into_any_element()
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
        let panel = div().flex_1().min_w_0().max_w(px(440.)).h(relative(0.92)).flex().flex_col().overflow_hidden().child(tabs).child(body);

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .child(div().relative().size_full().px(px(24.)).flex().items_center().justify_center().gap(px(if width > 1200.0 { 88. } else { 44. })).child(player).child(panel))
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
        if let Some(to) = self.album_of(&t) {
            items.push(item("albums", "Go to album".into(), Box::new(move |s, _, cx| s.follow(to.clone(), cx)), cx));
        }
        if let Some((_, Some(to))) = Self::artist_of(&t).pop() {
            items.push(item("artists", "Go to artist".into(), Box::new(move |s, _, cx| s.follow(to.clone(), cx)), cx));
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
        self.window_w = view.width;
        let full = self.view == View::NowPlaying;
        let side = self.side.filter(|_| !full);
        let usual = if vw < 1200.0 { (216.0, 250.0) } else { (270.0, 300.0) };
        let own = self.state.panels;
        let left = if own.0 > 0.0 { own.0 } else { usual.0 }.min(vw * 0.30);
        // The middle keeps enough room for a page.
        let right = if own.1 > 0.0 { own.1 } else { usual.1 }.min((vw - left - 440.0 - SEAM * 4.0).max(230.0));
        self.side_w = (left, right);
        BARS.with_borrow_mut(|v| v.clear());
        TILES.with_borrow_mut(|v| v.clear());
        FIELD.set(None);
        self.flowing = false;
        self.tracks_bounds.borrow_mut().remove(&Drag::Disc);
        GRIPS.with_borrow_mut(|v| v.clear());
        let middle = vw - SEAM * 3.0 - self.side_w.0 - if side.is_some() { self.side_w.1 + SEAM } else { 0.0 };
        self.page_w = middle - PAD * 2.0 - 2.0;
        let scale = window.scale_factor();
        let (x, y) = (SEAM * 2.0 + self.side_w.0, SEAM * 2.0 + 46.0);
        (self.stage, self.room) = if full {
            (Bounds::new(point(px(0.), px(0.)), view), waves::Room { w: vw, h: vh, scale, head: (0.0, 0.0) })
        } else {
            // The head stands at the right end of the greeting.
            let high = vh - y - SEAM - DOCK;
            let tall = (high * 0.53).clamp(260.0, 480.0).min(self.page_w * 0.56);
            (Bounds::new(point(px(x), px(y)), size(px(middle), px(high))), waves::Room { w: middle, h: high, scale, head: (middle - PAD - tall * 0.40, tall) })
        };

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
                        .child(div().relative().w(px(LIGHTS)).h_full().child(grip(WindowControlArea::Drag)))
                        .child(div().size(px(42.)).flex().items_center().justify_center().child(div().child(
                            icon_btn("back", "down", "Close full view", ink(0.9)).on_click(cx.listener(|this, _, _, cx| if this.history.is_empty() { this.go(View::Home, cx) } else { this.back(cx) })),
                        )))
                        .child(div().relative().flex_1().h_full().child(grip(WindowControlArea::Drag)))
                        .child(self.window_buttons()),
                )
                .child(arrive(div().relative().flex_1().min_h_0().flex().flex_col().child(np), "stage-in", 420, 26.))
        } else {
            let page = arrive(div().relative().flex_1().min_h_0().flex().flex_col().child(self.page(cx)), ("page", self.visits), 280, 10.);
            let panel = side.map(|s| self.side_panel(s, cx));
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(SEAM))
                .child(self.top_bar(middle, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.sidebar(cx))
                        .child(div().w(px(middle)).ml(px(SEAM)).when(side.is_some(), |d| d.mr(px(SEAM))).flex_none().h_full().px(px(PAD)).when(self.view != View::Home, |d| d.pt(px(22.))).relative().flex().flex_col().overflow_hidden().child(page).child(shade(ground(), true, if self.view == View::Home { 26. } else { 0. })).child(shade(ground(), false, 40.)))
                        .children(panel),
                )
                .child(self.capsule(vw > 1180.0, cx))
        };

        if self.flowing {
            window.request_animation_frame();
        }
        div()
            .id("root")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .font_family("Inter")
            .text_color(ink(TEXT))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, w, cx| {
                let s = w.viewport_size();
                if !this.state.still && matches!(this.view, View::Home | View::NowPlaying) {
                    this.waves.look(e.position.x / s.width * 2.0 - 1.0, e.position.y / s.height * 2.0 - 1.0);
                }
                if let Some(d) = this.drag {
                    if e.dragging() { this.drag_to(d, e.position, cx) } else { this.end_drag(cx) }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| this.add_paths(p.paths(), cx)))
            .child(div().relative().size_full().p(px(SEAM)).child(body))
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

/// The window: the moving light underneath, the interface kept from the last frame,
/// and the wave on the progress line. Only what moves is drawn anew.
pub struct Frame {
    shell: Entity<Shell>,
    /// The light, what it was made for, and the one it replaces.
    floor: Option<(Arc<RenderImage>, (u32, u32, u32))>,
    before: Option<(Arc<RenderImage>, Instant)>,
}

impl Frame {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        Self { shell: cx.new(|cx| Shell::new(id, window, cx)), floor: None, before: None }
    }
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picture = |img: Arc<RenderImage>, at: Bounds<Pixels>, within: Bounds<Pixels>| {
            canvas(|_, _, _| (), move |_, _, window, _| {
                window.with_content_mask(Some(ContentMask { bounds: within }), |window| window.paint_image(at, at, Corners::default(), img, 0, false).ok());
            })
            .absolute()
            .inset_0()
            .size_full()
        };
        // The light changes only with the song and the size of the window.
        let view = window.viewport_size();
        let scale = window.scale_factor();
        let (generation, palette) = { let g = self.shell.read(cx).glass.borrow(); (g.generation(), g.palette()) };
        let key = (generation, (f32::from(view.width) * scale).round().max(1.0) as u32, (f32::from(view.height) * scale).round().max(1.0) as u32);
        const FADE: f32 = 0.7;
        if self.floor.as_ref().is_none_or(|f| f.1 != key) {
            let new = crate::glass::floor(&palette, key.1, key.2);
            if let Some((old, was)) = self.floor.replace((new, key)) {
                let gone = if was.0 != key.0 { self.before.replace((old, Instant::now())).map(|b| b.0) } else { Some(old) };
                if let Some(gone) = gone {
                    window.drop_image(gone).ok();
                }
            }
        }
        let fade = self.before.as_ref().map(|b| (b.1.elapsed().as_secs_f32() / FADE).min(1.0));
        if fade == Some(1.0) && let Some((old, _)) = self.before.take() {
            window.drop_image(old).ok();
        } else if fade.is_some() {
            window.request_animation_frame();
        }
        let all = Bounds::new(point(px(0.), px(0.)), view);
        // Colour is for the player. The library stays on the plain ground.
        let full = self.shell.read(cx).view == View::NowPlaying;
        let floor = self.floor.as_ref().filter(|_| full).map(|f| picture(f.0.clone(), all, all));
        let before = self.before.as_ref().filter(|_| full).zip(fade).map(|(b, k)| div().absolute().inset_0().size_full().opacity(1.0 - k * k * (3.0 - 2.0 * k)).child(picture(b.0.clone(), all, all)));
        let (hills, line, ring, dock, disc, tiles, time) = self.shell.update(cx, |s, _| {
            s.seen = true;
            for old in s.spent.drain(..) {
                window.drop_image(old).ok();
            }
            let full = s.view == View::NowPlaying;
            let hills = s.waves.frame().filter(|_| full || s.view == View::Home).map(|(img, mut at)| {
                at.origin += s.stage.origin;
                if !full {
                    at.origin.y += s.home_scroll.offset().y;
                }
                picture(img, at, s.stage)
            });
            let track = s.tracks_bounds.borrow().get(if full { &Drag::BigSeek } else { &Drag::Seek }).copied();
            let line = s.waves.line().zip(track).filter(|_| s.dialog.is_none()).map(|(img, b)| {
                let tall = px(if full { SURF_BIG } else { SURF });
                let at = Bounds::new(point(b.left(), b.center().y - tall / 2.0), size(b.size.width, tall));
                picture(img, at, at)
            });
            let lens = s.tracks_bounds.borrow().get(&Drag::Lens).copied().filter(|_| full);
            let ring = s.waves.ring().zip(lens).map(|(img, b)| {
                let side = b.size.width * waves::HALO;
                let at = Bounds::new(point(b.center().x - side / 2.0, b.center().y - side / 2.0), size(side, side));
                picture(img, at, at)
            });
            let dock = s.waves.dock().filter(|_| !full).map(|img| {
                let at = Bounds::new(point(px(0.), view.height - px(DOCK)), size(view.width, px(DOCK)));
                picture(img, at, at)
            });
            let clear = s.dialog.is_none() && s.menu.is_none();
            let disc = s.waves.disc().zip(s.tracks_bounds.borrow().get(&Drag::Disc).copied()).filter(|_| clear).map(|(img, at)| picture(img, at, at));
            let mut tiles: Vec<_> = if clear { TILES.with_borrow(|v| v.iter().filter_map(|(at, mask)| Some((s.waves.tile(f32::from(at.size.width).round() as u32)?, *at, mask.clone()))).collect()) } else { vec![] };
            tiles.extend(FIELD.with_borrow(|f| f.clone()).zip(s.waves.field()).filter(|_| clear).map(|((at, mask), img)| (img, at, mask)));
            (hills, line, ring, dock, disc, tiles, s.waves.clock())
        });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(ground())
            .children(floor)
            .children(before)
            .children(hills)
            .children(ring)
            .children(dock)
            .child(self.shell.clone().cached(StyleRefinement::default().absolute().inset_0().size_full()))
            .children(line)
            .children(disc)
            .child(
                canvas(|_, window, _| GRIPS.with_borrow(|v| v.iter().map(|(area, b)| (*area, window.insert_hitbox(*b, HitboxBehavior::Normal))).collect::<Vec<_>>()), move |_, grips, window, _| {
                    for (area, place) in grips {
                        #[cfg(target_os = "macos")]
                        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
                            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && area == WindowControlArea::Drag && place.is_hovered(window) {
                                if e.click_count == 2 { window.titlebar_double_click() } else { window.start_window_move() }
                            }
                        });
                        #[cfg(not(target_os = "macos"))]
                        window.insert_window_control_hitbox(area, place);
                    }
                    for (img, at, mask) in tiles {
                        window.with_content_mask(Some(mask), |window| window.paint_image(at, at, Corners::default(), img, 0, false).ok());
                    }
                    for (b, mask, color) in BARS.with_borrow(|v| v.clone()) {
                        window.with_content_mask(Some(mask), |window| paint_bars(b, color, Some(time), window));
                    }
                })
                .absolute()
                .inset_0()
                .size_full(),
            )
    }
}
