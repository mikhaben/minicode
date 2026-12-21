use std::time::Duration;

use minicode_client::Step;
use minicode_protocol::AppId;
use minicode_protocol::blobs::BlobsUpload;
use minicode_protocol::files::{
    FilesList, FilesListParams, FilesRevisionParams, FilesRevisionTopic, SessionFile,
};
use minicode_protocol::sessions::SessionsDraft;
use rusqlite::params;
use serde_json::{Value, json};

use crate::flow::{Flow, command, create};
use crate::support::daemon::TestClient;

const MINIBOT: AppId = AppId::new("minibot");
const UPLOAD: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

async fn listed(client: &TestClient, session: &str) -> Vec<SessionFile> {
    let params = FilesListParams {
        session_id: session.to_owned(),
        app: None,
    };
    client.call::<FilesList>(params).await.unwrap().files
}

fn names(files: &[SessionFile]) -> Vec<(&str, u32, i64)> {
    files
        .iter()
        .map(|file| (file.block_id.as_str(), file.index, file.at))
        .collect()
}

fn image(id: &str) -> Value {
    json!({ "role": "image", "id": id, "image": { "blobId": format!("blob-{id}"),
        "name": format!("{id}.png"), "mimeType": "image/png", "size": 3 } })
}

fn sent(name: &str) -> Value {
    json!({ "blobId": format!("blob-{name}"), "name": name, "mimeType": "image/png",
        "kind": "image", "size": 2 })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_lists_its_agents_files_newest_turn_first_for_its_own_app() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let project = flow.open_project(&minicode).await;
    let root = create(&minicode, "create-root", &project).await;
    let child = create(&minicode, "create-child", &project).await;
    let grandchild = create(&minicode, "create-grandchild", &project).await;
    let started = {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        for (session, parent) in [(&child, &root), (&grandchild, &child)] {
            db.execute(
                "INSERT INTO agent_creations (session_id, creator_id, creator_harness, \
                 parent_id, kind, depth, may_orchestrate, reports_at_creation) \
                 VALUES (?1, ?2, 'claude', ?2, 'attached', 1, 0, 0)",
                params![session, parent],
            )
            .unwrap();
        }
        let blocks = [
            (
                &root,
                json!({ "role": "user", "id": "first", "text": "Look", "startedAt": 1_000,
                    "attachments": [sent("a.png"), { "path": "/p/notes.txt",
                        "name": "notes.txt", "mimeType": "text/plain", "kind": "file",
                        "size": 9 }] }),
            ),
            (&root, image("drawn")),
            (
                &root,
                json!({ "role": "user", "id": "second", "text": "Again", "startedAt": 2_000 }),
            ),
            (&root, image("redrawn")),
            (
                &child,
                json!({ "role": "user", "id": "asked", "text": "Check", "startedAt": 1_500,
                    "attachments": [sent("e.png")] }),
            ),
            (&grandchild, image("deep")),
        ];
        for (ord, (session, body)) in blocks.iter().enumerate() {
            db.execute(
                "INSERT INTO session_blocks (session_id, block_id, ord, revision, body) \
                 VALUES (?1, ?2, ?3, 1, ?4)",
                params![
                    session,
                    body["id"].as_str().unwrap(),
                    100 + ord as i64,
                    body.to_string()
                ],
            )
            .unwrap();
        }
        db.query_row(
            "SELECT created_at FROM sessions WHERE id = ?1",
            [&grandchild],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };

    let files = listed(&minicode, &root).await;
    assert_eq!(
        names(&files),
        [
            ("deep", 0, started),
            ("redrawn", 0, 2_000),
            ("asked", 0, 1_500),
            ("first", 0, 1_000),
            ("first", 1, 1_000),
            ("drawn", 0, 1_000),
        ]
    );
    let sessions: Vec<&str> = files.iter().map(|file| file.session_id.as_str()).collect();
    let (root, child, grandchild) = (root.as_str(), child.as_str(), grandchild.as_str());
    assert_eq!(sessions, [grandchild, root, child, root, root, root]);
    assert_eq!(files[4].attachment.as_ref().unwrap().blob_id, None);
    assert_eq!(
        names(&listed(&minicode, &child).await),
        [("deep", 0, started), ("asked", 0, 1_500)]
    );
    assert!(listed(&minicode, "missing-session").await.is_empty());

    let minibot = flow.daemon.connect_app(MINIBOT).await;
    assert!(listed(&minibot, &root).await.is_empty());
    assert!(listed(&minibot, &child).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_block_with_a_file_advances_the_files_revision() {
    let flow = Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut revisions = client
        .subscribe::<FilesRevisionTopic>(FilesRevisionParams {})
        .await
        .unwrap();
    let before = match revisions.next().await {
        Step::Snapshot { data, .. } => data.revision,
        other => panic!("expected the revision, got {other:?}"),
    };
    client
        .call::<BlobsUpload>(crate::blobs::chunk(UPLOAD, 0, 5, b"image"))
        .await
        .unwrap();
    let draft = json!({ "sessionId": session, "text": "Look", "attachments": [{
        "blobId": UPLOAD, "name": "shot.png", "mimeType": "image/png", "kind": "image",
        "size": 5 }] });
    command::<SessionsDraft>(&client, "draft", draft)
        .await
        .unwrap();
    match revisions.next().await {
        Step::Event { data, .. } => assert!(data.revision > before, "{data:?}"),
        other => panic!("expected a new revision, got {other:?}"),
    }
}
