use std::ops::Range;

use gpui::Hsla;

pub(super) type ColoredMarks = Vec<(Range<usize>, Hsla)>;

pub(super) struct InlineFind {
    marks: ColoredMarks,
    offset: usize,
}

impl InlineFind {
    pub(super) fn new(marks: ColoredMarks) -> Self {
        Self { marks, offset: 0 }
    }

    pub(super) fn take(&mut self, len: usize) -> ColoredMarks {
        let start = self.offset;
        let end = start + len;
        self.offset = end;
        self.marks
            .iter()
            .filter_map(|(range, color)| {
                let from = range.start.max(start);
                let to = range.end.min(end);
                (from < to).then(|| (from - start..to - start, *color))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_spanning_match_keeps_its_color_across_all_visible_fragments() {
        let color = Hsla::default();
        let mut find = InlineFind::new(vec![(5..13, color)]);
        assert_eq!(find.take(7), [(5..7, color)]);
        assert_eq!(find.take(0), []);
        assert_eq!(find.take(5), [(0..5, color)]);
        assert_eq!(find.take(6), [(0..1, color)]);
        assert_eq!(find.take(4), []);
    }
}
