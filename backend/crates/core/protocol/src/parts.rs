//! Large server frames as `part` frames.
//!
//! The server serializes a frame, and when its JSON is longer than [`super::MAX_FRAME_BYTES`] it
//! sends [`split_for`]'s parts back to back instead. The client feeds every part to a [`Reassembler`]
//! and decodes the text it returns as a [`ServerFrame`]. A connection that opted into
//! [`super::GATEWAY_STREAM`] gets parts that name their frame's id, which may interleave with
//! other ids' parts; its client joins them with a [`MultiReassembler`] (D208).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use super::frames::{Part, ServerFrame};
use minicode_kernel::error::LimitInfo;

/// The most bytes one reassembled frame may hold: the 64 MiB inbound message cap plus frame
/// overhead (FT `shared/protocol/src/parts.rs:13-15`).
pub const MAX_REASSEMBLED_BYTES: usize = 80 * 1024 * 1024;

static NEXT_MESSAGE: AtomicU64 = AtomicU64::new(1);

/// An `of` no other part sequence of this process has: the one producer every split and every
/// relayed sequence takes theirs from.
pub fn mint_of() -> u64 {
    NEXT_MESSAGE.fetch_add(1, Ordering::Relaxed)
}

/// Cuts `frame_json` into `part` frames whose chunks hold at most `max` bytes each, cutting only
/// between UTF-8 characters and complete JSON escapes. A unit wider than `max` travels alone.
/// Each serialized part, including its escaped chunk and envelope, also fits MAX_FRAME_BYTES.
/// Every call takes an `of` unique in this process.
/// When supplied, `id` names the request or subscription the frame belongs to on every part.
pub fn split_for(
    frame_json: &str,
    max: usize,
    id: Option<u64>,
) -> Result<Vec<ServerFrame>, SplitError> {
    let of = mint_of();
    let header = Part {
        of,
        index: u32::MAX,
        count: u32::MAX,
        chunk: String::new(),
        id,
    };
    let mut chunks = Vec::new();
    let mut rest = frame_json;
    loop {
        let end = bounded_chunk_end(rest, max, &header);
        if end == 0 && !rest.is_empty() {
            return Err(SplitError::IncompleteEscape);
        }
        let (chunk, tail) = rest.split_at(end);
        chunks.push(chunk);
        rest = tail;
        if rest.is_empty() {
            break;
        }
    }
    let count = u32::try_from(chunks.len()).expect("a frame has fewer than 2^32 parts");
    Ok((0..count)
        .zip(chunks)
        .map(|(index, chunk)| {
            ServerFrame::Part(Part {
                of,
                index,
                count,
                chunk: chunk.to_owned(),
                id,
            })
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SplitError {
    #[error("a frame ends inside a JSON escape")]
    IncompleteEscape,
}

/// Bytes available for an escaped chunk, excluding the exact serialized empty envelope.
pub(crate) fn wire_chunk_budget(header: &Part) -> usize {
    let empty = Part {
        of: header.of,
        index: header.index,
        count: header.count,
        chunk: String::new(),
        id: header.id,
    };
    super::MAX_FRAME_BYTES
        - serde_json::to_string(&ServerFrame::Part(empty))
            .expect("a part is plain data")
            .len()
}

/// The prefix that fits both the raw chunk cap and the serialized-message cap. An incomplete
/// trailing escape stays with the relay's carry until its next upstream piece arrives.
pub(crate) fn bounded_chunk_end(text: &str, max: usize, header: &Part) -> usize {
    let budget = wire_chunk_budget(header);
    let mut end = 0;
    let mut escaped_bytes = 0;
    while end < text.len() {
        let rest = &text[end..];
        let ch = rest.chars().next().expect("the remaining text is nonempty");
        let unit_bytes = if ch == '\\' {
            match rest.as_bytes().get(1) {
                None => break,
                Some(b'u') => 6,
                Some(_) => {
                    1 + rest[1..]
                        .chars()
                        .next()
                        .expect("the escape has a value")
                        .len_utf8()
                }
            }
        } else {
            ch.len_utf8()
        };
        let Some(unit) = text.get(end..end + unit_bytes) else {
            break;
        };
        let bytes: usize = unit
            .chars()
            .map(|ch| match ch {
                '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
                ch if ch < ' ' => 6,
                ch => ch.len_utf8(),
            })
            .sum();
        if escaped_bytes + bytes > budget || (end > 0 && end + unit_bytes > max) {
            break;
        }
        end += unit_bytes;
        escaped_bytes += bytes;
    }
    end
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PartError {
    /// A part that isn't the next one of the message being assembled, or that isn't the first
    /// part of a new message.
    #[error("part out of order")]
    OutOfOrder,
    /// A part whose count disagrees with the first part's, or a count of 0.
    #[error("part count mismatch")]
    CountMismatch,
    /// `actual` is the bytes received so far for the message.
    #[error("reassembled frame too large: {0}")]
    TooLarge(LimitInfo),
    /// A multiplexed part without an id, with another id than its sequence's, or starting a
    /// second sequence for an id whose first isn't complete.
    #[error("part id mismatch")]
    IdMismatch,
}

/// Joins consecutive parts back into the frame's JSON. After an error it drops the message it was
/// assembling and expects a new one.
#[derive(Debug, Default)]
pub struct Reassembler {
    current: Option<Assembling>,
}

#[derive(Debug)]
struct Assembling {
    of: u64,
    count: u32,
    next: u32,
    text: String,
}

impl Reassembler {
    pub fn new() -> Reassembler {
        Reassembler::default()
    }

    /// Returns the frame's JSON once its last part arrives.
    pub fn push(&mut self, part: Part) -> Result<Option<String>, PartError> {
        let mut assembling = match self.current.take() {
            Some(assembling) => {
                if part.of != assembling.of || part.index != assembling.next {
                    return Err(PartError::OutOfOrder);
                }
                if part.count != assembling.count {
                    return Err(PartError::CountMismatch);
                }
                assembling
            }
            None => {
                if part.index != 0 {
                    return Err(PartError::OutOfOrder);
                }
                if part.count == 0 {
                    return Err(PartError::CountMismatch);
                }
                Assembling {
                    of: part.of,
                    count: part.count,
                    next: 0,
                    text: String::new(),
                }
            }
        };
        if assembling.append(&part.chunk)? {
            return Ok(Some(assembling.text));
        }
        self.current = Some(assembling);
        Ok(None)
    }
}

impl Assembling {
    /// Adds the next chunk; true once it was the last.
    fn append(&mut self, chunk: &str) -> Result<bool, PartError> {
        let actual = self.text.len() + chunk.len();
        if actual > MAX_REASSEMBLED_BYTES {
            return Err(PartError::TooLarge(reassembled_limit(actual)));
        }
        self.text.push_str(chunk);
        self.next += 1;
        Ok(self.next == self.count)
    }
}

/// `max_reassembled_bytes`, asked for `actual`.
pub fn reassembled_limit(actual: usize) -> LimitInfo {
    LimitInfo {
        name: "max_reassembled_bytes".to_owned(),
        max: MAX_REASSEMBLED_BYTES as u64,
        actual: actual as u64,
    }
}

/// Joins the id'd parts of a multiplexed connection (D208): one sequence per `of`, each tied to
/// its id, with other ids' parts between them. After an error the connection is broken; the
/// caller stops reading it.
#[derive(Debug, Default)]
pub struct MultiReassembler {
    /// By `of`, each with the id its first part named.
    assembling: HashMap<u64, (u64, Assembling)>,
}

impl MultiReassembler {
    pub fn new() -> MultiReassembler {
        MultiReassembler::default()
    }

    /// Returns the frame's id and JSON once its last part arrives.
    pub fn push(&mut self, part: Part) -> Result<Option<(u64, String)>, PartError> {
        let Some(id) = part.id else {
            return Err(PartError::IdMismatch);
        };
        let (owner, mut assembling) = match self.assembling.remove(&part.of) {
            Some((owner, assembling)) => {
                if owner != id {
                    return Err(PartError::IdMismatch);
                }
                if part.index != assembling.next {
                    return Err(PartError::OutOfOrder);
                }
                if part.count != assembling.count {
                    return Err(PartError::CountMismatch);
                }
                (owner, assembling)
            }
            None => {
                if part.index != 0 {
                    return Err(PartError::OutOfOrder);
                }
                if part.count == 0 {
                    return Err(PartError::CountMismatch);
                }
                if self.assembling.values().any(|(other, _)| *other == id) {
                    return Err(PartError::IdMismatch);
                }
                let assembling = Assembling {
                    of: part.of,
                    count: part.count,
                    next: 0,
                    text: String::new(),
                };
                (id, assembling)
            }
        };
        if assembling.append(&part.chunk)? {
            return Ok(Some((owner, assembling.text)));
        }
        self.assembling.insert(assembling.of, (owner, assembling));
        Ok(None)
    }

    /// A whole `res` or `end` for `id` arrived: the frame of `id` not yet complete is dropped.
    pub fn discard(&mut self, id: u64) {
        self.assembling.retain(|_, (owner, _)| *owner != id);
    }
}
