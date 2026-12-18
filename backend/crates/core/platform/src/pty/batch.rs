use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};

pub struct Batcher {
    max_bytes: usize,
    delay: Duration,
    pending: BytesMut,
    first: Option<Instant>,
}

impl Batcher {
    pub fn new(max_bytes: usize, delay: Duration) -> Batcher {
        Batcher {
            max_bytes,
            delay,
            pending: BytesMut::new(),
            first: None,
        }
    }

    pub fn push(&mut self, bytes: &[u8], now: Instant) -> Option<Bytes> {
        if bytes.is_empty() {
            return None;
        }
        if self.pending.is_empty() {
            self.first = Some(now);
        }
        self.pending.extend_from_slice(bytes);
        if self.pending.len() < self.max_bytes {
            return None;
        }
        let batch = self.pending.split_to(self.max_bytes).freeze();
        self.first = (!self.pending.is_empty()).then_some(now);
        Some(batch)
    }

    pub fn due(&mut self, now: Instant) -> Option<Bytes> {
        let deadline = self.deadline()?;
        if now < deadline {
            return None;
        }
        self.take(now)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.first.map(|first| first + self.delay)
    }

    pub fn flush(&mut self) -> Option<Bytes> {
        let now = self.first?;
        self.take(now)
    }

    fn take(&mut self, now: Instant) -> Option<Bytes> {
        if self.pending.is_empty() {
            self.first = None;
            return None;
        }
        let len = self.pending.len().min(self.max_bytes);
        let batch = self.pending.split_to(len).freeze();
        self.first = (!self.pending.is_empty()).then_some(now);
        Some(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn small_pushes_come_out_once_per_delay() {
        let start = Instant::now();
        let mut batcher = Batcher::new(32 * 1024, 8 * MS);
        let mut batches = Vec::new();
        for i in 0..32u32 {
            let now = start + i * MS;
            if let Some(batch) = batcher.due(now) {
                batches.push((i, batch));
            }
            assert_eq!(batcher.push(&[i as u8], now), None);
        }
        let at: Vec<u32> = batches.iter().map(|(i, _)| *i).collect();
        assert_eq!(at, [8, 16, 24]);
        for (index, (_, batch)) in batches.iter().enumerate() {
            let first = index as u8 * 8;
            let expected: Vec<u8> = (first..first + 8).collect();
            assert_eq!(&batch[..], &expected[..]);
        }
        assert_eq!(batcher.deadline(), Some(start + 24 * MS + 8 * MS));
    }

    #[test]
    fn a_large_push_gives_one_full_batch_and_keeps_the_rest_until_due() {
        let start = Instant::now();
        let mut batcher = Batcher::new(32 * 1024, 8 * MS);
        let input: Vec<u8> = (0..40 * 1024).map(|i| (i % 251) as u8).collect();

        let full = batcher.push(&input, start).expect("a full batch at once");
        assert_eq!(&full[..], &input[..32 * 1024]);
        assert_eq!(batcher.due(start + 7 * MS), None);
        let rest = batcher.due(start + 8 * MS).expect("the remainder once due");
        assert_eq!(&rest[..], &input[32 * 1024..]);
        assert_eq!(batcher.deadline(), None);
        assert_eq!(batcher.flush(), None);
    }

    #[test]
    fn flush_takes_everything_in_capped_batches() {
        let start = Instant::now();
        let mut batcher = Batcher::new(4, 8 * MS);
        assert_eq!(batcher.push(b"abc", start), None);
        assert_eq!(
            batcher.push(b"defghij", start + MS).as_deref(),
            Some(&b"abcd"[..])
        );
        let mut rest = Vec::new();
        while let Some(batch) = batcher.flush() {
            assert!(batch.len() <= 4);
            rest.extend_from_slice(&batch);
        }
        assert_eq!(rest, b"efghij");
        assert_eq!(batcher.deadline(), None);
    }
}
