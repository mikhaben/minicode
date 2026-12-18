use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRange {
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
}

pub const MENU_GAP: f32 = 6.;

pub fn selection_range(text: &str, start_line: usize, end_line: usize) -> FileRange {
    FileRange {
        start_line,
        end_line,
        text: text.to_owned(),
    }
}

pub fn menu_visible(head_top: f32, head_bottom: f32, viewport: Range<f32>) -> bool {
    head_bottom > viewport.start && head_top < viewport.end
}
