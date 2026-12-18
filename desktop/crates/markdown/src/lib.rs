mod alerts;
mod build;
mod fence;
mod images;
mod mermaid;

use std::ops::Range;
use std::sync::Arc;

pub use alerts::split_alert;
pub use build::{parse_blocks, parse_blocks_with};
pub use fence::{CodeFence, file_name_for_language, language_from_file_name};
pub use mermaid::{DIAGRAM_FILE_NAME, DiagramLook, diagram_code_fence, is_mermaid, mermaid_svg};

pub const BLOCKS_A_GROWING_END_CAN_RESHAPE: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub math: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub style: InlineStyle,
    pub link: Option<String>,
    pub image: Option<InlineImage>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InlineImage {
    pub source: String,
    pub title: Option<String>,
    pub width: Option<String>,
    pub height: Option<String>,
    pub align: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Code {
        language: Option<String>,
        meta: String,
        code: String,
        closed: bool,
    },
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<Align>,
        header: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Rule,
    Html(String),
    Math(String),
    Footnote {
        label: String,
        blocks: Vec<Block>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopBlock {
    pub id: BlockId,
    pub range: Range<usize>,
    pub block: Block,
}

#[derive(Debug, Default)]
pub struct Document {
    text: String,
    blocks: Vec<Arc<TopBlock>>,
    next_id: u64,
    last_parse_bytes: usize,
    hard_breaks: bool,
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind(['\n', '\r']).map_or(0, |end| end + 1)
}

fn has_nonlocal_construct(text: &str) -> bool {
    text.contains("]:") || has_footnote_reference(text)
}

fn has_footnote_reference(text: &str) -> bool {
    text.match_indices("[^").any(|(at, _)| {
        let label: String = text[at + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        !label.is_empty() && label.len() <= 200 && text[at + 2 + label.len()..].starts_with(']')
    })
}

impl Document {
    pub fn new(text: &str) -> Document {
        let mut document = Document::default();
        document.set_text(text);
        document
    }

    pub fn with_hard_breaks(text: &str) -> Document {
        let mut document = Document {
            hard_breaks: true,
            ..Document::default()
        };
        document.set_text(text);
        document
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn blocks(&self) -> &[Arc<TopBlock>] {
        &self.blocks
    }

    pub fn last_parse_bytes(&self) -> usize {
        self.last_parse_bytes
    }

    pub fn append(&mut self, delta: &str) {
        let mut text = std::mem::take(&mut self.text);
        text.push_str(delta);
        self.reparse(text, true);
    }

    pub fn set_text(&mut self, text: &str) {
        let grows = text.starts_with(self.text.as_str());
        self.reparse(text.to_owned(), grows);
    }

    fn reparse(&mut self, text: String, grows: bool) {
        let settled = if grows
            && self.blocks.len() > BLOCKS_A_GROWING_END_CAN_RESHAPE
            && !has_nonlocal_construct(&text)
        {
            self.blocks.len() - BLOCKS_A_GROWING_END_CAN_RESHAPE
        } else {
            0
        };
        let offset = if settled == 0 {
            0
        } else {
            line_start(&text, self.blocks[settled].range.start)
        };
        let tail = &text[offset..];
        self.last_parse_bytes = tail.len();
        let parsed = parse_blocks_with(tail, self.hard_breaks);
        let mut previous = std::mem::take(&mut self.blocks);
        let replaced = previous.split_off(settled);
        self.blocks = previous;
        for (index, (range, block)) in parsed.into_iter().enumerate() {
            let range = range.start + offset..range.end + offset;
            let kept = replaced
                .get(index)
                .filter(|old| old.range == range && old.block == block)
                .cloned();
            let top = kept.unwrap_or_else(|| {
                self.next_id += 1;
                Arc::new(TopBlock {
                    id: BlockId(self.next_id),
                    range,
                    block,
                })
            });
            self.blocks.push(top);
        }
        self.text = text;
    }
}
