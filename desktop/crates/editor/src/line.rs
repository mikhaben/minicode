use crate::display::{DisplayLine, Glyph, Piece, wrap_rows};
use crate::element::{Editor, LINE_PADDING_LEFT, LINE_PADDING_RIGHT, LaidLine};
use crate::gutter::{FOLD_CLOSED, FOLD_OPEN, GIT_MARKER_WIDTH};
use crate::highlight;
use crate::rail::RAIL_WIDTH;
use gpui::{
    App, AvailableSpace, Bounds, ContentMask, Element, ElementId, Entity, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, ShapedLine, Size, Style, TextAlign, TextRun,
    UnderlineStyle, Window, fill, point, px, quad, relative, size,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

const SNIPPET_POSITION_WIDTH: f32 = 1.4;
const SNIPPET_POSITION_HEIGHT: f32 = 1.15;

pub struct LineElement {
    editor: Entity<Editor>,
    line: usize,
}

impl LineElement {
    pub fn new(editor: Entity<Editor>, line: usize) -> Self {
        Self { editor, line }
    }
}

impl IntoElement for LineElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

#[derive(Clone)]
pub struct Deleted {
    pub old_line: usize,
    pub shaped: ShapedLine,
    pub glyphs: Vec<Glyph>,
    pub rows: Vec<usize>,
}

impl Deleted {
    fn row_end(&self, row: usize) -> usize {
        self.rows
            .get(row + 1)
            .copied()
            .unwrap_or(self.shaped.text.len())
    }
}

#[derive(Clone)]
pub struct Shaped {
    pub above: Vec<Deleted>,
    pub below: Vec<Deleted>,
    pub inserted: bool,
    pub display: DisplayLine,
    pub shaped: ShapedLine,
    pub glyphs: Vec<Glyph>,
    pub indent: Pixels,
    pub rows: Vec<usize>,
    pub row_x: Vec<Pixels>,
}

impl Shaped {
    pub fn above_rows(&self) -> usize {
        self.above.iter().map(|deleted| deleted.rows.len()).sum()
    }

    pub fn below_rows(&self) -> usize {
        self.below.iter().map(|deleted| deleted.rows.len()).sum()
    }

    pub fn row_of(&self, display: usize) -> usize {
        self.rows
            .partition_point(|start| *start <= display)
            .saturating_sub(1)
    }

    pub fn row_end(&self, row: usize) -> usize {
        self.rows
            .get(row + 1)
            .copied()
            .unwrap_or(self.display.text.len())
    }

    pub fn row_left(&self, row: usize) -> Pixels {
        if row == 0 { px(0.) } else { self.indent }
    }

    pub fn x(&self, display: usize, row: usize) -> Pixels {
        self.row_left(row) + self.shaped.x_for_index(display) - self.row_x[row]
    }

    pub fn index_at(&self, row: usize, x: Pixels) -> usize {
        let row = row.min(self.rows.len() - 1);
        let target = x - self.row_left(row) + self.row_x[row];
        let index = self.shaped.closest_index_for_x(target);
        let end = self.row_end(row);
        let end = if row + 1 < self.rows.len() {
            self.display.text[..end]
                .char_indices()
                .next_back()
                .map_or(end, |(at, _)| at)
                .max(self.rows[row])
        } else {
            end
        };
        index.clamp(self.rows[row], end)
    }
}

fn glyphs(text: &str, shaped: &ShapedLine) -> Vec<Glyph> {
    let mut glyphs: Vec<(usize, Pixels)> = shaped
        .runs
        .iter()
        .flat_map(|run| {
            run.glyphs
                .iter()
                .map(|glyph| (glyph.index, glyph.position.x))
        })
        .collect();
    glyphs.sort_by_key(|(index, _)| *index);
    glyphs.dedup_by_key(|(index, _)| *index);
    let width = shaped.width;
    (0..glyphs.len())
        .map(|at| {
            let (index, x) = glyphs[at];
            let end = glyphs.get(at + 1).map_or(width, |(_, x)| *x);
            let ch = text[index..].chars().next().unwrap_or(' ');
            Glyph {
                index,
                x: f32::from(x),
                end: f32::from(end),
                space: ch == ' ',
                ideograph: ch >= '\u{2e80}',
            }
        })
        .collect()
}

fn split_runs(
    runs: Vec<TextRun>,
    range: Range<usize>,
    apply: impl Fn(&mut TextRun),
) -> Vec<TextRun> {
    if range.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut at = 0;
    for run in runs {
        let end = at + run.len;
        let a = range.start.clamp(at, end);
        let b = range.end.clamp(at, end);
        if at < a {
            out.push(TextRun {
                len: a - at,
                ..run.clone()
            });
        }
        if a < b {
            let mut middle = TextRun {
                len: b - a,
                ..run.clone()
            };
            apply(&mut middle);
            out.push(middle);
        }
        if b < end {
            out.push(TextRun {
                len: end - b,
                ..run
            });
        }
        at = end;
    }
    out
}

pub struct LineLayout {
    shaped: Rc<RefCell<Option<Shaped>>>,
}

impl Element for LineElement {
    type RequestLayoutState = LineLayout;
    type PrepaintState = Option<LaidLine>;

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
    ) -> (LayoutId, LineLayout) {
        let editor = self.editor.read(cx);
        let cell = Rc::new(RefCell::new(None));
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if editor.hides_line(self.line) {
            style.size.height = px(0.).into();
            return (
                window.request_layout(style, [], cx),
                LineLayout { shaped: cell },
            );
        }
        editor.count_layout();
        let look = editor.look().clone();
        let display = DisplayLine::build(editor.doc(), self.line, editor.folded());
        let base = TextRun {
            len: 0,
            font: gpui::font(look.font_family.clone()),
            color: look.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = Vec::new();
        let mut at = 0;
        for (range, category) in highlight::visible(editor.runs(), display.source.clone()) {
            let Some(span) = display.display_range(range.clone()) else {
                continue;
            };
            if span.start < at || span.is_empty() {
                continue;
            }
            if span.start > at {
                runs.push(TextRun {
                    len: span.start - at,
                    ..base.clone()
                });
            }
            runs.push(TextRun {
                len: span.end - span.start,
                color: highlight::color(*category, &look.syntax),
                underline: highlight::underlined(*category).then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(look.syntax.invalid),
                    wavy: false,
                }),
                ..base.clone()
            });
            at = span.end;
        }
        if at < display.text.len() || runs.is_empty() {
            runs.push(TextRun {
                len: display.text.len() - at,
                ..base.clone()
            });
        }
        for segment in &display.segments {
            let color = match segment.piece {
                Piece::Special => look.special_char,
                Piece::Fold => look.fold_placeholder,
                _ => continue,
            };
            runs = split_runs(runs, segment.display.clone(), |run| {
                run.color = color;
                run.underline = None;
            });
        }
        for diagnostic in editor.diagnostics() {
            if let Some(span) = display.display_range(diagnostic.range.clone()) {
                let color = look.lint;
                runs = split_runs(runs, span, |run| {
                    run.underline = Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(color),
                        wavy: true,
                    })
                });
            }
        }
        if let Some(marked) = editor.marked_range()
            && let Some(span) = display.display_range(marked)
        {
            runs = split_runs(runs, span, |run| {
                run.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(run.color),
                    wavy: false,
                })
            });
        }
        let shaped = window.text_system().shape_line(
            display.text.clone().into(),
            look.font_size,
            &runs,
            None,
        );
        let glyphs = glyphs(&display.text, &shaped);
        let ch = editor.char_width();
        let indent = ch * display.indent_columns as f32;
        let gutter = editor.gutter();
        let mut above = Vec::new();
        let mut below = Vec::new();
        for block in editor.deleted_blocks_at(self.line) {
            for (index, text) in block.texts.iter().enumerate() {
                let display = if text.is_empty() { " " } else { text.as_str() };
                let shaped = window.text_system().shape_line(
                    display.to_owned().into(),
                    look.font_size,
                    &[TextRun {
                        len: display.len(),
                        ..base.clone()
                    }],
                    None,
                );
                let deleted = Deleted {
                    old_line: block.first_old_line + index,
                    glyphs: self::glyphs(display, &shaped),
                    shaped,
                    rows: vec![0],
                };
                if block.below {
                    below.push(deleted);
                } else {
                    above.push(deleted);
                }
            }
        }
        let inserted = editor.is_inserted_line(self.line);
        *cell.borrow_mut() = Some(Shaped {
            above,
            below,
            inserted,
            display,
            shaped,
            glyphs,
            indent,
            rows: vec![0],
            row_x: vec![px(0.)],
        });
        let measured = cell.clone();
        let line_height = look.line_height;
        let id = window.request_measured_layout(style, move |known, available, _, _| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(width) => width,
                _ => px(f32::MAX / 4.),
            });
            let text_width = f32::from(
                width - px(gutter.width + LINE_PADDING_LEFT + LINE_PADDING_RIGHT + RAIL_WIDTH),
            )
            .max(f32::from(ch));
            let mut shaped = measured.borrow_mut();
            let Some(shaped) = shaped.as_mut() else {
                return Size::default();
            };
            let rest = (text_width - f32::from(indent)).max(f32::from(ch));
            shaped.rows = wrap_rows(&shaped.glyphs, text_width, rest);
            shaped.row_x = shaped
                .rows
                .iter()
                .map(|start| shaped.shaped.x_for_index(*start))
                .collect();
            for deleted in shaped.above.iter_mut().chain(shaped.below.iter_mut()) {
                deleted.rows = wrap_rows(&deleted.glyphs, text_width, text_width);
            }
            let rows = shaped.rows.len() + shaped.above_rows() + shaped.below_rows();
            size(width, line_height * rows as f32)
        });
        (id, LineLayout { shaped: cell })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut LineLayout,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<LaidLine> {
        let shaped = layout.shaped.borrow().clone()?;
        let editor = self.editor.read(cx);
        let laid = LaidLine {
            line: self.line,
            text_top: bounds.top() + editor.look().line_height * shaped.above_rows() as f32,
            bounds,
            text_left: bounds.left() + px(editor.gutter().width + LINE_PADDING_LEFT),
            shaped: Rc::new(shaped),
        };
        editor.record_line(laid.clone());
        Some(laid)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut LineLayout,
        laid: &mut Option<LaidLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(laid) = laid.as_ref() else {
            return;
        };
        let editor = self.editor.read(cx);
        let look = editor.look().clone();
        let lh = look.line_height;
        let shaped = &laid.shaped;
        let text_top = laid.text_top;
        let text_bottom = text_top + lh * shaped.rows.len() as f32;
        let display = &shaped.display;
        let gutter = editor.gutter();
        let selection = editor.model().selection();
        let range = selection.range();
        let focused = editor.is_focused(window);
        let caret_on = editor.caret_visible();
        let fold_marker = editor.fold_marker(self.line);
        let selection_matches = editor.selection_matches_in(display.source.clone());
        let snippet_fields = editor.snippet_fields_in(display.source.clone());
        let drop_caret = editor.drop_caret().filter(|at| display.contains(*at));
        let current_match = editor.current_search_match();
        let search_matches = editor.search_matches_in(display.source.clone());
        let marks = editor.matching_marks();
        let content_right = bounds.right() - px(RAIL_WIDTH);
        let line_box = Bounds::from_corners(
            point(bounds.left() + px(gutter.width), text_top),
            point(content_right, text_bottom),
        );
        let rows = shaped.rows.len();
        let rect = |span: Range<usize>, window: &mut Window, color: Hsla, border: Option<Hsla>| {
            for row in 0..rows {
                let a = span.start.max(shaped.rows[row]);
                let b = span.end.min(shaped.row_end(row));
                if a >= b && !(span.is_empty() && a == b && row == shaped.row_of(a)) {
                    continue;
                }
                let left = laid.text_left + shaped.x(a, row);
                let right = laid.text_left + shaped.x(b, row);
                let top = text_top + lh * row as f32;
                let area = Bounds::from_corners(point(left, top), point(right.max(left), top + lh));
                match border {
                    Some(border) => window.paint_quad(quad(
                        area,
                        px(0.),
                        color,
                        px(1.),
                        border,
                        Default::default(),
                    )),
                    None => window.paint_quad(fill(area, color)),
                }
            }
        };
        let marker =
            |window: &mut Window, top: Pixels, bottom: Pixels, fill_color: Hsla, edge: Hsla| {
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(bounds.left() + px(gutter.width), top),
                        point(content_right, bottom),
                    ),
                    fill_color,
                ));
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(bounds.left() + px(gutter.width), top),
                        point(bounds.left() + px(gutter.width + GIT_MARKER_WIDTH), bottom),
                    ),
                    edge,
                ));
            };
        if shaped.inserted {
            marker(
                window,
                text_top,
                text_bottom,
                look.diff_add,
                look.diff_add_edge,
            );
            window.paint_quad(fill(
                Bounds::from_corners(
                    point(bounds.left() + px(gutter.git_marker_left()), text_top),
                    point(
                        bounds.left() + px(gutter.git_marker_left() + GIT_MARKER_WIDTH),
                        text_bottom,
                    ),
                ),
                look.diff_add_edge,
            ));
        }
        let deleted_rows =
            |window: &mut Window, cx: &mut App, blocks: &[Deleted], mut top: Pixels| {
                for deleted in blocks {
                    let bottom = top + lh * deleted.rows.len() as f32;
                    marker(window, top, bottom, look.diff_del, look.diff_del_edge);
                    let mut cursor = deleted.shaped.cursor();
                    for row in 0..deleted.rows.len() {
                        let piece = cursor.take_until(deleted.row_end(row));
                        let _ = piece.paint(
                            point(laid.text_left, top + lh * row as f32),
                            lh,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                    top = bottom;
                }
            };
        deleted_rows(window, cx, &shaped.above, bounds.top());
        deleted_rows(window, cx, &shaped.below, text_bottom);
        if !range.is_empty() {
            let start = range.start.max(display.source.start);
            let end = range.end.min(display.source.end);
            if start <= end
                && range.start <= display.source.end
                && range.end >= display.source.start
            {
                let a = display.to_display(start);
                let b = display.to_display(end);
                let to_edge = range.end > display.source.end;
                for row in 0..rows {
                    let row_start = shaped.rows[row];
                    let row_end = shaped.row_end(row);
                    let last = row + 1 == rows;
                    if b < row_start || a > row_end || (a == row_end && !last) {
                        continue;
                    }
                    let left = laid.text_left + shaped.x(a.max(row_start), row);
                    let right =
                        if b > row_end || (last && to_edge) || (!last && b == row_end && b > a) {
                            content_right - px(LINE_PADDING_RIGHT)
                        } else {
                            laid.text_left + shaped.x(b, row)
                        };
                    let top = text_top + lh * row as f32;
                    if right > left {
                        window.paint_quad(fill(
                            Bounds::from_corners(point(left, top), point(right, top + lh)),
                            look.selection,
                        ));
                    }
                }
            }
        }
        let active = display.contains(selection.head);
        if active {
            window.paint_quad(fill(line_box, look.active_line));
            window.paint_quad(fill(
                Bounds::from_corners(
                    point(
                        bounds.left() + px(crate::gutter::GUTTER_PADDING_LEFT),
                        text_top,
                    ),
                    point(bounds.left() + px(gutter.border_left()), text_bottom),
                ),
                look.active_line,
            ));
        }
        for span in selection_matches {
            if let Some(span) = display.display_range(span) {
                rect(span, window, look.selection_match, None);
            }
        }
        for field in snippet_fields {
            let Some(span) = display.display_range(field.clone()) else {
                continue;
            };
            if !field.is_empty() {
                rect(span, window, look.snippet_field, None);
                continue;
            }
            let row = shaped.row_of(span.start);
            let x = laid.text_left + shaped.x(span.start, row);
            let text_height = shaped.shaped.ascent + shaped.shaped.descent;
            let top = text_top + lh * row as f32 + (lh - text_height) / 2.;
            let bottom = top + look.font_size * SNIPPET_POSITION_HEIGHT;
            let mut dot = top;
            while dot < bottom {
                window.paint_quad(fill(
                    Bounds::new(
                        point(x - px(SNIPPET_POSITION_WIDTH / 2.), dot),
                        size(px(SNIPPET_POSITION_WIDTH), px(SNIPPET_POSITION_WIDTH)),
                    ),
                    look.snippet_position,
                ));
                dot += px(SNIPPET_POSITION_WIDTH * 2.);
            }
        }
        for span in search_matches {
            let color = if Some(&span) == current_match.as_ref() {
                look.search_selected
            } else {
                look.search_match
            };
            if let Some(span) = display.display_range(span) {
                rect(span, window, color, None);
            }
        }
        for (span, matched) in marks {
            if let Some(span) = display.display_range(span) {
                let (color, border) = if matched {
                    (look.matching_bracket, look.matching_outline)
                } else {
                    (look.nonmatching_bracket, look.nonmatching_outline)
                };
                rect(span, window, color, Some(border));
            }
        }
        let number = (self.line + 1).to_string();
        let number_color = if active {
            look.active_gutter_text
        } else {
            look.gutter_text
        };
        let number_line = window.text_system().shape_line(
            number.clone().into(),
            look.font_size,
            &[TextRun {
                len: number.len(),
                font: gpui::font(look.font_family.clone()),
                color: number_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let _ = number_line.paint(
            point(
                bounds.left() + px(gutter.number_right()) - number_line.width,
                text_top,
            ),
            lh,
            TextAlign::Left,
            None,
            window,
            cx,
        );
        if let Some(folded) = fold_marker {
            let marker = if folded { FOLD_CLOSED } else { FOLD_OPEN };
            let marker_line = window.text_system().shape_line(
                marker.into(),
                look.font_size,
                &[TextRun {
                    len: marker.len(),
                    font: gpui::font(look.font_family.clone()),
                    color: look.fold_marker,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            );
            let _ = marker_line.paint(
                point(bounds.left() + px(gutter.fold_marker_left()), text_top),
                lh,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        let text_mask = Bounds::from_corners(
            point(bounds.left() + px(gutter.width), text_top),
            point(content_right, text_bottom),
        );
        window.with_content_mask(Some(ContentMask { bounds: text_mask }), |window| {
            let mut cursor = shaped.shaped.cursor();
            for row in 0..rows {
                let piece = cursor.take_until(shaped.row_end(row));
                let _ = piece.paint(
                    point(
                        laid.text_left + shaped.row_left(row),
                        text_top + lh * row as f32,
                    ),
                    lh,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            let caret_at = drop_caret.or_else(|| {
                (focused && caret_on && range.is_empty() && display.contains(selection.head))
                    .then_some(selection.head)
            });
            if let Some(caret_at) = caret_at {
                let at = display.to_display(caret_at);
                let row = shaped.row_of(at);
                let x = laid.text_left + shaped.x(at, row);
                let text_height = shaped.shaped.ascent + shaped.shaped.descent;
                let top = text_top + lh * row as f32 + (lh - text_height) / 2.;
                window.paint_quad(fill(
                    Bounds::new(point(x - px(0.6), top), size(px(1.2), text_height)),
                    look.caret,
                ));
            }
        });
    }
}
