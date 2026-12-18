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

fn uploaded(offset: u64, complete: bool) -> BlobUploadResult {
    BlobUploadResult {
        id: ID.to_owned(),
        offset,
        complete,
    }
}

#[tokio::test]
async fn ordered_chunks_and_an_identical_retry_are_accepted_while_changes_are_refused() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let up = |offset, data: &str| upload(&client, chunk(ID, offset, 6, data.as_bytes()));
    assert_eq!(up(0, "abc").await.unwrap(), uploaded(3, false));
    assert_eq!(up(0, "abc").await.unwrap(), uploaded(3, false));
    let changed = refused(up(0, "xyz").await);
    assert_eq!(
        (changed.code, changed.reason.as_deref()),
        (ErrorCode::Conflict, Some("blob_chunk_mismatch"))
    );
    assert_eq!(refused(up(4, "ef").await).code, ErrorCode::BadRequest);
    assert_eq!(up(3, "def").await.unwrap(), uploaded(6, true));
    assert_eq!(up(3, "def").await.unwrap(), uploaded(6, true));
    let escape = refused(upload(&client, chunk("../escape", 0, 1, b"a")).await);
    assert_eq!(escape.code, ErrorCode::BadRequest);
    assert!(!daemon.data("escape").exists());
}

#[tokio::test]
async fn reads_join_as_base64_and_serve_only_complete_blobs() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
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
}

#[tokio::test]
async fn limits_fail_naming_the_limit_and_data_must_be_strict_base64() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let limited = |error: minicode_kernel::error::BackendError, ends: &str| {
        assert_eq!(error.code, ErrorCode::LimitExceeded, "{}", error.message);
        assert!(error.message.ends_with(ends), "{}", error.message);
    };
    let huge = chunk(ID, 0, 20 * 1024 * 1024 + 1, b"a");
    limited(
        refused(upload(&client, huge).await),
        "blob_upload_bytes=20971520, asked for 20971521",
    );
    let wide = chunk(ID, 0, 1024 * 1024, &vec![7; 512 * 1024 + 1]);
    limited(
        refused(upload(&client, wide).await),
        "blob_chunk_bytes=524288, asked for 524289",
    );
    let named = BlobUploadParams {
        name: "n".repeat(256),
        ..chunk(ID, 0, 1, b"a")
    };
    limited(
        refused(upload(&client, named).await),
        "blob_name_chars=255, asked for 256",
    );
    let typed = BlobUploadParams {
        mime_type: "t".repeat(129),
        ..chunk(ID, 0, 1, b"a")
    };
    limited(
        refused(upload(&client, typed).await),
        "blob_mime_chars=128, asked for 129",
    );
    let long_read = refused(read(&client, ID, 0, Some(524_287)).await);
    limited(long_read, "blob_read_bytes=524286, asked for 524287");
    for data in ["@@@@", "YWJj\n", "YWJ="] {
        let bad = BlobUploadParams {
            data: data.to_owned(),
            ..chunk(ID, 0, 3, b"")
        };
        assert_eq!(
            refused(upload(&client, bad).await).code,
            ErrorCode::BadRequest,
            "{data:?}"
        );
    }
    assert!(!daemon.data("blobs").join(ID).exists());
}
