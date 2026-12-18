use std::fmt;
use std::path::PathBuf;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use rusqlite::Transaction;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, SessionId};
use minicode_protocol::AppId;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobId(String);

impl BlobId {
    pub fn new() -> BlobId {
        BlobId(uuid::Uuid::new_v4().to_string())
    }

    pub fn parse(text: &str) -> Result<BlobId, BackendError> {
        match uuid::Uuid::try_parse(text) {
            Ok(uuid) if uuid.hyphenated().to_string() == text => Ok(BlobId(text.to_owned())),
            _ => Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("blob id {text:?} is not a lowercase hyphenated UUID"),
            )),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for BlobId {
    fn default() -> BlobId {
        BlobId::new()
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BlobOwner {
    Session(SessionId),
    Note(String),
    InboxItem(String),
}

impl BlobOwner {
    pub fn kind(&self) -> &'static str {
        match self {
            BlobOwner::Session(_) => "session",
            BlobOwner::Note(_) => "note",
            BlobOwner::InboxItem(_) => "inbox_item",
        }
    }

    pub fn id(&self) -> &str {
        match self {
            BlobOwner::Session(session) => &session.0,
            BlobOwner::Note(id) | BlobOwner::InboxItem(id) => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobLimit {
    pub name: &'static str,
    pub max: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBlob {
    pub id: BlobId,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub limit: BlobLimit,
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMeta {
    pub id: BlobId,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub received: u64,
    pub sha256: Option<String>,
    pub created_at: i64,
    pub app: Option<AppId>,
}

impl BlobMeta {
    pub fn complete(&self) -> bool {
        self.sha256.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobChunk {
    pub data: Bytes,
    pub offset: u64,
    pub size: u64,
}

pub fn unknown_blob(id: &BlobId) -> BackendError {
    BackendError::new(
        ErrorCode::NotFound,
        format!("blob {id} is not on this machine"),
    )
}

#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn write_chunk(
        &self,
        new: &NewBlob,
        offset: u64,
        bytes: &[u8],
    ) -> Result<BlobMeta, BackendError>;

    async fn put(
        &self,
        new: NewBlob,
        bytes: Bytes,
        owner: Option<BlobOwner>,
    ) -> Result<BlobMeta, BackendError>;

    async fn read(&self, id: &BlobId, offset: u64, max_len: u64)
    -> Result<BlobChunk, BackendError>;

    async fn meta(&self, id: &BlobId) -> Result<BlobMeta, BackendError>;

    fn path(&self, id: &BlobId) -> PathBuf;

    fn bind(
        &self,
        tx: &Transaction<'_>,
        ids: &[BlobId],
        owner: &BlobOwner,
        app: Option<AppId>,
    ) -> Result<(), BackendError>;

    fn unbind(
        &self,
        tx: &Transaction<'_>,
        owner: &BlobOwner,
        ids: Option<&[BlobId]>,
    ) -> Result<Vec<BlobId>, BackendError>;

    fn unbind_and_keep(
        &self,
        tx: &Transaction<'_>,
        owner: &BlobOwner,
        ids: &[BlobId],
    ) -> Result<(), BackendError>;

    async fn collect(&self, ids: Vec<BlobId>);
}

pub fn decode_base64(data: &str, limit: &BlobLimit) -> Result<Vec<u8>, BackendError> {
    let invalid = || BackendError::new(ErrorCode::BadRequest, "the data is not valid base64");
    let body = data.trim_end_matches('=');
    let padding = data.len() - body.len();
    let alphabet = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/';
    if !data.len().is_multiple_of(4) || padding > 2 || !body.bytes().all(alphabet) {
        return Err(invalid());
    }
    let decoded = (data.len() / 4 * 3 - padding) as u64;
    if decoded > limit.max {
        return Err(BackendError::limit(
            LimitExceeded {
                name: limit.name,
                limit: limit.max,
                actual: decoded,
            },
            "The data is too large.",
        ));
    }
    STANDARD.decode(data).map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: BlobLimit = BlobLimit {
        name: "test_bytes",
        max: 4,
    };

    #[test]
    fn base64_is_strict_and_sized_before_decoding() {
        assert_eq!(decode_base64("YWJj", &LIMIT).unwrap(), b"abc");
        assert_eq!(decode_base64("YWI=", &LIMIT).unwrap(), b"ab");
        assert_eq!(decode_base64("", &LIMIT).unwrap(), b"");
        for bad in ["YWJ", "YW J", "YWI=\n", "YWJ=", "Y===", "YW-_", "=YWI"] {
            let error = decode_base64(bad, &LIMIT).unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest, "{bad:?}");
        }
        let error = decode_base64("YWJjZGU=", &LIMIT).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(
            error.message.ends_with("test_bytes=4, asked for 5"),
            "{}",
            error.message
        );
    }

    #[test]
    fn only_canonical_uuids_are_blob_ids() {
        let id = BlobId::new();
        assert_eq!(BlobId::parse(id.as_str()).unwrap(), id);
        for bad in [
            "../escape",
            "",
            "BBBBBBBB-BBBB-4BBB-8BBB-BBBBBBBBBBBB",
            "bbbbbbbbbbbb4bbb8bbbbbbbbbbbbbbb",
            "{bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb}",
        ] {
            let error = BlobId::parse(bad).unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest, "{bad:?}");
        }
    }
}
