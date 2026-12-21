use serde_json::Value;
use tokio::sync::broadcast;

use minicode_kernel::SessionId;
use minicode_platform::store::ModuleSchema;

use super::*;

fn sessions(conn: &Connection) {
    conn.execute(
        "INSERT INTO projects (id, cwd, name) VALUES ('p', '/p', 'p')",
        [],
    )
    .unwrap();
    for (id, created_at) in [
        ("root", 100),
        ("child", 200),
        ("grandchild", 300),
        ("other", 400),
    ] {
        conn.execute(
            "INSERT INTO sessions (id, project_id, app, status, revision, created_at, updated_at, \
             title, harness, archived, has_user_message, needs_input, body) \
             VALUES (?1, 'p', 'minicode', 'idle', 1, ?2, ?2, 't', 'claude', 0, 1, 0, '{}')",
            params![id, created_at],
        )
        .unwrap();
    }
}

fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(minicode_sessions::SCHEMA).unwrap();
    sessions(&conn);
    conn
}

fn block(conn: &Connection, session: &str, ord: i64, revision: i64, body: Value) {
    conn.execute(
        "INSERT INTO session_blocks (session_id, block_id, ord, revision, body) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            session,
            body["id"].as_str().unwrap(),
            ord,
            revision,
            body.to_string()
        ],
    )
    .unwrap();
}

fn image(id: &str) -> Value {
    json!({ "role": "image", "id": id, "image": { "blobId": format!("blob-{id}"),
        "name": format!("{id}.png"), "mimeType": "image/png", "size": 3 } })
}

fn sent(name: &str) -> Value {
    json!({ "blobId": format!("blob-{name}"), "name": name, "mimeType": "image/png",
        "kind": "image", "size": 2 })
}

fn text(id: &str) -> Value {
    json!({ "role": "assistant", "id": id, "text": "Done." })
}

#[test]
fn a_list_holds_every_sessions_files_newest_turn_first_in_transcript_order() {
    let conn = conn();
    let by_path = json!({ "path": "/p/notes.txt", "name": "notes.txt",
        "mimeType": "text/plain", "kind": "file", "size": 9 });
    block(&conn, "root", 0, 1, image("early"));
    block(
        &conn,
        "root",
        1,
        1,
        json!({ "role": "user", "id": "first", "text": "Look", "startedAt": 1_000,
            "attachments": [sent("a.png"), by_path] }),
    );
    block(&conn, "root", 2, 1, text("reply"));
    block(&conn, "root", 3, 1, image("drawn"));
    block(
        &conn,
        "root",
        4,
        1,
        json!({ "role": "user", "id": "second", "text": "Again", "startedAt": 2_000 }),
    );
    block(&conn, "root", 5, 1, image("redrawn"));
    block(
        &conn,
        "root",
        6,
        1,
        json!({ "role": "user", "id": "steer", "text": "Also", "acceptedAt": 2_500,
            "attachments": [sent("c.png")] }),
    );
    block(
        &conn,
        "root",
        7,
        1,
        json!({ "role": "user", "id": "draft", "text": "Later", "draft": true,
            "attachments": [sent("unsent.png")] }),
    );
    block(
        &conn,
        "child",
        0,
        1,
        json!({ "role": "user", "id": "asked", "text": "Check", "startedAt": 1_500,
            "attachments": [sent("e.png")] }),
    );
    block(&conn, "grandchild", 0, 1, image("deep"));
    block(&conn, "other", 0, 1, image("elsewhere"));

    let ids = ["root", "child", "grandchild"].map(str::to_owned);
    let listed = list(&conn, &ids).unwrap();
    let names: Vec<(&str, &str, u32, i64)> = listed
        .iter()
        .map(|file| {
            (
                file.session_id.as_str(),
                file.block_id.as_str(),
                file.index,
                file.at,
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("root", "redrawn", 0, 2_000),
            ("root", "steer", 0, 2_000),
            ("child", "asked", 0, 1_500),
            ("root", "first", 0, 1_000),
            ("root", "first", 1, 1_000),
            ("root", "drawn", 0, 1_000),
            ("grandchild", "deep", 0, 300),
            ("root", "early", 0, 100),
        ]
    );
    for file in &listed {
        assert!(
            file.image.is_some() != file.attachment.is_some(),
            "{file:?}"
        );
    }
    assert_eq!(
        listed[0].image.as_ref().map(|image| image.blob_id.as_str()),
        Some("blob-redrawn")
    );
    let unsaved = listed[4].attachment.as_ref().unwrap();
    assert_eq!(unsaved.blob_id, None);
    assert_eq!(unsaved.path.as_deref(), Some("/p/notes.txt"));
    assert_eq!(
        listed[3].attachment.as_ref().unwrap().blob_id.as_deref(),
        Some("blob-a.png")
    );
}

#[test]
fn only_a_saved_image_or_a_message_with_files_carries_one() {
    let conn = conn();
    block(&conn, "root", 0, 4, text("reply"));
    block(&conn, "root", 1, 5, image("drawn"));
    block(
        &conn,
        "root",
        2,
        6,
        json!({ "role": "user", "id": "sent", "text": "Look", "attachments": [sent("a.png")] }),
    );
    block(
        &conn,
        "root",
        3,
        7,
        json!({ "role": "user", "id": "plain", "text": "Hello", "startedAt": 1 }),
    );
    let carries = |session: &str, revision: u64| carries_files(&conn, session, revision).unwrap();
    assert!(!carries("root", 4), "a text block");
    assert!(carries("root", 5), "an image block");
    assert!(carries("root", 6), "a message with a file");
    assert!(!carries("root", 7), "a message without files");
    assert!(!carries("root", 8), "a revision that wrote nothing");
    assert!(!carries("missing", 5), "an unknown session");
}

async fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("host.db"),
        &[
            ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "sessions",
                schema: minicode_sessions::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    store
        .write(|tx| {
            sessions(tx);
            block(tx, "root", 0, 4, text("reply"));
            block(tx, "root", 1, 5, image("drawn"));
            Ok(())
        })
        .await
        .unwrap();
    (dir, store)
}

fn changed(revision: u64) -> SessionEvent {
    SessionEvent::Changed {
        session_id: SessionId("root".to_owned()),
        app: AppId::MINICODE,
        revision,
    }
}

async fn followed(store: Store, events: broadcast::Receiver<SessionEvent>) -> String {
    let revision = Arc::new(watch::channel(revision_item(0)).0);
    follow(
        store,
        events,
        Arc::clone(&revision),
        CancellationToken::new(),
    )
    .await;
    revision.borrow().cursor.clone()
}

#[tokio::test]
async fn saving_an_image_advances_the_revision_and_saving_text_does_not() {
    let (_dir, store) = store().await;
    let (bus, events) = broadcast::channel(16);
    bus.send(changed(4)).unwrap();
    bus.send(SessionEvent::ListChanged {
        project_id: "p".to_owned(),
        session: Some(SessionId("root".to_owned())),
    })
    .unwrap();
    bus.send(changed(5)).unwrap();
    drop(bus);
    assert_eq!(followed(store, events).await, "1");
}

#[tokio::test]
async fn a_follower_that_falls_behind_advances_the_revision() {
    let (_dir, store) = store().await;
    let (bus, events) = broadcast::channel(1);
    bus.send(changed(4)).unwrap();
    bus.send(changed(4)).unwrap();
    drop(bus);
    assert_eq!(followed(store, events).await, "1");
}
