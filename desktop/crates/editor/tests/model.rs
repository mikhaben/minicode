use minicode_editor::{
    Clock, EditKind, EditorModel, LineEnding, Motion, Selection, comment_tokens,
};
use minicode_syntax::editor::EditorLanguage as L;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct ManualClock(Mutex<Instant>);

impl ManualClock {
    fn advance(&self, ms: u64) {
        if let Ok(mut now) = self.0.lock() {
            *now += Duration::from_millis(ms);
        }
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        self.0
            .lock()
            .map(|now| *now)
            .unwrap_or_else(|_| Instant::now())
    }
}

fn model(text: &str) -> (EditorModel, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(Mutex::new(Instant::now())));
    (EditorModel::with_clock(text, clock.clone()), clock)
}

fn at_end(model: &mut EditorModel) {
    let len = model.len();
    model.set_selection(Selection::cursor(len));
}

#[test]
fn crlf_file_round_trips_crlf() {
    let (mut m, _) = model("a\r\nb\r\n");
    assert_eq!(m.text(), "a\nb\n");
    assert_eq!(m.line_ending(), LineEnding::CrLf);
    at_end(&mut m);
    m.insert("c");
    assert_eq!(m.text_for_disk(), "a\r\nb\r\nc");
}

#[test]
fn lone_cr_file_keeps_cr() {
    let (m, _) = model("a\rb");
    assert_eq!(m.text(), "a\nb");
    assert_eq!(m.text_for_disk(), "a\rb");
}

#[test]
fn unicode_separators_are_text_on_a_normalized_editor_line() {
    let (m, _) = model("a\u{85}b\u{2028}c\u{2029}d\nend");
    assert_eq!(m.doc().line_count(), 2);
    assert_eq!(m.doc().line_text(0), "a\u{85}b\u{2028}c\u{2029}d");
    assert_eq!(m.doc().line_text(1), "end");
}

#[test]
fn quick_keystrokes_undo_together_but_not_across_a_pause() {
    let (mut m, clock) = model("");
    for ch in ["a", "b", "c"] {
        m.insert(ch);
        clock.advance(100);
    }
    clock.advance(500);
    m.insert("d");
    assert_eq!(m.text(), "abcd");
    assert!(m.undo());
    assert_eq!(m.text(), "abc");
    assert!(m.undo());
    assert_eq!(m.text(), "");
    assert!(m.redo());
    assert_eq!(m.text(), "abc");
}

#[test]
fn moving_the_caret_starts_a_new_undo_group() {
    let (mut m, _) = model("xy");
    m.set_selection(Selection::cursor(1));
    m.insert("a");
    m.set_selection(Selection::cursor(3));
    m.insert("b");
    m.undo();
    assert_eq!(m.text(), "xay");
}

#[test]
fn disk_replace_is_not_undoable_and_bumps_the_revision() {
    let (mut m, _) = model("one\ntwo\n");
    let before = m.revision();
    assert!(m.replace_from_disk("one\n2\n"));
    assert!(m.revision() > before);
    assert_eq!(m.text(), "one\n2\n");
    assert!(!m.undo());
    assert_eq!(m.text(), "one\n2\n");
}

#[test]
fn disk_replace_keeps_the_caret_outside_the_change() {
    let (mut m, _) = model("aaa\nbbb\nccc");
    m.set_selection(Selection::cursor(10));
    m.replace_from_disk("aaa\nB\nccc");
    assert_eq!(m.selection(), Selection::cursor(8));
}

#[test]
fn selection_change_does_not_bump_the_revision() {
    let (mut m, _) = model("abc");
    let before = m.revision();
    m.set_selection(Selection::new(0, 2));
    m.move_caret(Motion::CharRight, false);
    assert_eq!(m.revision(), before);
}

#[test]
fn edit_then_mark_saved_of_the_earlier_document_stays_dirty() {
    let (mut m, _) = model("abc");
    let earlier = m.document();
    at_end(&mut m);
    m.insert("d");
    m.mark_saved(earlier);
    assert!(m.is_dirty());
}

#[test]
fn undo_back_to_the_saved_text_is_clean() {
    let (mut m, _) = model("abc");
    at_end(&mut m);
    m.insert("d");
    assert!(m.is_dirty());
    m.undo();
    assert!(!m.is_dirty());
}

#[test]
fn typing_back_the_saved_text_by_hand_is_clean() {
    let (mut m, clock) = model("abc");
    at_end(&mut m);
    m.insert("d");
    clock.advance(1000);
    m.delete_backward(false);
    assert_eq!(m.text(), "abc");
    assert!(!m.is_dirty());
}

#[test]
fn edit_during_a_save_stays_dirty() {
    let (mut m, _) = model("abc");
    at_end(&mut m);
    m.insert("d");
    let queued = m.document();
    m.insert("e");
    m.mark_saved(queued);
    assert!(m.is_dirty());
}

#[test]
fn alt_down_moves_a_line() {
    let (mut m, _) = model("one\ntwo\nthree");
    m.set_selection(Selection::cursor(1));
    assert!(m.move_lines(true));
    assert_eq!(m.text(), "two\none\nthree");
    assert_eq!(m.selection(), Selection::cursor(5));
    assert!(m.move_lines(false));
    assert_eq!(m.text(), "one\ntwo\nthree");
    assert_eq!(m.selection(), Selection::cursor(1));
}

#[test]
fn shift_alt_down_copies_a_line() {
    let (mut m, _) = model("one\ntwo");
    m.copy_lines(true);
    assert_eq!(m.text(), "one\none\ntwo");
    assert_eq!(m.selection(), Selection::cursor(4));
}

#[test]
fn delete_line_removes_the_line_and_its_break() {
    let (mut m, _) = model("one\ntwo\nthree");
    m.set_selection(Selection::cursor(5));
    m.delete_line();
    assert_eq!(m.text(), "one\nthree");
    assert_eq!(m.selection(), Selection::cursor(5));
    m.set_selection(Selection::cursor(8));
    m.delete_line();
    assert_eq!(m.text(), "one");
}

#[test]
fn mod_slash_toggles_slashes_in_typescript() {
    let (mut m, _) = model("  let a = 1;\n  let b;");
    m.set_comment_tokens(comment_tokens(L::TypeScript));
    m.select_all();
    m.toggle_line_comment();
    assert_eq!(m.text(), "  // let a = 1;\n  // let b;");
    m.toggle_line_comment();
    assert_eq!(m.text(), "  let a = 1;\n  let b;");
}

#[test]
fn mod_slash_toggles_hash_in_python() {
    let (mut m, _) = model("x = 1");
    m.set_comment_tokens(comment_tokens(L::Python));
    m.toggle_line_comment();
    assert_eq!(m.text(), "# x = 1");
    assert_eq!(m.selection(), Selection::cursor(0));
}

#[test]
fn block_comment_wraps_and_unwraps_the_selection() {
    let (mut m, _) = model("a { color: red }");
    m.set_comment_tokens(comment_tokens(L::Css));
    m.set_selection(Selection::new(4, 14));
    m.toggle_block_comment();
    assert_eq!(m.text(), "a { /* color: red */ }");
    m.toggle_block_comment();
    assert_eq!(m.text(), "a { color: red }");
}

#[test]
fn indent_more_and_less_by_two_spaces() {
    let (mut m, _) = model("a\nb");
    m.select_all();
    m.indent_more();
    assert_eq!(m.text(), "  a\n  b");
    m.indent_less();
    assert_eq!(m.text(), "a\nb");
}

#[test]
fn group_motion_skips_a_word_and_its_leading_space() {
    let (mut m, _) = model("foo bar.baz");
    m.move_caret(Motion::GroupRight, false);
    assert_eq!(m.selection().head, 3);
    m.move_caret(Motion::GroupRight, false);
    assert_eq!(m.selection().head, 7);
    m.move_caret(Motion::GroupLeft, true);
    assert_eq!(m.selection(), Selection::new(7, 4));
}

#[test]
fn vertical_motion_keeps_the_goal_column() {
    let (mut m, _) = model("abcdef\nab\nabcdef");
    m.set_selection(Selection::cursor(5));
    m.move_caret(Motion::LineDown, false);
    assert_eq!(m.selection().head, 9);
    m.move_caret(Motion::LineDown, false);
    assert_eq!(m.selection().head, 15);
}

#[test]
fn escape_simplifies_and_add_cursor_does_nothing() {
    let (mut m, _) = model("abc");
    m.set_selection(Selection::new(0, 2));
    m.add_cursor_vertically(true);
    assert_eq!(m.selection(), Selection::new(0, 2));
    m.simplify_selection();
    assert_eq!(m.selection(), Selection::cursor(2));
}

#[test]
fn copy_without_selection_is_line_wise_and_pastes_above() {
    let (mut m, _) = model("one\ntwo");
    m.set_selection(Selection::cursor(5));
    let clip = m.copy();
    assert!(clip.line_wise);
    m.paste(&clip);
    assert_eq!(m.text(), "one\ntwo\ntwo");
}

#[test]
fn utf16_offsets_count_surrogate_pairs() {
    let (m, _) = model("a😀b");
    assert_eq!(m.to_utf16(5), 3);
    assert_eq!(m.from_utf16(3), 5);
}

#[test]
fn backspace_merges_into_one_delete_group() {
    let (mut m, _) = model("abcd");
    at_end(&mut m);
    m.delete_backward(false);
    m.delete_backward(false);
    assert_eq!(m.text(), "ab");
    m.undo();
    assert_eq!(m.text(), "abcd");
    m.replace_selection("", EditKind::Delete);
}
