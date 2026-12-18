use std::collections::VecDeque;

pub(crate) const RING_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gap;

#[derive(Debug)]
pub(crate) struct Ring {
    bytes: VecDeque<u8>,
    start: u64,
    capacity: usize,
    truncated: bool,
}

impl Ring {
    pub(crate) fn new(capacity: usize) -> Ring {
        Ring {
            bytes: VecDeque::new(),
            start: 0,
            capacity,
            truncated: false,
        }
    }

    pub(crate) fn append(&mut self, data: &[u8]) {
        let overflow = (self.bytes.len() + data.len()).saturating_sub(self.capacity);
        if overflow == 0 {
            self.bytes.extend(data);
            return;
        }
        self.truncated = true;
        self.start += overflow as u64;
        let kept_old = overflow.min(self.bytes.len());
        self.bytes.drain(..kept_old);
        self.bytes.extend(&data[overflow - kept_old..]);
    }

    pub(crate) fn start(&self) -> u64 {
        self.start
    }

    pub(crate) fn end(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }

    pub(crate) fn truncated(&self) -> bool {
        self.truncated
    }

    pub(crate) fn read(&self, from: u64, max: usize) -> Result<Vec<u8>, Gap> {
        if from < self.start || from > self.end() {
            return Err(Gap);
        }
        let at = usize::try_from(from - self.start).map_err(|_| Gap)?;
        let len = (self.bytes.len() - at).min(max);
        Ok(self.bytes.range(at..at + len).copied().collect())
    }

    pub(crate) fn retained(&self) -> Vec<u8> {
        let (front, back) = self.bytes.as_slices();
        [front, back].concat()
    }

    pub(crate) fn replayable(&self) -> Vec<u8> {
        if !self.truncated {
            return self.retained();
        }
        match self.bytes.iter().position(|byte| *byte == b'\n') {
            Some(newline) => self.bytes.range(newline + 1..).copied().collect(),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_exactly_the_newest_capacity_including_partial_chunks_and_reports_truncation() {
        let mut ring = Ring::new(RING_BYTES);
        ring.append(&vec![1; RING_BYTES - 2]);
        ring.append(&[0xff, 0x80]);
        assert!(!ring.truncated());
        assert_eq!((ring.start(), ring.end()), (0, RING_BYTES as u64));
        ring.append(&[0x00, 0xfe, 0x81]);
        let bytes = ring.retained();
        assert_eq!(bytes.len(), RING_BYTES);
        assert_eq!(&bytes[RING_BYTES - 5..], &[0xff, 0x80, 0x00, 0xfe, 0x81]);
        assert!(bytes[..RING_BYTES - 5].iter().all(|byte| *byte == 1));
        assert!(ring.truncated());
        assert_eq!((ring.start(), ring.end()), (3, RING_BYTES as u64 + 3));

        let mut whole = vec![2; RING_BYTES];
        whole.extend_from_slice(&[3, 4]);
        ring.append(&whole);
        let mut expected = vec![2; RING_BYTES - 2];
        expected.extend_from_slice(&[3, 4]);
        assert_eq!(ring.retained(), expected);
        assert_eq!(ring.end(), 2 * RING_BYTES as u64 + 5);
    }

    #[test]
    fn reads_only_offsets_it_still_keeps() {
        let mut ring = Ring::new(8);
        ring.append(b"abcdef");
        ring.append(b"ghij");
        assert_eq!((ring.start(), ring.end()), (2, 10));
        assert_eq!(ring.read(1, 4), Err(Gap));
        assert_eq!(ring.read(11, 4), Err(Gap));
        assert_eq!(ring.read(2, 3).unwrap(), b"cde");
        assert_eq!(ring.read(7, 64).unwrap(), b"hij");
        assert_eq!(ring.read(10, 64).unwrap(), b"");
    }
}
