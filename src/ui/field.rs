//! A single-line text field: the username and the answer to greetd's
//! questions. Text arrives through GPUI's input handler, so xkb compose and
//! input methods work; editing keys are actions bound in `ui::bind_keys`.
//!
//! A masked field draws one small square per character instead of text.

use super::Settings;
use crate::auth::{Secret, wipe};
use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InteractiveElement,
    IntoElement, LayoutId, MouseButton, MouseDownEvent, ParentElement, Pixels, Render, ShapedLine,
    SharedString, Style, Styled, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    actions, div, fill, point, px, relative, rgb, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    lichen_field,
    [Backspace, Delete, Left, Right, Home, End, ClearLine]
);

/// The masked field's squares: side and advance, in logical pixels.
const MASK_SIDE: f32 = 6.0;
const MASK_ADVANCE: f32 = 10.0;
const CURSOR_WIDTH: f32 = 2.0;

/// The text and caret, GPUI-free. Offsets are UTF-8 bytes on grapheme
/// boundaries; the input handler's UTF-16 ranges convert at the edge.
#[derive(Default)]
pub struct Buffer {
    text: String,
    cursor: usize,
    /// Text an input method is still composing.
    marked: Option<Range<usize>>,
}

impl Buffer {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Characters as the user sees them (graphemes).
    pub fn graphemes_before(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())]
            .graphemes(true)
            .count()
    }

    pub fn set(&mut self, text: &str) {
        self.clear();
        self.text.push_str(text);
        self.cursor = self.text.len();
    }

    /// Empties the buffer, wiping what it held.
    pub fn clear(&mut self) {
        wipe(&mut self.text);
        self.cursor = 0;
        self.marked = None;
    }

    /// Moves the text out (for an answer), leaving the buffer empty.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.marked = None;
        std::mem::take(&mut self.text)
    }

    /// Replaces `range` (or the composition, or nothing at the caret) with
    /// `new`, and puts the caret after it. Newlines become spaces.
    pub fn replace(&mut self, range: Option<Range<usize>>, new: &str) -> Range<usize> {
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or(self.cursor..self.cursor);
        let range = self.clamp(range);
        let new = new.replace(['\n', '\r'], " ");
        let mut text = String::with_capacity(self.text.len() + new.len());
        text.push_str(&self.text[..range.start]);
        text.push_str(&new);
        text.push_str(&self.text[range.end..]);
        // The old copy may hold half a password.
        wipe(&mut self.text);
        self.text = text;
        self.cursor = range.start + new.len();
        self.marked = None;
        range.start..range.start + new.len()
    }

    fn clamp(&self, range: Range<usize>) -> Range<usize> {
        let fix = |offset: usize| {
            let mut offset = offset.min(self.text.len());
            while !self.text.is_char_boundary(offset) {
                offset -= 1;
            }
            offset
        };
        let (start, end) = (fix(range.start), fix(range.end));
        start.min(end)..start.max(end)
    }

    pub fn backspace(&mut self) {
        let start = self.previous_boundary(self.cursor);
        if start < self.cursor {
            self.replace(Some(start..self.cursor), "");
        }
    }

    pub fn delete(&mut self) {
        let end = self.next_boundary(self.cursor);
        if end > self.cursor {
            self.replace(Some(self.cursor..end), "");
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.previous_boundary(self.cursor);
    }

    pub fn right(&mut self) {
        self.cursor = self.next_boundary(self.cursor);
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.text.len())
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())]
            .chars()
            .map(char::len_utf16)
            .sum()
    }

    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        for (index, c) in self.text.char_indices() {
            if utf16 >= offset {
                return index;
            }
            utf16 += c.len_utf16();
        }
        self.text.len()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        wipe(&mut self.text);
    }
}

pub struct TextField {
    focus: FocusHandle,
    buffer: Buffer,
    masked: bool,
    placeholder: SharedString,
    /// Where the text was last painted, for the input method and clicks.
    last_bounds: Option<Bounds<Pixels>>,
    last_line: Option<ShapedLine>,
    /// How far the text is shifted left to keep the caret in view.
    scroll: Pixels,
}

impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            buffer: Buffer::default(),
            masked: false,
            placeholder: placeholder.into(),
            last_bounds: None,
            last_line: None,
            scroll: px(0.),
        }
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.set(text);
        cx.notify();
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        if self.masked != masked {
            self.masked = masked;
            cx.notify();
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.buffer.clear();
        self.scroll = px(0.);
        cx.notify();
    }

    /// The text as an answer for greetd; the field is left empty.
    pub fn take_secret(&mut self, cx: &mut Context<Self>) -> Secret {
        self.scroll = px(0.);
        cx.notify();
        Secret::new(self.buffer.take())
    }

    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Buffer)) {
        edit(&mut self.buffer);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Buffer::backspace);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Buffer::delete);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Buffer::left);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Buffer::right);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Buffer::home);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Buffer::end);
    }

    fn clear_line(&mut self, _: &ClearLine, _: &mut Window, cx: &mut Context<Self>) {
        self.clear(cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        // Masked text has no positions worth clicking between.
        if self.masked {
            self.buffer.end();
        } else if let (Some(bounds), Some(line)) = (self.last_bounds, &self.last_line) {
            let x = event.position.x - bounds.left() + self.scroll;
            let index = line.closest_index_for_x(x);
            self.buffer.cursor = self.buffer.clamp(index..index).start;
        }
        cx.notify();
    }

    /// The caret's x offset from the start of the text.
    fn caret_x(&self, line: Option<&ShapedLine>) -> Pixels {
        if self.masked {
            #[allow(clippy::cast_precision_loss)] // a few dozen characters
            let before = self.buffer.graphemes_before(self.buffer.cursor) as f32;
            px(before * MASK_ADVANCE)
        } else {
            line.map_or(px(0.), |line| line.x_for_index(self.buffer.cursor))
        }
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        // Input methods never get to read a hidden answer back.
        if self.masked {
            return None;
        }
        let range = self.buffer.clamp(self.buffer.range_from_utf16(&range));
        actual.replace(self.buffer.range_to_utf16(&range));
        Some(self.buffer.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let cursor = self.buffer.offset_to_utf16(self.buffer.cursor);
        Some(UTF16Selection {
            range: cursor..cursor,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer
            .marked
            .as_ref()
            .map(|range| self.buffer.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.buffer.range_from_utf16(&range));
        self.buffer.replace(range, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.buffer.range_from_utf16(&range));
        let inserted = self.buffer.replace(range, text);
        self.buffer.marked = (!inserted.is_empty()).then_some(inserted);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Candidate windows open by the caret.
        let x = bounds.left() + self.caret_x(self.last_line.as_ref()) - self.scroll;
        Some(Bounds::new(
            point(x, bounds.top()),
            size(px(CURSOR_WIDTH), bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        if self.masked {
            return None;
        }
        let local = self.last_bounds?.localize(&point)?;
        let index = self
            .last_line
            .as_ref()?
            .closest_index_for_x(local.x + self.scroll);
        Some(self.buffer.offset_to_utf16(index))
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_w_0()
            .key_context("LichenField")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::clear_line))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(FieldElement { field: cx.entity() })
    }
}

/// Paints a field's text (or squares) and caret, and registers it with the
/// platform's input handling.
struct FieldElement {
    field: Entity<TextField>,
}

struct Prepaint {
    line: Option<ShapedLine>,
    placeholder: Option<ShapedLine>,
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let field = self.field.read(cx);
        let theme = &cx.global::<Settings>().config.theme;
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let shape = |text: SharedString, colour: u32, marked: Option<&Range<usize>>| {
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: rgb(colour).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let runs = match marked {
                Some(marked) => vec![
                    TextRun {
                        len: marked.start,
                        ..run.clone()
                    },
                    TextRun {
                        len: marked.len(),
                        underline: Some(UnderlineStyle {
                            color: Some(rgb(colour).into()),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: text.len() - marked.end,
                        ..run
                    },
                ]
                .into_iter()
                .filter(|run| run.len > 0)
                .collect(),
                None => vec![run],
            };
            window
                .text_system()
                .shape_line(text, font_size, &runs, None)
        };

        let line = (!field.masked).then(|| {
            shape(
                SharedString::from(field.buffer.text().to_owned()),
                theme.text,
                field.buffer.marked.as_ref(),
            )
        });
        let placeholder = (field.buffer.is_empty() && !field.placeholder.is_empty())
            .then(|| shape(field.placeholder.clone(), theme.strong, None));
        Prepaint { line, placeholder }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );

        let theme = cx.global::<Settings>().config.theme.clone();
        let line = prepaint.line.take();
        let focused = focus.is_focused(window);
        let line_height = window.line_height();

        // Keep the caret inside the field, scrolling only as far as needed.
        let (caret, masked, count) = {
            let field = self.field.read(cx);
            let count = field.buffer.graphemes_before(field.buffer.text().len());
            (field.caret_x(line.as_ref()), field.masked, count)
        };
        let room = (bounds.size.width - px(CURSOR_WIDTH)).max(px(0.));
        let mut scroll = self.field.read(cx).scroll;
        if caret - scroll > room {
            scroll = caret - room;
        } else if caret < scroll {
            scroll = caret;
        }
        let origin = point(bounds.left() - scroll, bounds.top());

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(placeholder) = prepaint.placeholder.take()
                && (!focused || masked)
            {
                {
                    placeholder
                        .paint(
                            bounds.origin,
                            line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        )
                        .ok();
                }
            }
            if masked {
                let top = bounds.top() + (line_height - px(MASK_SIDE)) / 2.;
                for index in 0..count {
                    #[allow(clippy::cast_precision_loss)] // a few dozen characters
                    let x = origin.x + px(index as f32 * MASK_ADVANCE + 1.);
                    window.paint_quad(fill(
                        Bounds::new(point(x, top), size(px(MASK_SIDE), px(MASK_SIDE))),
                        rgb(theme.text),
                    ));
                }
            } else if let Some(line) = &line {
                line.paint(origin, line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
            if focused {
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + caret, bounds.top() + px(2.)),
                        size(px(CURSOR_WIDTH), line_height - px(4.)),
                    ),
                    rgb(theme.accent),
                ));
            }
        });

        self.field.update(cx, |field, _| {
            field.last_bounds = Some(bounds);
            field.last_line = line;
            field.scroll = scroll;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str) -> Buffer {
        let mut buffer = Buffer::default();
        buffer.set(text);
        buffer
    }

    #[test]
    fn types_at_the_caret() {
        let mut buffer = with("ac");
        buffer.left();
        buffer.replace(None, "b");
        assert_eq!(buffer.text(), "abc");
        assert_eq!(buffer.cursor, 2);
    }

    #[test]
    fn edits_whole_graphemes() {
        let mut buffer = with("ae\u{301}🙂");
        buffer.backspace();
        assert_eq!(buffer.text(), "ae\u{301}");
        buffer.backspace();
        assert_eq!(buffer.text(), "a");
        buffer.set("ae\u{301}b");
        buffer.home();
        buffer.right();
        buffer.delete();
        assert_eq!(buffer.text(), "ab");
        assert_eq!(buffer.graphemes_before(buffer.text().len()), 2);
    }

    #[test]
    fn edges_are_harmless() {
        let mut buffer = with("");
        buffer.backspace();
        buffer.delete();
        buffer.left();
        buffer.right();
        assert_eq!(buffer.text(), "");
        let mut buffer = with("ab");
        buffer.delete();
        buffer.home();
        buffer.backspace();
        assert_eq!(buffer.text(), "ab");
    }

    #[test]
    fn newlines_become_spaces() {
        let mut buffer = with("");
        buffer.replace(None, "a\nb");
        assert_eq!(buffer.text(), "a b");
    }

    #[test]
    fn composition_replaces_itself() {
        let mut buffer = with("x");
        let marked = buffer.replace(None, "´");
        buffer.marked = Some(marked);
        buffer.replace(None, "é");
        assert_eq!(buffer.text(), "xé");
        assert_eq!(buffer.marked, None);
    }

    #[test]
    fn converts_utf16_offsets() {
        let buffer = with("e🙂漢");
        assert_eq!(buffer.offset_to_utf16(buffer.text().len()), 4);
        assert_eq!(buffer.offset_from_utf16(1), 1);
        assert_eq!(buffer.offset_from_utf16(3), 5);
        assert_eq!(buffer.offset_from_utf16(99), buffer.text().len());
    }

    #[test]
    fn out_of_range_edits_are_clamped() {
        let mut buffer = with("é");
        // Inside the two-byte character, and past the end.
        buffer.replace(Some(1..9), "x");
        assert_eq!(buffer.text(), "x");
    }

    #[test]
    fn take_and_clear_empty_the_buffer() {
        let mut buffer = with("hunter2");
        assert_eq!(buffer.take(), "hunter2");
        assert!(buffer.is_empty());
        assert_eq!(buffer.cursor, 0);
        buffer.set("again");
        buffer.clear();
        assert!(buffer.is_empty());
    }
}
