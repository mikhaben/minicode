mod element;
mod glyphs;
mod text;

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    Global, Hsla, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollWheelEvent, SharedString, UTF16Selection, Window, WrappedLine, actions, point, px,
    size,
};
use minicode_theme::Theme;

pub use glyphs::{ReplacementContent, ReplacementGlyph};
pub use text::{Direction, FieldText, Selection};

actions!(
    field,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        DeleteToLineEnd,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        LineStart,
        LineEnd,
        SelectLineStart,
        SelectLineEnd,
        DocumentStart,
        DocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Newline,
        Submit,
        SubmitSecondary,
    ]
);

pub const KEY_CONTEXT: &str = "Field";

const CARET_WIDTH: f32 = 1.5;
const MASK: char = '\u{2022}';
const AUTOSCROLL_TICK_MS: u64 = 16;

pub fn bind_keys(cx: &mut App) {
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let word = if cfg!(target_os = "macos") {
        "alt"
    } else {
        "ctrl"
    };
    let context = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("home", LineStart, context),
        KeyBinding::new("end", LineEnd, context),
        KeyBinding::new("shift-home", SelectLineStart, context),
        KeyBinding::new("shift-end", SelectLineEnd, context),
        KeyBinding::new(&format!("{word}-left"), WordLeft, context),
        KeyBinding::new(&format!("{word}-right"), WordRight, context),
        KeyBinding::new(&format!("{word}-shift-left"), SelectWordLeft, context),
        KeyBinding::new(&format!("{word}-shift-right"), SelectWordRight, context),
        KeyBinding::new(&format!("{word}-backspace"), DeleteWordLeft, context),
        KeyBinding::new(&format!("{word}-delete"), DeleteWordRight, context),
        KeyBinding::new(&format!("{primary}-a"), SelectAll, context),
        KeyBinding::new(&format!("{primary}-c"), Copy, context),
        KeyBinding::new(&format!("{primary}-x"), Cut, context),
        KeyBinding::new(&format!("{primary}-v"), Paste, context),
        KeyBinding::new(&format!("{primary}-z"), Undo, context),
        KeyBinding::new(&format!("{primary}-shift-z"), Redo, context),
        KeyBinding::new("enter", Submit, context),
        KeyBinding::new("shift-enter", Newline, context),
        KeyBinding::new(&format!("{primary}-enter"), SubmitSecondary, context),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("cmd-left", LineStart, context),
            KeyBinding::new("cmd-right", LineEnd, context),
            KeyBinding::new("cmd-shift-left", SelectLineStart, context),
            KeyBinding::new("cmd-shift-right", SelectLineEnd, context),
            KeyBinding::new("cmd-up", DocumentStart, context),
            KeyBinding::new("cmd-down", DocumentEnd, context),
            KeyBinding::new("cmd-shift-up", SelectDocumentStart, context),
            KeyBinding::new("cmd-shift-down", SelectDocumentEnd, context),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, context),
            KeyBinding::new("cmd-delete", DeleteToLineEnd, context),
            KeyBinding::new("ctrl-a", LineStart, context),
            KeyBinding::new("ctrl-e", LineEnd, context),
            KeyBinding::new("ctrl-k", DeleteToLineEnd, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-y", Redo, context),
            KeyBinding::new("ctrl-home", DocumentStart, context),
            KeyBinding::new("ctrl-end", DocumentEnd, context),
            KeyBinding::new("ctrl-shift-home", SelectDocumentStart, context),
            KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, context),
        ]);
    }
    cx.bind_keys(bindings);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldColors {
    pub placeholder: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
}

impl Global for FieldColors {}

impl FieldColors {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            placeholder: theme.text_faint,
            selection: theme.accent.opacity(0.3),
            caret: theme.accent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    SingleLine,
    MultiLine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    Changed,
    Submit,
    SubmitSecondary,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Highlight {
    pub range: Range<usize>,
    pub color: Hsla,
}

pub struct Field {
    text: FieldText,
    highlights: Vec<Highlight>,
    glyphs: Vec<ReplacementGlyph>,
    kind: FieldKind,
    masked: bool,
    disabled: bool,
    focus: FocusHandle,
    placeholder: SharedString,
    unfocused_placeholder: Option<SharedString>,
    label: SharedString,
    locator_id: Option<SharedString>,
    combobox: Option<bool>,
    search: bool,
    min_height: Option<Pixels>,
    max_height: Option<Pixels>,
    layout: Layout,
    manual_scroll: bool,
    goal_x: Option<Pixels>,
    selecting: bool,
    drag_position: Option<Point<Pixels>>,
    autoscroll: Option<gpui::Task<()>>,
}

#[derive(Default)]
struct Layout {
    lines: Vec<WrappedLine>,
    line_height: Pixels,
    bounds: Option<Bounds<Pixels>>,
    scroll: Point<Pixels>,
}

impl EventEmitter<FieldEvent> for Field {}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Field {
    pub fn new(kind: FieldKind, cx: &mut Context<Self>) -> Self {
        Self {
            text: FieldText::default(),
            highlights: Vec::new(),
            glyphs: Vec::new(),
            kind,
            masked: false,
            disabled: false,
            focus: cx.focus_handle().tab_stop(true),
            placeholder: SharedString::default(),
            unfocused_placeholder: None,
            label: SharedString::default(),
            locator_id: None,
            combobox: None,
            search: false,
            min_height: None,
            max_height: None,
            layout: Layout::default(),
            manual_scroll: false,
            goal_x: None,
            selecting: false,
            drag_position: None,
            autoscroll: None,
        }
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = text.into();
        cx.notify();
    }

    pub fn set_unfocused_placeholder(
        &mut self,
        text: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.unfocused_placeholder != text {
            self.unfocused_placeholder = text;
            cx.notify();
        }
    }

    pub fn displayed_placeholder(&self, window: &Window) -> &str {
        if !self.disabled
            && !self.focus.is_focused(window)
            && let Some(unfocused) = &self.unfocused_placeholder
        {
            return unfocused;
        }
        &self.placeholder
    }

    pub(super) fn displayed_placeholder_shared(&self, window: &Window) -> SharedString {
        if !self.disabled
            && !self.focus.is_focused(window)
            && let Some(unfocused) = &self.unfocused_placeholder
        {
            return unfocused.clone();
        }
        self.placeholder.clone()
    }

    pub fn set_search(&mut self) {
        self.search = true;
    }

    pub fn set_combobox(&mut self, expanded: bool, cx: &mut Context<Self>) {
        if self.combobox != Some(expanded) {
            self.combobox = Some(expanded);
            cx.notify();
        }
    }

    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.focus = self.focus.clone().tab_stop(!disabled);
            self.selecting = false;
            cx.notify();
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    fn display_offset(&self, utf16: usize) -> usize {
        if self.masked {
            self.text.chars_before(utf16) * MASK.len_utf8()
        } else {
            self.text.byte_offset(utf16)
        }
    }

    fn utf16_from_display(&self, byte: usize) -> usize {
        if self.masked {
            self.text.utf16_of_char(byte / MASK.len_utf8())
        } else {
            self.text.utf16_offset(byte)
        }
    }

    fn display_text(&self) -> SharedString {
        if self.masked {
            SharedString::from(MASK.to_string().repeat(self.text.text().chars().count()))
        } else {
            SharedString::from(self.text.text().to_owned())
        }
    }

    pub fn set_label(&mut self, text: impl Into<SharedString>) {
        self.label = text.into();
    }

    pub fn set_locator_id(&mut self, id: impl Into<SharedString>) {
        self.locator_id = Some(id.into());
    }

    pub fn set_height_range(&mut self, min: Pixels, max: Pixels, cx: &mut Context<Self>) {
        self.min_height = Some(min);
        self.max_height = Some(max.max(min));
        cx.notify();
    }

    pub fn text(&self) -> &str {
        self.text.text()
    }

    pub fn selection(&self) -> &Selection {
        self.text.selection()
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.text.marked_range()
    }

    pub fn text_bounds(&self) -> Option<Bounds<Pixels>> {
        self.layout.bounds
    }

    pub fn is_composing(&self) -> bool {
        self.text.is_composing()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text.set_text(self.normalized(&text.into()));
        self.manual_scroll = false;
        cx.notify();
    }

    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text.paste(&self.normalized(text));
        self.changed(cx);
    }

    pub fn take(&mut self, cx: &mut Context<Self>) -> String {
        self.manual_scroll = false;
        self.layout.scroll = Point::default();
        cx.notify();
        self.text.take()
    }

    pub fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.select(
            Selection {
                range,
                direction: Direction::Forward,
            },
            cx,
        );
    }

    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.text.set_selection(selection);
        self.edited_view(cx);
    }

    pub fn highlights(&self) -> &[Highlight] {
        &self.highlights
    }

    pub fn set_highlights(&mut self, highlights: Vec<Highlight>, cx: &mut Context<Self>) {
        if self.highlights != highlights {
            self.highlights = highlights;
            cx.notify();
        }
    }

    fn normalized(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        match self.kind {
            FieldKind::SingleLine => text.replace('\n', " "),
            FieldKind::MultiLine => text,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.manual_scroll = false;
        self.goal_x = None;
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn edited_view(&mut self, cx: &mut Context<Self>) {
        self.manual_scroll = false;
        self.goal_x = None;
        cx.notify();
    }

    fn head(&self) -> usize {
        self.text.selection().head()
    }

    fn move_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.text.move_to(at);
        self.edited_view(cx);
    }

    fn select_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.text.select_to(at);
        self.edited_view(cx);
    }

    fn delete_selection_or(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.text.selection().range.is_empty() {
            self.text.select_to(to);
        }
        self.text.delete_backward();
        self.changed(cx);
    }

    fn position(&self, byte: usize) -> Point<Pixels> {
        element::caret_in(&self.layout.lines, byte, self.layout.line_height)
    }

    fn index(&self, position: Point<Pixels>) -> usize {
        if self.text.text().is_empty() {
            return 0;
        }
        let line_height = self.layout.line_height;
        let mut base = 0;
        let mut y = position.y.max(px(0.));
        for line in &self.layout.lines {
            let height = line.size(line_height).height;
            if y < height {
                let at = element::index_in_line(line, point(position.x, y), line_height);
                return self.utf16_from_display(base + at);
            }
            y -= height;
            base += line.len() + 1;
        }
        self.text.len_utf16()
    }

    fn caret_position(&self, at: usize) -> Point<Pixels> {
        self.position(self.display_offset(at))
    }

    fn window_index(&self, position: Point<Pixels>) -> usize {
        self.layout.bounds.map_or(0, |bounds| {
            self.index(position - bounds.origin + self.layout.scroll)
        })
    }

    fn visual_line_edge(&self, end: bool) -> usize {
        if self.kind == FieldKind::SingleLine || self.layout.lines.is_empty() {
            return if end { self.text.len_utf16() } else { 0 };
        }
        let caret = self.caret_position(self.head());
        let x = if end { px(f32::MAX) } else { px(0.) };
        self.index(point(x, caret.y + self.layout.line_height * 0.5))
    }

    fn vertical(&self, down: bool) -> (usize, Option<Pixels>) {
        let caret = self.caret_position(self.head());
        let x = self.goal_x.unwrap_or(caret.x);
        let line_height = self.layout.line_height;
        let y = if down {
            caret.y + line_height * 1.5
        } else {
            caret.y - line_height * 0.5
        };
        if y < px(0.) {
            (0, None)
        } else if y >= self.content_height() {
            (self.text.len_utf16(), None)
        } else {
            (self.index(point(x, y)), Some(x))
        }
    }

    fn move_vertically(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let (at, goal) = self.vertical(down);
        if extend {
            self.select_to(at, cx);
        } else {
            self.move_to(at, cx);
        }
        self.goal_x = goal;
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.text.delete_backward();
        self.changed(cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.text.delete_forward();
        self.changed(cx);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_selection_or(self.text.previous_word_start(self.head()), cx);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_selection_or(self.text.next_word_end(self.head()), cx);
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_selection_or(self.visual_line_edge(false), cx);
    }

    fn delete_to_line_end(&mut self, _: &DeleteToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_selection_or(self.visual_line_edge(true), cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let selection = self.text.selection().range.clone();
        let at = if selection.is_empty() {
            self.text.previous_grapheme(selection.start)
        } else {
            selection.start
        };
        self.move_to(at, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let selection = self.text.selection().range.clone();
        let at = if selection.is_empty() {
            self.text.next_grapheme(selection.end)
        } else {
            selection.end
        };
        self.move_to(at, cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.kind == FieldKind::SingleLine {
            cx.propagate();
            return;
        }
        self.move_vertically(false, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.kind == FieldKind::SingleLine {
            cx.propagate();
            return;
        }
        self.move_vertically(true, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.previous_grapheme(self.head()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.next_grapheme(self.head()), cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(false, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(true, true, cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.previous_word_start(self.head()), cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.next_word_end(self.head()), cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.previous_word_start(self.head()), cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.next_word_end(self.head()), cx);
    }

    fn line_start(&mut self, _: &LineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.visual_line_edge(false), cx);
    }

    fn line_end(&mut self, _: &LineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.visual_line_edge(true), cx);
    }

    fn select_line_start(&mut self, _: &SelectLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.visual_line_edge(false), cx);
    }

    fn select_line_end(&mut self, _: &SelectLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.visual_line_edge(true), cx);
    }

    fn document_start(&mut self, _: &DocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn document_end(&mut self, _: &DocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len_utf16(), cx);
    }

    fn select_document_start(
        &mut self,
        _: &SelectDocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(0, cx);
    }

    fn select_document_end(
        &mut self,
        _: &SelectDocumentEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(self.text.len_utf16(), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.text.select_all();
        self.edited_view(cx);
    }

    fn selected_text(&self) -> Option<String> {
        if self.masked {
            return None;
        }
        let range = self.text.selection().range.clone();
        (!range.is_empty()).then(|| self.text.text_for_range(range).0)
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.text.delete_backward();
            self.changed(cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.text.paste(&self.normalized(&text));
            self.changed(cx);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.text.undo() {
            self.changed(cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.text.redo() {
            self.changed(cx);
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            FieldKind::SingleLine => cx.propagate(),
            FieldKind::MultiLine => {
                self.text.replace_text_in_range(None, "\n");
                self.changed(cx);
            }
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        if !self.text.is_composing() {
            cx.emit(FieldEvent::Submit);
        }
    }

    fn submit_secondary(&mut self, _: &SubmitSecondary, _: &mut Window, cx: &mut Context<Self>) {
        if !self.text.is_composing() {
            cx.emit(FieldEvent::SubmitSecondary);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.selecting = true;
        self.drag_position = Some(event.position);
        let at = self.window_index(event.position);
        if event.modifiers.shift {
            self.select_to(at, cx);
        } else if event.click_count >= 3 {
            let line = self.text.line_at(at);
            self.text.move_to(line.start);
            self.select_to(line.end, cx);
        } else if event.click_count == 2 {
            let word = self.text.word_at(at);
            self.text.move_to(word.start);
            self.select_to(word.end, cx);
        } else {
            self.move_to(at, cx);
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.end_drag();
    }

    fn end_drag(&mut self) {
        self.selecting = false;
        self.drag_position = None;
        self.autoscroll = None;
    }

    fn drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_drag();
            return;
        }
        self.drag_position = Some(event.position);
        self.drag_select(cx);
        if self.autoscroll.is_none() && self.drag_overshoot() != px(0.) {
            self.autoscroll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(AUTOSCROLL_TICK_MS))
                        .await;
                    let stepped = this
                        .update(cx, |field, cx| field.autoscroll_step(cx))
                        .unwrap_or(false);
                    if !stepped {
                        break;
                    }
                }
            }));
        }
    }

    fn drag_select(&mut self, cx: &mut Context<Self>) {
        let (Some(position), Some(bounds)) = (self.drag_position, self.layout.bounds) else {
            return;
        };
        let y = position.y.clamp(bounds.top(), bounds.bottom() - px(1.));
        let at = self.window_index(point(position.x, y));
        self.goal_x = None;
        self.text.select_to(at);
        cx.notify();
    }

    fn drag_overshoot(&self) -> Pixels {
        match (self.kind, self.drag_position, self.layout.bounds) {
            (FieldKind::MultiLine, Some(position), Some(bounds)) if position.y < bounds.top() => {
                position.y - bounds.top()
            }
            (FieldKind::MultiLine, Some(position), Some(bounds))
                if position.y > bounds.bottom() =>
            {
                position.y - bounds.bottom()
            }
            _ => px(0.),
        }
    }

    fn content_height(&self) -> Pixels {
        let line_height = self.layout.line_height;
        self.layout
            .lines
            .iter()
            .map(|line| line.size(line_height).height)
            .fold(px(0.), |total, height| total + height)
    }

    fn max_scroll(&self) -> Pixels {
        let viewport = self
            .layout
            .bounds
            .map_or(px(0.), |bounds| bounds.size.height);
        (self.content_height() - viewport).max(px(0.))
    }

    fn autoscroll_step(&mut self, cx: &mut Context<Self>) -> bool {
        let overshoot = self.drag_overshoot();
        let max = self.max_scroll();
        if !self.selecting || overshoot == px(0.) || max <= px(0.) {
            self.autoscroll = None;
            return false;
        }
        let limit = self.layout.line_height * 3.;
        let step = (overshoot / 4.).clamp(-limit, limit);
        self.layout.scroll.y = (self.layout.scroll.y + step).clamp(px(0.), max);
        self.manual_scroll = true;
        self.drag_select(cx);
        true
    }

    fn scroll_wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.kind == FieldKind::SingleLine {
            return;
        }
        let max = self.max_scroll();
        let delta = event.delta.pixel_delta(self.layout.line_height).y;
        let next = (self.layout.scroll.y - delta).clamp(px(0.), max);
        if next == self.layout.scroll.y {
            return;
        }
        self.layout.scroll.y = next;
        self.manual_scroll = true;
        cx.stop_propagation();
        cx.notify();
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, range) = self.text.text_for_range(range);
        *adjusted = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.text.selection();
        Some(UTF16Selection {
            range: selection.range.clone(),
            reversed: selection.direction == Direction::Backward,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.text.marked_range()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.text.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text
            .replace_text_in_range(range, &self.normalized(text));
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text
            .replace_and_mark_text_in_range(range, &self.normalized(text), selected);
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.layout.bounds?;
        let origin = bounds.origin + self.caret_position(range.start) - self.layout.scroll;
        Some(Bounds::new(
            origin,
            size(px(CARET_WIDTH), self.layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.window_index(position))
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text.set_selection(Selection {
            range,
            direction: Direction::None,
        });
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.len_utf16())
    }
}

#[cfg(test)]
mod tests;
