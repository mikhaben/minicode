use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::blobs::{BlobReadParams, BlobUploadParams, BlobsRead, BlobsUpload};
use minicode_protocol::context::{NotesSaveImage, NotesSaveImageParams};
use serde_json::json;

use super::{chunk, refused};
use crate::flow::{Flow, command, create};
use crate::support::daemon::TestClient;

const MINIBOT: AppId = AppId::new("minibot");
const UPLOAD: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

fn read(id: &str) -> BlobReadParams {
    BlobReadParams {
        app: None,
        id: id.to_owned(),
        offset: 0,
        length: None,
    }
}

async fn read_code(client: &TestClient, id: &str) -> Option<ErrorCode> {
    client
        .call::<BlobsRead>(read(id))
        .await
        .err()
        .map(|error| refused::<()>(Err(error)).code)
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_blob_cannot_be_read_or_attached() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let project = flow.open_project(&minicode).await;
    minicode
        .call::<BlobsUpload>(chunk(UPLOAD, 0, 2, b"ab"))
        .await
        .unwrap();
    assert_eq!(read_code(&minicode, UPLOAD).await, None);

    let minibot = flow.daemon.connect_app(MINIBOT).await;
    let missing = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    assert_eq!(read_code(&minibot, UPLOAD).await, Some(ErrorCode::NotFound));
    let foreign = refused(minibot.call::<BlobsRead>(read(UPLOAD)).await);
    let absent = refused(minibot.call::<BlobsRead>(read(missing)).await);
    assert_eq!(foreign.message.replace(UPLOAD, missing), absent.message);
    let past = |id: &str| BlobReadParams {
        offset: 3,
        ..read(id)
    };
    let foreign = refused(minibot.call::<BlobsRead>(past(UPLOAD)).await);
    let absent = refused(minibot.call::<BlobsRead>(past(missing)).await);
    assert_eq!(
        (foreign.code, foreign.message.replace(UPLOAD, missing)),
        (absent.code, absent.message.clone())
    );
    let partial = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    minicode
        .call::<BlobsUpload>(chunk(partial, 0, 2, b"a"))
        .await
        .unwrap();
    let foreign = refused(minibot.call::<BlobsRead>(read(partial)).await);
    assert_eq!(
        (foreign.code, foreign.message.replace(partial, missing)),
        (absent.code, absent.message)
    );
    let rewrite = refused(
        minibot
            .call::<BlobsUpload>(chunk(UPLOAD, 0, 2, b"ab"))
            .await,
    );
    assert_eq!(rewrite.code, ErrorCode::NotFound);
    let append = |id: &str| chunk(id, 1, 2, b"b");
    let foreign = refused(minibot.call::<BlobsUpload>(append(UPLOAD)).await);
    let absent = refused(minibot.call::<BlobsUpload>(append(missing)).await);
    assert_eq!(
        (foreign.code, foreign.message.replace(UPLOAD, missing)),
        (absent.code, absent.message)
    );
    let text = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    minicode
        .call::<BlobsUpload>(BlobUploadParams {
            name: "private.txt".to_owned(),
            mime_type: "text/plain".to_owned(),
            ..chunk(text, 0, 2, b"ab")
        })
        .await
        .unwrap();
    let save = |id: &str| NotesSaveImageParams {
        app: None,
        note_id: "n9".to_owned(),
        path: None,
        blob_id: Some(id.to_owned()),
    };
    let foreign = refused(minibot.call::<NotesSaveImage>(save(text)).await);
    let absent = refused(minibot.call::<NotesSaveImage>(save(missing)).await);
    assert_eq!(
        (foreign.code, foreign.message.replace(text, missing)),
        (absent.code, absent.message)
    );

    let own = create(&minibot, "create-own", &project).await;
    let attached = command::<minicode_protocol::sessions::SessionsSend>(
        &minibot,
        "send-foreign",
        json!({ "sessionId": own, "text": "", "attachments": [{ "blobId": UPLOAD,
            "name": "shot.png", "mimeType": "image/png", "kind": "image", "size": 2 }] }),
    )
    .await;
    let Err(minicode_client::CallError::Server(error)) = attached else {
        panic!("another app's blob was attached: {attached:?}");
    };
    assert_eq!(error.code, ErrorCode::NotFound, "{}", error.message);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_notes_image_is_readable_by_every_app() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let minibot = flow.daemon.connect_app(MINIBOT).await;
    let file = flow.daemon.sandbox().home().join("shot.png");
    std::fs::write(&file, b"png").unwrap();
    let from_file = minicode
        .call::<NotesSaveImage>(NotesSaveImageParams {
            app: None,
            note_id: "n1".to_owned(),
            path: Some(file.to_string_lossy().into_owned()),
            blob_id: None,
        })
        .await
        .unwrap();
    minicode
        .call::<BlobsUpload>(chunk(UPLOAD, 0, 2, b"ab"))
        .await
        .unwrap();
    let kept = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    minicode
        .call::<BlobsUpload>(chunk(kept, 0, 2, b"cd"))
        .await
        .unwrap();
    let foreign_note = refused(
        minibot
            .call::<NotesSaveImage>(NotesSaveImageParams {
                app: None,
                note_id: "n2".to_owned(),
                path: None,
                blob_id: Some(UPLOAD.to_owned()),
            })
            .await,
    );
    assert_eq!(foreign_note.code, ErrorCode::NotFound);
    let from_upload = minicode
        .call::<NotesSaveImage>(NotesSaveImageParams {
            app: None,
            note_id: "n1".to_owned(),
            path: None,
            blob_id: Some(UPLOAD.to_owned()),
        })
        .await
        .unwrap();
    for image in [&from_file, &from_upload] {
        let id = image.reference.strip_prefix("blob:").unwrap();
        assert_eq!(read_code(&minibot, id).await, None, "{id}");
    }
    assert_eq!(read_code(&minibot, kept).await, Some(ErrorCode::NotFound));
}
