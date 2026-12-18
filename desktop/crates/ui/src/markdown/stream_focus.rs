use super::{Block, Context, Inline, Markdown};
use crate::motion::{self, CubicBezier, Rate};
use gpui::{App, Div, ParentElement, Styled, StyledText, TextFocus, Window, canvas, px};
use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

pub const FOCUS_DURATION: Duration = Duration::from_millis(235);
const EASE_OUT: CubicBezier = CubicBezier::new(0., 0., 0.58, 1.);

#[derive(Clone)]
pub struct ChunkFocus {
    pub source_start: usize,
    pub bytes: Range<usize>,
    pub whole: bool,
    pub started: Instant,
}

impl ChunkFocus {
    pub fn active(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) < FOCUS_DURATION
    }

    fn frame(&self, now: Instant) -> (f32, f32) {
        let fraction = now.saturating_duration_since(self.started).as_secs_f32()
            / FOCUS_DURATION.as_secs_f32();
        let sharp = EASE_OUT.at(fraction);
        (0.22 + 0.78 * sharp, 2. * (1. - sharp))
    }
}

impl Markdown {
    pub fn chunk_focus(mut self, chunks: Rc<Vec<ChunkFocus>>) -> Self {
        self.chunk_focus = Some(chunks);
        self
    }
}

pub fn stream_text_parts<'a>(block: &'a Block, parts: &mut Vec<&'a str>) {
    fn inlines<'a>(inlines: &'a [Inline], parts: &mut Vec<&'a str>) {
        parts.extend(inlines.iter().map(|inline| inline.text.as_str()));
    }

    match block {
        Block::Paragraph(text) | Block::Heading { inlines: text, .. } => inlines(text, parts),
        Block::Code { code, .. } => parts.push(code),
        Block::Quote(blocks) | Block::Footnote { blocks, .. } => {
            for block in blocks {
                stream_text_parts(block, parts);
            }
        }
        Block::List { items, .. } => {
            for block in items.iter().flat_map(|item| &item.blocks) {
                stream_text_parts(block, parts);
            }
        }
        Block::Table { header, rows, .. } => {
            for cell in header.iter().chain(rows.iter().flatten()) {
                inlines(cell, parts);
            }
        }
        Block::Rule | Block::Html(_) | Block::Math(_) => {}
    }
}

pub(super) struct FocusCursor {
    spans: Box<[TextFocus]>,
    index: usize,
    offset: usize,
}

impl Context<'_> {
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn focus_start(&self, len: usize) -> Option<usize> {
        let focus = self.focus.borrow();
        let focus = focus.as_ref()?;
        focus.spans[focus.index..]
            .iter()
            .find(|span| span.bytes.end > focus.offset)
            .map(|span| span.bytes.start.saturating_sub(focus.offset))
            .filter(|start| *start < len)
    }

    pub(super) fn focus_block(
        &self,
        chunks: &[ChunkFocus],
        start: usize,
        now: Instant,
    ) -> Option<f32> {
        let first = chunks.partition_point(|chunk| chunk.source_start < start);
        let chunks = &chunks[first..];
        let count = chunks.partition_point(|chunk| chunk.source_start == start);
        let chunks = &chunks[..count];
        if let Some(chunk) = chunks
            .last()
            .filter(|chunk| chunk.whole && chunk.active(now))
        {
            return Some(chunk.frame(now).0);
        }
        if !chunks.is_empty() {
            let spans: Box<[_]> = chunks
                .iter()
                .filter(|chunk| chunk.active(now))
                .map(|chunk| {
                    let (opacity, softness) = chunk.frame(now);
                    TextFocus {
                        bytes: chunk.bytes.clone(),
                        opacity,
                        softness: px(softness),
                    }
                })
                .collect();
            if !spans.is_empty() {
                self.focus.replace(Some(FocusCursor {
                    spans,
                    index: 0,
                    offset: 0,
                }));
            }
        }
        None
    }

    pub(super) fn focus_text(&self, text: StyledText, len: usize) -> StyledText {
        let mut focus = self.focus.borrow_mut();
        let Some(focus) = focus.as_mut() else {
            return text;
        };
        let start = focus.offset;
        focus.offset += len;
        let spans = &focus.spans[focus.index..];
        let first = spans.partition_point(|span| span.bytes.end <= start);
        focus.index += first;
        let spans = &spans[first..];
        let count = spans.partition_point(|span| span.bytes.start < focus.offset);
        if count == 0 {
            return text;
        }
        let spans = spans[..count]
            .iter()
            .map(|span| TextFocus {
                bytes: span.bytes.start.saturating_sub(start)
                    ..span.bytes.end.min(focus.offset) - start,
                opacity: span.opacity,
                softness: span.softness,
            })
            .collect();
        text.with_text_focus(spans, request)
    }

    pub(super) fn skip_focus_bytes(&self, len: usize) {
        if let Some(focus) = self.focus.borrow_mut().as_mut() {
            focus.offset += len;
        }
    }
}

fn request(window: &Window, cx: &mut App) {
    #[cfg(any(test, feature = "testing"))]
    gpui::frame_stats::count("visible stream focus");
    let _ = motion::request(Rate::Smooth, window, cx);
}

pub(super) fn fade_block(element: Div, opacity: f32) -> Div {
    element.opacity(opacity).relative().child(
        canvas(
            |_, _, _| (),
            |bounds, _, window, cx| {
                if bounds.intersects(&window.content_mask().bounds) {
                    request(window, cx);
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}
