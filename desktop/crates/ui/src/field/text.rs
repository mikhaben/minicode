use std::collections::VecDeque;
use std::ops::Range;

use minicode_display::text::utf16_len;
use unicode_segmentation::UnicodeSegmentation;

const UNDO_HISTORY_BYTES: usize = minicode_protocol::MAX_FRAME_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub range: Range<usize>,
    pub direction: Direction,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            range: at..at,
            direction: Direction::None,
        }
    }

    pub fn head(&self) -> usize {
        match self.direction {
            Direction::Backward => self.range.start,
            Direction::Forward | Direction::None => self.range.end,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

#[derive(Clone, Debug)]
struct Snapshot {
    text: String,
    selection: Selection,
}

impl Snapshot {
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.text.len()
    }
}

#[derive(Clone, Debug)]
struct UndoStep {
    before: Snapshot,
    kind: EditKind,
    end: usize,
}

impl UndoStep {
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.before.text.len()
    }
}

#[derive(Clone, Debug)]
pub struct FieldText {
    text: String,
    selection: Selection,
    marked: Option<Range<usize>>,
    composing_from: Option<Snapshot>,
    undo: VecDeque<UndoStep>,
    redo: VecDeque<Snapshot>,
    history_bytes: usize,
}

impl Default for FieldText {
    fn default() -> Self {
        Self::new(String::new(), Selection::caret(0))
    }
}

impl FieldText {
    pub fn new(text: String, selection: Selection) -> Self {
        let mut field = Self {
            text,
            selection: Selection::caret(0),
            marked: None,
            composing_from: None,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            history_bytes: 0,
        };
        field.selection = field.clamp_selection(selection);
        field
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn len_utf16(&self) -> usize {
        utf16_len(&self.text)
    }

    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    pub fn utf16_offset(&self, byte: usize) -> usize {
        let mut byte = byte.min(self.text.len());
        while !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        utf16_len(&self.text[..byte])
    }

    pub fn chars_before(&self, utf16: usize) -> usize {
        self.text[..self.byte_offset(utf16)].chars().count()
    }

    pub fn utf16_of_char(&self, chars: usize) -> usize {
        self.text.chars().take(chars).map(char::len_utf16).sum()
    }

    pub fn byte_offset(&self, utf16: usize) -> usize {
        let mut units = 0;
        for (index, character) in self.text.char_indices() {
            if units >= utf16 {
                return index;
            }
            units += character.len_utf16();
        }
        self.text.len()
    }

    fn clamp(&self, range: Range<usize>) -> Range<usize> {
        let length = self.len_utf16();
        let start = self.snap(range.start.min(length));
        let end = self.snap(range.end.min(length)).max(start);
        start..end
    }

    fn snap(&self, utf16: usize) -> usize {
        utf16_len(&self.text[..self.byte_offset(utf16)])
    }

    fn clamp_selection(&self, selection: Selection) -> Selection {
        Selection {
            range: self.clamp(selection.range),
            direction: selection.direction,
        }
    }

    pub fn text_for_range(&self, range: Range<usize>) -> (String, Range<usize>) {
        let range = self.clamp(range);
        let text = self.text[self.byte_offset(range.start)..self.byte_offset(range.end)].to_owned();
        (text, range)
    }

    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = self.clamp_selection(selection);
        self.close_typing_group();
    }

    fn close_typing_group(&mut self) {
        if let Some(step) = self.undo.back_mut() {
            step.kind = EditKind::Other;
        }
    }

    fn splice(&mut self, range: Range<usize>, inserted: &str) -> Range<usize> {
        let start = self.byte_offset(range.start);
        let end = self.byte_offset(range.end);
        self.text.replace_range(start..end, inserted);
        range.start..range.start + utf16_len(inserted)
    }

    fn record(&mut self, before: Snapshot, kind: EditKind, end: usize) {
        self.clear_redo();
        let continues = before.selection.range.is_empty()
            && kind != EditKind::Other
            && matches!(self.undo.back(), Some(last) if last.kind == kind && last.end == before.selection.head());
        match self.undo.back_mut() {
            Some(last) if continues => last.end = end,
            _ => self.push_undo(UndoStep { before, kind, end }),
        }
    }

    fn clear_redo(&mut self) {
        for snapshot in self.redo.drain(..) {
            self.history_bytes -= snapshot.bytes();
        }
    }

    fn push_undo(&mut self, step: UndoStep) {
        self.history_bytes += step.bytes();
        self.undo.push_back(step);
        self.trim_history();
    }

    fn trim_history(&mut self) {
        let asked = self.history_bytes;
        while self.history_bytes > UNDO_HISTORY_BYTES {
            let removed = if self.undo.len() > 1 {
                self.undo.pop_front().map(|step| step.bytes())
            } else if self.redo.len() > 1 {
                self.redo.remove(1).map(|snapshot| snapshot.bytes())
            } else {
                None
            };
            let Some(removed) = removed else {
                break;
            };
            self.history_bytes -= removed;
        }
        if self.history_bytes < asked {
            eprintln!(
                "Discarded older text history: undo_history_bytes={UNDO_HISTORY_BYTES}, asked for {asked}"
            );
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            selection: self.selection.clone(),
        }
    }

    pub fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str) {
        let target = self.clamp(
            range
                .or_else(|| self.marked.clone())
                .unwrap_or_else(|| self.selection.range.clone()),
        );
        let composed_from = self.composing_from.take();
        let was_composing = self.marked.take().is_some() || composed_from.is_some();
        let before = composed_from.unwrap_or_else(|| self.snapshot());
        let inserted = self.splice(target.clone(), text);
        self.selection = Selection::caret(inserted.end);
        let kind = if was_composing || text.chars().count() != 1 || !target.is_empty() {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        self.record(before, kind, inserted.end);
    }

    pub fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected_within: Option<Range<usize>>,
    ) {
        let target = self.clamp(
            range
                .or_else(|| self.marked.clone())
                .unwrap_or_else(|| self.selection.range.clone()),
        );
        if self.composing_from.is_none() {
            self.composing_from = Some(self.snapshot());
        }
        let inserted = self.splice(target, text);
        self.marked = (!inserted.is_empty()).then(|| inserted.clone());
        let within = selected_within.unwrap_or(inserted.len()..inserted.len());
        let start = (inserted.start + within.start).min(inserted.end);
        let end = (inserted.start + within.end).min(inserted.end).max(start);
        self.selection = Selection {
            range: self.clamp(start..end),
            direction: Direction::None,
        };
        self.clear_redo();
    }

    pub fn unmark_text(&mut self) {
        if self.marked.take().is_some()
            && let Some(before) = self.composing_from.take()
        {
            let end = self.selection.head();
            self.record(before, EditKind::Other, end);
        }
    }

    pub fn delete_backward(&mut self) {
        let range = if self.selection.range.is_empty() {
            let head = self.selection.head();
            if head == 0 {
                return;
            }
            self.previous_grapheme(head)..head
        } else {
            self.selection.range.clone()
        };
        self.delete(range, EditKind::Deleting);
    }

    pub fn delete_forward(&mut self) {
        let range = if self.selection.range.is_empty() {
            let head = self.selection.head();
            if head == self.len_utf16() {
                return;
            }
            head..self.next_grapheme(head)
        } else {
            self.selection.range.clone()
        };
        self.delete(range, EditKind::Other);
    }

    fn delete(&mut self, range: Range<usize>, kind: EditKind) {
        let before = self.snapshot();
        let kind = if self.selection.range.is_empty() {
            kind
        } else {
            EditKind::Other
        };
        self.splice(range.clone(), "");
        self.selection = Selection::caret(range.start);
        self.record(before, kind, range.start);
    }

    pub fn previous_grapheme(&self, utf16: usize) -> usize {
        let byte = self.byte_offset(utf16);
        let start = self.text[..byte]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index);
        self.utf16_offset(start)
    }

    pub fn next_grapheme(&self, utf16: usize) -> usize {
        let byte = self.byte_offset(utf16);
        let end = self.text[byte..]
            .graphemes(true)
            .next()
            .map_or(byte, |grapheme| byte + grapheme.len());
        self.utf16_offset(end)
    }

    pub fn previous_word_start(&self, utf16: usize) -> usize {
        let byte = self.byte_offset(utf16);
        let start = self
            .text
            .unicode_word_indices()
            .map(|(index, _)| index)
            .take_while(|index| *index < byte)
            .last()
            .unwrap_or(0);
        self.utf16_offset(start)
    }

    pub fn next_word_end(&self, utf16: usize) -> usize {
        let byte = self.byte_offset(utf16);
        let end = self
            .text
            .unicode_word_indices()
            .map(|(index, word)| index + word.len())
            .find(|end| *end > byte)
            .unwrap_or(self.text.len());
        self.utf16_offset(end)
    }

    pub fn word_at(&self, utf16: usize) -> Range<usize> {
        let byte = self.byte_offset(utf16);
        self.text
            .split_word_bound_indices()
            .find(|(index, word)| byte >= *index && byte < index + word.len())
            .map_or(utf16..utf16, |(index, word)| {
                self.utf16_offset(index)..self.utf16_offset(index + word.len())
            })
    }

    pub fn line_at(&self, utf16: usize) -> Range<usize> {
        let byte = self.byte_offset(utf16);
        let start = self.text[..byte].rfind('\n').map_or(0, |index| index + 1);
        let end = self.text[byte..]
            .find('\n')
            .map_or(self.text.len(), |index| byte + index);
        self.utf16_offset(start)..self.utf16_offset(end)
    }

    pub fn move_to(&mut self, utf16: usize) {
        self.set_selection(Selection::caret(utf16));
    }

    pub fn select_to(&mut self, utf16: usize) {
        let anchor = match self.selection.direction {
            Direction::Backward => self.selection.range.end,
            Direction::Forward | Direction::None => self.selection.range.start,
        };
        let head = self.snap(utf16.min(self.len_utf16()));
        let selection = match head.cmp(&anchor) {
            std::cmp::Ordering::Less => Selection {
                range: head..anchor,
                direction: Direction::Backward,
            },
            std::cmp::Ordering::Equal => Selection::caret(head),
            std::cmp::Ordering::Greater => Selection {
                range: anchor..head,
                direction: Direction::Forward,
            },
        };
        self.set_selection(selection);
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection {
            range: 0..self.len_utf16(),
            direction: Direction::Forward,
        });
    }

    pub fn set_text(&mut self, text: String) {
        let end = utf16_len(&text);
        *self = Self::new(text, Selection::caret(end));
    }

    pub fn take(&mut self) -> String {
        std::mem::take(self).text
    }

    pub fn paste(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let before = self.snapshot();
        self.marked = None;
        self.composing_from = None;
        let inserted = self.splice(self.selection.range.clone(), &normalized);
        self.selection = Selection::caret(inserted.end);
        self.record(before, EditKind::Other, inserted.end);
    }

    pub fn undo(&mut self) -> bool {
        if self.marked.is_some() {
            return false;
        }
        let Some(step) = self.undo.pop_back() else {
            return false;
        };
        self.history_bytes -= step.bytes();
        let current = self.snapshot();
        self.history_bytes += current.bytes();
        self.redo.push_back(current);
        self.text = step.before.text;
        self.selection = step.before.selection;
        self.trim_history();
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.marked.is_some() {
            return false;
        }
        let Some(next) = self.redo.pop_back() else {
            return false;
        };
        self.history_bytes -= next.bytes();
        let before = self.snapshot();
        self.text = next.text;
        self.selection = next.selection;
        self.push_undo(UndoStep {
            before,
            kind: EditKind::Other,
            end: self.selection.head(),
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> FieldText {
        let mut field = FieldText::default();
        for character in text.chars() {
            field.replace_text_in_range(None, &character.to_string());
        }
        field
    }

    #[test]
    fn utf16_ranges_from_the_platform_land_on_the_right_characters() {
        let mut field = FieldText::new("a😀é漢b".into(), Selection::caret(0));
        assert_eq!(field.len_utf16(), 6);
        assert_eq!(field.text_for_range(1..3).0, "😀");
        field.replace_text_in_range(Some(3..5), "x");
        assert_eq!(field.text(), "a😀xb");
        assert_eq!(field.selection(), &Selection::caret(4));
    }

    #[test]
    fn a_range_inside_a_surrogate_pair_snaps_to_a_character_boundary() {
        let field = FieldText::new("a😀b".into(), Selection::caret(2));
        assert_eq!(field.selection(), &Selection::caret(3));
        assert_eq!(field.text_for_range(2..9), ("b".to_owned(), 3..4));
    }

    #[test]
    fn an_ime_composition_commits_in_place_and_undoes_as_one_step() {
        let mut field = typed("I ");
        field.replace_and_mark_text_in_range(None, "k", None);
        field.replace_and_mark_text_in_range(None, "か", Some(1..1));
        field.replace_and_mark_text_in_range(None, "かん", Some(2..2));
        assert_eq!(field.marked_range(), Some(2..4));
        assert!(!field.undo(), "undo must wait for the composition to end");
        field.replace_text_in_range(None, "漢");
        assert_eq!(field.text(), "I 漢");
        assert_eq!(field.marked_range(), None);
        assert_eq!(field.selection(), &Selection::caret(3));
        assert!(field.undo());
        assert_eq!(field.text(), "I ");
        assert!(field.undo());
        assert_eq!(field.text(), "");
    }

    #[test]
    fn unmarking_keeps_the_composed_text_as_one_undo_step() {
        let mut field = FieldText::default();
        field.replace_and_mark_text_in_range(None, "ㅎ", None);
        field.replace_and_mark_text_in_range(None, "한", None);
        field.unmark_text();
        assert_eq!((field.text(), field.marked_range()), ("한", None));
        assert!(field.undo());
        assert_eq!(field.text(), "");
    }

    #[test]
    fn typing_groups_into_one_undo_step_until_the_caret_moves() {
        let mut field = typed("abc");
        field.set_selection(Selection::caret(1));
        field.replace_text_in_range(None, "X");
        field.replace_text_in_range(None, "Y");
        assert_eq!(field.text(), "aXYbc");
        assert!(field.undo());
        assert_eq!(field.text(), "abc");
        assert!(field.undo());
        assert_eq!(field.text(), "");
        assert!(!field.undo());
    }

    #[test]
    fn backspace_removes_a_whole_emoji_and_backspaces_group_together() {
        let mut field = typed("hi😀");
        field.delete_backward();
        assert_eq!(field.text(), "hi");
        field.delete_backward();
        assert_eq!(field.text(), "h");
        assert!(field.undo());
        assert_eq!(field.text(), "hi😀");
        assert_eq!(field.selection(), &Selection::caret(4));
    }

    #[test]
    fn deleting_a_selection_or_forward_removes_exactly_that_text() {
        let mut field = FieldText::new(
            "hello world".into(),
            Selection {
                range: 5..11,
                direction: Direction::Backward,
            },
        );
        field.delete_backward();
        assert_eq!(field.text(), "hello");
        field.set_selection(Selection::caret(0));
        field.delete_forward();
        assert_eq!(field.text(), "ello");
    }

    #[test]
    fn paste_normalizes_line_endings_and_is_its_own_undo_step() {
        let mut field = typed("a");
        field.paste("one\r\ntwo\rthree");
        assert_eq!(field.text(), "aone\ntwo\nthree");
        field.replace_text_in_range(None, "!");
        assert!(field.undo());
        assert_eq!(field.text(), "aone\ntwo\nthree");
        assert!(field.undo());
        assert_eq!(field.text(), "a");
    }

    #[test]
    fn redo_restores_undone_text_and_a_new_edit_drops_the_redo_history() {
        let mut field = typed("ab");
        field.paste("cd");
        assert!(field.undo());
        assert!(field.redo());
        assert_eq!(field.text(), "abcd");
        assert!(field.undo());
        field.replace_text_in_range(None, "z");
        assert!(!field.redo());
        assert_eq!(field.text(), "abz");
    }

    #[test]
    fn a_large_draft_keeps_its_recent_undo_groups_and_drops_the_oldest() {
        let draft = "x".repeat(1536 * 1024);
        let mut field = FieldText::new(draft.clone(), Selection::caret(draft.len()));
        for suffix in ["one", "two", "three"] {
            field.paste(suffix);
        }
        assert_eq!(&field.text()[draft.len()..], "onetwothree");
        assert!(field.undo());
        assert_eq!(&field.text()[draft.len()..], "onetwo");
        assert!(field.undo());
        assert_eq!(&field.text()[draft.len()..], "one");
        assert!(!field.undo());
        assert!(field.redo());
        assert!(field.redo());
        assert_eq!(&field.text()[draft.len()..], "onetwothree");
        assert_eq!(field.selection(), &Selection::caret(draft.len() + 11));
    }

    #[test]
    fn the_newest_undo_group_can_exceed_the_history_budget() {
        let draft = "x".repeat(4 * 1024 * 1024 + 1);
        let mut field = FieldText::new(draft.clone(), Selection::caret(draft.len()));
        field.paste("one");
        field.paste("two");
        assert!(field.undo());
        assert_eq!(&field.text()[draft.len()..], "one");
        assert!(!field.undo());
        assert!(field.redo());
        assert_eq!(&field.text()[draft.len()..], "onetwo");
    }

    #[test]
    fn trimming_redo_history_keeps_the_newest_text_reachable() {
        let draft = "x".repeat(UNDO_HISTORY_BYTES / 2 - 1000);
        let mut field = FieldText::new(draft.clone(), Selection::caret(draft.len()));
        let first = "a".repeat(100);
        let second = "b".repeat(2000);
        field.paste(&first);
        field.paste(&second);
        assert!(field.undo());
        assert!(field.undo());
        assert_eq!(field.text(), draft);
        assert!(field.history_bytes <= UNDO_HISTORY_BYTES);
        while field.redo() {}
        assert!(
            field.text().len() == draft.len() + first.len() + second.len()
                && field.text().ends_with(&second),
            "redo stopped {} bytes past the draft",
            field.text().len() - draft.len()
        );
    }

    #[test]
    fn the_selection_head_follows_its_direction() {
        let backward = Selection {
            range: 2..5,
            direction: Direction::Backward,
        };
        assert_eq!(backward.head(), 2);
        assert_eq!(
            Selection {
                direction: Direction::Forward,
                ..backward
            }
            .head(),
            5
        );
    }

    #[test]
    fn backspace_removes_a_whole_grapheme_cluster() {
        let family = "👨\u{200d}👩\u{200d}👧";
        let mut field = typed(&format!("a{family}🇺🇦"));
        field.delete_backward();
        assert_eq!(field.text(), format!("a{family}"));
        field.delete_backward();
        assert_eq!(field.text(), "a");
        field.move_to(0);
        assert_eq!(field.next_grapheme(0), 1);
    }

    #[test]
    fn word_and_line_boundaries_skip_spaces_and_punctuation() {
        let field = FieldText::new("one, two  three\nfour".into(), Selection::caret(0));
        assert_eq!(field.next_word_end(0), 3);
        assert_eq!(field.next_word_end(3), 8);
        assert_eq!(field.previous_word_start(10), 5);
        assert_eq!(field.previous_word_start(5), 0);
        assert_eq!(field.word_at(6), 5..8);
        assert_eq!(field.line_at(17), 16..20);
        assert_eq!(field.line_at(2), 0..15);
    }

    #[test]
    fn extending_a_selection_past_its_anchor_flips_its_direction() {
        let mut field = FieldText::new("hello world".into(), Selection::caret(5));
        field.select_to(8);
        assert_eq!(
            field.selection(),
            &Selection {
                range: 5..8,
                direction: Direction::Forward
            }
        );
        field.select_to(2);
        assert_eq!(
            field.selection(),
            &Selection {
                range: 2..5,
                direction: Direction::Backward
            }
        );
        field.select_to(5);
        assert_eq!(field.selection(), &Selection::caret(5));
    }

    #[test]
    fn set_text_and_take_start_a_fresh_history() {
        let mut field = typed("draft");
        field.set_text("restored".into());
        assert_eq!(field.selection(), &Selection::caret(8));
        assert!(!field.undo());
        field.paste(" text");
        assert_eq!(field.take(), "restored text");
        assert_eq!(field.text(), "");
        assert!(!field.undo());
    }
}
