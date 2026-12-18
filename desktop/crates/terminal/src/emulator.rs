use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color as AnsiColor, CursorShape as AnsiCursorShape, CursorStyle as AnsiCursorStyle, NamedColor,
    Processor, Rgb as AnsiRgb,
};

pub use alacritty_terminal::index::{Point as GridPoint, Side};

use crate::osc::{OscColor, osc_color_reply, scan_osc_cwd};

pub const SCROLLBACK_LINES: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridSize {
    cols: usize,
    rows: usize,
}

impl GridSize {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: usize::from(cols.max(2)),
            rows: usize::from(rows.max(1)),
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellColor {
    Foreground,
    Background,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

fn map_color(color: AnsiColor) -> CellColor {
    match color {
        AnsiColor::Spec(AnsiRgb { r, g, b }) => CellColor::Rgb(r, g, b),
        AnsiColor::Indexed(index) => CellColor::Indexed(index),
        AnsiColor::Named(named) => {
            let index = named as usize;
            if let Ok(index) = u8::try_from(index)
                && index < 16
            {
                return CellColor::Indexed(index);
            }
            match named {
                NamedColor::Background => CellColor::Background,
                NamedColor::DimBlack
                | NamedColor::DimRed
                | NamedColor::DimGreen
                | NamedColor::DimYellow
                | NamedColor::DimBlue
                | NamedColor::DimMagenta
                | NamedColor::DimCyan
                | NamedColor::DimWhite => u8::try_from(index - NamedColor::DimBlack as usize)
                    .map_or(CellColor::Foreground, CellColor::Indexed),
                _ => CellColor::Foreground,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellSnapshot {
    pub ch: char,
    pub fg: CellColor,
    pub bg: CellColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub inverse: bool,
    pub hidden: bool,
    pub wide: bool,
    pub wide_spacer: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
    HollowBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    pub blinking: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub lines: Vec<Vec<CellSnapshot>>,
    pub cursor: Option<CursorSnapshot>,
    pub display_offset: usize,
    pub history: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    Title(Option<String>),
    Cwd(String),
    Bell,
    Write(Vec<u8>),
    Reply(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryColors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
}

#[derive(Default, Clone)]
struct EventCapture {
    events: Arc<Mutex<Vec<Event>>>,
}

impl EventListener for EventCapture {
    fn send_event(&self, event: Event) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

pub struct Emulator {
    term: Term<EventCapture>,
    parser: Processor,
    capture: EventCapture,
    query: Option<QueryColors>,
    osc_rest: Vec<u8>,
}

impl Emulator {
    pub fn new(cols: u16, rows: u16) -> Self {
        let capture = EventCapture::default();
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            default_cursor_style: AnsiCursorStyle {
                shape: AnsiCursorShape::Beam,
                blinking: true,
            },
            ..Config::default()
        };
        let term = Term::new(config, &GridSize::new(cols, rows), capture.clone());
        Self {
            term,
            parser: Processor::new(),
            capture,
            query: None,
            osc_rest: Vec::new(),
        }
    }

    pub fn set_query_colors(&mut self, colors: QueryColors) {
        self.query = Some(colors);
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TermEvent> {
        let (cwd, rest) = scan_osc_cwd(bytes, &self.osc_rest);
        self.osc_rest = rest;
        self.parser.advance(&mut self.term, bytes);
        let mut events = self.drain_events();
        if let Some(cwd) = cwd {
            events.push(TermEvent::Cwd(cwd));
        }
        events
    }

    pub fn reset(&mut self) {
        let (cols, rows) = (self.cols(), self.rows());
        let query = self.query;
        *self = Emulator::new(
            u16::try_from(cols).unwrap_or(u16::MAX),
            u16::try_from(rows).unwrap_or(u16::MAX),
        );
        self.query = query;
    }

    fn drain_events(&mut self) -> Vec<TermEvent> {
        let drained: Vec<Event> = self
            .capture
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect();
        let mut events = Vec::new();
        for event in drained {
            match event {
                Event::PtyWrite(text) => events.push(TermEvent::Write(text.into_bytes())),
                Event::Title(title) => events.push(TermEvent::Title(Some(title))),
                Event::ResetTitle => events.push(TermEvent::Title(None)),
                Event::Bell => events.push(TermEvent::Bell),
                Event::ColorRequest(index, _) => {
                    if let Some(reply) = self.color_reply(index) {
                        events.push(TermEvent::Reply(reply));
                    }
                }
                _ => {}
            }
        }
        events
    }

    fn color_reply(&self, index: usize) -> Option<Vec<u8>> {
        let query = self.query?;
        let (code, rgb) = match index {
            256 => (OscColor::Foreground, query.foreground),
            257 => (OscColor::Background, query.background),
            258 => (OscColor::Cursor, query.cursor),
            _ => return None,
        };
        Some(osc_color_reply(code, rgb))
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(GridSize::new(cols, rows));
    }

    pub fn cols(&self) -> usize {
        self.term.columns()
    }

    pub fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn alt_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn history_lines(&self) -> usize {
        self.term.grid().history_size()
    }

    pub fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn clear(&mut self) {
        let line = self.term.grid().cursor.point.line.0;
        let lift = if line > 0 {
            format!("\x1b[{line}S\x1b[{line}A")
        } else {
            String::new()
        };
        self.parser
            .advance(&mut self.term, format!("{lift}\x1b[3J").as_bytes());
        self.drain_events();
    }

    pub fn note(&mut self, text: &str) {
        self.parser.advance(&mut self.term, text.as_bytes());
        self.drain_events();
    }

    pub fn grid_point(&self, viewport_row: usize, col: usize) -> Point {
        let row = i32::try_from(viewport_row).unwrap_or(i32::MAX);
        let offset = i32::try_from(self.display_offset()).unwrap_or(i32::MAX);
        Point::new(
            Line(row - offset),
            Column(col.min(self.cols().saturating_sub(1))),
        )
    }

    pub fn start_selection(&mut self, ty: SelectionType, point: Point, side: Side) {
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    pub fn update_selection(&mut self, point: Point, side: Side) {
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    pub fn has_selection_anchor(&self) -> bool {
        self.term.selection.is_some()
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn select_all(&mut self) {
        let mut selection = Selection::new(
            SelectionType::Simple,
            Point::new(self.term.topmost_line(), Column(0)),
            Side::Left,
        );
        selection.update(
            Point::new(self.term.bottommost_line(), self.term.last_column()),
            Side::Right,
        );
        self.term.selection = Some(selection);
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    pub fn has_selection(&self) -> bool {
        self.selection_text().is_some()
    }

    fn selection_range(&self) -> Option<SelectionRange> {
        self.term
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(&self.term))
    }

    fn line(&self, viewport_row: usize, selection: Option<SelectionRange>) -> Vec<CellSnapshot> {
        let line = self.grid_point(viewport_row, 0).line;
        let row = &self.term.grid()[line];
        (0..self.cols())
            .map(|col| {
                let cell = &row[Column(col)];
                CellSnapshot {
                    ch: cell.c,
                    fg: map_color(cell.fg),
                    bg: map_color(cell.bg),
                    bold: cell.flags.intersects(Flags::BOLD),
                    dim: cell.flags.intersects(Flags::DIM),
                    italic: cell.flags.intersects(Flags::ITALIC),
                    underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                    strike: cell.flags.intersects(Flags::STRIKEOUT),
                    inverse: cell.flags.intersects(Flags::INVERSE),
                    hidden: cell.flags.intersects(Flags::HIDDEN),
                    wide: cell.flags.intersects(Flags::WIDE_CHAR),
                    wide_spacer: cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
                    selected: selection
                        .is_some_and(|range| range.contains(Point::new(line, Column(col)))),
                }
            })
            .collect()
    }

    fn cursor(&self) -> Option<CursorSnapshot> {
        let content = self.term.renderable_content();
        if content.cursor.shape == AnsiCursorShape::Hidden
            || !content.mode.contains(TermMode::SHOW_CURSOR)
        {
            return None;
        }
        let Point { line, column } = content.cursor.point;
        let row = usize::try_from(line.0 + i32::try_from(self.display_offset()).ok()?).ok()?;
        if row >= self.rows() {
            return None;
        }
        let style = self.term.cursor_style();
        let shape = match style.shape {
            AnsiCursorShape::Beam => CursorShape::Beam,
            AnsiCursorShape::Underline => CursorShape::Underline,
            AnsiCursorShape::HollowBlock => CursorShape::HollowBlock,
            AnsiCursorShape::Block | AnsiCursorShape::Hidden => CursorShape::Block,
        };
        Some(CursorSnapshot {
            row,
            col: column.0,
            shape,
            blinking: style.blinking,
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        let selection = self.selection_range();
        Snapshot {
            lines: (0..self.rows())
                .map(|row| self.line(row, selection))
                .collect(),
            cursor: self.cursor(),
            display_offset: self.display_offset(),
            history: self.history_lines(),
        }
    }

    pub fn row_text(&self, viewport_row: usize) -> String {
        let text: String = self
            .line(viewport_row, None)
            .iter()
            .filter(|cell| !cell.wide_spacer)
            .map(|cell| cell.ch)
            .collect();
        text.trim_end().to_owned()
    }
}
