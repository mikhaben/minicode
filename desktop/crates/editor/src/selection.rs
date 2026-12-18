use crate::buffer::Document;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn cursor(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn clamp(self, len: usize) -> Self {
        Self::new(self.anchor.min(len), self.head.min(len))
    }

    pub fn map_through(self, edit: Range<usize>, inserted: usize) -> Self {
        let map = |at: usize| {
            if at <= edit.start {
                at
            } else if at >= edit.end {
                at - (edit.end - edit.start) + inserted
            } else {
                edit.start + inserted
            }
        };
        Self::new(map(self.anchor), map(self.head))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Other,
}

fn class(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Space
    } else if ch.is_alphanumeric() || ch == '_' || ch == '$' {
        CharClass::Word
    } else {
        CharClass::Other
    }
}

pub fn next_grapheme(doc: &Document, at: usize) -> usize {
    let line = doc.line_of(at);
    let range = doc.line_range(line);
    if at >= range.end {
        return doc.next_char_boundary(at);
    }
    let text = doc.slice(at..range.end);
    text.grapheme_indices(true)
        .nth(1)
        .map_or(range.end, |(index, _)| at + index)
}

pub fn prev_grapheme(doc: &Document, at: usize) -> usize {
    let line = doc.line_of(at);
    let range = doc.line_range(line);
    if at <= range.start {
        return doc.prev_char_boundary(at);
    }
    let text = doc.slice(range.start..at);
    text.grapheme_indices(true)
        .next_back()
        .map_or(range.start, |(index, _)| range.start + index)
}

pub fn group_forward(doc: &Document, at: usize) -> usize {
    let line_end = doc.line_end(doc.line_of(at));
    if at >= line_end {
        return doc.next_char_boundary(at);
    }
    let mut pos = at;
    let mut group: Option<CharClass> = None;
    while pos < line_end {
        let Some(ch) = doc.char_at(pos) else { break };
        let kind = class(ch);
        match group {
            None if kind == CharClass::Space => {}
            None => group = Some(kind),
            Some(current) if current != kind => break,
            Some(_) => {}
        }
        pos += ch.len_utf8();
    }
    pos
}

pub fn group_backward(doc: &Document, at: usize) -> usize {
    let line_start = doc.line_start(doc.line_of(at));
    if at <= line_start {
        return doc.prev_char_boundary(at);
    }
    let mut pos = at;
    let mut group: Option<CharClass> = None;
    while pos > line_start {
        let Some(ch) = doc.char_before(pos) else {
            break;
        };
        let kind = class(ch);
        match group {
            None if kind == CharClass::Space => {}
            None => group = Some(kind),
            Some(current) if current != kind => break,
            Some(_) => {}
        }
        pos -= ch.len_utf8();
    }
    pos
}

pub fn word_at(doc: &Document, at: usize) -> Range<usize> {
    let range = doc.line_range(doc.line_of(at));
    let is_word = |ch: char| class(ch) == CharClass::Word;
    let mut start = at;
    while start > range.start && doc.char_before(start).is_some_and(is_word) {
        start = doc.prev_char_boundary(start);
    }
    let mut end = at;
    while end < range.end && doc.char_at(end).is_some_and(is_word) {
        end = doc.next_char_boundary(end);
    }
    if start == end {
        return at..next_grapheme(doc, at).min(range.end);
    }
    start..end
}

pub fn column_of(doc: &Document, at: usize) -> usize {
    let start = doc.line_start(doc.line_of(at));
    doc.slice(start..at).chars().count()
}

pub fn offset_at_column(doc: &Document, line: usize, column: usize) -> usize {
    let range = doc.line_range(line);
    let text = doc.slice(range.clone());
    text.char_indices()
        .nth(column)
        .map_or(range.end, |(index, _)| range.start + index)
}
