//! Single-line text field with selection, clipboard and IME support.
//! The input-handler half follows GPUI's `input` example (Apache-2.0).

use gpui::prelude::*;
use gpui::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub enum InputEvent {
    Changed,
    Enter,
    Escape,
}

pub struct TextInput {
    pub focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    secret: bool,
    selection: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    layout: Option<(ShapedLine, Bounds<Pixels>, Pixels)>,
    selecting: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

const DOT: &str = "•";

impl TextInput {
    pub fn new(placeholder: &str, secret: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.to_string().into(),
            secret,
            selection: 0..0,
            reversed: false,
            marked: None,
            layout: None,
            selecting: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, t: &str, cx: &mut Context<Self>) {
        self.text = t.into();
        self.selection = t.len()..t.len();
        self.marked = None;
        cx.notify();
    }

    fn cursor(&self) -> usize {
        if self.reversed { self.selection.start } else { self.selection.end }
    }

    fn move_to(&mut self, at: usize, extend: bool, cx: &mut Context<Self>) {
        if extend {
            let anchor = if self.reversed { self.selection.end } else { self.selection.start };
            self.reversed = at < anchor;
            self.selection = anchor.min(at)..anchor.max(at);
        } else {
            self.selection = at..at;
            self.reversed = false;
        }
        cx.notify();
    }

    fn prev(&self, at: usize, word: bool) -> usize {
        if word {
            self.text.unicode_word_indices().rev().map(|w| w.0).find(|i| *i < at).unwrap_or(0)
        } else {
            self.text.grapheme_indices(true).rev().map(|g| g.0).find(|i| *i < at).unwrap_or(0)
        }
    }

    fn next(&self, at: usize, word: bool) -> usize {
        let end = self.text.len();
        if word {
            self.text.unicode_word_indices().map(|(i, w)| i + w.len()).find(|i| *i > at).unwrap_or(end)
        } else {
            self.text.grapheme_indices(true).map(|g| g.0).find(|i| *i > at).unwrap_or(end)
        }
    }

    fn replace(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        let new: String = new.chars().filter(|c| !c.is_control()).collect();
        self.text.replace_range(range.clone(), &new);
        let at = range.start + new.len();
        self.selection = at..at;
        self.reversed = false;
        self.marked = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let ctrl = super::command_key(&m);
        // A Mac jumps by words with Option and to either end with Command.
        let word = if cfg!(target_os = "macos") { m.alt } else { ctrl };
        let far = cfg!(target_os = "macos") && ctrl;
        let sel = self.selection.clone();
        match e.keystroke.key.as_str() {
            "left" if !m.shift && !sel.is_empty() => self.move_to(sel.start, false, cx),
            "right" if !m.shift && !sel.is_empty() => self.move_to(sel.end, false, cx),
            "left" if far => self.move_to(0, m.shift, cx),
            "right" if far => self.move_to(self.text.len(), m.shift, cx),
            "left" => self.move_to(self.prev(self.cursor(), word), m.shift, cx),
            "right" => self.move_to(self.next(self.cursor(), word), m.shift, cx),
            "home" => self.move_to(0, m.shift, cx),
            "end" => self.move_to(self.text.len(), m.shift, cx),
            "backspace" if sel.is_empty() => self.replace(self.prev(sel.start, word)..sel.start, "", cx),
            "delete" if sel.is_empty() => self.replace(sel.end..self.next(sel.end, word), "", cx),
            "backspace" | "delete" => self.replace(sel, "", cx),
            "enter" => cx.emit(InputEvent::Enter),
            "escape" => cx.emit(InputEvent::Escape),
            "a" if ctrl => {
                self.selection = 0..self.text.len();
                self.reversed = false;
                cx.notify();
            }
            "c" | "x" if ctrl => {
                if !self.secret && !sel.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text[sel.clone()].into()));
                    if e.keystroke.key == "x" {
                        self.replace(sel, "", cx);
                    }
                }
            }
            "v" if ctrl => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.replace(sel, t.trim_end_matches(['\r', '\n']), cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn shown(&self) -> String {
        if self.secret { DOT.repeat(self.text.chars().count()) } else { self.text.clone() }
    }

    /// Byte offset in the real text to byte offset in the displayed text, and back.
    fn to_shown(&self, at: usize) -> usize {
        if self.secret { self.text[..at].chars().count() * DOT.len() } else { at }
    }

    fn from_shown(&self, at: usize) -> usize {
        if self.secret {
            self.text.char_indices().nth(at / DOT.len()).map_or(self.text.len(), |c| c.0)
        } else {
            at
        }
    }

    fn index_at(&self, p: Point<Pixels>) -> usize {
        let Some((line, b, scroll)) = &self.layout else { return 0 };
        if self.text.is_empty() {
            return 0;
        }
        self.from_shown(line.closest_index_for_x(p.x - b.left() + *scroll))
    }

    fn from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let at = |n: usize| {
            let mut units = 0;
            self.text
                .char_indices()
                .find(|(_, c)| {
                    let here = units >= n;
                    units += c.len_utf16();
                    here
                })
                .map_or(self.text.len(), |c| c.0)
        };
        at(r.start)..at(r.end)
    }

    fn to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let at = |n: usize| self.text[..n].encode_utf16().count();
        at(r.start)..at(r.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.from_utf16(&r);
        actual.replace(self.to_utf16(&r));
        Some(self.text[r].to_string())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.to_utf16(&self.selection), reversed: self.reversed })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.selection = self.from_utf16(&r);
        self.reversed = false;
        cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.to_utf16(r))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.from_utf16(&r)).or(self.marked.clone()).unwrap_or(self.selection.clone());
        self.replace(r, new, cx);
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.from_utf16(&r)).or(self.marked.clone()).unwrap_or(self.selection.clone());
        let start = r.start;
        self.replace(r, new, cx);
        self.marked = (self.selection.end > start).then(|| start..self.selection.end);
    }
    fn bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let (line, _, scroll) = self.layout.as_ref()?;
        let r = self.from_utf16(&r);
        let x = |i| b.left() + line.x_for_index(self.to_shown(i)) - *scroll;
        Some(Bounds::from_corners(point(x(r.start), b.top()), point(x(r.end), b.bottom())))
    }
    fn selection_bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(r, b, w, cx).into_iter().collect()
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let i = self.index_at(p);
        Some(self.to_utf16(&(0..i)).end)
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        div()
            .id("text-input")
            .track_focus(&self.focus)
            .w_full()
            .h(px(24.))
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                if e.click_count == 2 {
                    this.selection = 0..this.text.len();
                    this.reversed = false;
                    cx.notify();
                } else {
                    this.selecting = true;
                    this.move_to(this.index_at(e.position), e.modifiers.shift, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.selecting && e.dragging() {
                    this.move_to(this.index_at(e.position), true, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let focus = me.read(cx).focus.clone();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, me.clone()), cx);
                        let this = me.read(cx);
                        let style = window.text_style();
                        let empty = this.text.is_empty();
                        let shown: SharedString = if empty { this.placeholder.clone() } else { this.shown().into() };
                        let color = if empty { white().opacity(0.45) } else { style.color };
                        let run = TextRun {
                            len: shown.len(),
                            font: style.font(),
                            color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let size_px = style.font_size.to_pixels(window.rem_size());
                        let line = window.text_system().shape_line(shown, size_px, &[run], None);
                        let x = |i: usize| if empty { px(0.) } else { line.x_for_index(this.to_shown(i)) };
                        let cursor = x(this.cursor());
                        let scroll = (cursor - bounds.size.width + px(4.)).max(px(0.));
                        let left = bounds.left() - scroll;
                        let sel = this.selection.clone();
                        let focused = focus.is_focused(window);
                        if !sel.is_empty() && focused {
                            window.paint_quad(fill(
                                Bounds::from_corners(point(left + x(sel.start), bounds.top()), point(left + x(sel.end), bounds.bottom())),
                                white().opacity(0.24),
                            ));
                        }
                        let origin = point(left, bounds.top());
                        line.paint(origin, bounds.size.height, TextAlign::Left, None, window, cx).ok();
                        if focused {
                            window.paint_quad(fill(
                                Bounds::new(point(left + cursor, bounds.top() + px(3.)), size(px(1.5), bounds.size.height - px(6.))),
                                white(),
                            ));
                        }
                        me.update(cx, |this, _| this.layout = Some((line, bounds, scroll)));
                    },
                )
                .size_full(),
            )
    }
}
