use crate::history::EditKind;
use crate::model::{EditorModel, INDENT_UNIT, TAB_SIZE};
use crate::selection::{
    Selection, column_of, group_backward, group_forward, next_grapheme, offset_at_column,
    prev_grapheme, word_at,
};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    CharLeft,
    CharRight,
    GroupLeft,
    GroupRight,
    LineUp,
    LineDown,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub text: String,
    pub line_wise: bool,
}

impl EditorModel {
    pub fn move_caret(&mut self, motion: Motion, extend: bool) {
        let selection = self.selection;
        let collapse = !extend && !selection.is_empty();
        let head = match motion {
            Motion::CharLeft if collapse => selection.start(),
            Motion::CharRight if collapse => selection.end(),
            _ => self.motion_target(motion, selection.head),
        };
        let keeps_goal = matches!(motion, Motion::LineUp | Motion::LineDown);
        let goal = self.goal_column;
        self.selection = if extend {
            Selection::new(selection.anchor, head)
        } else {
            Selection::cursor(head)
        };
        self.goal_column = if keeps_goal { goal } else { None };
    }

    fn motion_target(&mut self, motion: Motion, head: usize) -> usize {
        let doc = &self.doc;
        match motion {
            Motion::CharLeft => prev_grapheme(doc, head),
            Motion::CharRight => next_grapheme(doc, head),
            Motion::GroupLeft => group_backward(doc, head),
            Motion::GroupRight => group_forward(doc, head),
            Motion::LineStart => doc.line_start(doc.line_of(head)),
            Motion::LineEnd => doc.line_end(doc.line_of(head)),
            Motion::DocStart => 0,
            Motion::DocEnd => doc.len(),
            Motion::LineUp | Motion::LineDown => {
                let line = doc.line_of(head);
                let goal = *self.goal_column.get_or_insert_with(|| column_of(doc, head));
                if motion == Motion::LineUp {
                    if line == 0 {
                        return 0;
                    }
                    offset_at_column(doc, line - 1, goal)
                } else {
                    if line + 1 >= doc.line_count() {
                        return doc.len();
                    }
                    offset_at_column(doc, line + 1, goal)
                }
            }
        }
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection::new(0, self.doc.len()));
    }

    pub fn simplify_selection(&mut self) {
        let head = self.selection.head;
        self.set_selection(Selection::cursor(head));
    }

    pub fn select_word_at(&mut self, at: usize) {
        let range = word_at(&self.doc, at);
        self.set_selection(Selection::new(range.start, range.end));
    }

    pub fn select_line(&mut self) {
        let lines = self.selected_lines();
        let start = self.doc.line_start(lines.start);
        let end = self.line_end_with_break(lines.end - 1);
        self.set_selection(Selection::new(start, end));
    }

    pub fn delete_backward(&mut self, by_group: bool) {
        self.delete_motion(if by_group {
            Motion::GroupLeft
        } else {
            Motion::CharLeft
        });
    }

    pub fn delete_forward(&mut self, by_group: bool) {
        self.delete_motion(if by_group {
            Motion::GroupRight
        } else {
            Motion::CharRight
        });
    }

    pub fn delete_to_line_start(&mut self) {
        self.delete_motion(Motion::LineStart);
    }

    fn delete_motion(&mut self, motion: Motion) {
        let selection = self.selection;
        let range = if selection.is_empty() {
            let head = selection.head;
            let target = match motion {
                Motion::CharLeft => self.doc.prev_char_boundary(head),
                Motion::LineStart if head == self.doc.line_start(self.doc.line_of(head)) => {
                    self.doc.prev_char_boundary(head)
                }
                _ => self.motion_target(motion, head),
            };
            head.min(target)..head.max(target)
        } else {
            selection.range()
        };
        if range.is_empty() {
            return;
        }
        let at = range.start;
        self.edit(
            vec![(range, String::new())],
            Selection::cursor(at),
            EditKind::Delete,
        );
    }

    pub fn copy(&self) -> Clip {
        if self.selection.is_empty() {
            let line = self.doc.line_of(self.selection.head);
            return Clip {
                text: format!("{}\n", self.doc.line_text(line)),
                line_wise: true,
            };
        }
        Clip {
            text: self.selected_text(),
            line_wise: false,
        }
    }

    pub fn cut(&mut self) -> Clip {
        let clip = self.copy();
        if self.selection.is_empty() {
            self.delete_line();
        } else {
            self.replace_selection("", EditKind::Delete);
        }
        clip
    }

    pub fn paste(&mut self, clip: &Clip) {
        if clip.line_wise && self.selection.is_empty() {
            let head = self.selection.head;
            let start = self.doc.line_start(self.doc.line_of(head));
            let offset = head + clip.text.len();
            self.edit(
                vec![(start..start, clip.text.clone())],
                Selection::cursor(offset),
                EditKind::Other,
            );
            return;
        }
        self.replace_selection(&clip.text, EditKind::Other);
    }

    pub fn selected_lines(&self) -> Range<usize> {
        let selection = self.selection;
        let first = self.doc.line_of(selection.start());
        let mut last = self.doc.line_of(selection.end());
        if last > first && selection.end() == self.doc.line_start(last) {
            last -= 1;
        }
        first..last + 1
    }

    fn line_end_with_break(&self, line: usize) -> usize {
        if line + 1 < self.doc.line_count() {
            self.doc.line_start(line + 1)
        } else {
            self.doc.len()
        }
    }

    pub fn move_lines(&mut self, down: bool) -> bool {
        let lines = self.selected_lines();
        let doc = &self.doc;
        if (!down && lines.start == 0) || (down && lines.end >= doc.line_count()) {
            return false;
        }
        let block_start = doc.line_start(lines.start);
        let block_end = doc.line_end(lines.end - 1);
        let block = doc.slice(block_start..block_end);
        let selection = self.selection;
        if down {
            let next = doc.line_text(lines.end);
            let next_end = doc.line_end(lines.end);
            let shift = next.len() + 1;
            let text = format!("{next}\n{block}");
            self.edit(
                vec![(block_start..next_end, text)],
                Selection::new(selection.anchor + shift, selection.head + shift),
                EditKind::Other,
            );
        } else {
            let previous_start = doc.line_start(lines.start - 1);
            let previous = doc.line_text(lines.start - 1);
            let shift = previous.len() + 1;
            let text = format!("{block}\n{previous}");
            self.edit(
                vec![(previous_start..block_end, text)],
                Selection::new(selection.anchor - shift, selection.head - shift),
                EditKind::Other,
            );
        }
        true
    }

    pub fn copy_lines(&mut self, down: bool) {
        let lines = self.selected_lines();
        let block_start = self.doc.line_start(lines.start);
        let block_end = self.doc.line_end(lines.end - 1);
        let block = self.doc.slice(block_start..block_end);
        let selection = self.selection;
        let shift = block.len() + 1;
        if down {
            self.edit(
                vec![(block_end..block_end, format!("\n{block}"))],
                Selection::new(selection.anchor + shift, selection.head + shift),
                EditKind::Other,
            );
        } else {
            self.edit(
                vec![(block_start..block_start, format!("{block}\n"))],
                selection,
                EditKind::Other,
            );
        }
    }

    pub fn delete_line(&mut self) {
        let lines = self.selected_lines();
        let doc = &self.doc;
        let column = column_of(doc, self.selection.head);
        let (start, end, line) = if lines.end < doc.line_count() {
            (
                doc.line_start(lines.start),
                doc.line_start(lines.end),
                lines.start,
            )
        } else if lines.start > 0 {
            (doc.line_end(lines.start - 1), doc.len(), lines.start - 1)
        } else {
            (0, doc.len(), 0)
        };
        self.edit(
            vec![(start..end, String::new())],
            Selection::cursor(start),
            EditKind::Delete,
        );
        self.selection = Selection::cursor(offset_at_column(&self.doc, line, column));
    }

    pub fn insert_blank_line(&mut self) {
        let line = self.doc.line_of(self.selection.head);
        let end = self.doc.line_end(line);
        self.edit(
            vec![(end..end, "\n".into())],
            Selection::cursor(end + 1),
            EditKind::Input,
        );
    }

    pub fn indent_more(&mut self) {
        let lines = self.selected_lines();
        let edits: Vec<_> = lines
            .clone()
            .filter(|line| !self.doc.line_text(*line).is_empty() || lines.len() == 1)
            .map(|line| {
                let at = self.doc.line_start(line);
                (at..at, INDENT_UNIT.to_owned())
            })
            .collect();
        self.edit_lines(edits);
    }

    pub fn indent_less(&mut self) {
        let edits: Vec<_> = self
            .selected_lines()
            .filter_map(|line| {
                let text = self.doc.line_text(line);
                let columns = leading_columns(&text);
                if columns == 0 {
                    return None;
                }
                let target = (columns - 1) / INDENT_UNIT.len() * INDENT_UNIT.len();
                let indent_len = text.len() - text.trim_start_matches([' ', '\t']).len();
                let at = self.doc.line_start(line);
                Some((at..at + indent_len, " ".repeat(target)))
            })
            .collect();
        self.edit_lines(edits);
    }

    fn edit_lines(&mut self, edits: Vec<(Range<usize>, String)>) {
        let selection = self.selection;
        let map = |at: usize| {
            edits.iter().fold(at, |mapped, (range, text)| {
                if range.start < at {
                    let removed = range.end.min(at) - range.start;
                    mapped - removed + text.len()
                } else {
                    mapped
                }
            })
        };
        let after = Selection::new(map(selection.anchor), map(selection.head));
        self.edit(edits, after, EditKind::Other);
    }

    pub fn toggle_line_comment(&mut self) -> bool {
        let Some(token) = self.comments.line else {
            return self.toggle_block_comment();
        };
        let lines: Vec<usize> = self.selected_lines().collect();
        let texts: Vec<String> = lines.iter().map(|l| self.doc.line_text(*l)).collect();
        let nonblank: Vec<usize> = (0..lines.len())
            .filter(|i| !texts[*i].trim().is_empty())
            .collect();
        if nonblank.is_empty() {
            return false;
        }
        let commented = nonblank
            .iter()
            .all(|i| texts[*i].trim_start().starts_with(token));
        let edits = if commented {
            nonblank
                .iter()
                .map(|i| {
                    let text = &texts[*i];
                    let indent = text.len() - text.trim_start().len();
                    let at = self.doc.line_start(lines[*i]) + indent;
                    let after = &text[indent + token.len()..];
                    let len = token.len() + usize::from(after.starts_with(' '));
                    (at..at + len, String::new())
                })
                .collect()
        } else {
            let indent = nonblank
                .iter()
                .map(|i| texts[*i].len() - texts[*i].trim_start().len())
                .min()
                .unwrap_or(0);
            nonblank
                .iter()
                .map(|i| {
                    let at = self.doc.line_start(lines[*i]) + indent;
                    (at..at, format!("{token} "))
                })
                .collect()
        };
        self.edit_lines(edits);
        true
    }

    pub fn toggle_block_comment(&mut self) -> bool {
        let Some((open, close)) = self.comments.block else {
            return false;
        };
        let range = if self.selection.is_empty() {
            let line = self.doc.line_of(self.selection.head);
            let text = self.doc.line_text(line);
            let start = self.doc.line_start(line) + (text.len() - text.trim_start().len());
            start..self.doc.line_start(line) + text.trim_end().len()
        } else {
            self.selection.range()
        };
        let text = self.doc.slice(range.clone());
        let selection = self.selection;
        if let Some(inner) = text
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
        {
            let lead = usize::from(inner.starts_with(' '));
            let inner = &inner[lead..];
            let inner = inner.strip_suffix(' ').unwrap_or(inner).to_owned();
            let removed_open = open.len() + lead;
            let start = range.start;
            let map = |at: usize| at.saturating_sub(removed_open).max(start);
            let after = Selection::new(map(selection.anchor), map(selection.head));
            self.edit(vec![(range, inner)], after, EditKind::Other);
        } else {
            let wrapped = format!("{open} {text} {close}");
            let shift = open.len() + 1;
            let after = if selection.is_empty() {
                Selection::cursor(selection.head + shift)
            } else {
                Selection::new(range.start, range.start + wrapped.len())
            };
            self.edit(vec![(range, wrapped)], after, EditKind::Other);
        }
        true
    }

    pub fn add_cursor_vertically(&mut self, _down: bool) {}
}

pub fn leading_columns(text: &str) -> usize {
    let mut columns = 0;
    for ch in text.chars() {
        match ch {
            ' ' => columns += 1,
            '\t' => columns += TAB_SIZE - columns % TAB_SIZE,
            _ => break,
        }
    }
    columns
}
