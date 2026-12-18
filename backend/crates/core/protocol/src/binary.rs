//! Binary WebSocket frames, which carry terminal bytes. They go only to a client whose `hello`
//! opted into `binary` (D82, D92).
//!
//! Every terminal frame starts with a kind byte and the subscription id it belongs to, a little-endian
//! `u64`. An output frame adds the stream offset of its first byte, an input frame the sequence of
//! its unit, each also a little-endian `u64`:
//!
//! | Kind | Direction | Layout |
//! | --- | --- | --- |
//! | `0x01` output | server to client | `[0x01][sub][offset][bytes]` |
//! | `0x02` replay | server to client | `[0x02][sub][bytes]` |
//! | `0x81` input | client to server | `[0x81][sub][seq][bytes]`: unit `seq` of the subscription's input stream, one keystroke, IME commit or whole paste |
//! | `0x82` reply | client to server | `[0x82][sub][bytes]`: an emulator's automatic reply |
//!
//! Input is addressed by the sender's own subscription, so only a connection that watches a
//! terminal can type into it. The terminal applies each unit of a stream once, in order (D387).
//!
//! CH22's exception needs `deflate-v1`, not `binary`: server-only kind `0x03` carries a 4-byte
//! big-endian uncompressed UTF-8 length and raw deflate of one text message, with no subscription id.

use minicode_kernel::error::LimitInfo;

/// The most bytes an output or replay frame carries. Policy (FT P5-D5): far under the 4 MiB frame
/// cap, and fine-grained against the 16 MiB subscription budget.
pub const MAX_TERMINAL_CHUNK_BYTES: usize = 64 * 1024;
/// The most bytes an input or reply frame carries: `terminal_write_bytes` (D75, FT's value). The
/// same value is the client's queued-input budget.
pub const MAX_TERMINAL_INPUT_BYTES: usize = 4 * 1024 * 1024;
/// The kind byte and the subscription id. An output frame adds an 8-byte offset, an input frame
/// an 8-byte sequence.
pub const HEADER_BYTES: usize = 9;
const OUTPUT_HEADER_BYTES: usize = HEADER_BYTES + 8;
const INPUT_HEADER_BYTES: usize = HEADER_BYTES + 8;

pub const KIND_TERMINAL_OUTPUT: u8 = 0x01;
pub const KIND_TERMINAL_REPLAY: u8 = 0x02;
pub const KIND_TERMINAL_INPUT: u8 = 0x81;
pub const KIND_TERMINAL_REPLY: u8 = 0x82;
pub const KIND_DEFLATE_TEXT: u8 = 0x03;

const CHUNK_LIMIT: &str = "terminal_chunk_bytes";
const INPUT_LIMIT: &str = "terminal_write_bytes";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryFrame<'a> {
    /// Live output; `offset` is the stream position of the first byte.
    TerminalOutput {
        sub: u64,
        offset: u64,
        bytes: &'a [u8],
    },
    TerminalReplay {
        sub: u64,
        bytes: &'a [u8],
    },
    /// Input unit `seq` of the subscription's input stream.
    TerminalInput {
        sub: u64,
        seq: u64,
        bytes: &'a [u8],
    },
    TerminalReply {
        sub: u64,
        bytes: &'a [u8],
    },
}

/// What one client input frame is (D387).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// Unit `seq` of the subscription's input stream: an input frame.
    Unit(u64),
    /// An emulator's automatic reply, outside the stream: a reply frame.
    Reply,
}

impl<'a> BinaryFrame<'a> {
    /// The input or reply frame of `kind` for subscription `sub`.
    pub fn input(sub: u64, kind: InputKind, bytes: &'a [u8]) -> BinaryFrame<'a> {
        match kind {
            InputKind::Unit(seq) => BinaryFrame::TerminalInput { sub, seq, bytes },
            InputKind::Reply => BinaryFrame::TerminalReply { sub, bytes },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BinaryError {
    #[error("binary frame of {len} bytes is shorter than its {header}-byte header")]
    Short { len: usize, header: usize },
    #[error("unknown binary frame kind {0:#04x}")]
    UnknownKind(u8),
    /// The payload is over its kind's limit: `terminal_chunk_bytes` for output and replay,
    /// `terminal_write_bytes` for input and replies. The header was read, so the refusal can go
    /// to the subscription that sent it.
    #[error("{limit}")]
    TooLarge {
        kind: u8,
        sub: u64,
        limit: LimitInfo,
    },
}

impl minicode_kernel::LogCause for BinaryError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            BinaryError::Short { .. } => "binary.short".into(),
            BinaryError::UnknownKind(_) => "binary.unknown_kind".into(),
            BinaryError::TooLarge { limit, .. } => format!("limit.{}", limit.name).into(),
        }
    }
}

pub fn encode(frame: &BinaryFrame<'_>) -> Vec<u8> {
    let (kind, sub, word, bytes) = match *frame {
        BinaryFrame::TerminalOutput { sub, offset, bytes } => {
            (KIND_TERMINAL_OUTPUT, sub, Some(offset), bytes)
        }
        BinaryFrame::TerminalReplay { sub, bytes } => (KIND_TERMINAL_REPLAY, sub, None, bytes),
        BinaryFrame::TerminalInput { sub, seq, bytes } => {
            (KIND_TERMINAL_INPUT, sub, Some(seq), bytes)
        }
        BinaryFrame::TerminalReply { sub, bytes } => (KIND_TERMINAL_REPLY, sub, None, bytes),
    };
    let mut out = Vec::with_capacity(OUTPUT_HEADER_BYTES + bytes.len());
    out.push(kind);
    out.extend_from_slice(&sub.to_le_bytes());
    if let Some(word) = word {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(bytes);
    out
}

/// Reads the kind and the header first, then checks the payload against its kind's limit.
pub fn decode(frame: &[u8]) -> Result<BinaryFrame<'_>, BinaryError> {
    let Some(&kind) = frame.first() else {
        return Err(BinaryError::Short {
            len: 0,
            header: HEADER_BYTES,
        });
    };
    let (header, limit, limit_name) = match kind {
        KIND_TERMINAL_OUTPUT => (OUTPUT_HEADER_BYTES, MAX_TERMINAL_CHUNK_BYTES, CHUNK_LIMIT),
        KIND_TERMINAL_REPLAY => (HEADER_BYTES, MAX_TERMINAL_CHUNK_BYTES, CHUNK_LIMIT),
        KIND_TERMINAL_INPUT => (INPUT_HEADER_BYTES, MAX_TERMINAL_INPUT_BYTES, INPUT_LIMIT),
        KIND_TERMINAL_REPLY => (HEADER_BYTES, MAX_TERMINAL_INPUT_BYTES, INPUT_LIMIT),
        other => return Err(BinaryError::UnknownKind(other)),
    };
    if frame.len() < header {
        return Err(BinaryError::Short {
            len: frame.len(),
            header,
        });
    }
    let sub = read_u64(&frame[1..HEADER_BYTES]);
    let bytes = &frame[header..];
    if bytes.len() > limit {
        return Err(BinaryError::TooLarge {
            kind,
            sub,
            limit: LimitInfo {
                name: limit_name.to_owned(),
                max: limit as u64,
                actual: bytes.len() as u64,
            },
        });
    }
    Ok(match kind {
        KIND_TERMINAL_OUTPUT => BinaryFrame::TerminalOutput {
            sub,
            offset: read_u64(&frame[HEADER_BYTES..OUTPUT_HEADER_BYTES]),
            bytes,
        },
        KIND_TERMINAL_REPLAY => BinaryFrame::TerminalReplay { sub, bytes },
        KIND_TERMINAL_INPUT => BinaryFrame::TerminalInput {
            sub,
            seq: read_u64(&frame[HEADER_BYTES..INPUT_HEADER_BYTES]),
            bytes,
        },
        _ => BinaryFrame::TerminalReply { sub, bytes },
    })
}

/// Splits output or replay bytes into payloads of at most [`MAX_TERMINAL_CHUNK_BYTES`].
pub fn chunks(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.chunks(MAX_TERMINAL_CHUNK_BYTES)
}

/// `bytes` is exactly eight bytes, sliced by the caller from a checked header.
fn read_u64(bytes: &[u8]) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(bytes);
    u64::from_le_bytes(word)
}
