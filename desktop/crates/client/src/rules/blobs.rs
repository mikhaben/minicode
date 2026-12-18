use std::fmt::Display;
use std::future::Future;

use minicode_protocol::blobs::{BlobReadParams, BlobReadResult};

const JS_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobStep {
    Next { offset: u64 },
    Done(Blob),
}

#[derive(Clone, Debug)]
pub struct BlobRead {
    id: String,
    offset: u64,
    size: Option<u64>,
    mime_type: Option<String>,
    name: String,
    bytes: Vec<u8>,
}

impl BlobRead {
    pub fn new(id: impl Into<String>, size: Option<u64>) -> BlobRead {
        BlobRead {
            id: id.into(),
            offset: 0,
            size,
            mime_type: None,
            name: String::new(),
            bytes: Vec::new(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn accept(&mut self, page: &BlobReadResult) -> Result<BlobStep, String> {
        let invalid = || {
            format!(
                "Blob {} has an invalid page at offset {}",
                self.id, self.offset
            )
        };
        let data = page.data.as_bytes();
        let padding = if data.ends_with(b"==") {
            2
        } else {
            u64::from(data.ends_with(b"="))
        };
        let decoded = (data.len() as u64 / 4 * 3).checked_sub(padding);
        let advance = page.offset.checked_sub(self.offset);
        let advances =
            page.offset > self.offset || (self.offset == 0 && page.size == 0 && page.offset == 0);
        let valid = self.size.is_none_or(|size| size == page.size)
            && self
                .mime_type
                .as_ref()
                .is_none_or(|mime| *mime == page.mime_type)
            && page.size <= JS_SAFE_INTEGER
            && page.offset <= JS_SAFE_INTEGER
            && page.offset <= page.size
            && advances
            && data.len().is_multiple_of(4)
            && is_padded_base64(data)
            && decoded.is_some()
            && decoded == advance
            && (page.offset >= page.size || decoded.is_some_and(|bytes| bytes % 3 == 0));
        if !valid {
            return Err(invalid());
        }
        if self.mime_type.is_none() {
            self.name = page.name.clone();
        }
        self.size = Some(page.size);
        self.mime_type = Some(page.mime_type.clone());
        self.bytes.extend(decode_base64(data));
        self.offset = page.offset;
        if self.offset == page.size {
            return Ok(BlobStep::Done(Blob {
                name: std::mem::take(&mut self.name),
                mime_type: page.mime_type.clone(),
                size: page.size,
                bytes: std::mem::take(&mut self.bytes),
            }));
        }
        Ok(BlobStep::Next {
            offset: self.offset,
        })
    }
}

fn over_limit(id: &str, size: u64, max_bytes: u64) -> Option<String> {
    (size > max_bytes)
        .then(|| format!("Blob {id} is {size} bytes, over the {max_bytes}-byte limit"))
}

pub async fn read_blob<Page, Error>(
    id: &str,
    size: Option<u64>,
    max_bytes: u64,
    mut request: impl FnMut(BlobReadParams) -> Option<Page>,
) -> Option<Result<Blob, String>>
where
    Page: Future<Output = Result<BlobReadResult, Error>>,
    Error: Display,
{
    if let Some(refused) = size.and_then(|size| over_limit(id, size, max_bytes)) {
        return Some(Err(refused));
    }
    let mut read = BlobRead::new(id, size);
    loop {
        let params = BlobReadParams {
            id: id.to_owned(),
            offset: read.offset(),
            length: None,
            app: None,
        };
        let page = match request(params)?.await {
            Ok(page) => page,
            Err(error) => return Some(Err(error.to_string())),
        };
        if let Some(refused) = over_limit(id, page.size, max_bytes) {
            return Some(Err(refused));
        }
        match read.accept(&page) {
            Err(error) => return Some(Err(error)),
            Ok(BlobStep::Next { .. }) => {}
            Ok(BlobStep::Done(blob)) => return Some(Ok(blob)),
        }
    }
}

pub(crate) fn is_padded_base64(data: &[u8]) -> bool {
    let body = data.len() - data.iter().rev().take_while(|&&byte| byte == b'=').count();
    data.len() - body <= 2
        && data[..body]
            .iter()
            .all(|&byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
}

fn sextet(byte: u8) -> u32 {
    match byte {
        b'A'..=b'Z' => u32::from(byte - b'A'),
        b'a'..=b'z' => u32::from(byte - b'a') + 26,
        b'0'..=b'9' => u32::from(byte - b'0') + 52,
        b'+' => 62,
        _ => 63,
    }
}

pub(crate) fn decode_base64(data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.len() / 4 * 3);
    for quad in data.as_chunks::<4>().0 {
        let kept = quad.iter().take_while(|&&byte| byte != b'=').count();
        let word = quad[..kept]
            .iter()
            .enumerate()
            .fold(0, |word, (index, &byte)| {
                word | sextet(byte) << (18 - 6 * index)
            });
        bytes.extend(word.to_be_bytes()[1..].iter().take(kept.saturating_sub(1)));
    }
    bytes
}

pub const UPLOAD_CHUNK_BYTES: usize = 512 * 1024;

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode_base64(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (index, &byte)| {
            word | u32::from(byte) << (16 - 8 * index)
        });
        for index in 0..4 {
            text.push(if index <= chunk.len() {
                char::from(BASE64[(word >> (18 - 6 * index) & 63) as usize])
            } else {
                '='
            });
        }
    }
    text
}

pub fn upload_chunks(size: usize) -> Vec<std::ops::Range<usize>> {
    if size == 0 {
        return std::iter::once(0..0).collect();
    }
    (0..size)
        .step_by(UPLOAD_CHUNK_BYTES)
        .map(|start| start..(start + UPLOAD_CHUNK_BYTES).min(size))
        .collect()
}

pub fn upload_acknowledged(
    sent: &std::ops::Range<usize>,
    size: usize,
    offset: u64,
    complete: bool,
) -> bool {
    offset == sent.end as u64 && complete == (offset == size as u64)
}

#[cfg(test)]
mod upload_tests {
    use super::*;

    #[test]
    fn an_upload_goes_in_whole_pieces_and_an_empty_file_still_sends_one() {
        let size = UPLOAD_CHUNK_BYTES * 2 + 5;
        assert_eq!(
            upload_chunks(size),
            [
                0..UPLOAD_CHUNK_BYTES,
                UPLOAD_CHUNK_BYTES..UPLOAD_CHUNK_BYTES * 2,
                UPLOAD_CHUNK_BYTES * 2..size
            ]
        );
        assert_eq!(upload_chunks(0), std::iter::once(0..0).collect::<Vec<_>>());
    }

    #[test]
    fn encoding_round_trips_every_padding_length() {
        for text in [&b""[..], b"M", b"Ma", b"Man", b"Many!"] {
            assert_eq!(decode_base64(encode_base64(text).as_bytes()), text);
        }
        assert_eq!(encode_base64(b"Ma"), "TWE=");
    }

    #[test]
    fn an_acknowledgement_must_land_where_the_piece_ended() {
        assert!(upload_acknowledged(&(0..10), 20, 10, false));
        assert!(upload_acknowledged(&(10..20), 20, 20, true));
        assert!(!upload_acknowledged(&(0..10), 20, 9, false));
        assert!(!upload_acknowledged(&(10..20), 20, 20, false));
    }
}

#[cfg(test)]
mod tests {
    use std::future::{Ready, ready};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    fn now<T>(future: impl Future<Output = T>) -> T {
        let mut future = pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("the read waited on a page that was already there"),
        }
    }

    fn page(data: &str, offset: u64, size: u64) -> BlobReadResult {
        BlobReadResult {
            data: data.into(),
            offset,
            size,
            name: "chart.png".into(),
            mime_type: "image/png".into(),
        }
    }

    type Answer = Ready<Result<BlobReadResult, String>>;

    #[test]
    fn a_blob_is_read_page_after_page_from_where_the_last_one_ended() {
        let mut asked = Vec::new();
        let pages = [page("TWFu", 3, 5), page("TWE=", 5, 5)];
        let blob = now(read_blob("b1", Some(5), 10, |params| -> Option<Answer> {
            asked.push(params.offset);
            Some(ready(Ok(pages[asked.len() - 1].clone())))
        }));
        assert_eq!(asked, [0, 3]);
        assert_eq!(blob.expect("not cancelled").expect("read").bytes, b"ManMa");
    }

    #[test]
    fn a_blob_over_the_limit_is_refused_by_size_and_limit_and_read_no_further() {
        let mut asked = 0;
        let unknown = now(read_blob("b1", None, 4, |_| -> Option<Answer> {
            asked += 1;
            Some(ready(Ok(page("TWFu", 3, 6))))
        }));
        assert_eq!(
            unknown,
            Some(Err("Blob b1 is 6 bytes, over the 4-byte limit".into()))
        );
        assert_eq!(asked, 1);
        let declared = now(read_blob("b2", Some(6), 4, |_| -> Option<Answer> {
            panic!("a blob declared over the limit was requested")
        }));
        assert_eq!(
            declared,
            Some(Err("Blob b2 is 6 bytes, over the 4-byte limit".into()))
        );
    }

    #[test]
    fn a_read_whose_owner_is_gone_stops_and_a_failed_page_says_why() {
        let mut asked = 0;
        let gone = now(read_blob("b1", Some(5), 10, |_| -> Option<Answer> {
            asked += 1;
            (asked == 1).then(|| ready(Ok(page("TWFu", 3, 5))))
        }));
        assert_eq!((gone, asked), (None, 2));
        let failed = now(read_blob("b1", Some(5), 10, |_| -> Option<Answer> {
            Some(ready(Err("the machine went offline".into())))
        }));
        assert_eq!(failed, Some(Err("the machine went offline".into())));
    }

    #[test]
    fn decodes_every_padding_length() {
        assert_eq!(decode_base64(b"TWFu"), b"Man");
        assert_eq!(decode_base64(b"TWE="), b"Ma");
        assert_eq!(decode_base64(b"TQ=="), b"M");
        assert_eq!(decode_base64(b"/+8A"), [0xff, 0xef, 0x00]);
        assert_eq!(decode_base64(b""), b"");
    }
}
