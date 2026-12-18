use crate::buffer::Document;
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldState {
    folded: Vec<Range<usize>>,
}

impl FoldState {
    pub fn folded(&self) -> &[Range<usize>] {
        &self.folded
    }

    pub fn fold_at(&mut self, folds: &[Range<usize>], doc: &Document, head: usize) -> bool {
        let line = doc.line_of(head);
        let open = |fold: &&Range<usize>| !self.folded.contains(fold);
        let candidate = folds
            .iter()
            .filter(open)
            .find(|fold| doc.line_of(fold.start) == line)
            .or_else(|| {
                folds
                    .iter()
                    .filter(open)
                    .filter(|fold| fold.start <= head && head <= fold.end)
                    .max_by_key(|fold| fold.start)
            });
        match candidate {
            Some(fold) => {
                self.folded.push(fold.clone());
                self.folded.sort_by_key(|fold| fold.start);
                true
            }
            None => false,
        }
    }

    pub fn unfold_at(&mut self, doc: &Document, head: usize) -> bool {
        let line = doc.line_of(head);
        let before = self.folded.len();
        self.folded.retain(|fold| {
            let start_line = doc.line_of(fold.start);
            let end_line = doc.line_of(fold.end);
            !(start_line <= line && line <= end_line)
        });
        before != self.folded.len()
    }

    pub fn fold_all(&mut self, folds: &[Range<usize>]) {
        self.folded = folds.to_vec();
    }

    pub fn unfold_all(&mut self) {
        self.folded.clear();
    }

    pub fn toggle(&mut self, fold: Range<usize>) {
        if let Some(index) = self.folded.iter().position(|open| *open == fold) {
            self.folded.remove(index);
        } else {
            self.folded.push(fold);
            self.folded.sort_by_key(|fold| fold.start);
        }
    }

    pub fn hides_line(&self, doc: &Document, line: usize) -> bool {
        self.folded
            .iter()
            .any(|fold| doc.line_of(fold.start) < line && line <= doc.line_of(fold.end))
    }

    pub fn map(&mut self, edit: Range<usize>, inserted: usize) {
        self.folded.retain_mut(|fold| {
            if edit.end <= fold.start {
                let shift = |at: usize| at - (edit.end - edit.start) + inserted;
                *fold = shift(fold.start)..shift(fold.end);
                true
            } else {
                edit.start >= fold.end
            }
        });
    }
}
