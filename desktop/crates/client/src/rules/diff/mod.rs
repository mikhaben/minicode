pub mod actions;
pub mod chunk;
pub mod line_diff;
pub mod merge;
pub mod unified;
pub mod window;

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub from_a: usize,
    pub to_a: usize,
    pub from_b: usize,
    pub to_b: usize,
}

impl Change {
    pub(crate) fn offset(self, off_a: isize, off_b: isize) -> Self {
        Self {
            from_a: self.from_a.saturating_add_signed(off_a),
            to_a: self.to_a.saturating_add_signed(off_a),
            from_b: self.from_b.saturating_add_signed(off_b),
            to_b: self.to_b.saturating_add_signed(off_b),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub changes: Vec<Change>,
    pub precise: bool,
}

pub trait Clock {
    fn now_ms(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub scan_limit: Option<i64>,
    pub timeout_ms: i64,
}

pub const LINE_PASS: Budget = Budget {
    scan_limit: Some(5_000),
    timeout_ms: 200,
};

pub const EDITOR: Budget = Budget {
    scan_limit: Some(5_000),
    timeout_ms: 100,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Characters(Budget),
    Lines,
}

#[derive(Clone, Copy)]
pub struct DiffConfig<'c> {
    pub engine: Engine,
    pub clock: &'c dyn Clock,
}

impl<'c> DiffConfig<'c> {
    pub fn unified(clock: &'c dyn Clock) -> Self {
        Self {
            engine: Engine::Lines,
            clock,
        }
    }

    pub fn editor(clock: &'c dyn Clock) -> Self {
        Self {
            engine: Engine::Characters(EDITOR),
            clock,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextLine {
    pub number: usize,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utf16Text {
    units: Vec<u16>,
    starts: Vec<usize>,
}

const NEWLINE: u16 = b'\n' as u16;

impl Utf16Text {
    pub fn new(text: &str) -> Self {
        Self::from_units(text.encode_utf16().collect())
    }

    pub fn from_units(units: Vec<u16>) -> Self {
        let starts = std::iter::once(0)
            .chain(
                units
                    .iter()
                    .enumerate()
                    .filter(|(_, unit)| **unit == NEWLINE)
                    .map(|(at, _)| at + 1),
            )
            .collect();
        Self { units, starts }
    }

    pub fn len16(&self) -> usize {
        self.units.len()
    }

    pub fn units(&self) -> &[u16] {
        &self.units
    }

    pub fn lines(&self) -> usize {
        self.starts.len()
    }

    pub fn line(&self, number: usize) -> TextLine {
        let from = self.starts[number - 1];
        let to = self
            .starts
            .get(number)
            .map_or(self.units.len(), |next| next - 1);
        TextLine { number, from, to }
    }

    pub fn line_at(&self, pos: usize) -> TextLine {
        self.line(self.starts.partition_point(|start| *start <= pos).max(1))
    }

    pub fn slice(&self, from: usize, to: usize) -> &[u16] {
        let to = to.min(self.units.len());
        &self.units[from.min(to)..to]
    }

    pub fn slice_string(&self, from: usize, to: usize) -> String {
        String::from_utf16_lossy(self.slice(from, to))
    }

    pub fn byte_offset(text: &str, pos: usize) -> usize {
        let mut units = 0;
        for (byte, ch) in text.char_indices() {
            if units >= pos {
                return byte;
            }
            units += ch.len_utf16();
        }
        text.len()
    }
}
