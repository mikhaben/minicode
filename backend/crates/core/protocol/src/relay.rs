//! Relaying a frame from one connection to another without reassembling it (D208). The gateway
//! rewrites only the id at the head of a frame's JSON, gives a relayed part sequence its own `of`
//! and `id`, and reads a subscription item's cursor as the pieces pass. Everything else in the
//! frame passes as it came, unknown fields included.
//!
//! A producer that advertises [`super::GATEWAY_STREAM`] starts every `res`, `snap` and `evt`
//! frame with `{"t":"<kind>","id":<id>`, so the head sits in the first piece and nothing inside
//! the payload is ever taken for it.

use super::MAX_FRAME_BYTES;
use super::frames::Part;
use super::parts::{
    MAX_REASSEMBLED_BYTES, bounded_chunk_end, mint_of, reassembled_limit, wire_chunk_budget,
};
use minicode_kernel::error::LimitInfo;

/// The frames that start with their id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Res,
    Snap,
    Evt,
    End,
}

const KINDS: [(&str, Kind); 4] = [
    ("res", Kind::Res),
    ("snap", Kind::Snap),
    ("evt", Kind::Evt),
    ("end", Kind::End),
];

/// A frame's head: its kind, its id and where the id's digits are in its JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub kind: Kind,
    pub id: u64,
    start: usize,
    end: usize,
}

/// The head of `text` when it starts with `{"t":"<kind>","id":<digits>` followed by `,` or `}`.
pub fn head(text: &str) -> Option<Head> {
    let rest = text.strip_prefix("{\"t\":\"")?;
    let (kind, rest) = KINDS.iter().find_map(|(name, kind)| {
        let rest = rest.strip_prefix(name)?.strip_prefix("\",\"id\":")?;
        Some((*kind, rest))
    })?;
    let start = text.len() - rest.len();
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let end = start + digits;
    if digits == 0 || !matches!(text.as_bytes().get(end), Some(b',' | b'}')) {
        return None;
    }
    let id = text[start..end].parse().ok()?;
    Some(Head {
        kind,
        id,
        start,
        end,
    })
}

/// `text` with the id of its head replaced by `id`.
pub fn with_id(text: &str, head: &Head, id: u64) -> String {
    let id = id.to_string();
    let mut out = String::with_capacity(text.len() - (head.end - head.start) + id.len());
    out.push_str(&text[..head.start]);
    out.push_str(&id);
    out.push_str(&text[head.end..]);
    out
}

/// The top-level `cursor` of a whole frame's JSON.
pub fn cursor_of(text: &str) -> Option<String> {
    let mut scan = CursorScan::default();
    scan.feed(text);
    scan.cursor()
}

/// Reads the top-level `cursor` string of a frame's JSON as its pieces pass, keeping only that
/// value and a key's first bytes. Structural characters are ASCII, so pieces cut between UTF-8
/// characters scan the same as the whole text.
#[derive(Debug, Default)]
pub struct CursorScan {
    depth: u32,
    in_string: bool,
    escaped: bool,
    /// At depth 1, whether the next string is a key.
    key_next: bool,
    reading: Reading,
    /// The key being read, kept only while it may still be `cursor`.
    key: Vec<u8>,
    key_is_cursor: bool,
    /// The cursor's value as it appears between its quotes, escapes included.
    value: Vec<u8>,
    cursor: Option<Vec<u8>>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Reading {
    #[default]
    Other,
    Key,
    Cursor,
}

const CURSOR_KEY: &[u8] = b"cursor";

impl CursorScan {
    pub fn feed(&mut self, piece: &str) {
        for &byte in piece.as_bytes() {
            self.byte(byte);
        }
    }

    fn byte(&mut self, byte: u8) {
        if self.in_string {
            if self.escaped {
                self.escaped = false;
                self.keep(byte);
            } else if byte == b'\\' {
                self.escaped = true;
                self.keep(byte);
            } else if byte == b'"' {
                self.in_string = false;
                match self.reading {
                    Reading::Key => self.key_is_cursor = self.key == CURSOR_KEY,
                    Reading::Cursor => self.cursor = Some(std::mem::take(&mut self.value)),
                    Reading::Other => {}
                }
                self.reading = Reading::Other;
            } else {
                self.keep(byte);
            }
            return;
        }
        match byte {
            b'"' => {
                self.in_string = true;
                self.reading = match (self.depth, self.key_next) {
                    (1, true) => {
                        self.key.clear();
                        Reading::Key
                    }
                    (1, false) if self.key_is_cursor => {
                        self.value.clear();
                        Reading::Cursor
                    }
                    _ => Reading::Other,
                };
            }
            b'{' | b'[' => {
                self.depth += 1;
                if self.depth == 1 {
                    self.key_next = true;
                }
            }
            b'}' | b']' => self.depth = self.depth.saturating_sub(1),
            b':' if self.depth == 1 => self.key_next = false,
            b',' if self.depth == 1 => {
                self.key_next = true;
                self.key_is_cursor = false;
            }
            _ => {}
        }
    }

    fn keep(&mut self, byte: u8) {
        match self.reading {
            Reading::Key if self.key.len() <= CURSOR_KEY.len() => self.key.push(byte),
            Reading::Cursor => self.value.push(byte),
            Reading::Key | Reading::Other => {}
        }
    }

    /// The cursor read so far, unescaped.
    pub fn cursor(&self) -> Option<String> {
        let raw = self.cursor.as_ref()?;
        let mut quoted = Vec::with_capacity(raw.len() + 2);
        quoted.push(b'"');
        quoted.extend_from_slice(raw);
        quoted.push(b'"');
        serde_json::from_slice(&quoted).ok()
    }
}

/// Why a frame couldn't be relayed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayError {
    /// A malformed frame cannot be split into complete JSON escapes.
    #[error("invalid frame: {0}")]
    InvalidFrame(#[from] super::parts::SplitError),
    /// The upstream broke the part or head contract.
    #[error("{0}")]
    Protocol(String),
    /// A limit of the rewritten frame: its total bytes or its part count.
    #[error("{0}")]
    Limit(LimitInfo),
}

/// One upstream part sequence re-issued under another id and a fresh `of`, without reassembly.
/// The declared count reserves the worst-case wire expansion of each upstream chunk. Empty
/// pieces fill its unused slots, keeping the count stable and each push's allocation bounded.
/// Only an incomplete trailing JSON escape and the cursor carry into the next upstream piece.
#[derive(Debug)]
pub struct PartRelay {
    upstream_of: u64,
    upstream_count: u32,
    /// The next upstream index expected.
    next: u32,
    of: u64,
    id: u64,
    count: u32,
    index: u32,
    slots: u32,
    kind: Kind,
    carry: String,
    /// Bytes of the rewritten frame so far.
    written: usize,
    scan: CursorScan,
}

impl PartRelay {
    /// The first part of an upstream sequence, which carries the frame's head, re-issued for `id`.
    pub fn start(part: &Part, id: u64) -> Result<(PartRelay, Vec<Part>), RelayError> {
        if part.index != 0 || part.count == 0 {
            return Err(RelayError::Protocol(format!(
                "a relayed frame started with part {} of {}",
                part.index, part.count
            )));
        }
        checked_chunk(part)?;
        let head = head(&part.chunk).ok_or_else(|| {
            RelayError::Protocol(
                "a relayed frame's first part doesn't start with its kind and id".to_owned(),
            )
        })?;
        if head.kind == Kind::End {
            return Err(RelayError::Protocol(
                "an end frame came in parts".to_owned(),
            ));
        }
        let chunk = with_id(&part.chunk, &head, id);
        let widest = Part {
            of: u64::MAX,
            index: u32::MAX,
            count: u32::MAX,
            chunk: String::new(),
            id: Some(u64::MAX),
        };
        let id_growth = u64::MAX.to_string().len() - 1;
        let slots =
            (6 * (MAX_FRAME_BYTES + id_growth + 5)).div_ceil(wire_chunk_budget(&widest) - 7) as u32;
        let asked = u64::from(part.count) * u64::from(slots);
        let count = u32::try_from(asked).map_err(|_| {
            RelayError::Limit(LimitInfo {
                name: "part_count".to_owned(),
                max: u64::from(u32::MAX),
                actual: asked,
            })
        })?;
        let mut relay = PartRelay {
            upstream_of: part.of,
            upstream_count: part.count,
            next: 0,
            of: mint_of(),
            id,
            count,
            index: 0,
            slots,
            kind: head.kind,
            carry: String::new(),
            written: 0,
            scan: CursorScan::default(),
        };
        let parts = relay.take(chunk)?;
        Ok((relay, parts))
    }

    /// The next upstream part; the parts to send for it.
    pub fn push(&mut self, part: &Part) -> Result<Vec<Part>, RelayError> {
        if self.complete()
            || part.of != self.upstream_of
            || part.index != self.next
            || part.count != self.upstream_count
        {
            return Err(RelayError::Protocol(format!(
                "relayed part {} of {} ({}) doesn't follow part {} of {} ({})",
                part.index, part.count, part.of, self.next, self.upstream_count, self.upstream_of
            )));
        }
        checked_chunk(part)?;
        self.take(part.chunk.clone())
    }

    /// Whether the upstream's last part went through.
    pub fn complete(&self) -> bool {
        self.next == self.upstream_count
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The frame's top-level cursor, once the part that holds it went through.
    pub fn cursor(&self) -> Option<String> {
        self.scan.cursor()
    }

    fn take(&mut self, chunk: String) -> Result<Vec<Part>, RelayError> {
        self.next += 1;
        self.written += chunk.len();
        if self.written > MAX_REASSEMBLED_BYTES {
            return Err(RelayError::Limit(reassembled_limit(self.written)));
        }
        let mut text = std::mem::take(&mut self.carry);
        text.push_str(&chunk);
        let mut parts = Vec::new();
        while !text.is_empty() {
            let header = Part {
                of: self.of,
                index: self.index,
                count: self.count,
                chunk: String::new(),
                id: Some(self.id),
            };
            let cut = bounded_chunk_end(&text, MAX_FRAME_BYTES, &header);
            if cut == 0 {
                break;
            }
            let rest = text.split_off(cut);
            parts.push(self.emit(text));
            text = rest;
        }
        if self.complete() && !text.is_empty() {
            return Err(RelayError::Protocol(
                "a relayed frame ends inside a JSON escape".to_owned(),
            ));
        }
        self.carry = text;
        let end = self.next * self.slots;
        if self.index > end {
            return Err(RelayError::Protocol(
                "a relayed frame doesn't fit its declared parts".to_owned(),
            ));
        }
        while self.index < end {
            parts.push(self.emit(String::new()));
        }
        Ok(parts)
    }

    fn emit(&mut self, chunk: String) -> Part {
        if self.kind != Kind::Res {
            self.scan.feed(&chunk);
        }
        let part = Part {
            of: self.of,
            index: self.index,
            count: self.count,
            chunk,
            id: Some(self.id),
        };
        self.index += 1;
        part
    }
}

/// An upstream chunk is at most [`MAX_FRAME_BYTES`], so a piece plus the escape carry is bounded.
fn checked_chunk(part: &Part) -> Result<(), RelayError> {
    if part.chunk.len() > MAX_FRAME_BYTES {
        return Err(RelayError::Protocol(format!(
            "a relayed part's chunk holds {} bytes, more than {MAX_FRAME_BYTES}",
            part.chunk.len()
        )));
    }
    Ok(())
}
