use super::chunk::{Chunk, build};
use super::{DiffConfig, Utf16Text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range16 {
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChunkRange {
    from_a: usize,
    to_a: usize,
    from_b: usize,
    to_b: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineSpan {
    from: usize,
    to: usize,
}

struct Edit {
    from: usize,
    to: usize,
    insert: Vec<u16>,
}

pub fn find_chunk<'a>(doc: &Utf16Text, chunks: &'a [Chunk], pos: usize) -> Option<&'a Chunk> {
    let at = pos.min(doc.len16());
    if let Some(covering) = chunks
        .iter()
        .find(|chunk| chunk.from_b <= at && chunk.end_b() >= at)
    {
        return Some(covering);
    }
    if doc.len16() == 0 {
        return chunks.first();
    }
    let line = doc.line_at(at);
    chunks.iter().find(|chunk| {
        chunk.from_b == chunk.to_b && chunk.from_b >= line.from && chunk.from_b <= line.to + 1
    })
}

fn selected_lines(doc: &Utf16Text, range: Option<Range16>) -> Option<LineSpan> {
    let range = range.filter(|range| range.from != range.to)?;
    let from = range.from.min(range.to);
    let to = range.from.max(range.to);
    let start = doc.line_at(from.min(doc.len16())).number;
    let end_line = doc.line_at(to.min(doc.len16()));
    let end = if end_line.from == to {
        start.max(end_line.number - 1)
    } else {
        end_line.number
    };
    Some(LineSpan {
        from: start,
        to: end,
    })
}

fn hunk_lines(doc: &Utf16Text, from: usize, to: usize, end: usize) -> Option<LineSpan> {
    if from == to {
        return None;
    }
    if doc.len16() == 0 {
        return Some(LineSpan { from: 1, to: 1 });
    }
    let start = from.min(doc.len16());
    let last = start.max(end.min(doc.len16()).saturating_sub(1));
    Some(LineSpan {
        from: doc.line_at(start).number,
        to: doc.line_at(last).number,
    })
}

fn offsets_for_lines(doc: &Utf16Text, from_line: usize, to_line: usize) -> (usize, usize) {
    (doc.line(from_line).from, doc.line(to_line).to + 1)
}

fn narrow_chunk(
    original: &Utf16Text,
    doc: &Utf16Text,
    chunk: &Chunk,
    selection: Option<Range16>,
) -> ChunkRange {
    let whole = ChunkRange {
        from_a: chunk.from_a,
        to_a: chunk.to_a,
        from_b: chunk.from_b,
        to_b: chunk.to_b,
    };
    let (Some(selected), Some(hunk_b)) = (
        selected_lines(doc, selection),
        hunk_lines(doc, chunk.from_b, chunk.to_b, chunk.end_b()),
    ) else {
        return whole;
    };
    let from_line = selected.from.max(hunk_b.from);
    let to_line = selected.to.min(hunk_b.to);
    if from_line > to_line || (from_line == hunk_b.from && to_line == hunk_b.to) {
        return whole;
    }
    let (from_b, to_b) = offsets_for_lines(doc, from_line, to_line);
    let narrowed_b = ChunkRange {
        from_b,
        to_b,
        ..whole
    };
    let Some(hunk_a) = hunk_lines(original, chunk.from_a, chunk.to_a, chunk.end_a()) else {
        return narrowed_b;
    };
    if hunk_a.to - hunk_a.from != hunk_b.to - hunk_b.from {
        return narrowed_b;
    }
    let a_from_line = hunk_a.from + (from_line - hunk_b.from);
    let (from_a, to_a) =
        offsets_for_lines(original, a_from_line, a_from_line + (to_line - from_line));
    ChunkRange {
        from_a,
        to_a,
        from_b,
        to_b,
    }
}

fn apply_side(
    source: &Utf16Text,
    target: &Utf16Text,
    from_s: usize,
    to_s: usize,
    from_t: usize,
    to_t: usize,
) -> Edit {
    let mut insert = source
        .slice(from_s, from_s.max(to_s.saturating_sub(1)))
        .to_vec();
    if from_s != to_s && to_t <= target.len16() {
        insert.push(u16::from(b'\n'));
    }
    Edit {
        from: from_t,
        to: target.len16().min(to_t),
        insert,
    }
}

fn action_range(
    original: &Utf16Text,
    doc: &Utf16Text,
    pos: usize,
    selection: Option<Range16>,
    config: &DiffConfig,
) -> Option<ChunkRange> {
    let chunks = build(original, doc, config);
    let chunk = find_chunk(doc, &chunks, pos)?;
    Some(narrow_chunk(original, doc, chunk, selection))
}

fn replaced(text: &Utf16Text, edit: Edit) -> String {
    let units = text.units();
    let from = edit.from.min(units.len());
    let to = edit.to.clamp(from, units.len());
    let mut out = Vec::with_capacity(units.len() + edit.insert.len());
    out.extend_from_slice(&units[..from]);
    out.extend_from_slice(&edit.insert);
    out.extend_from_slice(&units[to..]);
    String::from_utf16_lossy(&out)
}

pub fn stage_chunk_text(
    original: &str,
    current: &str,
    pos: usize,
    selection: Option<Range16>,
    config: &DiffConfig,
) -> Option<String> {
    let original = Utf16Text::new(original);
    let doc = Utf16Text::new(current);
    let range = action_range(&original, &doc, pos, selection, config)?;
    let edit = apply_side(
        &doc,
        &original,
        range.from_b,
        range.to_b,
        range.from_a,
        range.to_a,
    );
    Some(replaced(&original, edit))
}

pub fn revert_chunk_text(
    original: &str,
    current: &str,
    pos: usize,
    selection: Option<Range16>,
    config: &DiffConfig,
) -> Option<String> {
    let original = Utf16Text::new(original);
    let doc = Utf16Text::new(current);
    let range = action_range(&original, &doc, pos, selection, config)?;
    let edit = apply_side(
        &original,
        &doc,
        range.from_a,
        range.to_a,
        range.from_b,
        range.to_b,
    );
    Some(replaced(&doc, edit))
}
