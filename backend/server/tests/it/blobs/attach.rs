use std::sync::Arc;

use minicode_harness::api::{
    Admission, AttachmentKind, HarnessSignal, TurnAttachment, TurnInput, TurnOutcome,
};
use minicode_kernel::Clock;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    Attachment, Block, SessionStatus, SessionsCreate, SessionsSend, SessionsUndoSend,
};
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::blobs::{BlobId, BlobOwner, BlobStore, NewBlob};
use minicode_sessions::media::SessionMedia;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::{Value, json};

use crate::sessions::Engine;

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

fn turn() -> ScriptedHarness {
    ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ])
}

fn blobs(engine: &Engine) -> Arc<Blobs> {
    Blobs::new(
        engine.fixture.store.clone(),
        engine.fixture.sandbox.root(),
        Clock::system(),
    )
}

async fn upload(blobs: &Blobs, bytes: &[u8], declared: u64) -> BlobId {
    let id = BlobId::new();
    let new = NewBlob {
        app: Some(AppId::MINICODE),
        id: id.clone(),
        name: "shot.png".to_owned(),
        mime_type: "image/png".to_owned(),
        size: declared,
        limit: minicode_runtime::blobs::BlobLimit {
            name: "blob_upload_bytes",
            max: 20 * 1024 * 1024,
        },
    };
    blobs.write_chunk(&new, 0, bytes).await.unwrap();
    id
}

fn image(id: &BlobId, size: u64) -> Value {
    json!({ "blobId": id.to_string(), "name": "shot.png", "mimeType": "image/png",
        "kind": "image", "size": size })
}

async fn send(
    engine: &Engine,
    session: &str,
    id: &str,
    attachments: Value,
) -> Result<(), BackendError> {
    let params = json!({ "sessionId": session, "text": "", "attachments": attachments });
    engine
        .command(SessionsSend::NAME, id, params)
        .await
        .map(drop)
}

fn submitted(calls: &[Call]) -> Vec<TurnInput> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { input, .. } => Some(input.clone()),
            _ => None,
        })
        .collect()
}

fn idle(value: &minicode_protocol::sessions::HostSession) -> bool {
    value.status == SessionStatus::Idle && !value.session.blocks.is_empty()
}

fn sent_attachments(value: &minicode_protocol::sessions::HostSession) -> Vec<Attachment> {
    match value.session.blocks.first().map(|block| &**block) {
        Some(Block::User(user)) => user.attachments.clone(),
        other => panic!("the transcript starts with {other:?}"),
    }
}

#[tokio::test]
async fn a_send_binds_its_uploads_and_hands_the_harness_their_file() {
    let engine = Engine::start(turn()).await;
    let blobs = blobs(&engine);
    let mut bytes = PNG.to_vec();
    bytes.extend_from_slice(b"image-bytes");
    let id = upload(&blobs, &bytes, bytes.len() as u64).await;
    let session = engine.create("create").await;
    send(
        &engine,
        &session,
        "image-turn",
        json!([image(&id, bytes.len() as u64)]),
    )
    .await
    .unwrap();
    let settled = engine.until(&session, "the image turn settles", idle).await;

    let inputs = submitted(&engine.harness.calls());
    assert_eq!(
        inputs[0].attachments,
        [TurnAttachment {
            name: "shot.png".to_owned(),
            mime_type: "image/png".to_owned(),
            kind: AttachmentKind::Image,
            path: blobs.path(&id),
        }]
    );
    assert_eq!(std::fs::read(blobs.path(&id)).unwrap(), bytes);
    let sent = sent_attachments(&settled);
    assert_eq!(
        (sent[0].blob_id.as_deref(), sent[0].path.as_deref()),
        (Some(id.as_str()), None)
    );
    let refs = engine
        .fixture
        .rows("SELECT blob_id, owner_kind, owner_id FROM blob_refs")
        .await;
    assert_eq!(
        refs,
        [[
            Some(id.to_string()),
            Some("session".to_owned()),
            Some(session)
        ]]
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_send_naming_an_unknown_or_unfinished_upload_changes_nothing() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let blobs = blobs(&engine);
    let partial = upload(&blobs, b"half", 8).await;
    let complete = upload(&blobs, &PNG, PNG.len() as u64).await;
    let session = engine.create("create").await;
    for (command, missing) in [("partial", &partial), ("unknown", &BlobId::new())] {
        let error = send(
            &engine,
            &session,
            command,
            json!([image(&complete, PNG.len() as u64), image(missing, 8)]),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.code,
            ErrorCode::NotFound,
            "{command}: {}",
            error.message
        );
    }
    let value = engine.fixture.find(&session).await.unwrap();
    assert!(value.session.blocks.is_empty());
    assert!(
        engine
            .fixture
            .rows("SELECT * FROM blob_refs")
            .await
            .is_empty()
    );
    assert!(submitted(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_folder_travels_by_its_path() {
    let engine = Engine::start(turn()).await;
    let folder = engine.fixture.sandbox.root().join("sources");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("file.txt"), "source").unwrap();
    let reference = json!({ "path": folder, "name": "sources", "mimeType": "inode/directory",
        "kind": "file", "size": 4096 });
    let session = engine.create("create").await;
    send(&engine, &session, "folder", json!([reference]))
        .await
        .unwrap();
    let settled = engine
        .until(&session, "the folder turn settles", idle)
        .await;
    let inputs = submitted(&engine.harness.calls());
    assert_eq!(inputs[0].attachments[0].path, folder);
    assert_eq!(
        serde_json::to_value(sent_attachments(&settled)).unwrap(),
        json!([reference])
    );
    engine.stop().await;
}

#[tokio::test]
async fn only_existing_absolute_folders_and_files_are_accepted_by_their_path() {
    let engine = Engine::start(turn()).await;
    let root = engine.fixture.sandbox.root().to_owned();
    let folder = root.join("sources");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("file.txt");
    std::fs::write(&file, "source").unwrap();
    let reference = |path: Value, mime: &str| json!({ "path": path, "name": "sources", "mimeType": mime, "kind": "file", "size": 1 });
    let session = engine.create("create").await;
    let cases = [
        (
            reference(json!("relative"), "inode/directory"),
            ErrorCode::BadRequest,
        ),
        (
            json!({ "name": "sources", "mimeType": "inode/directory", "kind": "file",
                "size": 1, "blobId": BlobId::new().to_string() }),
            ErrorCode::BadRequest,
        ),
        (
            reference(json!(folder), "text/plain"),
            ErrorCode::BadRequest,
        ),
        (
            reference(json!(file), "inode/directory"),
            ErrorCode::BadRequest,
        ),
        (
            reference(json!(folder.join("gone.txt")), "text/plain"),
            ErrorCode::NotFound,
        ),
    ];
    for (index, (attachment, code)) in cases.into_iter().enumerate() {
        let error = send(
            &engine,
            &session,
            &format!("bad-{index}"),
            json!([attachment]),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, code, "case {index}: {}", error.message);
    }
    let value = engine.fixture.find(&session).await.unwrap();
    assert!(value.session.blocks.is_empty(), "a refused send saved");
    send(
        &engine,
        &session,
        "file",
        json!([reference(json!(file), "text/plain")]),
    )
    .await
    .unwrap();
    let settled = engine.until(&session, "the file turn settles", idle).await;
    let inputs = submitted(&engine.harness.calls());
    assert_eq!(inputs[0].attachments[0].path, file);
    assert_eq!(sent_attachments(&settled).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_generated_image_is_a_blob_its_session_references() {
    use std::os::unix::fs::MetadataExt;

    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let blobs = blobs(&engine);
    let media = SessionMedia::new(engine.core().clone(), blobs.clone());
    let first = SessionId(engine.create("first").await);
    let second = SessionId(engine.create("second").await);
    let minibot = second.0.clone();
    engine
        .fixture
        .store
        .write(move |tx| {
            tx.execute(
                "UPDATE sessions SET app = 'minibot' WHERE id = ?1",
                [&minibot],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let encoded = "iVBORw0K\nGgo=";
    let mine = media
        .save_generated_image(&first, encoded, "../../private image")
        .await
        .unwrap();
    let theirs = media
        .save_generated_image(&second, encoded, "other")
        .await
        .unwrap();
    assert_eq!((mine.mime_type, mine.size), ("image/png", 8));
    let mine_id = BlobId::parse(&mine.blob_id).unwrap();
    let meta = blobs.meta(&mine_id).await.unwrap();
    assert_eq!(meta.name, "private-image.png");
    let chunk = blobs.read(&mine_id, 0, 524_286).await.unwrap();
    assert_eq!(&chunk.data[..], PNG);
    let file = std::fs::metadata(blobs.path(&mine_id)).unwrap();
    assert_eq!(file.mode() & 0o777, 0o600);
    assert_eq!(meta.app, Some(AppId::MINICODE));
    let their_meta = blobs
        .meta(&BlobId::parse(&theirs.blob_id).unwrap())
        .await
        .unwrap();
    assert_eq!(their_meta.app, Some(AppId::new("minibot")));

    let not_png = media
        .save_generated_image(&first, "bm90LXBuZw==", "invalid")
        .await
        .unwrap_err();
    assert_eq!(not_png.code, ErrorCode::BadRequest);
    let unknown = media
        .save_generated_image(&SessionId("gone".to_owned()), encoded, "x")
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    let mut large = PNG.to_vec();
    large.resize(25 * 1024 * 1024 + 1, 0);
    let large = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, large);
    let error = media
        .save_generated_image(&first, &large, "large")
        .await
        .unwrap_err();
    assert!(
        error
            .message
            .ends_with("generated_image_bytes=26214400, asked for 26214401"),
        "{}",
        error.message
    );

    let owner = BlobOwner::Session(first);
    let unbinding = Arc::clone(&blobs);
    let unbound = engine
        .fixture
        .store
        .write(move |tx| Ok(unbinding.unbind(tx, &owner, None)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unbound, std::slice::from_ref(&mine_id));
    blobs.collect(unbound).await;
    assert!(!blobs.path(&mine_id).exists());
    let theirs_id = BlobId::parse(&theirs.blob_id).unwrap();
    assert_eq!(&blobs.read(&theirs_id, 0, 9).await.unwrap().data[..], PNG);
    engine.stop().await;
}

#[tokio::test]
async fn the_media_sink_saves_and_discards_a_sessions_images() {
    use minicode_harness::api::GeneratedMediaSink;

    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let blobs = blobs(&engine);
    let sink: Arc<dyn GeneratedMediaSink> =
        Arc::new(SessionMedia::new(engine.core().clone(), blobs.clone()));
    let session = SessionId(engine.create("first").await);
    let encoded = "iVBORw0KGgo=";
    let late = sink.save_image(&session, encoded, "late").await.unwrap();
    let kept = sink.save_image(&session, encoded, "kept").await.unwrap();
    let late_id = BlobId::parse(&late.blob_id).unwrap();
    let kept_id = BlobId::parse(&kept.blob_id).unwrap();
    assert_eq!(&blobs.read(&late_id, 0, 9).await.unwrap().data[..], PNG);
    let jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
    let jpg = sink
        .save_image_bytes(&session, jpeg.clone(), "misnamed.png")
        .await
        .unwrap();
    assert_eq!((jpg.mime_type, jpg.size), ("image/jpeg", jpeg.len() as u64));
    let jpg_id = BlobId::parse(&jpg.blob_id).unwrap();
    assert_eq!(blobs.meta(&jpg_id).await.unwrap().name, "misnamed.jpg");
    let webp = b"RIFF\x12\x00\x00\x00WEBPVP8 ".to_vec();
    let saved_webp = sink
        .save_image_bytes(&session, webp.clone(), "diagram")
        .await
        .unwrap();
    assert_eq!(
        (saved_webp.mime_type, saved_webp.size),
        ("image/webp", webp.len() as u64)
    );
    let refused = sink
        .save_image(&SessionId("gone".to_owned()), encoded, "x")
        .await
        .unwrap_err();
    assert!(refused.contains("gone"), "{refused}");

    sink.discard(&session, &[late.blob_id.clone(), "not-a-blob".to_owned()])
        .await;
    assert_eq!(
        blobs.read(&late_id, 0, 9).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(!blobs.path(&late_id).exists());
    assert_eq!(&blobs.read(&kept_id, 0, 9).await.unwrap().data[..], PNG);
    engine.stop().await;
}

#[tokio::test]
async fn undoing_a_creates_first_message_keeps_its_upload_for_the_next_send() {
    let engine = Engine::start(turn()).await;
    let blobs = blobs(&engine);
    let id = upload(&blobs, &PNG, PNG.len() as u64).await;
    let params = json!({ "projectId": engine.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised",
        "initialMessage": { "text": "", "attachments": [image(&id, PNG.len() as u64)],
            "undoMs": 10_000 } });
    let created = engine
        .command(SessionsCreate::NAME, "first", params)
        .await
        .unwrap()
        .session_id;
    engine
        .command(
            SessionsUndoSend::NAME,
            "undo",
            json!({ "sessionId": created, "messageId": "first" }),
        )
        .await
        .unwrap();
    let started = std::time::Instant::now();
    while engine.fixture.find(&created).await.is_some() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the undone create's session is deleted"
        );
        tokio::task::yield_now().await;
    }

    assert_eq!(&blobs.read(&id, 0, 9).await.unwrap().data[..], PNG);
    let session = engine.create("again").await;
    send(
        &engine,
        &session,
        "resend",
        json!([image(&id, PNG.len() as u64)]),
    )
    .await
    .unwrap();
    engine
        .until(&session, "the resent image settles", idle)
        .await;
    assert_eq!(submitted(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}
