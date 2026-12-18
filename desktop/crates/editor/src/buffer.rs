pub use minicode_app_client::rules::line_endings::{
    LineEnding, detect_line_ending, normalize_line_breaks, restore_line_ending,
};
use ropey::Rope;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(pub u64);

impl Revision {
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Document(Rope);

impl Document {
    pub fn from_text(text: &str) -> Self {
        Self(Rope::from_str(text))
    }

    pub fn rope(&self) -> &Rope {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.0.len_bytes() == 0
    }

    pub fn line_count(&self) -> usize {
        self.0.len_lines()
    }

    pub fn text(&self) -> String {
        self.0.to_string()
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.0.byte_slice(range).to_string()
    }

    pub fn with_line_ending(&self, ending: LineEnding) -> String {
        restore_line_ending(&self.text(), ending)
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.0.byte_to_line(offset.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.0.line_to_byte(line.min(self.0.len_lines()))
    }

    pub fn line_end(&self, line: usize) -> usize {
        let next = line + 1;
        if next >= self.0.len_lines() {
            self.len()
        } else {
            self.0.line_to_byte(next) - 1
        }
    }

    pub fn line_range(&self, line: usize) -> Range<usize> {
        self.line_start(line)..self.line_end(line)
    }

    pub fn line_text(&self, line: usize) -> String {
        self.slice(self.line_range(line))
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        if offset >= self.len() {
            return None;
        }
        Some(self.0.char(self.0.byte_to_char(offset)))
    }

    pub fn char_before(&self, offset: usize) -> Option<char> {
        if offset == 0 || offset > self.len() {
            return None;
        }
        Some(self.0.char(self.0.byte_to_char(offset) - 1))
    }

    pub fn next_char_boundary(&self, offset: usize) -> usize {
        self.char_at(offset)
            .map_or(self.len(), |ch| offset + ch.len_utf8())
    }

    pub fn prev_char_boundary(&self, offset: usize) -> usize {
        self.char_before(offset)
            .map_or(0, |ch| offset - ch.len_utf8())
    }

    pub fn to_utf16(&self, offset: usize) -> usize {
        let char_index = self.0.byte_to_char(offset.min(self.len()));
        self.0.char_to_utf16_cu(char_index)
    }

    pub fn from_utf16(&self, unit: usize) -> usize {
        let unit = unit.min(self.0.len_utf16_cu());
        self.0.char_to_byte(self.0.utf16_cu_to_char(unit))
    }

    pub fn len_utf16(&self) -> usize {
        self.0.len_utf16_cu()
    }

    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str) {
        let start = self.0.byte_to_char(range.start);
        let end = self.0.byte_to_char(range.end);
        self.0.remove(start..end);
        self.0.insert(start, text);
    }
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.0.len_bytes() == other.0.len_bytes() && self.0 == other.0
    }
}

impl Eq for Document {}
