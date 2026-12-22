use super::*;
use crate::core::fixtures::{PROJECT, client, value};
use crate::store::SaveEvent;
use minicode_kernel::SessionId;
use minicode_platform::store::ModuleSchema;
use minicode_protocol::sessions::{
    AttrValue, HostSession, SessionAttention, SessionAttentionKind, UsageLimit,
};
use minicode_transcript::apply::ChangedBlocks;
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn store(path: &std::path::Path) -> Store {
    Store::open(
        path,
        &[
            ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "sessions",
                schema: crate::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap()
}

async fn fixture() -> (tempfile::TempDir, SessionsListHandler) {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir.path().join("host.db"));
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (id, cwd, name) VALUES (?1, '/repo', 'repo')",
                [PROJECT],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    (
        dir,
        SessionsListHandler {
            store,
            events: SessionEvents::new(),
            agents: None,
        },
    )
}

async fn save(handler: &SessionsListHandler, value: HostSession) {
    SessionStore::write(&handler.store, move |tx| {
        SessionStore::save(
            tx,
            &value,
            None,
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
    })
    .await
    .unwrap();
}

async fn open(
    handler: &SessionsListHandler,
    accept: Option<bool>,
    cursor: Option<String>,
) -> (TopicItem, Box<dyn TopicStream>) {
    let mut params = json!({"projectId": PROJECT});
    if let Some(accept) = accept {
        params["acceptUnchanged"] = json!(accept);
    }
    open_params(handler, params, cursor).await
}

async fn open_params(
    handler: &SessionsListHandler,
    params: Value,
    cursor: Option<String>,
) -> (TopicItem, Box<dyn TopicStream>) {
    handler
        .open(
            CallContext {
                client: client("list"),
                connection: 1,
                env: None,
                grant: None,
                command_id: None,
                cancel: CancellationToken::new(),
            },
            params,
            cursor,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn sessions_list_reopen_requires_opt_in_and_matching_contents() {
    let (_dir, handler) = fixture().await;
    for populated in [false, true] {
        if populated {
            save(&handler, value("one", vec![])).await;
        }
        let (first, _) = open(&handler, Some(true), None).await;
        assert!(first.data.to_value().is_array());
        assert_eq!(
            first.cursor,
            if populated {
                "HRfyTINCifJqs7h2Xtx5eB"
            } else {
                "XO1xGCyyYoZ8flLFO_FXSb"
            }
        );
        let (resumed, _) = open(&handler, Some(true), Some(first.cursor.clone())).await;
        assert_eq!(resumed.data, json!({"kind": "unchanged"}));
        assert_eq!(resumed.cursor, first.cursor);
        for accept in [None, Some(false)] {
            let (legacy, _) = open(&handler, accept, Some(first.cursor.clone())).await;
            assert_eq!(legacy.data, first.data);
            assert_eq!(legacy.cursor, first.cursor);
        }
        let (stale, _) = open(&handler, Some(true), Some("stale".to_owned())).await;
        assert_eq!(stale.data, first.data);
    }
}

#[tokio::test]
async fn sessions_list_upsert_and_remove_invalidate_the_cursor() {
    let (_dir, handler) = fixture().await;
    save(&handler, value("one", vec![])).await;
    let (first, _) = open(&handler, Some(true), None).await;
    let mut updated = value("one", vec![]);
    updated.seen_at = Some(123);
    save(&handler, updated).await;
    let (changed, _) = open(&handler, Some(true), Some(first.cursor)).await;
    assert_eq!(changed.data.to_value()[0]["seenAt"], 123);
    handler
        .store
        .write(|tx| {
            tx.execute("DELETE FROM sessions WHERE id = 'one'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let (removed, _) = open(&handler, Some(true), Some(changed.cursor)).await;
    assert_eq!(removed.data, json!([]));
}

async fn batch(all: bool) {
    let (_dir, handler) = fixture().await;
    for id in ["one", "two", "three"] {
        save(&handler, value(id, vec![])).await;
    }
    let (_, mut stream) = open(&handler, if all { None } else { Some(true) }, None).await;
    for (id, updated_at) in [("one", 300), ("two", 200)] {
        let mut updated = value(id, vec![]);
        updated.updated_at = updated_at;
        updated.session.title = format!("updated {id}");
        save(&handler, updated).await;
    }
    handler
        .store
        .write(|tx| {
            tx.execute("DELETE FROM sessions WHERE id = 'three'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    if all {
        handler.events.publish(SessionEvent::ListChanged {
            project_id: PROJECT.to_owned(),
            session: None,
        });
    } else {
        for id in ["one", "two", "three"] {
            handler.events.publish(SessionEvent::ListChanged {
                project_id: PROJECT.to_owned(),
                session: Some(SessionId(id.to_owned())),
            });
        }
    }
    let (current, _) = open(&handler, Some(true), None).await;
    let mut previous = None;
    for index in 0..3 {
        let Some(TopicStep::Event(item)) = stream.next().await else {
            panic!("expected a list event");
        };
        assert_ne!(previous.as_ref(), Some(&item.cursor));
        let (resumed, _) = open(&handler, Some(true), Some(item.cursor.clone())).await;
        if index < 2 {
            assert_ne!(
                item.cursor, current.cursor,
                "a partial batch must not name the final list"
            );
            assert_eq!(resumed.data, current.data);
        } else {
            assert_eq!(item.cursor, current.cursor);
            assert_eq!(resumed.data, json!({"kind": "unchanged"}));
        }
        previous = Some(item.cursor);
    }
}

#[tokio::test]
async fn sessions_list_all_batch_cursors_name_each_event() {
    batch(true).await;
}

#[tokio::test]
async fn sessions_list_targeted_batch_cursors_name_each_event() {
    batch(false).await;
}

#[tokio::test]
async fn sessions_list_cursor_survives_a_fresh_store_and_event_bus() {
    let (dir, handler) = fixture().await;
    save(&handler, value("one", vec![])).await;
    let (first, stream) = open(&handler, Some(true), None).await;
    drop(stream);
    drop(handler);
    let fresh = SessionsListHandler {
        store: store(&dir.path().join("host.db")),
        events: SessionEvents::new(),
        agents: None,
    };
    let (resumed, _) = open(&fresh, Some(true), Some(first.cursor.clone())).await;
    assert_eq!(resumed.data, json!({"kind": "unchanged"}));
    assert_eq!(resumed.cursor, first.cursor);
}

async fn reopen_known(
    handler: &SessionsListHandler,
    known: &[(&str, u64)],
    filter: Value,
) -> Value {
    let known: Vec<Value> = known
        .iter()
        .map(|(id, revision)| json!({"id": id, "revision": revision}))
        .collect();
    let params = json!({"projectId": PROJECT, "known": known, "filter": filter});
    open_params(handler, params, None).await.0.data.to_value()
}

#[tokio::test]
async fn sessions_list_known_resends_only_the_saved_row_and_reports_the_deleted_one() {
    let (_dir, handler) = fixture().await;
    let ids: Vec<String> = (0..500).map(|n| format!("s{n:03}")).collect();
    let rows: Vec<HostSession> = ids.iter().map(|id| value(id, vec![])).collect();
    SessionStore::write(&handler.store, move |tx| {
        for row in &rows {
            let changed = ChangedBlocks::default();
            SessionStore::save(tx, row, None, &changed, &SaveEvent::Changed, None)?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let held: Vec<(&str, u64)> = ids.iter().map(|id| (id.as_str(), 1)).collect();
    let mut saved = value("s123", vec![]);
    saved.revision = 2;
    saved.session.title = "saved again".to_owned();
    save(&handler, saved).await;
    handler
        .store
        .write(|tx| {
            tx.execute("DELETE FROM sessions WHERE id = 's456'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let resumed = reopen_known(&handler, &held, Value::Null).await;
    assert_eq!(resumed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(resumed["sessions"][0]["title"], "saved again");
    assert_eq!(resumed["removed"], json!(["s456"]));
}

#[tokio::test]
async fn sessions_list_known_sends_unheld_rows_in_list_order_and_overrides_a_matching_cursor() {
    let (_dir, handler) = fixture().await;
    for (id, updated_at) in [("old", 100), ("new", 300), ("mid", 200)] {
        let mut row = value(id, vec![]);
        row.updated_at = updated_at;
        save(&handler, row).await;
    }
    let (first, _) = open(&handler, Some(true), None).await;
    let resumed = reopen_known(&handler, &[("mid", 1)], Value::Null).await;
    let sent = resumed["sessions"].as_array().unwrap();
    assert_eq!(
        [&sent[0]["id"], &sent[1]["id"]],
        [&json!("new"), &json!("old")]
    );
    assert_eq!(sent.len(), 2);
    let known = json!({"projectId": PROJECT, "acceptUnchanged": true, "known": []});
    let (item, _) = open_params(&handler, known, Some(first.cursor.clone())).await;
    assert_eq!(item.data.to_value()["kind"], "changed");
    assert_eq!(item.cursor, first.cursor);
}

#[tokio::test]
async fn sessions_list_known_reports_a_row_that_left_the_filter_or_the_app_as_removed() {
    let (_dir, handler) = fixture().await;
    let filter = json!({"namespace": "t", "key": "k", "value": true});
    let mut tagged = value("tagged", vec![]);
    tagged.attributes.insert(
        "t".to_owned(),
        [("k".to_owned(), AttrValue::Bool(true))].into(),
    );
    save(&handler, tagged).await;
    let mut other_app = value("other-app", vec![]);
    other_app.app = minicode_protocol::minibot::MINIBOT_APP;
    save(&handler, other_app).await;
    assert_eq!(
        reopen_known(&handler, &[("tagged", 1)], filter.clone()).await,
        json!({"kind": "unchanged"})
    );
    let mut untagged = value("tagged", vec![]);
    untagged.revision = 2;
    save(&handler, untagged).await;
    let resumed = reopen_known(&handler, &[("tagged", 1)], filter).await;
    assert_eq!(resumed["sessions"], json!([]));
    assert_eq!(resumed["removed"], json!(["tagged"]));
    let resumed = reopen_known(&handler, &[("tagged", 2), ("other-app", 1)], Value::Null).await;
    assert_eq!(resumed["removed"], json!(["other-app"]));
}

#[tokio::test]
async fn sessions_list_known_handles_scheduled_resume_set_unchanged_and_cleared_without_rev_bump() {
    const RESETS_AT: i64 = 1_800_000_600_000;
    let (_dir, handler) = fixture().await;
    save(&handler, value("one", vec![])).await;
    let (initial, _) = open(&handler, Some(true), None).await;
    let known = json!({
        "projectId": PROJECT,
        "acceptUnchanged": true,
        "known": [{"id": "one", "revision": 1}],
    });

    let mut armed = value("one", vec![]);
    armed.session.usage_limit = Some(UsageLimit {
        resets_at: Some(RESETS_AT),
        resume_at_reset: true,
        ..UsageLimit::default()
    });
    save(&handler, armed).await;

    let (gained, _) = open_params(&handler, known.clone(), Some(initial.cursor.clone())).await;
    assert_eq!(gained.data.to_value()["kind"], "changed");
    assert_eq!(
        gained.data.to_value()["sessions"][0]["scheduledResumeAt"],
        RESETS_AT
    );

    let (still_armed, _) = open_params(&handler, known.clone(), Some(gained.cursor.clone())).await;
    assert_eq!(still_armed.data, json!({"kind": "unchanged"}));
    assert_eq!(still_armed.cursor, gained.cursor);

    save(&handler, value("one", vec![])).await;
    let (cleared, _) = open_params(&handler, known, Some(gained.cursor)).await;
    assert!(cleared.data.to_value().is_array());
    assert_eq!(cleared.data.to_value()[0]["id"], "one");
    assert!(
        cleared.data.to_value()[0]
            .get("scheduledResumeAt")
            .is_none()
    );
}

#[tokio::test]
async fn sessions_list_resume_from_known_handles_open_ask_transitions_without_revision_bump() {
    let (_dir, handler) = fixture().await;
    save(&handler, value("one", vec![])).await;
    let base = SessionStore::read(&handler.store, |conn| SessionStore::summary(conn, "one"))
        .await
        .unwrap()
        .unwrap();
    let scope = list_scope(AppId::MINICODE, None);
    let known = vec![KnownSession {
        id: "one".to_owned(),
        revision: base.revision,
    }];

    let plain = vec![Listed::new(base.clone())];
    let plain_digest = list_digest(&scope, &plain);

    let mut asked_summary = base;
    asked_summary.open_ask = Some(SessionAttention {
        kind: SessionAttentionKind::Question,
        title: "Need answer".to_owned(),
    });
    let asked = vec![Listed::new(asked_summary)];
    let asked_digest = list_digest(&scope, &asked);
    assert_ne!(plain_digest, asked_digest);

    assert!(matches!(
        resume_from_known(&asked, &known, Some(&asked_digest), &asked_digest),
        KnownResume::Resume(SessionsListResume::Unchanged)
    ));

    match resume_from_known(&asked, &known, Some(&plain_digest), &asked_digest) {
        KnownResume::Resume(SessionsListResume::Changed { sessions, removed }) => {
            assert!(removed.is_empty());
            assert_eq!(sessions.len(), 1);
            assert_eq!(
                sessions[0].open_ask.as_ref().map(|ask| ask.title.as_str()),
                Some("Need answer")
            );
        }
        other => panic!("expected open_ask update to be emitted, got {other:?}"),
    }

    assert!(matches!(
        resume_from_known(&plain, &known, Some(&asked_digest), &plain_digest),
        KnownResume::Full
    ));
}
