use serde::{Deserialize, Serialize};

use super::unified::{FoldReveal, UnifiedBlock, revealed_fold};
use crate::rules::unified_line::{UnifiedLine, UnifiedLineKind};

pub const UNIFIED_LINE_PX: i64 = 20;
pub const UNIFIED_FOLD_PX: i64 = 32;
pub const UNIFIED_HUNK_PX: i64 = 22;
pub const UNIFIED_OVERSCAN_PX: f64 = 1200.;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum DiffViewRow {
    Line {
        line: UnifiedLine,
        stage: bool,
        height: i64,
    },
    Fold {
        id: String,
        hidden: usize,
        height: i64,
    },
}

impl DiffViewRow {
    pub fn height(&self) -> i64 {
        match self {
            Self::Line { height, .. } | Self::Fold { height, .. } => *height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowWindow {
    pub start: usize,
    pub end: usize,
    pub pad_top: i64,
    pub pad_bottom: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLayout {
    pub offsets: Vec<i64>,
    pub total_height: i64,
}

fn line_height(line: &UnifiedLine) -> i64 {
    if line.kind == UnifiedLineKind::Hunk {
        UNIFIED_HUNK_PX
    } else {
        UNIFIED_LINE_PX
    }
}

fn is_change(line: &UnifiedLine) -> bool {
    matches!(line.kind, UnifiedLineKind::Add | UnifiedLineKind::Del)
}

fn push_lines(rows: &mut Vec<DiffViewRow>, lines: &[UnifiedLine], can_stage: bool) {
    rows.extend(lines.iter().map(|line| DiffViewRow::Line {
        stage: can_stage && is_change(line) && line.pos.is_some(),
        height: line_height(line),
        line: line.clone(),
    }));
}

pub fn flatten_visible_rows(
    blocks: &[UnifiedBlock],
    reveal_for: impl Fn(&str) -> Option<FoldReveal>,
    can_stage_hunk: bool,
) -> Vec<DiffViewRow> {
    let mut rows = Vec::new();
    for block in blocks {
        match block {
            UnifiedBlock::Fold { id, lines } => {
                let split = revealed_fold(lines.len(), reveal_for(id));
                push_lines(&mut rows, &lines[..split.head], false);
                if split.hidden > 0 {
                    rows.push(DiffViewRow::Fold {
                        id: id.clone(),
                        hidden: split.hidden,
                        height: UNIFIED_FOLD_PX,
                    });
                }
                push_lines(&mut rows, &lines[lines.len() - split.tail..], false);
            }
            UnifiedBlock::Hunk {
                lines,
                pos: block_pos,
            } => {
                for line in lines {
                    let pos = line.pos.or(*block_pos);
                    let stage = can_stage_hunk && is_change(line) && pos.is_some();
                    let mut line = line.clone();
                    if stage {
                        line.pos = pos;
                    }
                    rows.push(DiffViewRow::Line {
                        height: line_height(&line),
                        line,
                        stage,
                    });
                }
            }
        }
    }
    rows
}

pub fn layout_rows(rows: &[DiffViewRow]) -> RowLayout {
    let offsets: Vec<i64> = std::iter::once(0)
        .chain(rows.iter().scan(0, |top, row| {
            *top += row.height();
            Some(*top)
        }))
        .collect();
    RowLayout {
        total_height: offsets.last().copied().unwrap_or(0),
        offsets,
    }
}

pub fn window_rows(
    rows: &[DiffViewRow],
    view_top: f64,
    view_bottom: f64,
    overscan: f64,
    layout: &RowLayout,
) -> RowWindow {
    let total = layout.total_height;
    if rows.is_empty() {
        return RowWindow {
            start: 0,
            end: 0,
            pad_top: 0,
            pad_bottom: 0,
        };
    }
    let from = view_top - overscan;
    let to = view_bottom + overscan;
    if to <= 0. {
        return RowWindow {
            start: 0,
            end: 0,
            pad_top: 0,
            pad_bottom: total,
        };
    }
    if from >= total as f64 {
        return RowWindow {
            start: rows.len(),
            end: rows.len(),
            pad_top: total,
            pad_bottom: 0,
        };
    }
    let upper = layout.offsets.partition_point(|top| *top as f64 <= from);
    let start = upper.saturating_sub(1).min(rows.len());
    let lower = layout.offsets.partition_point(|top| (*top as f64) < to);
    let end = lower.min(rows.len()).max(start);
    RowWindow {
        start,
        end,
        pad_top: layout.offsets.get(start).copied().unwrap_or(total),
        pad_bottom: total - layout.offsets.get(end).copied().unwrap_or(total),
    }
}
