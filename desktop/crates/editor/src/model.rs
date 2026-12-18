use crate::buffer::{Document, LineEnding, Revision, detect_line_ending, normalize_line_breaks};
use crate::comments::CommentTokens;
use crate::history::{Change, EditKind, History};
use crate::selection::Selection;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub range: Range<usize>,
    pub inserted: usize,
    pub line: usize,
    pub removed_lines: usize,
    pub inserted_lines: usize,
    pub range16: Range<usize>,
    pub inserted16: usize,
    pub len16: usize,
}

pub const INDENT_UNIT: &str = "  ";
pub const TAB_SIZE: usize = 4;

pub struct EditorModel {
    pub(crate) doc: Document,
    line_ending: LineEnding,
    revision: Revision,
    pub(crate) selection: Selection,
    pub(crate) goal_column: Option<usize>,
    history: History,
    saved: Document,
    clock: Arc<dyn Clock>,
    pub(crate) comments: CommentTokens,
    applied: Vec<Applied>,
}

impl EditorModel {
    pub fn new(text: &str) -> Self {
        Self::with_clock(text, Arc::new(SystemClock))
    }

    pub fn with_clock(text: &str, clock: Arc<dyn Clock>) -> Self {
        let doc = Document::from_text(&normalize_line_breaks(text));
        Self {
            saved: doc.clone(),
            doc,
            line_ending: detect_line_ending(text),
            revision: Revision::default(),
            selection: Selection::default(),
            goal_column: None,
            history: History::default(),
            clock,
            comments: CommentTokens::default(),
            applied: Vec::new(),
        }
    }

    pub fn set_comment_tokens(&mut self, tokens: CommentTokens) {
        self.comments = tokens;
    }

    pub fn text(&self) -> String {
        self.doc.text()
    }

    pub fn document(&self) -> Document {
        self.doc.clone()
    }

    pub fn doc(&self) -> &Document {
        &self.doc
    }

    pub fn len(&self) -> usize {
        self.doc.len()
    }

    pub fn is_empty(&self) -> bool {
        self.doc.is_empty()
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn text_for_disk(&self) -> String {
        self.doc.with_line_ending(self.line_ending)
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = selection.clamp(self.doc.len());
        self.goal_column = None;
        self.history.break_group();
    }

    pub fn selected_text(&self) -> String {
        self.doc.slice(self.selection.range())
    }

    pub fn mark_saved(&mut self, doc: Document) {
        self.saved = doc;
    }

    pub fn saved(&self) -> &Document {
        &self.saved
    }

    pub fn is_dirty(&self) -> bool {
        self.doc != self.saved
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn to_utf16(&self, offset: usize) -> usize {
        self.doc.to_utf16(offset)
    }

    pub fn from_utf16(&self, unit: usize) -> usize {
        self.doc.from_utf16(unit)
    }

    pub fn edit(&mut self, edits: Vec<(Range<usize>, String)>, after: Selection, kind: EditKind) {
        let changes = self.apply_edits(edits);
        if changes.is_empty() {
            self.selection = after.clamp(self.doc.len());
            return;
        }
        let before = self.selection;
        self.selection = after.clamp(self.doc.len());
        self.goal_column = None;
        let now = self.clock.now();
        self.history
            .record(changes, kind, before, self.selection, now);
    }

    pub fn replace_selection(&mut self, text: &str, kind: EditKind) {
        let text = normalize_line_breaks(text);
        let range = self.selection.range();
        let caret = range.start + text.len();
        self.edit(vec![(range, text)], Selection::cursor(caret), kind);
    }

    pub fn insert(&mut self, text: &str) {
        self.replace_selection(text, EditKind::Input);
    }

    pub fn replace_from_disk(&mut self, text: &str) -> bool {
        let target = normalize_line_breaks(text);
        let current = self.doc.text();
        if current == target {
            return false;
        }
        let prefix = common_prefix(&current, &target);
        let suffix = common_suffix(&current[prefix..], &target[prefix..]);
        let removed = prefix..current.len() - suffix;
        let inserted = &target[prefix..target.len() - suffix];
        self.record_applied(removed.clone(), inserted);
        self.doc.replace(removed.clone(), inserted);
        self.selection = self
            .selection
            .map_through(removed, inserted.len())
            .clamp(self.doc.len());
        self.line_ending = detect_line_ending(text);
        self.revision = self.revision.next();
        self.history.break_group();
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(group) = self.history.pop_undo() else {
            return false;
        };
        for change in group.changes.iter().rev() {
            self.apply_change(&change.inverse());
        }
        self.selection = group.before.clamp(self.doc.len());
        self.goal_column = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(group) = self.history.pop_redo() else {
            return false;
        };
        for change in &group.changes {
            self.apply_change(change);
        }
        self.selection = group.after.clamp(self.doc.len());
        self.goal_column = None;
        true
    }

    fn apply_edits(&mut self, mut edits: Vec<(Range<usize>, String)>) -> Vec<Change> {
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let mut changes = Vec::new();
        for (range, inserted) in edits {
            let range = range.start.min(self.doc.len())..range.end.min(self.doc.len());
            let removed = self.doc.slice(range.clone());
            if removed == inserted {
                continue;
            }
            let change = Change {
                at: range.start,
                removed,
                inserted,
            };
            self.apply_change(&change);
            changes.push(change);
        }
        changes
    }

    pub fn take_applied(&mut self) -> Vec<Applied> {
        std::mem::take(&mut self.applied)
    }

    fn record_applied(&mut self, range: Range<usize>, inserted: &str) {
        let removed_lines = self.doc.line_of(range.end) - self.doc.line_of(range.start);
        self.applied.push(Applied {
            range16: self.doc.to_utf16(range.start)..self.doc.to_utf16(range.end),
            inserted16: inserted.encode_utf16().count(),
            len16: self.doc.len_utf16(),
            line: self.doc.line_of(range.start),
            inserted: inserted.len(),
            removed_lines,
            inserted_lines: inserted.matches('\n').count(),
            range,
        });
    }

    fn apply_change(&mut self, change: &Change) {
        self.record_applied(
            change.at..change.at + change.removed.len(),
            &change.inserted,
        );
        self.doc.replace(
            change.at..change.at + change.removed.len(),
            &change.inserted,
        );
        self.revision = self.revision.next();
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    let mut len = 0;
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            break;
        }
        len += x.len_utf8();
    }
    len
}

fn common_suffix(a: &str, b: &str) -> usize {
    let mut len = 0;
    for (x, y) in a.chars().rev().zip(b.chars().rev()) {
        if x != y {
            break;
        }
        len += x.len_utf8();
    }
    len
}
