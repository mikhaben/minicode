use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{ListState, Pixels, SharedString, px};
use minicode_markdown::{Block, TopBlock, is_mermaid};

use crate::list::{Row, RowList};
use crate::markdown::{CodeScrolls, Markdown, MarkdownLook, Piece, collapsed_gaps};

pub const CODE_PIECE_LINES: usize = 16;
pub const TABLE_PIECE_ROWS: usize = 10;
pub const LIST_PIECE_ITEMS: usize = 10;
const OVERDRAW: Pixels = px(600.);
const ESTIMATED_ROW: Pixels = px(48.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentRow {
    pub block: Arc<TopBlock>,
    pub piece: Option<Piece>,
    pub source: usize,
    pub part: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKey {
    Lead(usize),
    Block(u64, usize),
}

pub struct DocumentList {
    list: RowList<DocumentKey>,
    rows: Vec<DocumentRow>,
    lead: usize,
    code_scrolls: CodeScrolls,
}

impl Default for DocumentList {
    fn default() -> Self {
        Self {
            list: RowList::with_uniform_item_height(OVERDRAW, ESTIMATED_ROW),
            rows: Vec::new(),
            lead: 0,
            code_scrolls: CodeScrolls::default(),
        }
    }
}

impl DocumentList {
    pub fn sync(&mut self, source: &str, blocks: &[Arc<TopBlock>], lead: &[u64]) {
        self.rows = document_rows(blocks);
        self.lead = lead.len();
        let keyed = lead
            .iter()
            .enumerate()
            .map(|(at, signature)| Row {
                key: DocumentKey::Lead(at),
                signature: *signature,
            })
            .chain(
                self.rows
                    .iter()
                    .zip(row_signatures(source, &self.rows, lead.is_empty()))
                    .map(|(row, signature)| Row {
                        key: DocumentKey::Block(row.block.id.0, row.part),
                        signature,
                    }),
            )
            .collect();
        self.list.sync(keyed);
    }

    pub fn state(&self) -> &ListState {
        self.list.state()
    }

    pub fn list(&self) -> &RowList<DocumentKey> {
        &self.list
    }

    pub fn rows(&self) -> &[DocumentRow] {
        &self.rows
    }

    pub fn lead(&self) -> usize {
        self.lead
    }

    pub fn blocks(&self) -> Vec<Block> {
        self.rows
            .iter()
            .map(|row| row.block.block.clone())
            .collect()
    }

    pub fn remeasure_lead(&self) {
        self.list.state().remeasure_items(0..self.lead);
    }

    pub fn reveal(&self, row: usize) {
        self.list.state().scroll_to_reveal_item(self.lead + row);
    }

    pub fn gap(&self, row: usize, look: &MarkdownLook) -> Pixels {
        row_gap(&self.rows, row, look)
    }

    pub fn markdown(&self, row: usize, prefix: &str, look: Rc<MarkdownLook>) -> Markdown {
        let shown = &self.rows[row];
        Markdown::new(shown.id(prefix), vec![shown.block.clone()], look)
            .piece(shown.piece.clone())
            .code_scrolls(self.code_scrolls.clone())
    }
}

impl DocumentRow {
    pub fn id(&self, prefix: &str) -> SharedString {
        SharedString::from(match self.piece {
            None => format!("{prefix}{}", self.block.id.0),
            Some(_) => format!("{prefix}{}-{}", self.block.id.0, self.part),
        })
    }
}

pub fn document_rows(blocks: &[Arc<TopBlock>]) -> Vec<DocumentRow> {
    blocks
        .iter()
        .enumerate()
        .flat_map(|(at, top)| {
            pieces(top)
                .into_iter()
                .enumerate()
                .map(move |(part, (block, piece))| DocumentRow {
                    block,
                    piece,
                    source: at,
                    part,
                })
        })
        .collect()
}

pub fn row_gap(rows: &[DocumentRow], row: usize, look: &MarkdownLook) -> Pixels {
    let Some(before) = row.checked_sub(1).map(|before| &rows[before]) else {
        return Pixels::ZERO;
    };
    let shown = &rows[row];
    if before.source == shown.source {
        return Pixels::ZERO;
    }
    collapsed_gaps(&[
        look.spacing(&before.block.block),
        look.spacing(&shown.block.block),
    ])[1]
}

pub fn row_signatures(source: &str, rows: &[DocumentRow], opens: bool) -> Vec<u64> {
    let last = rows.len().saturating_sub(1);
    rows.iter()
        .enumerate()
        .map(|(at, row)| {
            let before = at.checked_sub(1).map(|before| &*rows[before].block);
            signature(source, &row.block, before, (at == 0 && opens, at == last))
        })
        .collect()
}

fn signature(source: &str, top: &TopBlock, before: Option<&TopBlock>, edges: (bool, bool)) -> u64 {
    let mut hasher = DefaultHasher::new();
    for block in before.into_iter().chain([top]) {
        source
            .get(block.range.clone())
            .unwrap_or_default()
            .hash(&mut hasher);
    }
    edges.hash(&mut hasher);
    hasher.finish()
}

fn derived(top: &TopBlock, block: Block) -> Arc<TopBlock> {
    Arc::new(TopBlock {
        id: top.id,
        range: top.range.clone(),
        block,
    })
}

fn piece(part: usize, parts: usize, offset: usize, whole_code: Option<Arc<str>>) -> Piece {
    Piece {
        first: part == 0,
        last: part + 1 == parts,
        offset,
        whole_code,
        whole_table: None,
    }
}

pub fn pieces(top: &Arc<TopBlock>) -> Vec<(Arc<TopBlock>, Option<Piece>)> {
    match &top.block {
        Block::Code {
            language,
            meta,
            code,
            closed,
        } if !language.as_deref().is_some_and(is_mermaid) => {
            let lines: Vec<&str> = code.trim_end_matches('\n').split('\n').collect();
            if lines.len() <= CODE_PIECE_LINES {
                return vec![(top.clone(), None)];
            }
            let whole: Arc<str> = Arc::from(code.as_str());
            let parts = lines.len().div_ceil(CODE_PIECE_LINES);
            lines
                .chunks(CODE_PIECE_LINES)
                .enumerate()
                .map(|(part, chunk)| {
                    let block = Block::Code {
                        language: language.clone(),
                        meta: meta.clone(),
                        code: chunk.join("\n"),
                        closed: *closed,
                    };
                    let offset = part * CODE_PIECE_LINES;
                    (
                        derived(top, block),
                        Some(piece(part, parts, offset, Some(whole.clone()))),
                    )
                })
                .collect()
        }
        Block::Table {
            alignments,
            header,
            rows,
        } if rows.len() > TABLE_PIECE_ROWS => {
            let parts = rows.len().div_ceil(TABLE_PIECE_ROWS);
            let whole = Arc::new(top.block.clone());
            rows.chunks(TABLE_PIECE_ROWS)
                .enumerate()
                .map(|(part, chunk)| {
                    let block = Block::Table {
                        alignments: alignments.clone(),
                        header: if part == 0 {
                            header.clone()
                        } else {
                            vec![Vec::new(); header.len()]
                        },
                        rows: chunk.to_vec(),
                    };
                    let offset = part * TABLE_PIECE_ROWS;
                    let piece = Piece {
                        whole_table: Some(whole.clone()),
                        ..piece(part, parts, offset, None)
                    };
                    (derived(top, block), Some(piece))
                })
                .collect()
        }
        Block::List { start, items } if items.len() > LIST_PIECE_ITEMS => {
            let parts = items.len().div_ceil(LIST_PIECE_ITEMS);
            items
                .chunks(LIST_PIECE_ITEMS)
                .enumerate()
                .map(|(part, chunk)| {
                    let block = Block::List {
                        start: *start,
                        items: chunk.to_vec(),
                    };
                    let offset = part * LIST_PIECE_ITEMS;
                    (derived(top, block), Some(piece(part, parts, offset, None)))
                })
                .collect()
        }
        _ => vec![(top.clone(), None)],
    }
}
