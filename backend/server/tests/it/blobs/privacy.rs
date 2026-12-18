use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;

use minicode_kernel::Clock;
use minicode_kernel::error::ErrorCode;
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::blobs::BlobsUpload;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::blobs::{BlobId, BlobLimit, BlobStore, NewBlob};

use super::{chunk, refused};
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::sandbox::Sandbox;

const ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path).unwrap().mode() & 0o777
}

#[tokio::test]
async fn blob_files_are_0600_in_a_0700_folder() {
    let sandbox = Sandbox::new();
    let store = Store::open(
        &sandbox.root().join("host.db"),
        &[minicode_platform::store::ModuleSchema {
            id: "backend",
            schema: BACKEND_SCHEMA,
            migrations: &[],
        }],
    )
    .unwrap();
    let blobs = Blobs::new(store, sandbox.root(), Clock::system());
    let declared = |id: &BlobId| NewBlob {
        app: Some(AppId::MINICODE),
        id: id.clone(),
        name: "a.txt".to_owned(),
        mime_type: "text/plain".to_owned(),
        size: 3,
        limit: BlobLimit {
            name: "test_bytes",
            max: 16,
        },
    };
    let chunked = BlobId::new();
    blobs
        .write_chunk(&declared(&chunked), 0, b"abc")
        .await
        .unwrap();
    let put = BlobId::new();
    blobs.put(declared(&put), "abc".into(), None).await.unwrap();

    assert_eq!(mode(&sandbox.root().join("blobs")), 0o700);
    for id in [&chunked, &put] {
        assert_eq!(mode(&blobs.path(id)), 0o600, "{id}");
    }
}

#[tokio::test]
async fn a_link_in_place_of_the_folder_or_a_blob_file_is_refused() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let elsewhere = daemon.sandbox().root().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, daemon.data("blobs")).unwrap();
    let linked = client.call::<BlobsUpload>(chunk(ID, 0, 6, b"abc")).await;
    assert_eq!(refused(linked).code, ErrorCode::Internal);
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);

    std::fs::remove_file(daemon.data("blobs")).unwrap();
    client
        .call::<BlobsUpload>(chunk(ID, 0, 6, b"abc"))
        .await
        .unwrap();
    let file = daemon.data("blobs").join(ID);
    let outside = elsewhere.join("outside");
    std::fs::write(&outside, b"secret").unwrap();
    std::fs::remove_file(&file).unwrap();
    symlink(&outside, &file).unwrap();
    let followed = client.call::<BlobsUpload>(chunk(ID, 3, 6, b"def")).await;
    assert_eq!(refused(followed).code, ErrorCode::Internal);
    assert_eq!(std::fs::read(&outside).unwrap(), b"secret");
}
