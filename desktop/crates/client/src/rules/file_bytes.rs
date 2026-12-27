use std::fmt::Display;
use std::future::Future;

use minicode_protocol::workspace::{FileBytes, ReadBytesParams, ReadPurpose};

use crate::rules::blobs::{decode_base64, is_padded_base64};

pub async fn stream_file_bytes<Chunk, Error, OnChunk, OnChunkFut>(
    path: &str,
    purpose: ReadPurpose,
    within: Option<&str>,
    max_bytes: u64,
    limit_name: &str,
    mut request: impl FnMut(ReadBytesParams) -> Option<Chunk>,
    mut on_chunk: OnChunk,
) -> Option<Result<u64, String>>
where
    Chunk: Future<Output = Result<FileBytes, Error>>,
    Error: Display,
    OnChunk: FnMut(Vec<u8>, u64) -> OnChunkFut,
    OnChunkFut: Future<Output = Result<(), String>>,
{
    let mut offset = 0u64;
    let mut written = 0u64;
    loop {
        let params = ReadBytesParams {
            path: path.to_owned(),
            purpose,
            offset: Some(offset),
            within: within.map(str::to_owned),
        };
        let chunk = match request(params)?.await {
            Ok(chunk) => chunk,
            Err(error) => return Some(Err(error.to_string())),
        };
        let data = chunk.data.as_bytes();
        if !data.len().is_multiple_of(4) || !is_padded_base64(data) {
            return Some(Err(format!(
                "File {path} has an invalid chunk at offset {offset}"
            )));
        }
        let decoded = decode_base64(data);
        let next_written = written.saturating_add(decoded.len() as u64);
        if next_written > max_bytes {
            return Some(Err(format!(
                "File is too large ({limit_name}={max_bytes}, asked for {next_written})."
            )));
        }
        if !decoded.is_empty()
            && let Err(error) = on_chunk(decoded, chunk.size).await
        {
            return Some(Err(error));
        }
        written = next_written;
        if chunk.eof {
            return Some(Ok(written));
        }
        if chunk.offset <= offset {
            return Some(Err("File byte read did not advance".to_owned()));
        }
        offset = chunk.offset;
    }
}

pub async fn read_file_bytes<Chunk, Error>(
    path: &str,
    purpose: ReadPurpose,
    within: Option<&str>,
    mut request: impl FnMut(ReadBytesParams) -> Option<Chunk>,
) -> Option<Result<Vec<u8>, String>>
where
    Chunk: Future<Output = Result<FileBytes, Error>>,
    Error: Display,
{
    let mut offset = 0;
    let mut bytes = Vec::new();
    loop {
        let params = ReadBytesParams {
            path: path.to_owned(),
            purpose,
            offset: Some(offset),
            within: within.map(str::to_owned),
        };
        let chunk = match request(params)?.await {
            Ok(chunk) => chunk,
            Err(error) => return Some(Err(error.to_string())),
        };
        let data = chunk.data.as_bytes();
        if !data.len().is_multiple_of(4) || !is_padded_base64(data) {
            return Some(Err(format!(
                "File {path} has an invalid chunk at offset {offset}"
            )));
        }
        bytes.extend(decode_base64(data));
        if chunk.eof {
            return Some(Ok(bytes));
        }
        if chunk.offset <= offset {
            return Some(Err("File byte read did not advance".to_owned()));
        }
        offset = chunk.offset;
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::rules::blobs::encode_base64;

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut future = Box::pin(future);
        loop {
            if let Poll::Ready(output) = Pin::as_mut(&mut future).poll(&mut cx) {
                return output;
            }
        }
    }

    #[test]
    fn stream_file_bytes_enforces_max_bytes_and_aborts_on_consumer_error() {
        block_on(async {
            let mut calls = 0usize;
            let result = stream_file_bytes(
                "/remote/clip.mov",
                ReadPurpose::Media,
                None,
                5,
                "max_media_bytes",
                |params| {
                    calls += 1;
                    let chunk = if params.offset == Some(0) {
                        FileBytes {
                            data: encode_base64(b"1234"),
                            offset: 4,
                            size: 8,
                            eof: false,
                        }
                    } else {
                        FileBytes {
                            data: encode_base64(b"5678"),
                            offset: 8,
                            size: 8,
                            eof: true,
                        }
                    };
                    Some(async move { Ok::<_, &str>(chunk) })
                },
                |_, _| async { Ok(()) },
            )
            .await
            .expect("stream result");
            assert_eq!(calls, 2);
            let error = result.expect_err("exceeded budget must fail");
            assert!(error.contains("max_media_bytes=5"), "{error}");
            assert!(error.contains("asked for 8"), "{error}");

            let mut abort_calls = 0usize;
            let aborted = stream_file_bytes(
                "/remote/spoof.mov",
                ReadPurpose::Media,
                None,
                100,
                "max_media_bytes",
                |_| {
                    abort_calls += 1;
                    Some(async move {
                        Ok::<_, &str>(FileBytes {
                            data: encode_base64(b"not-video"),
                            offset: 9,
                            size: 100,
                            eof: false,
                        })
                    })
                },
                |_, _| async { Err("bad header".to_owned()) },
            )
            .await
            .expect("abort result");
            assert_eq!(abort_calls, 1, "consumer error stops further page reads");
            assert_eq!(aborted, Err("bad header".to_owned()));
        });
    }
}
