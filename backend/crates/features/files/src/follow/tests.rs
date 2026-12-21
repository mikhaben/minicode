use rusqlite::params;
use serde_json::Value;
use tokio::sync::broadcast;

use minicode_kernel::SessionId;
use minicode_platform::store::ModuleSchema;
use minicode_protocol::AppId;

use super::*;
use crate::tests::{block, conn, image, sent, sessions, text};

fn rewrite(conn: &Connection, block_id: &str, revision: i64, body: Value) {
    conn.execute(
        "UPDATE session_blocks SET revision = ?2, body = ?3 \
         WHERE session_id = 'root' AND block_id = ?1",
        params![block_id, revision, body.to_string()],
    )
    .unwrap();
}

fn seen(observed: Observed) -> (Files, bool) {
    match observed {
        Observed::Seen { files, changed } => (files, changed),
        Observed::Gone => panic!("the session is gone"),
    }
}

#[test]
fn only_a_save_that_changes_a_sessions_files_changes_them() {
    let conn = conn();
    let asked = json!({ "role": "user", "id": "asked", "text": "Look", "startedAt": 1,
        "attachments": [sent("a.png")] });
    block(&conn, "root", 0, 1, asked.clone());
    let (files, changed) = seen(observe(&conn, "root", 1, None).unwrap());
    assert!(changed, "the first sight of a save that wrote a file");
    assert_eq!(files.0.len(), 1);

    let mut metered = asked.clone();
    metered["turnMetrics"] = json!({ "inputTokens": 12 });
    rewrite(&conn, "asked", 2, metered);
    let (files, changed) = seen(observe(&conn, "root", 2, Some(files)).unwrap());
    assert!(!changed, "a rewrite that keeps its files");
    let (files, changed) = seen(observe(&conn, "root", 2, Some(files)).unwrap());
    assert!(!changed, "the same revision announced again");

    block(&conn, "root", 1, 3, text("reply"));
    block(
        &conn,
        "root",
        2,
        3,
        json!({ "role": "user", "id": "later", "text": "Later", "draft": true,
            "attachments": [sent("unsent.png")] }),
    );
    let (files, changed) = seen(observe(&conn, "root", 3, Some(files)).unwrap());
    assert!(!changed, "a text block and a draft");

    block(&conn, "root", 3, 4, image("drawn"));
    let (files, changed) = seen(observe(&conn, "root", 4, Some(files)).unwrap());
    assert!(changed, "a new image");
    assert_eq!(files.0.len(), 2);

    let mut swapped = asked.clone();
    swapped["attachments"] = json!([sent("b.png")]);
    rewrite(&conn, "asked", 5, swapped);
    let (files, changed) = seen(observe(&conn, "root", 5, Some(files)).unwrap());
    assert!(changed, "a message whose file changed");

    conn.execute("DELETE FROM session_blocks WHERE block_id = 'drawn'", [])
        .unwrap();
    let (files, changed) = seen(observe(&conn, "root", 6, Some(files)).unwrap());
    assert!(changed, "a removed image");
    assert_eq!(files.0.len(), 1);

    let mut emptied = asked;
    emptied["attachments"] = json!([]);
    rewrite(&conn, "asked", 7, emptied);
    let (files, changed) = seen(observe(&conn, "root", 7, Some(files)).unwrap());
    assert!(changed, "a message that lost its files");
    assert!(files.0.is_empty());

    conn.execute("DELETE FROM sessions WHERE id = 'root'", [])
        .unwrap();
    assert_eq!(
        observe(&conn, "root", 8, Some(files)).unwrap(),
        Observed::Gone
    );
}

#[test]
fn followed_sessions_stay_within_their_byte_budget_dropping_the_oldest() {
    let files = |block_id: &str| Files(HashMap::from([(block_id.repeat(30), 0)]));
    let entry = 10 + 30 + size_of::<u64>();
    let mut followed = Followed::new(2 * entry);
    followed.put("a".repeat(10), files("x"));
    followed.put("b".repeat(10), files("y"));
    assert_eq!(followed.bytes, 2 * entry);
    followed.put("a".repeat(10), files("x"));
    followed.put("c".repeat(10), files("z"));
    assert_eq!(followed.bytes, 2 * entry);
    assert!(followed.get(&"b".repeat(10)).is_none(), "the oldest went");
    assert!(followed.get(&"a".repeat(10)).is_some());
    assert!(followed.get(&"c".repeat(10)).is_some());
    followed.put("d".repeat(10), Files(HashMap::from([("w".repeat(200), 0)])));
    assert_eq!(
        followed.bytes, 0,
        "older sessions go first, then one over the budget alone"
    );
    assert!(followed.get(&"d".repeat(10)).is_none());
    assert!(followed.get(&"a".repeat(10)).is_none());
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
async fn saving_an_image_advances_the_revision_once() {
    let (_dir, store) = store().await;
    let (bus, events) = broadcast::channel(16);
    bus.send(changed(5)).unwrap();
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
