use serde::{Deserialize, Serialize};

use super::chunk::build;
use super::{Clock, DiffConfig, Utf16Text};
use crate::rules::unified_line::{UnifiedLine, UnifiedLineKind};

pub const UNIFIED_CONTEXT_DEFAULT: usize = 3;
pub const UNIFIED_FOLD_STEP: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum UnifiedBlock {
    Hunk {
        lines: Vec<UnifiedLine>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pos: Option<u64>,
    },
    Fold {
        id: String,
        lines: Vec<UnifiedLine>,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldReveal {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevealedFold {
    pub head: usize,
    pub tail: usize,
    pub hidden: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FoldDirection {
    Up,
    Down,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedFileDiff {
    pub additions: usize,
    pub deletions: usize,
    pub lines: Vec<UnifiedLine>,
    pub blocks: Vec<UnifiedBlock>,
}

pub fn build_unified_file(
    original: &str,
    current: &str,
    context: usize,
    clock: &dyn Clock,
) -> UnifiedFileDiff {
    let lines = unified_lines(original, current, clock);
    let count = |kind: UnifiedLineKind| lines.iter().filter(|line| line.kind == kind).count();
    UnifiedFileDiff {
        additions: count(UnifiedLineKind::Add),
        deletions: count(UnifiedLineKind::Del),
        blocks: fold_unified_lines(&lines, context),
        lines,
    }
}

fn visible_context(lines: &[UnifiedLine], context: usize) -> Vec<bool> {
    let mut visible: Vec<bool> = lines
        .iter()
        .map(|line| line.kind != UnifiedLineKind::Context)
        .collect();
    if context == 0 {
        return visible;
    }
    let is_change =
        |line: &UnifiedLine| !matches!(line.kind, UnifiedLineKind::Context | UnifiedLineKind::Hunk);
    let mut since_change: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        since_change = if is_change(line) {
            Some(0)
        } else {
            since_change.map(|since| since + 1)
        };
        if since_change.is_some_and(|since| since <= context) {
            visible[index] = true;
        }
    }
    let mut until_change: Option<usize> = None;
    for (index, line) in lines.iter().enumerate().rev() {
        until_change = if is_change(line) {
            Some(0)
        } else {
            until_change.map(|until| until + 1)
        };
        if until_change.is_some_and(|until| until <= context) {
            visible[index] = true;
        }
    }
    visible
}

pub fn fold_unified_lines(lines: &[UnifiedLine], context: usize) -> Vec<UnifiedBlock> {
    let visible = visible_context(lines, context);
    let hidden = |index: usize| lines[index].kind == UnifiedLineKind::Context && !visible[index];
    let mut blocks = Vec::new();
    let (mut index, mut fold_id) = (0, 0);
    while index < lines.len() {
        let start = index;
        if hidden(index) {
            while index < lines.len() && hidden(index) {
                index += 1;
            }
            blocks.push(UnifiedBlock::Fold {
                id: format!("fold-{fold_id}"),
                lines: lines[start..index].to_vec(),
            });
            fold_id += 1;
            continue;
        }
        let mut pos = None;
        while index < lines.len() && !hidden(index) {
            pos = pos.or(lines[index].pos);
            index += 1;
        }
        blocks.push(UnifiedBlock::Hunk {
            lines: lines[start..index].to_vec(),
            pos,
        });
    }
    blocks
}

pub fn revealed_fold(total: usize, reveal: Option<FoldReveal>) -> RevealedFold {
    let reveal = reveal.unwrap_or_default();
    let start = reveal.start.min(total);
    let end = reveal.end.min(total - start);
    RevealedFold {
        head: start,
        tail: end,
        hidden: total - start - end,
    }
}

pub fn expand_fold(
    reveal: Option<FoldReveal>,
    total: usize,
    direction: FoldDirection,
    step: usize,
) -> FoldReveal {
    if direction == FoldDirection::All || total == 0 {
        return FoldReveal {
            start: total,
            end: 0,
        };
    }
    let current = reveal.unwrap_or_default();
    match direction {
        FoldDirection::Down => FoldReveal {
            start: current.start + step,
            end: current.end,
        },
        _ => FoldReveal {
            start: current.start,
            end: current.end + step,
        },
    }
}

struct NumberedLine {
    text: String,
    number: u64,
}

fn lines_in_range(doc: &Utf16Text, from: usize, to: usize) -> Vec<NumberedLine> {
    if from >= to || doc.len16() == 0 {
        return Vec::new();
    }
    let end = from.max(to - 1).min(doc.len16() - 1);
    let first = doc.line_at(from.min(doc.len16())).number;
    let last = doc.line_at(end).number;
    (first..=last)
        .map(|number| {
            let line = doc.line(number);
            NumberedLine {
                text: doc.slice_string(line.from, line.to),
                number: number as u64,
            }
        })
        .collect()
}

fn context_lines(
    new_doc: &Utf16Text,
    old_doc: &Utf16Text,
    from_b: usize,
    to_b: usize,
    from_a: usize,
) -> Vec<UnifiedLine> {
    let inserted = lines_in_range(new_doc, from_b, to_b);
    if inserted.is_empty() {
        return Vec::new();
    }
    let deleted = lines_in_range(old_doc, from_a, from_a + (to_b - from_b));
    inserted
        .into_iter()
        .enumerate()
        .map(|(index, line)| UnifiedLine {
            kind: UnifiedLineKind::Context,
            old_number: Some(deleted.get(index).map_or(line.number, |old| old.number)),
            new_number: Some(line.number),
            text: line.text,
            pos: None,
        })
        .collect()
}

fn unified_lines(original: &str, current: &str, clock: &dyn Clock) -> Vec<UnifiedLine> {
    let old_doc = Utf16Text::new(original);
    let new_doc = Utf16Text::new(current);
    let whole = || context_lines(&new_doc, &old_doc, 0, new_doc.len16(), 0);
    if old_doc == new_doc {
        return whole();
    }
    let chunks = build(&old_doc, &new_doc, &DiffConfig::unified(clock));
    if chunks.is_empty() {
        return whole();
    }
    let mut lines = Vec::new();
    let (mut old_pos, mut new_pos) = (0, 0);
    for chunk in &chunks {
        if new_pos < chunk.from_b {
            lines.extend(context_lines(
                &new_doc,
                &old_doc,
                new_pos,
                chunk.from_b,
                old_pos,
            ));
        }
        let pos = Some(chunk.from_b as u64);
        for line in lines_in_range(&old_doc, chunk.from_a, chunk.to_a) {
            lines.push(UnifiedLine {
                kind: UnifiedLineKind::Del,
                text: line.text,
                old_number: Some(line.number),
                new_number: None,
                pos,
            });
        }
        for line in lines_in_range(&new_doc, chunk.from_b, chunk.to_b) {
            lines.push(UnifiedLine {
                kind: UnifiedLineKind::Add,
                text: line.text,
                old_number: None,
                new_number: Some(line.number),
                pos,
            });
        }
        old_pos = chunk.to_a;
        new_pos = chunk.to_b;
    }
    if new_pos < new_doc.len16() {
        lines.extend(context_lines(
            &new_doc,
            &old_doc,
            new_pos,
            new_doc.len16(),
            old_pos,
        ));
    }
    lines
}
