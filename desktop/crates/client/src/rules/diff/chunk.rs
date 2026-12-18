use serde::{Deserialize, Serialize};

use super::merge::presentable_diff;
use super::{Change, DiffConfig, Utf16Text};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chunk {
    pub changes: Vec<Change>,
    pub from_a: usize,
    pub to_a: usize,
    pub from_b: usize,
    pub to_b: usize,
    pub precise: bool,
}

impl Chunk {
    pub fn end_a(&self) -> usize {
        self.from_a.max(self.to_a.saturating_sub(1))
    }

    pub fn end_b(&self) -> usize {
        self.from_b.max(self.to_b.saturating_sub(1))
    }

    fn offset(&self, off_a: isize, off_b: isize) -> Self {
        Self {
            changes: self.changes.clone(),
            from_a: self.from_a.saturating_add_signed(off_a),
            to_a: self.to_a.saturating_add_signed(off_a),
            from_b: self.from_b.saturating_add_signed(off_b),
            to_b: self.to_b.saturating_add_signed(off_b),
            precise: self.precise,
        }
    }
}

pub fn build(a: &Utf16Text, b: &Utf16Text, config: &DiffConfig) -> Vec<Chunk> {
    let diff = presentable_diff(a.units(), b.units(), config);
    to_chunks(&diff.changes, a, b, 0, 0, diff.precise)
}

fn from_line(from_a: usize, from_b: usize, a: &Utf16Text, b: &Utf16Text) -> (usize, usize) {
    let (line_a, line_b) = (a.line_at(from_a), b.line_at(from_b));
    if line_a.to == from_a && line_b.to == from_b && from_a < a.len16() && from_b < b.len16() {
        (from_a + 1, from_b + 1)
    } else {
        (line_a.from, line_b.from)
    }
}

fn to_line(to_a: usize, to_b: usize, a: &Utf16Text, b: &Utf16Text) -> (usize, usize) {
    let (line_a, line_b) = (a.line_at(to_a), b.line_at(to_b));
    if line_a.from == to_a && line_b.from == to_b {
        (to_a, to_b)
    } else {
        (line_a.to + 1, line_b.to + 1)
    }
}

fn to_chunks(
    changes: &[Change],
    a: &Utf16Text,
    b: &Utf16Text,
    off_a: usize,
    off_b: usize,
    precise: bool,
) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut i = 0;
    while i < changes.len() {
        let change = changes[i].offset(off_a as isize, off_b as isize);
        let (from_a, from_b) = from_line(change.from_a, change.from_b, a, b);
        let (mut to_a, mut to_b) = to_line(change.to_a, change.to_b, a, b);
        let relative = |change: Change| change.offset(-(from_a as isize), -(from_b as isize));
        let mut chunk = vec![relative(change)];
        while i + 1 < changes.len() {
            let next = changes[i + 1].offset(off_a as isize, off_b as isize);
            let (next_a, next_b) = from_line(next.from_a, next.from_b, a, b);
            if next_a > to_a + 1 && next_b > to_b + 1 {
                break;
            }
            chunk.push(relative(next));
            (to_a, to_b) = to_line(next.to_a, next.to_b, a, b);
            i += 1;
        }
        chunks.push(Chunk {
            changes: chunk,
            from_a,
            to_a: from_a.max(to_a),
            from_b,
            to_b: from_b.max(to_b),
            precise,
        });
        i += 1;
    }
    chunks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocChanges {
    pub len: usize,
    pub ranges: Vec<Change>,
}

const UPDATE_MARGIN: usize = 1000;

fn find_pos(chunks: &[Chunk], pos: usize, is_a: bool, start: bool) -> (usize, usize) {
    let (mut lo, mut hi) = (0, chunks.len());
    loop {
        if lo == hi {
            let (ref_a, ref_b) = lo
                .checked_sub(1)
                .map_or((0, 0), |last| (chunks[last].to_a, chunks[last].to_b));
            let reference = if is_a { ref_a } else { ref_b };
            let off = pos as isize - reference as isize;
            return (
                ref_a.saturating_add_signed(off),
                ref_b.saturating_add_signed(off),
            );
        }
        let mid = (lo + hi) >> 1;
        let chunk = &chunks[mid];
        let (from, to) = if is_a {
            (chunk.from_a, chunk.to_a)
        } else {
            (chunk.from_b, chunk.to_b)
        };
        if from > pos {
            hi = mid;
        } else if to <= pos {
            lo = mid + 1;
        } else if start {
            return (chunk.from_a, chunk.from_b);
        } else {
            return (chunk.to_a, chunk.to_b);
        }
    }
}

struct Range {
    from_a: usize,
    to_a: usize,
    from_b: usize,
    to_b: usize,
    diff_a: isize,
    diff_b: isize,
}

fn find_ranges_for_change(
    chunks: &[Chunk],
    changes: &DocChanges,
    is_a: bool,
    other_len: usize,
) -> Vec<Range> {
    let mut ranges: Vec<Range> = Vec::new();
    for changed in &changes.ranges {
        let (mut from_a, mut to_a) = (0, if is_a { changes.len } else { other_len });
        let (mut from_b, mut to_b) = (0, if is_a { other_len } else { changes.len });
        if changed.from_a > UPDATE_MARGIN {
            (from_a, from_b) = find_pos(chunks, changed.from_a - UPDATE_MARGIN, is_a, true);
        }
        if changed.to_a + UPDATE_MARGIN < changes.len {
            (to_a, to_b) = find_pos(chunks, changed.to_a + UPDATE_MARGIN, is_a, false);
        }
        let len_diff =
            (changed.to_b - changed.from_b) as isize - (changed.to_a - changed.from_a) as isize;
        let (diff_a, diff_b) = if is_a { (len_diff, 0) } else { (0, len_diff) };
        match ranges.last_mut() {
            Some(last) if last.to_a >= from_a => {
                last.to_a = to_a;
                last.to_b = to_b;
                last.diff_a += diff_a;
                last.diff_b += diff_b;
            }
            _ => ranges.push(Range {
                from_a,
                to_a,
                from_b,
                to_b,
                diff_a,
                diff_b,
            }),
        }
    }
    ranges
}

fn update_chunks(
    ranges: &[Range],
    chunks: &[Chunk],
    a: &Utf16Text,
    b: &Utf16Text,
    config: &DiffConfig,
) -> Vec<Chunk> {
    if ranges.is_empty() {
        return chunks.to_vec();
    }
    let mut result = Vec::new();
    let (mut off_a, mut off_b, mut chunk_i) = (0isize, 0isize, 0);
    for i in 0..=ranges.len() {
        let range = ranges.get(i);
        let from_a = range.map_or(a.len16(), |range| range.from_a.saturating_add_signed(off_a));
        let from_b = range.map_or(b.len16(), |range| range.from_b.saturating_add_signed(off_b));
        while let Some(next) = chunks.get(chunk_i) {
            if range.is_some()
                && (next.to_a.saturating_add_signed(off_a) > from_a
                    || next.to_b.saturating_add_signed(off_b) > from_b)
            {
                break;
            }
            result.push(next.offset(off_a, off_b));
            chunk_i += 1;
        }
        let Some(range) = range else {
            break;
        };
        let to_a = range.to_a.saturating_add_signed(off_a + range.diff_a);
        let to_b = range.to_b.saturating_add_signed(off_b + range.diff_b);
        let diff = presentable_diff(a.slice(from_a, to_a), b.slice(from_b, to_b), config);
        result.extend(to_chunks(&diff.changes, a, b, from_a, from_b, diff.precise));
        off_a += range.diff_a;
        off_b += range.diff_b;
        while let Some(next) = chunks.get(chunk_i) {
            if next.from_a.saturating_add_signed(off_a) > to_a
                && next.from_b.saturating_add_signed(off_b) > to_b
            {
                break;
            }
            chunk_i += 1;
        }
    }
    result
}

pub fn update_b(
    chunks: &[Chunk],
    a: &Utf16Text,
    b: &Utf16Text,
    changes: &DocChanges,
    config: &DiffConfig,
) -> Vec<Chunk> {
    update_chunks(
        &find_ranges_for_change(chunks, changes, false, a.len16()),
        chunks,
        a,
        b,
        config,
    )
}
