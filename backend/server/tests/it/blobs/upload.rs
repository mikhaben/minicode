use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::blobs::{
    BlobReadParams, BlobReadResult, BlobUploadParams, BlobUploadResult, BlobsRead, BlobsUpload,
};

use super::{chunk, refused};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};

const ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

async fn upload(
    client: &TestClient,
    params: BlobUploadParams,
) -> Result<BlobUploadResult, minicode_client::CallError> {
    client.call::<BlobsUpload>(params).await
}

async fn read(
    client: &TestClient,
    id: &str,
    offset: u64,
    length: Option<u64>,
) -> Result<BlobReadResult, minicode_client::CallError> {
    let params = BlobReadParams {
        app: None,
        id: id.to_owned(),
        offset,
        length,
    };
    client.call::<BlobsRead>(params).await
}

#[tokio::test]
async fn reads_join_as_base64_and_serve_only_complete_blobs() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    let chunked = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let up = |offset, data: &str| upload(&client, chunk(chunked, offset, 6, data.as_bytes()));
    let chunk_ok = |offset, complete| BlobUploadResult {
        id: chunked.to_owned(),
        offset,
        complete,
    };
    assert_eq!(up(0, "abc").await.unwrap(), chunk_ok(3, false));
    assert_eq!(up(0, "abc").await.unwrap(), chunk_ok(3, false));
    let changed = refused(up(0, "xyz").await);
    assert_eq!(
        (changed.code, changed.reason.as_deref()),
        (ErrorCode::Conflict, Some("blob_chunk_mismatch"))
    );
    assert_eq!(refused(up(4, "ef").await).code, ErrorCode::BadRequest);
    assert_eq!(up(3, "def").await.unwrap(), chunk_ok(6, true));
    assert_eq!(up(3, "def").await.unwrap(), chunk_ok(6, true));
    let escape = refused(upload(&client, chunk("../escape", 0, 1, b"a")).await);
    assert_eq!(escape.code, ErrorCode::BadRequest);
    assert!(!daemon.data("escape").exists());

    let bytes: Vec<u8> = (0..10).collect();
    upload(&client, chunk(ID, 0, 10, &bytes)).await.unwrap();

    let first = read(&webview, ID, 0, Some(4)).await.unwrap();
    assert_eq!(
        (
            first.offset,
            first.size,
            first.name.as_str(),
            first.mime_type.as_str()
        ),
        (3, 10, "shot.png", "image/png")
    );
    let second = read(&webview, ID, first.offset, None).await.unwrap();
    assert_eq!(second.offset, 10);
    let joined = STANDARD.decode(first.data + &second.data).unwrap();
    assert_eq!(joined, bytes);
    let past = refused(read(&client, ID, 11, None).await);
    assert_eq!(past.code, ErrorCode::BadRequest);

    let partial = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    upload(&client, chunk(partial, 0, 4, b"ab")).await.unwrap();
    for id in [partial, "dddddddd-dddd-4ddd-8ddd-dddddddddddd"] {
        assert_eq!(
            refused(read(&client, id, 0, None).await).code,
            ErrorCode::NotFound
        );
    }

    let huge = chunk(
        "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
        0,
        20 * 1024 * 1024 + 1,
        b"a",
    );
    let error = refused(upload(&client, huge).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{}", error.message);
    assert!(
        error
            .message
            .ends_with("blob_upload_bytes=20971520, asked for 20971521"),
        "{}",
        error.message
    );
}
