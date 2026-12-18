use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontStyle, FontWeight,
    GlobalElementId, Hsla, InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Role, ScrollDelta,
    ScrollWheelEvent, ShapedLine, SharedString, Size, StrikethroughStyle, Style, Styled, TextAlign,
    TextRun, UTF16Selection, UnderlineStyle, Window, div, point, prelude::*, px, size,
};
use minicode_theme::{TerminalColors, Theme, terminal_indexed, terminal_rgb};
use minicode_ui::motion::{self, Rate};

use crate::emulator::{
    CellColor, CellSnapshot, CursorShape, Emulator, QueryColors, Snapshot, TermEvent,
};
use crate::keys::{self, IS_MAC, Pointer, Wheel};
use crate::selection::{Geometry, selection_kind};
use minicode_ui::a11y::Named;
use minicode_ui::field;
use minicode_ui::font::installed_terminal_font;

pub const FONT_SIZE: f32 = 13.;
pub const SHELL_PADDING_X: f32 = 10.;
pub const SHELL_PADDING_Y: f32 = 8.;
pub const SHELL_SCROLLBAR_GUTTER: f32 = 14.;
pub const TUI_SCROLLBAR_GUTTER: f32 = 1.;
pub const CURSOR_BAR_WIDTH: f32 = 1.;
pub const CURSOR_BLINK: Duration = Duration::from_millis(1_200);
pub const DIM_OPACITY: f32 = 0.5;

#[derive(Clone, Debug, PartialEq)]
pub struct TerminalLook {
    pub colors: TerminalColors,
    pub background: Hsla,
    pub font: Font,
    pub font_size: Pixels,
}

impl TerminalLook {
    pub fn minicode(theme: &Theme, cx: &App) -> Self {
        Self {
            colors: theme.terminal(),
            background: theme.bg,
            font: installed_terminal_font(cx),
            font_size: px(FONT_SIZE),
        }
    }

    fn query(&self) -> QueryColors {
        let bytes = |rgb: minicode_theme::Rgb| [rgb.r, rgb.g, rgb.b];
        QueryColors {
            foreground: bytes(self.colors.query_foreground),
            background: bytes(self.colors.query_background),
            cursor: bytes(self.colors.query_cursor),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalViewEvent {
    Input(Vec<u8>),
    Reply(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Title(Option<String>),
    Cwd(String),
    Bell,
}

pub struct TerminalView {
    emulator: Emulator,
    look: TerminalLook,
    focus: FocusHandle,
    geometry: Rc<Cell<Option<Geometry>>>,
    reported: Option<(u16, u16)>,
    marked: Option<String>,
    selecting: bool,
    reporting: Option<(MouseButton, (usize, usize))>,
    hovered_cell: Option<(usize, usize)>,
    scroll_remainder: f32,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(look: TerminalLook, cx: &mut Context<Self>) -> Self {
        let mut emulator = Emulator::new(80, 24);
        emulator.set_query_colors(look.query());
        Self {
            emulator,
            look,
            focus: cx.focus_handle().tab_stop(true),
            geometry: Rc::default(),
            reported: None,
            marked: None,
            selecting: false,
            reporting: None,
            hovered_cell: None,
            scroll_remainder: 0.,
        }
    }

    pub fn emulator(&self) -> &Emulator {
        &self.emulator
    }

    pub fn set_look(&mut self, look: TerminalLook, cx: &mut Context<Self>) {
        self.emulator.set_query_colors(look.query());
        self.look = look;
        cx.notify();
    }

    pub fn feed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let events = self.emulator.feed(bytes);
        self.emit_all(events, cx);
    }

    pub fn feed_replayed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let mut events = self.emulator.feed(bytes);
        events.retain(|event| !matches!(event, TermEvent::Cwd(_)));
        self.emit_all(events, cx);
    }

    fn emit_all(&mut self, events: Vec<TermEvent>, cx: &mut Context<Self>) {
        for event in events {
            cx.emit(match event {
                TermEvent::Title(title) => TerminalViewEvent::Title(title),
                TermEvent::Cwd(cwd) => TerminalViewEvent::Cwd(cwd),
                TermEvent::Bell => TerminalViewEvent::Bell,
                TermEvent::Write(bytes) => TerminalViewEvent::Input(bytes),
                TermEvent::Reply(bytes) => TerminalViewEvent::Reply(bytes),
            });
        }
        cx.notify();
    }

    pub fn replay(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.emulator.reset();
        self.feed(bytes, cx);
    }

    pub fn note(&mut self, text: &str, cx: &mut Context<Self>) {
        self.emulator.note(text);
        cx.notify();
    }

    pub fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.selecting = false;
        self.emulator.scroll_to_bottom();
        self.emulator.clear_selection();
        cx.emit(TerminalViewEvent::Input(bytes));
        cx.notify();
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.emulator.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = keys::paste_bytes(text, self.emulator.mode());
        self.input(bytes, cx);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.emulator.select_all();
        cx.notify();
    }

    fn fit(&mut self, cols: usize, rows: usize, cx: &mut Context<Self>) {
        let size = (
            u16::try_from(cols).unwrap_or(u16::MAX),
            u16::try_from(rows).unwrap_or(u16::MAX),
        );
        if self.reported == Some(size) {
            return;
        }
        self.reported = Some(size);
        self.emulator.resize(size.0, size.1);
        cx.emit(TerminalViewEvent::Resize {
            cols: size.0,
            rows: size.1,
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        let keystroke = &event.keystroke;
        let m = &keystroke.modifiers;
        let command = if IS_MAC { m.platform } else { m.control };
        if (m.platform || m.control) && !m.alt && keystroke.key == "c" {
            if self.emulator.has_selection() {
                cx.stop_propagation();
                self.copy(cx);
                return;
            }
            if m.platform && !m.control {
                return;
            }
        }
        if (m.platform || m.control) && !m.alt && keystroke.key == "v" {
            if command {
                cx.stop_propagation();
                self.paste(cx);
            }
            return;
        }
        if keys::is_clear_shortcut(keystroke) {
            cx.stop_propagation();
            self.emulator.clear();
            cx.notify();
            return;
        }
        if keys::is_text_input(keystroke) {
            return;
        }
        if let Some(bytes) = keys::bytes_for(keystroke, self.emulator.mode()) {
            cx.stop_propagation();
            self.input(bytes, cx);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(geometry) = self.geometry.get() else {
            return;
        };
        let hit = geometry.hit(event.position);
        let mode = self.emulator.mode();
        if keys::reports_pointer(mode, &event.modifiers) {
            let pointer = Pointer::Press(event.button);
            if let Some(report) =
                keys::mouse_report(pointer, hit.row, hit.col, &event.modifiers, mode)
            {
                self.emulator.clear_selection();
                self.reporting = Some((event.button, (hit.row, hit.col)));
                cx.emit(TerminalViewEvent::Input(report));
                cx.notify();
            }
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let at = self.emulator.grid_point(hit.row, hit.col);
        if event.modifiers.shift && self.emulator.has_selection_anchor() {
            self.emulator.update_selection(at, hit.side);
        } else {
            self.emulator
                .start_selection(selection_kind(event.click_count), at, hit.side);
        }
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.report_motion(event, cx) || !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let Some(geometry) = self.geometry.get() else {
            return;
        };
        let hit = geometry.hit(event.position);
        let at = self.emulator.grid_point(hit.row, hit.col);
        self.emulator.update_selection(at, hit.side);
        cx.notify();
    }

    fn report_motion(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(geometry) = self.geometry.get() else {
            return false;
        };
        let hit = geometry.hit(event.position);
        let cell = (hit.row, hit.col);
        let mode = self.emulator.mode();
        let pointer = match self.reporting {
            Some((held, last)) => {
                if last == cell {
                    return true;
                }
                self.reporting = Some((held, cell));
                Pointer::Drag(held)
            }
            None if !self.selecting
                && event.pressed_button.is_none()
                && geometry.contains(event.position)
                && keys::reports_pointer(mode, &event.modifiers) =>
            {
                if self.hovered_cell.replace(cell) == Some(cell) {
                    return true;
                }
                Pointer::Move
            }
            None => return false,
        };
        if let Some(report) = keys::mouse_report(pointer, hit.row, hit.col, &event.modifiers, mode)
        {
            cx.emit(TerminalViewEvent::Input(report));
        }
        true
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some((held, _)) = self.reporting.filter(|(held, _)| *held == event.button) {
            self.reporting = None;
            let hit = self
                .geometry
                .get()
                .map(|geometry| geometry.hit(event.position));
            let report = hit.and_then(|hit| {
                keys::mouse_report(
                    Pointer::Release(held),
                    hit.row,
                    hit.col,
                    &event.modifiers,
                    self.emulator.mode(),
                )
            });
            if let Some(report) = report {
                cx.emit(TerminalViewEvent::Input(report));
            }
            return;
        }
        if event.button == MouseButton::Left {
            self.selecting = false;
        }
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(geometry) = self.geometry.get() else {
            return;
        };
        let line = geometry.cell.height.as_f32().max(1.);
        let delta = match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => pixels.y.as_f32() / line,
        } + self.scroll_remainder;
        let lines = delta.trunc() as i32;
        self.scroll_remainder = delta.fract();
        let hit = geometry.hit(event.position);
        match keys::wheel(lines, hit.row, hit.col, self.emulator.mode()) {
            Wheel::Report(bytes) => cx.emit(TerminalViewEvent::Input(bytes)),
            Wheel::Scrollback(lines) => {
                self.emulator.scroll(lines);
                cx.notify();
            }
            Wheel::Ignored => {}
        }
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        *adjusted = Some(0..0);
        Some(String::new())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self
            .marked
            .as_ref()
            .map_or(0, |marked| marked.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|marked| 0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.input(text.as_bytes().to_vec(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let geometry = self.geometry.get()?;
        let cursor = self.emulator.snapshot().cursor?;
        Some(Bounds::new(
            point(
                geometry.origin.x + geometry.cell.width * cursor.col as f32,
                geometry.origin.y + geometry.cell.height * cursor.row as f32,
            ),
            geometry.cell,
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        div()
            .id("terminal")
            .named(Role::MultilineTextInput, "Terminal input")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .cursor(gpui::CursorStyle::IBeam)
            .on_key_down(cx.listener(|this, event, _, cx| this.key_down(event, cx)))
            .on_action(cx.listener(|this, _: &field::Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &field::Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &field::SelectAll, _, cx| this.select_all(cx)))
            .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.mouse_down(event, window, cx);
            }))
            .on_scroll_wheel(cx.listener(|this, event, _, cx| this.scroll(event, cx)))
            .child(Grid {
                view: cx.entity(),
                focused,
            })
    }
}

struct Grid {
    view: Entity<TerminalView>,
    focused: bool,
}

impl IntoElement for Grid {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

#[derive(Clone, PartialEq)]
struct Pen {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

struct Painted {
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    cursor: Option<(Bounds<Pixels>, Hsla, bool)>,
    marked: Option<(Point<Pixels>, ShapedLine)>,
    line_height: Pixels,
}

pub fn resolve(color: CellColor, colors: &TerminalColors) -> Option<Hsla> {
    match color {
        CellColor::Foreground => Some(colors.foreground),
        CellColor::Background => None,
        CellColor::Indexed(index) => Some(terminal_rgb(terminal_indexed(index))),
        CellColor::Rgb(r, g, b) => Some(terminal_rgb(minicode_theme::Rgb { r, g, b })),
    }
}

fn bright(cell: &CellSnapshot) -> CellColor {
    match cell.fg {
        CellColor::Indexed(index) if cell.bold && index < 8 => CellColor::Indexed(index + 8),
        other => other,
    }
}

fn cell_rect(geometry: &Geometry, row: usize, start: usize, end: usize) -> Bounds<Pixels> {
    Bounds::new(
        point(
            geometry.origin.x + geometry.cell.width * start as f32,
            geometry.origin.y + geometry.cell.height * row as f32,
        ),
        size(
            geometry.cell.width * (end - start) as f32,
            geometry.cell.height,
        ),
    )
}

pub fn fit(bounds: Bounds<Pixels>, natural: Size<Pixels>, alt_screen: bool) -> Geometry {
    let (pad_x, pad_y, gutter) = if alt_screen {
        (0., 0., TUI_SCROLLBAR_GUTTER)
    } else {
        (SHELL_PADDING_X, SHELL_PADDING_Y, SHELL_SCROLLBAR_GUTTER)
    };
    let width = (bounds.size.width - px(pad_x * 2. + gutter)).max(px(0.));
    let height = (bounds.size.height - px(pad_y * 2.)).max(px(0.));
    let round = |value: f32| {
        if alt_screen {
            value.ceil()
        } else {
            value.floor()
        }
    };
    let cols = (round(width / natural.width) as usize).max(2);
    let rows = (round(height / natural.height) as usize).max(1);
    let cell = if alt_screen {
        size(
            (width / cols as f32).max(natural.width),
            (height / rows as f32).max(natural.height),
        )
    } else {
        natural
    };
    Geometry {
        origin: point(bounds.left() + px(pad_x), bounds.top() + px(pad_y)),
        cell,
        cols,
        rows,
    }
}

impl Element for Grid {
    type RequestLayoutState = ();
    type PrepaintState = Painted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = gpui::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Painted {
        let look = self.view.read(cx).look.clone();
        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&look.font);
        let font_size = look.font_size;
        let natural = size(
            text_system
                .advance(font_id, font_size, 'm')
                .map_or(px(7.8), |advance| advance.width),
            (text_system.ascent(font_id, font_size)
                + text_system.descent(font_id, font_size).abs())
            .ceil()
            .max(px(14.)),
        );
        let alt_screen = self.view.read(cx).emulator.alt_screen();
        let geometry = fit(bounds, natural, alt_screen);
        let snapshot: Snapshot = self.view.update(cx, |view, cx| {
            view.fit(geometry.cols, geometry.rows, cx);
            view.geometry.set(Some(geometry));
            view.emulator.snapshot()
        });
        let marked = self.view.read(cx).marked.clone();
        let colors = look.colors;
        let selection = if self.focused {
            colors.selection
        } else {
            colors.selection_inactive
        };
        let stretched = geometry.cell.width != natural.width;
        let mut painted = Painted {
            lines: Vec::new(),
            rects: Vec::new(),
            cursor: None,
            marked: None,
            line_height: geometry.cell.height,
        };
        for (row, cells) in snapshot.lines.iter().enumerate() {
            let y = geometry.origin.y + geometry.cell.height * row as f32;
            let mut span: Option<(usize, usize, Hsla)> = None;
            let mut runs: Vec<(usize, String, Pen, bool)> = Vec::new();
            for (col, cell) in cells.iter().enumerate() {
                if cell.wide_spacer {
                    continue;
                }
                let mut fg = resolve(bright(cell), &colors).unwrap_or(colors.foreground);
                let mut bg = resolve(cell.bg, &colors);
                if cell.inverse {
                    let back = bg.unwrap_or(look.background);
                    bg = Some(fg);
                    fg = back;
                }
                if cell.dim {
                    fg.a *= DIM_OPACITY;
                }
                if cell.selected {
                    bg = Some(selection);
                }
                let width = if cell.wide { 2 } else { 1 };
                match (span, bg) {
                    (Some((start, end, fill)), Some(bg)) if end == col && fill == bg => {
                        span = Some((start, end + width, fill));
                    }
                    (_, bg) => {
                        if let Some((start, end, fill)) = span.take() {
                            painted
                                .rects
                                .push((cell_rect(&geometry, row, start, end), fill));
                        }
                        span = bg.map(|bg| (col, col + width, bg));
                    }
                }
                let ch = if cell.hidden || cell.ch == '\0' {
                    ' '
                } else {
                    cell.ch
                };
                let pen = Pen {
                    fg,
                    bold: cell.bold,
                    italic: cell.italic,
                    underline: cell.underline,
                    strike: cell.strike,
                };
                match runs.last_mut() {
                    Some((start, text, last, false))
                        if !stretched
                            && !cell.wide
                            && *last == pen
                            && *start + text.chars().count() == col =>
                    {
                        text.push(ch);
                    }
                    _ => runs.push((col, ch.to_string(), pen, cell.wide)),
                }
            }
            if let Some((start, end, fill)) = span {
                painted
                    .rects
                    .push((cell_rect(&geometry, row, start, end), fill));
            }
            for (col, text, pen, wide) in runs {
                if text.trim().is_empty() {
                    continue;
                }
                let mut run_font = look.font.clone();
                if pen.bold {
                    run_font.weight = FontWeight::BOLD;
                }
                if pen.italic {
                    run_font.style = FontStyle::Italic;
                }
                let run = TextRun {
                    len: text.len(),
                    font: run_font,
                    color: pen.fg,
                    background_color: None,
                    underline: pen.underline.then_some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(pen.fg),
                        wavy: false,
                    }),
                    strikethrough: pen.strike.then_some(StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(pen.fg),
                    }),
                };
                let width = geometry.cell.width * if wide { 2. } else { 1. };
                let shaped = text_system.shape_line(
                    SharedString::from(text),
                    font_size,
                    &[run],
                    Some(width),
                );
                painted.lines.push((
                    point(geometry.origin.x + geometry.cell.width * col as f32, y),
                    shaped,
                ));
            }
        }
        if let Some(cursor) = snapshot.cursor {
            let x = geometry.origin.x + geometry.cell.width * cursor.col as f32;
            let y = geometry.origin.y + geometry.cell.height * cursor.row as f32;
            let blinking = self.focused && cursor.blinking;
            let shown = !blinking
                || match motion::pose(CURSOR_BLINK, Rate::Low, window, cx) {
                    motion::Pose::Moving(phase) => phase < 0.5,
                    motion::Pose::Still(_) => true,
                };
            if let Some(text) = marked {
                let run = TextRun {
                    len: text.len(),
                    font: look.font.clone(),
                    color: colors.foreground,
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(colors.foreground),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let shaped =
                    text_system.shape_line(SharedString::from(text), font_size, &[run], None);
                painted.marked = Some((point(x, y), shaped));
            } else if shown {
                let cell = geometry.cell;
                let (rect, hollow) = match (cursor.shape, self.focused) {
                    (_, false) | (CursorShape::HollowBlock, _) => {
                        (Bounds::new(point(x, y), cell), true)
                    }
                    (CursorShape::Beam, true) => (
                        Bounds::new(point(x, y), size(px(CURSOR_BAR_WIDTH), cell.height)),
                        false,
                    ),
                    (CursorShape::Underline, true) => (
                        Bounds::new(
                            point(x, y + cell.height - px(CURSOR_BAR_WIDTH)),
                            size(cell.width, px(CURSOR_BAR_WIDTH)),
                        ),
                        false,
                    ),
                    (CursorShape::Block, true) => (Bounds::new(point(x, y), cell), false),
                };
                painted.cursor = Some((rect, colors.cursor, hollow));
            }
        }
        painted
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        painted: &mut Painted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        let view = self.view.downgrade();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == gpui::DispatchPhase::Capture {
                let _ = view.update(cx, |view, cx| view.mouse_move(event, cx));
            }
        });
        let view = self.view.downgrade();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == gpui::DispatchPhase::Capture {
                let _ = view.update(cx, |view, cx| view.mouse_up(event, cx));
            }
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (rect, fill) in &painted.rects {
                window.paint_quad(gpui::fill(*rect, *fill));
            }
            for (origin, line) in &painted.lines {
                let _ = line.paint(
                    *origin,
                    painted.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if let Some((rect, fill, hollow)) = painted.cursor {
                if hollow {
                    window.paint_quad(gpui::outline(rect, fill, gpui::BorderStyle::Solid));
                } else {
                    window.paint_quad(gpui::fill(rect, fill));
                }
            }
            if let Some((origin, line)) = &painted.marked {
                let _ = line.paint(
                    *origin,
                    painted.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        });
    }
}
