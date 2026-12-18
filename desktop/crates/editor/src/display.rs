use crate::buffer::Document;
use crate::commands::leading_columns;
use crate::model::TAB_SIZE;
use std::ops::Range;

pub const MAX_WRAP_INDENT: usize = 40;
pub const FOLD_PLACEHOLDER: &str = "…";
const SPECIAL_DOT: char = '\u{2022}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    Text,
    Tab,
    Special,
    Fold,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub source: Range<usize>,
    pub display: Range<usize>,
    pub piece: Piece,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DisplayLine {
    pub line: usize,
    pub source: Range<usize>,
    pub text: String,
    pub segments: Vec<Segment>,
    pub indent_columns: usize,
}

pub fn is_special(ch: char) -> bool {
    matches!(ch,
        '\u{0}'..='\u{8}'
        | '\u{a}'..='\u{1f}'
        | '\u{7f}'..='\u{9f}'
        | '\u{ad}'
        | '\u{61c}'
        | '\u{200b}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{2028}'
        | '\u{2029}'
        | '\u{202d}'
        | '\u{202e}'
        | '\u{2066}'
        | '\u{2067}'
        | '\u{2069}'
        | '\u{feff}'
        | '\u{fff9}'..='\u{fffc}')
}

pub fn special_placeholder(ch: char) -> char {
    let code = ch as u32;
    if code >= 32 {
        SPECIAL_DOT
    } else if code == 10 {
        '\u{2424}'
    } else {
        char::from_u32(0x2400 + code).unwrap_or(SPECIAL_DOT)
    }
}

impl DisplayLine {
    pub fn build(doc: &Document, line: usize, folded: &[Range<usize>]) -> Self {
        let start = doc.line_start(line);
        let mut end = doc.line_end(line);
        let mut out = DisplayLine {
            line,
            indent_columns: leading_columns(&doc.slice(start..end)).min(MAX_WRAP_INDENT),
            ..Self::default()
        };
        let mut at = start;
        let mut column = 0;
        loop {
            let fold = folded
                .iter()
                .find(|fold| fold.start >= at && fold.start <= end && fold.end > fold.start);
            let stop = fold.map_or(end, |fold| fold.start);
            out.push_text(&doc.slice(at..stop), at, &mut column);
            match fold {
                Some(fold) => {
                    let display = out.text.len();
                    out.text.push_str(FOLD_PLACEHOLDER);
                    column += 1;
                    out.segments.push(Segment {
                        source: fold.clone(),
                        display: display..out.text.len(),
                        piece: Piece::Fold,
                    });
                    at = fold.end;
                    end = doc.line_end(doc.line_of(fold.end));
                }
                None => break,
            }
        }
        out.source = start..end;
        out
    }

    fn push_text(&mut self, text: &str, from: usize, column: &mut usize) {
        let mut run: Option<(usize, usize)> = None;
        let flush = |line: &mut Self, run: &mut Option<(usize, usize)>, to: usize| {
            if let Some((source, display)) = run.take() {
                line.segments.push(Segment {
                    source: source..to,
                    display: display..line.text.len(),
                    piece: Piece::Text,
                });
            }
        };
        for (index, ch) in text.char_indices() {
            let source = from + index;
            if ch == '\t' || is_special(ch) {
                flush(self, &mut run, source);
                let display = self.text.len();
                let piece = if ch == '\t' {
                    let width = TAB_SIZE - *column % TAB_SIZE;
                    self.text.extend(std::iter::repeat_n(' ', width));
                    *column += width;
                    Piece::Tab
                } else {
                    self.text.push(special_placeholder(ch));
                    *column += 1;
                    Piece::Special
                };
                self.segments.push(Segment {
                    source: source..source + ch.len_utf8(),
                    display: display..self.text.len(),
                    piece,
                });
                continue;
            }
            if run.is_none() {
                run = Some((source, self.text.len()));
            }
            self.text.push(ch);
            *column += 1;
        }
        flush(self, &mut run, from + text.len());
    }

    pub fn to_display(&self, offset: usize) -> usize {
        for segment in &self.segments {
            if offset < segment.source.start {
                return segment.display.start;
            }
            if offset < segment.source.end || offset == segment.source.start {
                return match segment.piece {
                    Piece::Text => segment.display.start + offset - segment.source.start,
                    _ if offset == segment.source.start => segment.display.start,
                    Piece::Fold => segment.display.start,
                    _ => segment.display.end,
                };
            }
        }
        self.text.len()
    }

    pub fn to_source(&self, display: usize) -> usize {
        for segment in &self.segments {
            if display < segment.display.end || display == segment.display.start {
                if display <= segment.display.start {
                    return segment.source.start;
                }
                return match segment.piece {
                    Piece::Text => segment.source.start + display - segment.display.start,
                    _ => {
                        let middle = (segment.display.start + segment.display.end) / 2;
                        if display < middle || segment.piece == Piece::Fold {
                            segment.source.start
                        } else {
                            segment.source.end
                        }
                    }
                };
            }
        }
        self.source.end
    }

    pub fn contains(&self, offset: usize) -> bool {
        self.source.start <= offset && offset <= self.source.end
    }

    pub fn special(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.segments
            .iter()
            .filter(|segment| segment.piece == Piece::Special)
            .map(|segment| segment.display.clone())
    }

    pub fn fold(&self) -> impl Iterator<Item = &Segment> + '_ {
        self.segments
            .iter()
            .filter(|segment| segment.piece == Piece::Fold)
    }

    pub fn display_range(&self, source: Range<usize>) -> Option<Range<usize>> {
        let start = source.start.max(self.source.start);
        let end = source.end.min(self.source.end);
        (start < end || (source.is_empty() && self.contains(source.start)))
            .then(|| self.to_display(start)..self.to_display(end))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub index: usize,
    pub x: f32,
    pub end: f32,
    pub space: bool,
    pub ideograph: bool,
}

pub fn wrap_rows(glyphs: &[Glyph], first_width: f32, rest_width: f32) -> Vec<usize> {
    let mut rows = vec![0];
    let mut row_start = 0;
    let mut row_x = 0.;
    let mut limit = first_width;
    let mut candidate: Option<(usize, f32)> = None;
    let mut after_space = false;
    for glyph in glyphs {
        if glyph.space {
            after_space = true;
            continue;
        }
        if after_space || glyph.ideograph {
            candidate = Some((glyph.index, glyph.x));
            after_space = false;
        }
        while glyph.end - row_x > limit && glyph.index > row_start {
            let (index, x) = candidate
                .filter(|(index, _)| *index > row_start)
                .unwrap_or((glyph.index, glyph.x));
            rows.push(index);
            row_start = index;
            row_x = x;
            limit = rest_width;
            candidate = None;
        }
    }
    rows
}
