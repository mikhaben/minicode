use std::ops::Range;
use std::sync::Arc;

use gpui::{Div, Font, Styled, TextRun, prelude::FluentBuilder, px};

use super::{Block, Context, code_runs};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub first: bool,
    pub last: bool,
    pub offset: usize,
    pub whole_code: Option<Arc<str>>,
    pub whole_table: Option<Arc<Block>>,
}

impl Piece {
    pub(super) fn frame(&self, frame: Div) -> Div {
        frame
            .when(!self.first, |frame| {
                frame.rounded_t(px(0.)).border_t(px(0.))
            })
            .when(!self.last, |frame| frame.rounded_b(px(0.)).border_b(px(0.)))
    }
}

pub(super) fn strip_newline(code: &str) -> &str {
    code.strip_suffix('\n').unwrap_or(code)
}

pub(super) fn trim_newlines(code: &str) -> &str {
    code.trim_end_matches('\n')
}

pub(super) fn opens(piece: Option<&Piece>) -> bool {
    piece.is_none_or(|piece| piece.first)
}

pub(super) fn closes(piece: Option<&Piece>) -> bool {
    piece.is_none_or(|piece| piece.last)
}

pub(super) fn line_bytes(text: &str, lines: Range<usize>) -> Range<usize> {
    let mut start = text.len();
    let mut end = text.len();
    let mut at = 0;
    for (index, line) in text.split('\n').enumerate() {
        if index == lines.start {
            start = at;
        }
        if index + 1 == lines.end {
            end = at + line.len();
            break;
        }
        at += line.len() + 1;
    }
    start.min(end)..end
}

pub(super) fn slice_runs(runs: &[TextRun], bytes: Range<usize>) -> Vec<TextRun> {
    let mut at = 0;
    let mut sliced = Vec::new();
    for run in runs {
        let (from, to) = (at.max(bytes.start), (at + run.len).min(bytes.end));
        if from < to {
            sliced.push(TextRun {
                len: to - from,
                ..run.clone()
            });
        }
        at += run.len;
        if at >= bytes.end {
            break;
        }
    }
    sliced
}

impl Context<'_> {
    pub(super) fn code_text(
        &self,
        language: Option<&str>,
        code: &str,
        piece: Option<&Piece>,
        font: Font,
        trim: fn(&str) -> &str,
    ) -> (String, Vec<TextRun>) {
        let look = &self.look.code;
        let whole = piece.and_then(|piece| Some((piece, piece.whole_code.as_ref()?)));
        let Some((piece, whole)) = whole else {
            let shown = trim(code).to_owned();
            let runs = code_runs(
                look,
                &mut self.highlights.borrow_mut().0,
                font,
                language,
                &shown,
            );
            return (shown, runs);
        };
        let shown = trim(whole);
        let runs = code_runs(
            look,
            &mut self.highlights.borrow_mut().0,
            font,
            language,
            shown,
        );
        let lines = trim(code).split('\n').count();
        let bytes = line_bytes(shown, piece.offset..piece.offset + lines);
        (shown[bytes.clone()].to_owned(), slice_runs(&runs, bytes))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Hsla, font};

    use super::*;

    fn run(len: usize, color: Hsla) -> TextRun {
        TextRun {
            len,
            font: font("Mono"),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    #[test]
    fn a_line_range_names_its_bytes_without_the_closing_newline() {
        let text = "one\ntwo\nthree\nfour";
        assert_eq!(&text[line_bytes(text, 0..2)], "one\ntwo");
        assert_eq!(&text[line_bytes(text, 1..3)], "two\nthree");
        assert_eq!(&text[line_bytes(text, 3..4)], "four");
    }

    #[test]
    fn sliced_runs_cover_exactly_the_slice_with_each_run_keeping_its_colour() {
        let (red, blue) = (gpui::red(), gpui::blue());
        let runs = [run(4, red), run(4, blue), run(4, red)];
        let sliced = slice_runs(&runs, 2..9);
        assert_eq!(
            sliced
                .iter()
                .map(|run| (run.len, run.color))
                .collect::<Vec<_>>(),
            [(2, red), (4, blue), (1, red)]
        );
    }
}
