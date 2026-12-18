use crate::model::Applied;
use minicode_app_client::rules::diff::actions::{Range16, revert_chunk_text, stage_chunk_text};
use minicode_app_client::rules::diff::chunk::{self, Chunk, DocChanges};
use minicode_app_client::rules::diff::{Change, Clock, DiffConfig, SystemClock, Utf16Text};
use minicode_app_client::rules::unified_line::{UnifiedLine, UnifiedLineKind};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Staged,
    Unstaged,
    Head,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickKind {
    Add,
    Del,
    Mod,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffTick {
    pub kind: TickKind,
    pub pos16: usize,
    pub line: usize,
    pub inserted: Option<Range<usize>>,
    pub deleted: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedBlock {
    pub chunk: usize,
    pub line: usize,
    pub below: bool,
    pub first_old_line: usize,
    pub texts: Vec<String>,
}

pub struct DiffMode {
    kind: DiffKind,
    original: Utf16Text,
    current: Utf16Text,
    chunks: Vec<Chunk>,
    clock: Arc<dyn Clock + Send + Sync>,
}

impl DiffMode {
    pub fn new(original: &str, kind: DiffKind, current: &str) -> Self {
        Self::with_clock(original, kind, current, Arc::new(SystemClock))
    }

    pub fn with_clock(
        original: &str,
        kind: DiffKind,
        current: &str,
        clock: Arc<dyn Clock + Send + Sync>,
    ) -> Self {
        let mut mode = Self {
            kind,
            original: Utf16Text::new(original),
            current: Utf16Text::new(current),
            chunks: Vec::new(),
            clock,
        };
        mode.rebuild();
        mode
    }

    fn rebuild(&mut self) {
        let config = DiffConfig::editor(self.clock.as_ref());
        self.chunks = chunk::build(&self.original, &self.current, &config);
    }

    pub fn kind(&self) -> DiffKind {
        self.kind
    }

    pub fn can_stage(&self) -> bool {
        self.kind == DiffKind::Unstaged
    }

    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    pub fn original(&self) -> &Utf16Text {
        &self.original
    }

    pub fn current(&self) -> &Utf16Text {
        &self.current
    }

    pub fn set_original(&mut self, original: &str, kind: DiffKind) {
        self.original = Utf16Text::new(original);
        self.kind = kind;
        self.rebuild();
    }

    pub fn apply(&mut self, applied: &[Applied], current: &str) {
        let previous_len = self.current.len16();
        self.current = Utf16Text::new(current);
        let [change] = applied else {
            if !applied.is_empty() {
                self.rebuild();
            }
            return;
        };
        let replaces_all = change.range16.start == 0 && change.range16.end == previous_len;
        if replaces_all {
            self.rebuild();
            return;
        }
        let changes = DocChanges {
            len: change.len16,
            ranges: vec![Change {
                from_a: change.range16.start,
                to_a: change.range16.end,
                from_b: change.range16.start,
                to_b: change.range16.start + change.inserted16,
            }],
        };
        let config = DiffConfig::editor(self.clock.as_ref());
        self.chunks = chunk::update_b(
            &self.chunks,
            &self.original,
            &self.current,
            &changes,
            &config,
        );
    }

    pub fn widget_pos(&self, chunk: &Chunk) -> usize {
        if self.current.len16() == 0 {
            0
        } else {
            chunk.from_b.min(self.current.len16())
        }
    }

    pub fn deleted_count(&self, chunk: &Chunk) -> usize {
        if chunk.from_a == chunk.to_a {
            return 0;
        }
        let len = self.original.len16();
        let from = chunk.from_a.min(len);
        let last = chunk.from_a.max(chunk.to_a.saturating_sub(1)).min(len);
        self.original.line_at(last).number - self.original.line_at(from).number + 1
    }

    pub fn deleted_texts(&self, chunk: &Chunk) -> Vec<String> {
        if chunk.from_a == chunk.to_a {
            return Vec::new();
        }
        self.original
            .slice_string(chunk.from_a, chunk.from_a.max(chunk.to_a.saturating_sub(1)))
            .split('\n')
            .map(str::to_owned)
            .collect()
    }

    pub fn deleted_blocks(&self) -> Vec<DeletedBlock> {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| chunk.from_a != chunk.to_a)
            .map(|(index, chunk)| {
                let pos = self.widget_pos(chunk);
                let line = self.current.line_at(pos);
                DeletedBlock {
                    chunk: index,
                    line: line.number - 1,
                    below: pos != line.from,
                    first_old_line: self
                        .original
                        .line_at(chunk.from_a.min(self.original.len16()))
                        .number,
                    texts: self.deleted_texts(chunk),
                }
            })
            .collect()
    }

    pub fn inserted_lines(&self, chunk: &Chunk) -> Option<Range<usize>> {
        if chunk.from_b == chunk.to_b {
            return None;
        }
        let len = self.current.len16();
        let start = chunk.from_b.min(len);
        let last = start.max(chunk.end_b().min(len).saturating_sub(1));
        Some(self.current.line_at(start).number - 1..self.current.line_at(last).number)
    }

    pub fn inserted_line_set(&self) -> Vec<Range<usize>> {
        self.chunks
            .iter()
            .filter_map(|chunk| self.inserted_lines(chunk))
            .collect()
    }

    pub fn stats(&self) -> (usize, usize) {
        self.chunks.iter().fold((0, 0), |(adds, dels), chunk| {
            (
                adds + self.inserted_lines(chunk).map_or(0, |lines| lines.len()),
                dels + self.deleted_count(chunk),
            )
        })
    }

    pub fn ticks(&self) -> Vec<DiffTick> {
        self.chunks
            .iter()
            .filter_map(|chunk| {
                let insertion = chunk.from_b != chunk.to_b;
                let deletion = chunk.from_a != chunk.to_a;
                if !insertion && !deletion {
                    return None;
                }
                let pos16 = chunk.from_b.min(self.current.len16());
                Some(DiffTick {
                    kind: match (insertion, deletion) {
                        (true, true) => TickKind::Mod,
                        (false, true) => TickKind::Del,
                        _ => TickKind::Add,
                    },
                    pos16,
                    line: self.current.line_at(pos16).number - 1,
                    inserted: self.inserted_lines(chunk),
                    deleted: self.deleted_count(chunk),
                })
            })
            .collect()
    }

    pub fn positions(&self) -> Vec<usize> {
        self.ticks().into_iter().map(|tick| tick.pos16).collect()
    }

    pub fn chunk_at_line(&self, line: usize) -> Option<usize> {
        self.chunks.iter().position(|chunk| {
            let pos = self.widget_pos(chunk);
            let start = self.current.line_at(pos).number - 1;
            let end = self.inserted_lines(chunk).map_or(
                start + usize::from(pos != self.current.line_at(pos).from),
                |lines| lines.end - 1,
            );
            start <= line && line <= end
        })
    }

    pub fn comment_line(&self, chunk: usize, line: Option<usize>) -> Option<UnifiedLine> {
        let chunk = self.chunks.get(chunk)?;
        if let Some(line) = line
            && self
                .inserted_lines(chunk)
                .is_some_and(|lines| lines.contains(&line))
        {
            let text = self.current.line(line + 1);
            return Some(UnifiedLine {
                kind: UnifiedLineKind::Add,
                text: self.current.slice_string(text.from, text.to),
                old_number: None,
                new_number: Some(line as u64 + 1),
                pos: None,
            });
        }
        if chunk.from_a != chunk.to_a {
            let old = self
                .original
                .line_at(chunk.from_a.min(self.original.len16()));
            return Some(UnifiedLine {
                kind: UnifiedLineKind::Del,
                text: self.original.slice_string(old.from, old.to),
                old_number: Some(old.number as u64),
                new_number: None,
                pos: None,
            });
        }
        None
    }

    pub fn stage_text(&self, pos16: usize, selection16: Option<Range<usize>>) -> Option<String> {
        let config = DiffConfig::editor(self.clock.as_ref());
        stage_chunk_text(
            &self.original_text(),
            &self.current_text(),
            pos16,
            selection16.map(|range| Range16 {
                from: range.start,
                to: range.end,
            }),
            &config,
        )
    }

    pub fn revert_text(&self, pos16: usize, selection16: Option<Range<usize>>) -> Option<String> {
        let config = DiffConfig::editor(self.clock.as_ref());
        revert_chunk_text(
            &self.original_text(),
            &self.current_text(),
            pos16,
            selection16.map(|range| Range16 {
                from: range.start,
                to: range.end,
            }),
            &config,
        )
    }

    fn original_text(&self) -> String {
        self.original.slice_string(0, self.original.len16())
    }

    fn current_text(&self) -> String {
        self.current.slice_string(0, self.current.len16())
    }

    pub fn deleted_comment_line(&self, old_number: usize) -> UnifiedLine {
        let line = self.original.line(old_number);
        UnifiedLine {
            kind: UnifiedLineKind::Del,
            text: self.original.slice_string(line.from, line.to),
            old_number: Some(old_number as u64),
            new_number: None,
            pos: None,
        }
    }
}
