use std::os::unix::fs::symlink;

use super::*;
use crate::backend::SCHEMA;
use minicode_kernel::{ManualClock, SessionId};

const PROBE: &str = "MINICODE_BLOBS_PROBE";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: Arc<Blobs>,
    clock: ManualClock,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("host.db"),
        &[minicode_platform::store::ModuleSchema {
            id: "backend",
            schema: SCHEMA,
            migrations: &[],
        }],
    )
    .unwrap();
    let clock = ManualClock::new(1_000);
    let blobs = Blobs::new(store.clone(), dir.path(), clock.clock());
    Fixture {
        dir,
        store,
        blobs,
        clock,
    }
}

fn declared(id: &BlobId, size: u64) -> NewBlob {
    NewBlob {
        app: Some(AppId::MINICODE),
        id: id.clone(),
        name: "shot.png".to_owned(),
        mime_type: "image/png".to_owned(),
        size,
        limit: UPLOAD_LIMIT,
    }
}

fn session(id: &str) -> BlobOwner {
    BlobOwner::Session(SessionId(id.to_owned()))
}

impl Fixture {
    async fn upload(&self, bytes: &[u8]) -> BlobId {
        let id = BlobId::new();
        let meta = self
            .blobs
            .write_chunk(&declared(&id, bytes.len() as u64), 0, bytes)
            .await
            .unwrap();
        assert!(meta.complete());
        id
    }

    async fn bind(&self, ids: &[BlobId], owner: &BlobOwner) -> Result<(), BackendError> {
        let (blobs, ids, owner) = (Arc::clone(&self.blobs), ids.to_vec(), owner.clone());
        self.store
            .write(move |tx| Ok(blobs.bind(tx, &ids, &owner, Some(AppId::MINICODE))))
            .await
            .unwrap()
    }

    async fn unbind(&self, owner: &BlobOwner, ids: Option<Vec<BlobId>>) -> Vec<BlobId> {
        let (blobs, owner) = (Arc::clone(&self.blobs), owner.clone());
        self.store
            .write(move |tx| Ok(blobs.unbind(tx, &owner, ids.as_deref())))
            .await
            .unwrap()
            .unwrap()
    }

    async fn all(&self, id: &BlobId) -> Vec<u8> {
        let chunk = self.blobs.read(id, 0, READ_BYTES).await.unwrap();
        assert_eq!(chunk.offset, chunk.size);
        chunk.data.to_vec()
    }
}

#[tokio::test]
async fn chunks_are_idempotent_by_offset_and_refuse_changes_and_gaps() {
    let f = fixture();
    let id = BlobId::new();
    let new = declared(&id, 6);
    let first = f.blobs.write_chunk(&new, 0, b"abc").await.unwrap();
    assert_eq!((first.received, first.complete()), (3, false));
    let again = f.blobs.write_chunk(&new, 0, b"abc").await.unwrap();
    assert_eq!(again.received, 3);
    let changed = f.blobs.write_chunk(&new, 0, b"xyz").await.unwrap_err();
    assert_eq!(
        (changed.code, changed.reason.as_deref()),
        (ErrorCode::Conflict, Some("blob_chunk_mismatch"))
    );
    let gap = f.blobs.write_chunk(&new, 4, b"ef").await.unwrap_err();
    assert_eq!(gap.code, ErrorCode::BadRequest);
    let straddle = f.blobs.write_chunk(&new, 2, b"cd").await.unwrap_err();
    assert_eq!(straddle.code, ErrorCode::BadRequest);
    let past = f.blobs.write_chunk(&new, 3, b"defg").await.unwrap_err();
    assert_eq!(past.code, ErrorCode::BadRequest);
    let resized = f
        .blobs
        .write_chunk(&declared(&id, 7), 3, b"def")
        .await
        .unwrap_err();
    assert_eq!(resized.reason.as_deref(), Some("blob_chunk_mismatch"));
    let done = f.blobs.write_chunk(&new, 3, b"def").await.unwrap();
    assert_eq!((done.received, done.complete()), (6, true));
    assert_eq!(
        done.sha256.as_deref(),
        Some(hex::encode(Sha256::digest(b"abcdef")).as_str())
    );
    assert_eq!(f.blobs.write_chunk(&new, 3, b"def").await.unwrap(), done);
    assert_eq!(f.all(&id).await, b"abcdef");

    let large = declared(&BlobId::new(), UPLOAD_LIMIT.max + 1);
    let error = f.blobs.write_chunk(&large, 0, b"a").await.unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("blob_upload_bytes=20971520, asked for 20971521"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn a_crash_between_fsync_and_row_update_doesnt_misplace_the_next_chunk() {
    if std::env::var_os(PROBE).is_none() {
        run_faulted("a_crash_between_fsync_and_row_update_doesnt_misplace_the_next_chunk");
        return;
    }
    let f = fixture();
    let bytes: Vec<u8> = (0..30).collect();
    let id = BlobId::new();
    let new = declared(&id, 30);
    let path = f.blobs.path(&id);
    let length = || std::fs::metadata(&path).unwrap().len();
    let crashed = f.blobs.write_chunk(&new, 0, &bytes[..20]).await;
    assert!(
        crashed
            .unwrap_err()
            .message
            .contains("blobs.chunk.after_fsync")
    );
    assert_eq!(length(), 20);
    assert_eq!(f.blobs.meta(&id).await.unwrap().received, 0);

    let retried = f.blobs.write_chunk(&new, 0, &bytes[..10]).await.unwrap();
    assert_eq!(retried.received, 10);
    assert_eq!(length(), 10, "the stale bytes past the row were cut");
    let done = f.blobs.write_chunk(&new, 10, &bytes[10..]).await.unwrap();
    assert!(done.complete());
    assert_eq!(f.all(&id).await, bytes);
    assert_eq!(length(), 30);
}

#[tokio::test]
async fn reads_split_on_multiples_of_three_and_join_as_base64() {
    let f = fixture();
    let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    bytes.resize(524_288, 1);
    let id = BlobId::new();
    let new = declared(&id, bytes.len() as u64);
    f.blobs.write_chunk(&new, 0, &bytes).await.unwrap();
    let first = f.blobs.read(&id, 0, READ_BYTES).await.unwrap();
    assert_eq!((first.offset, first.size), (524_286, 524_288));
    let second = f.blobs.read(&id, first.offset, READ_BYTES).await.unwrap();
    assert_eq!(second.offset, 524_288);
    let joined = STANDARD.encode(&first.data) + &STANDARD.encode(&second.data);
    assert_eq!(STANDARD.decode(joined).unwrap(), bytes);
    let small = f.blobs.read(&id, 0, 5).await.unwrap();
    assert_eq!((small.data.len(), small.offset), (3, 3));
    let end = f.blobs.read(&id, 524_288, READ_BYTES).await.unwrap();
    assert!(end.data.is_empty());

    let past = f.blobs.read(&id, 524_289, READ_BYTES).await.unwrap_err();
    assert_eq!(past.code, ErrorCode::BadRequest);
    let nothing = f.blobs.read(&id, 0, 2).await.unwrap_err();
    assert_eq!(nothing.code, ErrorCode::BadRequest);
    let large = f.blobs.read(&id, 0, READ_BYTES + 1).await.unwrap_err();
    assert!(
        large
            .message
            .ends_with("blob_read_bytes=524286, asked for 524287"),
        "{}",
        large.message
    );

    let partial = BlobId::new();
    f.blobs
        .write_chunk(&declared(&partial, 4), 0, b"ab")
        .await
        .unwrap();
    for id in [partial, BlobId::new()] {
        let error = f.blobs.read(&id, 0, READ_BYTES).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
    }
}

#[tokio::test]
async fn a_file_that_disagrees_with_its_row_or_is_a_link_is_refused() {
    let f = fixture();
    let id = f.upload(b"abcdef").await;
    std::fs::write(f.blobs.path(&id), b"abc").unwrap();
    let short = f.blobs.read(&id, 0, READ_BYTES).await.unwrap_err();
    assert_eq!(short.code, ErrorCode::Internal);

    let outside = f.dir.path().join("outside");
    std::fs::write(&outside, b"secret").unwrap();
    let linked = f.upload(b"secret").await;
    std::fs::remove_file(f.blobs.path(&linked)).unwrap();
    symlink(&outside, f.blobs.path(&linked)).unwrap();
    let read = f.blobs.read(&linked, 0, READ_BYTES).await.unwrap_err();
    assert_eq!(read.code, ErrorCode::Internal);

    let partial = BlobId::new();
    let new = declared(&partial, 6);
    f.blobs.write_chunk(&new, 0, b"abc").await.unwrap();
    std::fs::remove_file(f.blobs.path(&partial)).unwrap();
    symlink(&outside, f.blobs.path(&partial)).unwrap();
    let write = f.blobs.write_chunk(&new, 3, b"def").await.unwrap_err();
    assert_eq!(write.code, ErrorCode::Internal);
    assert_eq!(std::fs::read(&outside).unwrap(), b"secret");
}

#[tokio::test]
async fn a_put_blob_is_complete_and_referenced_by_its_owner() {
    let f = fixture();
    let id = BlobId::new();
    let meta = f
        .blobs
        .put(
            declared(&id, 3),
            Bytes::from_static(b"png"),
            Some(session("s1")),
        )
        .await
        .unwrap();
    assert!(meta.complete());
    assert_eq!(f.all(&id).await, b"png");
    let later = 1_000 + RETENTION_MS + 1;
    assert_eq!(sweep(&f.store, &*f.blobs, later).await.unwrap(), 0);
    assert_eq!(f.unbind(&session("s1"), None).await, vec![id.clone()]);

    let wrong = f
        .blobs
        .put(
            declared(&BlobId::new(), 4),
            Bytes::from_static(b"png"),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(wrong.code, ErrorCode::BadRequest);
    let taken = f
        .blobs
        .put(declared(&id, 3), Bytes::from_static(b"png"), None)
        .await
        .unwrap_err();
    assert_eq!(taken.code, ErrorCode::Conflict);
}

#[tokio::test]
async fn bind_needs_complete_blobs_and_collect_spares_referenced_ones() {
    let f = fixture();
    let shared = f.upload(b"shared").await;
    let own = f.upload(b"own").await;
    let partial = BlobId::new();
    f.blobs
        .write_chunk(&declared(&partial, 4), 0, b"ab")
        .await
        .unwrap();
    for missing in [partial.clone(), BlobId::new()] {
        let error = f
            .bind(&[shared.clone(), missing], &session("s1"))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
    }
    f.bind(&[shared.clone(), own.clone()], &session("s1"))
        .await
        .unwrap();
    let note = BlobOwner::Note("n1".to_owned());
    f.bind(std::slice::from_ref(&shared), &note).await.unwrap();

    let left = f.unbind(&session("s1"), None).await;
    assert_eq!(left, vec![own.clone()]);
    f.blobs.collect(vec![shared.clone(), own.clone()]).await;
    assert_eq!(f.all(&shared).await, b"shared");
    assert!(!f.blobs.path(&own).exists());
    assert_eq!(
        f.blobs.meta(&own).await.unwrap_err().code,
        ErrorCode::NotFound
    );

    assert!(f.unbind(&note, Some(vec![own.clone()])).await.is_empty());
    assert_eq!(
        f.unbind(&note, Some(vec![shared.clone()])).await,
        vec![shared]
    );
}

#[tokio::test]
async fn the_sweep_takes_only_old_unreferenced_blobs_and_interrupted_removals() {
    let f = fixture();
    let old = f.upload(b"old").await;
    let kept = f.upload(b"kept").await;
    f.bind(std::slice::from_ref(&kept), &session("s1"))
        .await
        .unwrap();
    f.clock.set_ms(1_000 + DAY_MS);
    let young = f.upload(b"young").await;
    let interrupted = f.upload(b"interrupted").await;
    let key = interrupted.to_string();
    f.store
        .write(move |tx| {
            tx.execute("UPDATE blobs SET deleting = 1 WHERE id = ?1", [key])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        f.blobs.meta(&interrupted).await.unwrap_err().code,
        ErrorCode::NotFound
    );

    let now = 1_000 + RETENTION_MS + 1;
    assert_eq!(sweep(&f.store, &*f.blobs, now).await.unwrap(), 2);
    for gone in [&old, &interrupted] {
        assert!(!f.blobs.path(gone).exists(), "{gone} is still on disk");
        let id = gone.to_string();
        let rows: i64 = f
            .store
            .read(move |conn| {
                Ok(
                    conn.query_row("SELECT COUNT(*) FROM blobs WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?,
                )
            })
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }
    assert_eq!(f.all(&kept).await, b"kept");
    assert_eq!(f.all(&young).await, b"young");
}

#[tokio::test]
async fn limits_fail_naming_the_limit_and_data_must_be_strict_base64() {
    let f = fixture();
    let id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let chunk = |offset, size, bytes: &[u8]| BlobUploadParams {
        app: None,
        id: id.to_owned(),
        name: "shot.png".to_owned(),
        mime_type: "image/png".to_owned(),
        size,
        offset,
        data: STANDARD.encode(bytes),
    };
    let limited = |error: BackendError, ends: &str| {
        assert_eq!(error.code, ErrorCode::LimitExceeded, "{}", error.message);
        assert!(error.message.ends_with(ends), "{}", error.message);
    };
    let huge = chunk(0, 20 * 1024 * 1024 + 1, b"a");
    limited(
        upload(&*f.blobs, AppId::MINICODE, huge).await.unwrap_err(),
        "blob_upload_bytes=20971520, asked for 20971521",
    );
    let wide = chunk(0, 1024 * 1024, &vec![7; 512 * 1024 + 1]);
    limited(
        upload(&*f.blobs, AppId::MINICODE, wide).await.unwrap_err(),
        "blob_chunk_bytes=524288, asked for 524289",
    );
    let named = BlobUploadParams {
        name: "n".repeat(256),
        ..chunk(0, 1, b"a")
    };
    limited(
        upload(&*f.blobs, AppId::MINICODE, named).await.unwrap_err(),
        "blob_name_chars=255, asked for 256",
    );
    let typed = BlobUploadParams {
        mime_type: "t".repeat(129),
        ..chunk(0, 1, b"a")
    };
    limited(
        upload(&*f.blobs, AppId::MINICODE, typed).await.unwrap_err(),
        "blob_mime_chars=128, asked for 129",
    );
    let long_read = read(
        &*f.blobs,
        AppId::MINICODE,
        BlobReadParams {
            app: None,
            id: id.to_owned(),
            offset: 0,
            length: Some(524_287),
        },
    )
    .await
    .unwrap_err();
    limited(long_read, "blob_read_bytes=524286, asked for 524287");
    for data in ["@@@@", "YWJj\n", "YWJ="] {
        let bad = BlobUploadParams {
            data: data.to_owned(),
            ..chunk(0, 3, b"")
        };
        assert_eq!(
            upload(&*f.blobs, AppId::MINICODE, bad)
                .await
                .unwrap_err()
                .code,
            ErrorCode::BadRequest,
            "{data:?}"
        );
    }
    assert!(!f.dir.path().join("blobs").join(id).exists());
}

fn run_faulted(test: &str) {
    let root = tempfile::tempdir().unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([&format!("{module}::{test}"), "--exact"])
        .env_clear()
        .env("HOME", root.path())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", root.path())
        .env("MINICODE_TEST_FAULT", CHUNK_AFTER_FSYNC)
        .env(PROBE, "1");
    if let Some(run) = std::env::var_os("MINICODE_TEST_RUN") {
        command.env("MINICODE_TEST_RUN", run);
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test} failed in its faulted process\n{stdout}\n{stderr}"
    );
}
