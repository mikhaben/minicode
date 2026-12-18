mod apps;
mod attach;
mod golden;
mod privacy;
mod upload;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_client::CallError;
use minicode_kernel::error::BackendError;
use minicode_protocol::blobs::BlobUploadParams;

pub fn chunk(id: &str, offset: u64, size: u64, bytes: &[u8]) -> BlobUploadParams {
    BlobUploadParams {
        app: None,
        id: id.to_owned(),
        offset,
        size,
        name: "shot.png".to_owned(),
        mime_type: "image/png".to_owned(),
        data: STANDARD.encode(bytes),
    }
}

#[track_caller]
pub fn refused<T: std::fmt::Debug>(result: Result<T, CallError>) -> BackendError {
    match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a server error, got {other:?}"),
    }
}
