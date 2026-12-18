//! The blob API (D68): one way for every client, local or remote, to send and read the bytes of
//! attachments, generated images, note assets and inbox media. A blob is uploaded in chunks and
//! read in ranges, by id; no data-directory path ever crosses the wire.
//!
//! An upload names the blob by an id the client picks and sends its bytes in order, each chunk at
//! the offset the previous answer gave. A chunk is idempotent by its offset, so a chunk whose
//! answer was lost is simply sent again. Once complete, a blob is read in chunks whose sizes are
//! multiples of 3 (the last excepted), so their base64 joins into the blob's.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, Method};

/// `blobs.upload`: writes one chunk of a blob.
pub struct BlobsUpload;

impl Method for BlobsUpload {
    const NAME: &'static str = "blobs.upload";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = BlobUploadParams;
    type Result = BlobUploadResult;
}

/// One chunk. The first chunk creates the blob and fixes its `size`, `name` and `mimeType`; later
/// chunks repeat them unchanged. A chunk at the blob's received length is appended; a chunk inside
/// what the blob holds must equal those bytes (`conflict`, reason `blob_chunk_mismatch`
/// otherwise); a chunk that would leave a gap, or end past `size`, fails `bad_request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlobUploadParams {
    /// The blob's id: a UUID the client generates, lowercase with hyphens.
    #[schemars(pattern(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"))]
    pub id: String,
    /// Where this chunk's bytes start in the blob.
    pub offset: u64,
    /// The whole blob's size: at most 20 MiB (`blob_upload_bytes`).
    #[schemars(range(max = 20_971_520))]
    pub size: u64,
    /// The file name to show, at most 255 characters (`blob_name_chars`).
    #[schemars(length(min = 1, max = 255))]
    pub name: String,
    /// At most 128 characters (`blob_mime_chars`).
    #[schemars(length(min = 1, max = 128))]
    pub mime_type: String,
    /// The chunk's bytes in standard base64 with padding, at most 512 KiB of them
    /// (`blob_chunk_bytes`).
    #[schemars(length(max = 699_052))]
    pub data: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlobUploadResult {
    pub id: String,
    /// How many bytes the blob holds now: the offset of the next chunk.
    pub offset: u64,
    /// The blob holds all its bytes; a message may now attach it.
    pub complete: bool,
}

/// `blobs.read`: bytes of a complete blob. An unknown or incomplete blob fails `not_found`; an
/// offset past the size fails `bad_request`.
pub struct BlobsRead;

impl Method for BlobsRead {
    const NAME: &'static str = "blobs.read";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = BlobReadParams;
    type Result = BlobReadResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlobReadParams {
    #[schemars(pattern(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"))]
    pub id: String,
    pub offset: u64,
    /// The most bytes to return, rounded down to a multiple of 3 unless the rest of the blob fits:
    /// at most 524,286 (`blob_read_bytes`), which is also the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 524_286))]
    pub length: Option<u64>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlobReadResult {
    /// The bytes in standard base64 with padding.
    pub data: String,
    /// Where the next read starts; equal to `size` once the blob is read to its end.
    pub offset: u64,
    pub size: u64,
    pub name: String,
    pub mime_type: String,
}
