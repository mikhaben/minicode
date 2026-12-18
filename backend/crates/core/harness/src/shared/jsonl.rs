use minicode_kernel::LogCause;
use std::io;

use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use minicode_kernel::LimitExceeded;

pub const HARNESS_LINE_BYTES: usize = 64 * 1024 * 1024;

pub const PREVIEW_CHARS: usize = 120;

const RETAINED_LINE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineError {
    #[error("line {line_no} is not JSON: {preview}")]
    NotJson { line_no: u64, preview: String },
    #[error("line {line_no} is too long: {limit}")]
    TooLong { line_no: u64, limit: LimitExceeded },
}

impl LogCause for LineError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            LineError::NotJson { .. } => "line.not_json".into(),
            LineError::TooLong { limit, .. } => limit.cause(),
        }
    }
}

pub struct Line<'a> {
    pub no: u64,
    pub bytes: &'a [u8],
}

pub struct LineReader<R> {
    reader: BufReader<R>,
    max_line_bytes: usize,
    line: Vec<u8>,
    handed: bool,
    skipping: Option<u64>,
    line_no: u64,
}

impl<R: AsyncRead + Unpin> LineReader<R> {
    pub fn new(reader: R, max_line_bytes: usize) -> Self {
        Self {
            reader: BufReader::new(reader),
            max_line_bytes,
            line: Vec::new(),
            handed: false,
            skipping: None,
            line_no: 0,
        }
    }

    pub async fn next_line(&mut self) -> io::Result<Option<Result<Line<'_>, LineError>>> {
        if std::mem::take(&mut self.handed) {
            self.line.clear();
            self.line.shrink_to(RETAINED_LINE_BYTES);
        }
        let max = u64::try_from(self.max_line_bytes).unwrap_or(u64::MAX);
        loop {
            if let Some(skipped) = self.skipping {
                let actual = self.skip_line(skipped).await?;
                self.skipping = None;
                self.line_no += 1;
                return Ok(Some(Err(LineError::TooLong {
                    line_no: self.line_no,
                    limit: LimitExceeded {
                        name: "harness_line_bytes",
                        limit: max,
                        actual,
                    },
                })));
            }
            let room = max.saturating_add(1).saturating_sub(self.line.len() as u64);
            let read = (&mut self.reader)
                .take(room)
                .read_until(b'\n', &mut self.line)
                .await?;
            if read == 0 && self.line.is_empty() {
                return Ok(None);
            }
            if read == 0 || self.line.ends_with(b"\n") {
                self.line_no += 1;
                self.handed = true;
                return Ok(Some(Ok(Line {
                    no: self.line_no,
                    bytes: trim_line_end(&self.line),
                })));
            }
            if self.line.len() > self.max_line_bytes {
                self.skipping = Some(self.line.len() as u64);
                self.line.clear();
                self.line.shrink_to(RETAINED_LINE_BYTES);
            }
        }
    }

    async fn skip_line(&mut self, mut skipped: u64) -> io::Result<u64> {
        loop {
            let buffer = self.reader.fill_buf().await?;
            if buffer.is_empty() {
                return Ok(skipped);
            }
            match buffer.iter().position(|&b| b == b'\n') {
                Some(at) => {
                    self.reader.consume(at + 1);
                    return Ok(skipped.saturating_add(at as u64));
                }
                None => {
                    let consumed = buffer.len();
                    self.reader.consume(consumed);
                    skipped = skipped.saturating_add(consumed as u64);
                    self.skipping = Some(skipped);
                }
            }
        }
    }
}

pub struct JsonlReader<R> {
    lines: LineReader<R>,
}

impl<R: AsyncRead + Unpin> JsonlReader<R> {
    pub fn new(reader: R, max_line_bytes: usize) -> Self {
        Self {
            lines: LineReader::new(reader, max_line_bytes),
        }
    }

    pub async fn next_value(&mut self) -> io::Result<Option<Result<Value, LineError>>> {
        loop {
            let line = match self.lines.next_line().await? {
                None => return Ok(None),
                Some(Err(error)) => return Ok(Some(Err(error))),
                Some(Ok(line)) => line,
            };
            if line.bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            return Ok(Some(serde_json::from_slice(line.bytes).map_err(|_| {
                LineError::NotJson {
                    line_no: line.no,
                    preview: String::from_utf8_lossy(line.bytes)
                        .chars()
                        .take(PREVIEW_CHARS)
                        .collect(),
                }
            })));
        }
    }
}

fn trim_line_end(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

pub struct JsonlWriter<W> {
    writer: W,
}

impl<W: AsyncWrite + Unpin> JsonlWriter<W> {
    pub fn new(writer: W) -> Self {
        Self { writer }
    }

    pub async fn send<T: Serialize + ?Sized>(&mut self, value: &T) -> io::Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        self.writer.write_all(&line).await?;
        self.writer.flush().await
    }

    pub fn into_inner(self) -> W {
        self.writer
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::Duration;

    use serde_json::json;
    use tokio::io::{AsyncReadExt, BufWriter, ReadBuf};

    use super::*;

    struct Chunks(VecDeque<Vec<u8>>);

    impl AsyncRead for Chunks {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if let Some(chunk) = self.0.pop_front() {
                buf.put_slice(&chunk);
            }
            Poll::Ready(Ok(()))
        }
    }

    fn reader<R: AsyncRead + Unpin>(input: R) -> JsonlReader<R> {
        JsonlReader::new(input, HARNESS_LINE_BYTES)
    }

    async fn read_all<R: AsyncRead + Unpin>(
        reader: &mut JsonlReader<R>,
    ) -> Vec<Result<Value, LineError>> {
        let mut items = Vec::new();
        while let Some(item) = reader.next_value().await.expect("read") {
            items.push(item);
        }
        items
    }

    #[tokio::test]
    async fn character_split_across_reads_arrives_whole() {
        let bytes = "{\"text\":\"привіт, їжак\"}\n".as_bytes();
        let split = bytes
            .iter()
            .position(|&b| b >= 0x80)
            .expect("multi-byte char")
            + 1;
        let chunks = Chunks(VecDeque::from([
            bytes[..split].to_vec(),
            bytes[split..].to_vec(),
        ]));
        let items = read_all(&mut reader(chunks)).await;
        assert_eq!(items, vec![Ok(json!({"text": "привіт, їжак"}))]);
    }

    #[tokio::test]
    async fn bad_line_is_reported_and_reading_continues() {
        let input = "{\"a\":1}\nnot json at all\n\n{\"b\":2}\r\n";
        let items = read_all(&mut reader(input.as_bytes())).await;
        assert_eq!(
            items,
            vec![
                Ok(json!({"a": 1})),
                Err(LineError::NotJson {
                    line_no: 2,
                    preview: "not json at all".into()
                }),
                Ok(json!({"b": 2})),
            ]
        );
    }

    #[tokio::test]
    async fn final_line_without_newline_is_read() {
        let items = read_all(&mut reader("{\"a\":1}\n{\"last\":true}".as_bytes())).await;
        assert_eq!(items, vec![Ok(json!({"a": 1})), Ok(json!({"last": true}))]);
    }

    #[tokio::test]
    async fn preview_is_capped() {
        let line = format!("{}\n", "ж".repeat(PREVIEW_CHARS * 3));
        let items = read_all(&mut reader(line.as_bytes())).await;
        let Some(Err(LineError::NotJson { preview, .. })) = items.into_iter().next() else {
            panic!("expected a line error");
        };
        assert_eq!(preview.chars().count(), PREVIEW_CHARS);
    }

    #[tokio::test]
    async fn a_long_line_is_skipped_across_reads_and_reports_its_length() {
        let long = format!("\"{}\"", "x".repeat(38));
        assert_eq!(long.len(), 40);
        let input = format!("{long}\n[1]\n{long}");
        let chunks = Chunks(input.as_bytes().chunks(5).map(<[u8]>::to_vec).collect());
        let mut reader = JsonlReader::new(chunks, 16);
        let too_long = |line_no| {
            Err(LineError::TooLong {
                line_no,
                limit: LimitExceeded {
                    name: "harness_line_bytes",
                    limit: 16,
                    actual: 40,
                },
            })
        };
        assert_eq!(
            read_all(&mut reader).await,
            vec![too_long(1), Ok(json!([1])), too_long(3)]
        );
    }

    #[tokio::test]
    async fn a_17_byte_line_fails_a_16_byte_limit_and_the_next_line_reads() {
        let input = "\"0123456789abcde\"\n\"0123456789abcd\"\n";
        let mut reader = JsonlReader::new(input.as_bytes(), 16);
        let first = reader.next_value().await.expect("read").expect("a line");
        assert_eq!(
            first.unwrap_err().to_string(),
            "line 1 is too long: harness_line_bytes=16, asked for 17"
        );
        let second = reader.next_value().await.expect("read").expect("a line");
        assert_eq!(second, Ok(json!("0123456789abcd")));
        assert_eq!(reader.next_value().await.expect("read"), None);
    }

    #[tokio::test]
    async fn a_long_line_or_a_skipped_one_leaves_no_long_buffer_behind_once_the_next_line_reads() {
        let long = "x".repeat(4 * RETAINED_LINE_BYTES);
        let input = format!("\"{long}\"\n[1]\n");
        let mut lines = LineReader::new(input.as_bytes(), HARNESS_LINE_BYTES);
        let first = lines.next_line().await.expect("read").expect("a line");
        assert_eq!(
            first.map(|line| line.bytes.len()).ok(),
            Some(long.len() + 2)
        );
        let next = lines.next_line().await.expect("read").expect("a line");
        assert_eq!(
            next.map(|line| line.bytes.to_vec()).ok(),
            Some(b"[1]".to_vec())
        );
        assert!(
            lines.line.capacity() <= RETAINED_LINE_BYTES,
            "a handed line keeps {} bytes after a {}-byte one, retained_line_bytes={RETAINED_LINE_BYTES}",
            lines.line.capacity(),
            long.len()
        );

        let mut skipping = LineReader::new(input.as_bytes(), 2 * RETAINED_LINE_BYTES);
        let skipped = skipping.next_line().await.expect("read").expect("a line");
        assert!(matches!(
            skipped,
            Err(LineError::TooLong { line_no: 1, .. })
        ));
        let next = skipping.next_line().await.expect("read").expect("a line");
        assert_eq!(
            next.map(|line| line.bytes.to_vec()).ok(),
            Some(b"[1]".to_vec())
        );
        assert!(
            skipping.line.capacity() <= RETAINED_LINE_BYTES,
            "a skipped line leaves {} bytes, retained_line_bytes={RETAINED_LINE_BYTES}",
            skipping.line.capacity()
        );
    }

    #[tokio::test]
    async fn send_writes_one_flushed_line() {
        let (ours, mut theirs) = tokio::io::duplex(1024);
        let mut writer = JsonlWriter::new(BufWriter::new(ours));
        let message = json!({"type": "user", "text": "ї"});
        writer.send(&message).await.expect("send");
        let line = format!("{}\n", serde_json::to_string(&message).expect("serialize"));
        let expected = line.as_bytes();
        let mut got = vec![0; expected.len()];
        tokio::time::timeout(Duration::from_secs(5), theirs.read_exact(&mut got))
            .await
            .expect("the line was never flushed")
            .expect("read");
        assert_eq!(got, expected);
        writer.send(&json!(2)).await.expect("send");
        let mut second = [0; 2];
        tokio::time::timeout(Duration::from_secs(5), theirs.read_exact(&mut second))
            .await
            .expect("the line was never flushed")
            .expect("read");
        assert_eq!(&second, b"2\n");
    }
}
