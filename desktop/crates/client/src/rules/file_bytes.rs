use std::fmt::Display;
use std::future::Future;

use minicode_protocol::workspace::{FileBytes, ReadBytesParams, ReadPurpose};

use crate::rules::blobs::{decode_base64, is_padded_base64};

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
