use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ContentMask, Context, CursorStyle, DispatchPhase, Element,
    ElementId, ElementInputHandler, Entity, GlobalElementId, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseMoveEvent, Pixels, Point, Role, SharedString, Style, TextAlign, TextRun,
    UnderlineStyle, Window, WrappedLine, div, fill, point, prelude::*, px, relative, size,
};

use crate::a11y::Named;
use crate::locator::{Target, locator};

use super::{
    CARET_WIDTH, Field, FieldColors, FieldKind, FieldText, Highlight, KEY_CONTEXT, Layout,
};

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("field")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .named(
                match (self.combobox, self.kind) {
                    (Some(_), _) => Role::ComboBox,
                    (None, FieldKind::SingleLine) if self.search => Role::SearchInput,
                    (None, FieldKind::SingleLine) => Role::TextInput,
                    (None, FieldKind::MultiLine) => Role::MultilineTextInput,
                },
                self.label.clone(),
            )
            .when_some(self.combobox, |field, expanded| {
                field.aria_expanded(expanded)
            })
            .aria_value(SharedString::from(self.text.text().to_owned()))
            .children(locator(
                cx,
                if self.disabled {
                    Target::Surface
                } else {
                    Target::Field
                },
                self.locator_id.clone(),
                self.label.clone(),
            ))
            .w_full()
            .min_w_0()
            .when(!self.disabled, |field| {
                field
                    .cursor(CursorStyle::IBeam)
                    .on_action(cx.listener(Self::backspace))
                    .on_action(cx.listener(Self::delete))
                    .on_action(cx.listener(Self::delete_word_left))
                    .on_action(cx.listener(Self::delete_word_right))
                    .on_action(cx.listener(Self::delete_to_line_start))
                    .on_action(cx.listener(Self::delete_to_line_end))
                    .on_action(cx.listener(Self::left))
                    .on_action(cx.listener(Self::right))
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::select_left))
                    .on_action(cx.listener(Self::select_right))
                    .on_action(cx.listener(Self::select_up))
                    .on_action(cx.listener(Self::select_down))
                    .on_action(cx.listener(Self::word_left))
                    .on_action(cx.listener(Self::word_right))
                    .on_action(cx.listener(Self::select_word_left))
                    .on_action(cx.listener(Self::select_word_right))
                    .on_action(cx.listener(Self::line_start))
                    .on_action(cx.listener(Self::line_end))
                    .on_action(cx.listener(Self::select_line_start))
                    .on_action(cx.listener(Self::select_line_end))
                    .on_action(cx.listener(Self::document_start))
                    .on_action(cx.listener(Self::document_end))
                    .on_action(cx.listener(Self::select_document_start))
                    .on_action(cx.listener(Self::select_document_end))
                    .on_action(cx.listener(Self::select_all))
                    .on_action(cx.listener(Self::copy))
                    .on_action(cx.listener(Self::cut))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::undo))
                    .on_action(cx.listener(Self::redo))
                    .on_action(cx.listener(Self::newline))
                    .on_action(cx.listener(Self::submit))
                    .on_action(cx.listener(Self::submit_secondary))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            })
            .on_scroll_wheel(cx.listener(Self::scroll_wheel))
            .child(FieldElement { field: cx.entity() })
    }
}

struct FieldElement {
    field: Entity<Field>,
}

struct Prepaint {
    lines: Vec<WrappedLine>,
    line_height: Pixels,
    scroll: Point<Pixels>,
    placeholder: bool,
    glyphs: Vec<gpui::AnyElement>,
}

impl IntoElement for FieldElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

fn wrapped_height(lines: &[WrappedLine], line_height: Pixels) -> Pixels {
    lines
        .iter()
        .map(|line| line.size(line_height).height)
        .fold(px(0.), |total, height| total + height)
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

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
        let field = self.field.read(cx);
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = text_style.line_height_in_pixels(window.rem_size());
        let min_height = field.min_height.unwrap_or(line_height);
        let max_height = field.max_height;
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if field.kind == FieldKind::SingleLine || field.text.text().is_empty() {
            style.size.height = match field.kind {
                FieldKind::SingleLine => line_height,
                FieldKind::MultiLine => min_height,
            }
            .into();
            return (window.request_layout(style, [], cx), ());
        }
        let text = field.display_text();
        let gaps = field.glyph_gaps();
        let sizes = field.glyph_sizes();
        let run = text_style.to_run(text.len());
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
            });
            let height = window
                .text_system()
                .shape_spaced_text(
                    text.clone(),
                    font_size,
                    std::slice::from_ref(&run),
                    width,
                    None,
                    px(0.),
                    &gaps,
                    &sizes,
                    &[],
                )
                .map(|lines| wrapped_height(&lines, line_height))
                .unwrap_or(line_height);
            let height = height.max(min_height);
            let height = max_height.map_or(height, |max| height.min(max));
            size(width.unwrap_or_default(), height)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let colors = *cx.global::<FieldColors>();
        let field = self.field.read(cx);
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = text_style.line_height_in_pixels(window.rem_size());
        let placeholder = field.text.text().is_empty();
        let display = if placeholder {
            field.displayed_placeholder_shared(window)
        } else {
            field.display_text()
        };
        let base = text_style.to_run(display.len());
        let runs = if placeholder {
            vec![TextRun {
                color: colors.placeholder,
                ..base
            }]
        } else if field.masked {
            vec![base]
        } else {
            let mut highlights = field.highlights.clone();
            highlights.extend(field.active_glyphs().iter().map(|glyph| Highlight {
                range: glyph.range.clone(),
                color: base.color.opacity(0.),
            }));
            styled_runs(&field.text, &highlights, base)
        };
        let wrap = (field.kind == FieldKind::MultiLine).then_some(bounds.size.width);
        let lines: Vec<WrappedLine> = window
            .text_system()
            .shape_spaced_text(
                display,
                font_size,
                &runs,
                wrap,
                None,
                px(0.),
                &field.glyph_gaps(),
                &field.glyph_sizes(),
                &[],
            )
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let caret = if placeholder {
            Point::default()
        } else {
            caret_in(&lines, field.display_offset(field.head()), line_height)
        };
        let content_height = wrapped_height(&lines, line_height);
        let scroll_y = match field.kind {
            FieldKind::SingleLine => px(0.),
            FieldKind::MultiLine if field.manual_scroll => field.layout.scroll.y,
            FieldKind::MultiLine => reveal(
                caret.y,
                line_height,
                field.layout.scroll.y,
                bounds.size.height,
            ),
        }
        .clamp(px(0.), (content_height - bounds.size.height).max(px(0.)));
        let scroll_x = match field.kind {
            FieldKind::MultiLine => px(0.),
            FieldKind::SingleLine if placeholder => px(0.),
            FieldKind::SingleLine => reveal(
                caret.x,
                px(CARET_WIDTH),
                field.layout.scroll.x,
                bounds.size.width,
            ),
        }
        .max(px(0.));
        let glyphs = field
            .active_glyphs()
            .into_iter()
            .map(|glyph| {
                let range =
                    field.display_offset(glyph.range.start)..field.display_offset(glyph.range.end);
                (glyph, range)
            })
            .collect();
        let glyphs = super::glyphs::prepaint_glyphs(
            glyphs,
            &lines,
            bounds,
            line_height,
            point(scroll_x, scroll_y),
            window,
            cx,
        );
        Prepaint {
            lines,
            line_height,
            scroll: point(scroll_x, scroll_y),
            placeholder,
            glyphs,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        paint_drag_listener(&self.field, window, cx);
        let colors = *cx.global::<FieldColors>();
        let field = self.field.read(cx);
        let focus = field.focus.clone();
        let disabled = field.disabled;
        let show_caret = !disabled && focus.is_focused(window) && !crate::screenshot::capturing(cx);
        let selection = if state.placeholder || disabled {
            0..0
        } else {
            let range = &field.text.selection().range;
            field.display_offset(range.start)..field.display_offset(range.end)
        };
        let caret = if state.placeholder {
            0
        } else {
            field.display_offset(field.head())
        };
        if !disabled {
            window.handle_input(
                &focus,
                ElementInputHandler::new(bounds, self.field.clone()),
                cx,
            );
        }
        let line_height = state.line_height;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let x = bounds.left() - state.scroll.x;
            let mut y = bounds.top() - state.scroll.y;
            let mut base = 0;
            for line in &state.lines {
                let height = line.size(line_height).height;
                if y + height >= bounds.top() && y < bounds.bottom() {
                    paint_selection(
                        line,
                        selection.start.saturating_sub(base).min(line.len())
                            ..selection.end.saturating_sub(base).min(line.len()),
                        point(x, y),
                        line_height,
                        bounds.size.width,
                        colors.selection,
                        window,
                    );
                    line.paint(point(x, y), line_height, TextAlign::Left, None, window, cx)
                        .ok();
                }
                base += line.len() + 1;
                y += height;
            }
            for glyph in &mut state.glyphs {
                glyph.paint(window, cx);
            }
            if show_caret && selection.is_empty() {
                let at = caret_in(&state.lines, caret, line_height);
                window.paint_quad(fill(
                    Bounds::new(
                        bounds.origin + at - state.scroll,
                        size(px(CARET_WIDTH), line_height),
                    ),
                    colors.caret,
                ));
            }
        });
        let lines = std::mem::take(&mut state.lines);
        let placeholder = state.placeholder;
        let scroll = state.scroll;
        self.field.update(cx, |field, _| {
            field.layout = Layout {
                lines: if placeholder { Vec::new() } else { lines },
                line_height,
                bounds: Some(bounds),
                scroll,
            };
        });
    }
}

pub(super) fn styled_runs(
    text: &FieldText,
    highlights: &[Highlight],
    base: TextRun,
) -> Vec<TextRun> {
    let bytes = |range: &Range<usize>| text.byte_offset(range.start)..text.byte_offset(range.end);
    let marked = text.marked_range().map(|range| bytes(&range));
    let colored: Vec<(Range<usize>, Hsla)> = highlights
        .iter()
        .map(|highlight| (bytes(&highlight.range), highlight.color))
        .filter(|(range, _)| !range.is_empty())
        .collect();
    let mut boundaries = vec![0, text.text().len()];
    for range in colored.iter().map(|(range, _)| range).chain(marked.iter()) {
        boundaries.extend([range.start, range.end]);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let underline = UnderlineStyle {
        color: Some(base.color),
        thickness: px(1.),
        wavy: false,
    };
    boundaries
        .windows(2)
        .map(|pair| {
            let at = pair[0];
            let color = colored
                .iter()
                .rev()
                .find(|(range, _)| range.contains(&at))
                .map_or(base.color, |(_, color)| *color);
            TextRun {
                len: pair[1] - at,
                color,
                underline: marked
                    .as_ref()
                    .filter(|range| range.contains(&at))
                    .map(|_| underline),
                ..base.clone()
            }
        })
        .collect()
}

fn reveal(start: Pixels, extent: Pixels, scroll: Pixels, viewport: Pixels) -> Pixels {
    if start < scroll {
        start
    } else if start + extent > scroll + viewport {
        (start + extent - viewport).min(start)
    } else {
        scroll
    }
}

fn row_of(line: &WrappedLine, byte: usize) -> (usize, Pixels) {
    let mut row = 0;
    let mut start_x = px(0.);
    for boundary in line.wrap_boundaries() {
        let glyph = &line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
        if byte < glyph.index {
            break;
        }
        row += 1;
        start_x = glyph.position.x;
    }
    (row, start_x)
}

fn caret_in_line(line: &WrappedLine, byte: usize, line_height: Pixels) -> Point<Pixels> {
    let (row, start_x) = row_of(line, byte);
    point(
        line.unwrapped_layout.x_for_index(byte) - start_x,
        line_height * row as f32,
    )
}

pub(super) fn span_end_x(lines: &[WrappedLine], start: usize, end: usize) -> Pixels {
    let mut base = 0;
    for line in lines {
        if start <= base + line.len() {
            let (_, start_x) = row_of(line, start - base);
            let local_end = end.saturating_sub(base).min(line.len());
            return line.unwrapped_layout.x_for_index(local_end) - start_x;
        }
        base += line.len() + 1;
    }
    px(0.)
}

pub(super) fn caret_in(lines: &[WrappedLine], byte: usize, line_height: Pixels) -> Point<Pixels> {
    let mut base = 0;
    let mut y = px(0.);
    for line in lines {
        if byte <= base + line.len() {
            return caret_in_line(line, byte - base, line_height) + point(px(0.), y);
        }
        base += line.len() + 1;
        y += line.size(line_height).height;
    }
    point(px(0.), y)
}

pub(super) fn index_in_line(
    line: &WrappedLine,
    position: Point<Pixels>,
    line_height: Pixels,
) -> usize {
    let boundaries = line.wrap_boundaries();
    let row_count = boundaries.len() + 1;
    let row = if line_height > px(0.) {
        ((position.y / line_height) as usize).min(row_count - 1)
    } else {
        0
    };
    let row_start = if row == 0 {
        0
    } else {
        let boundary = boundaries[row - 1];
        line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
    };
    let row_max = if row + 1 < row_count {
        let boundary = boundaries[row];
        let limit = line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index;
        line.text[..limit]
            .char_indices()
            .next_back()
            .map_or(row_start, |(at, _)| at.max(row_start))
    } else {
        line.len()
    };
    let row_y = line_height * (row as f32 + 0.5);
    line.closest_index_for_position(point(position.x, row_y), line_height)
        .unwrap_or_else(|index| index)
        .clamp(row_start, row_max)
}

fn paint_selection(
    line: &WrappedLine,
    range: Range<usize>,
    origin: Point<Pixels>,
    line_height: Pixels,
    width: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    if range.is_empty() {
        return;
    }
    let start = line
        .position_for_index(range.start, line_height)
        .unwrap_or_default();
    let end = line
        .position_for_index(range.end, line_height)
        .unwrap_or_default();
    let mut row = start.y;
    while row <= end.y {
        let left = if row == start.y { start.x } else { px(0.) };
        let right = if row == end.y { end.x } else { width };
        window.paint_quad(fill(
            Bounds::new(
                origin + point(left, row),
                size((right - left).max(px(1.)), line_height),
            ),
            color,
        ));
        row += line_height;
    }
}

fn paint_drag_listener(field: &Entity<Field>, window: &mut Window, cx: &App) {
    if !field.read(cx).selecting {
        return;
    }
    let field = field.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            field.update(cx, |field, cx| field.drag_move(event, cx));
        }
    });
}
