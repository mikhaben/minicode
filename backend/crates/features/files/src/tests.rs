use rusqlite::params;
use serde_json::Value;

use super::*;

pub(crate) fn sessions(conn: &Connection) {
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

pub(crate) fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(minicode_sessions::SCHEMA).unwrap();
    sessions(&conn);
    conn
}

pub(crate) fn block(conn: &Connection, session: &str, ord: i64, revision: i64, body: Value) {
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

pub(crate) fn image(id: &str) -> Value {
    json!({ "role": "image", "id": id, "image": { "blobId": format!("blob-{id}"),
        "name": format!("{id}.png"), "mimeType": "image/png", "size": 3 } })
}

pub(crate) fn sent(name: &str) -> Value {
    json!({ "blobId": format!("blob-{name}"), "name": name, "mimeType": "image/png",
        "kind": "image", "size": 2 })
}

pub(crate) fn text(id: &str) -> Value {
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
