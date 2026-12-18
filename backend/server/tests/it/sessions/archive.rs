use super::{Host, fields, user};
use crate::client::SchemaCheck;
use minicode_protocol::history::{SessionsArchive, SessionsArchiveParams};
use minicode_sessions::store::SaveEvent;

#[tokio::test]
async fn archive_refuses_oversized_pages() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("archive-limit", &check).await;
    let result = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 0,
            limit: 501,
            app: None,
        })
        .await;
    let error = crate::support::server_error(result);
    assert_eq!(error.code, minicode_kernel::error::ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("archive_sessions=500, asked for 501")
    );
    let page = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 0,
            limit: 500,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(page.total, 0);
    check.assert_clean();
}

#[tokio::test]
async fn archive_ignores_unrelated_malformed_bodies() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("archive-malformed", &check).await;
    let mut archived = host
        .fixture
        .session("valid-archive", vec![user("u", "saved")]);
    archived.archived = true;
    host.fixture
        .save(&archived, None, fields(), SaveEvent::Changed)
        .await;
    let value = host.fixture.session("malformed", vec![]);
    host.fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
    host.fixture
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE sessions SET body = 'broken' WHERE id = 'malformed'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let page = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 0,
            limit: 25,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.sessions[0].id, "valid-archive");
    check.assert_clean();
}

#[tokio::test]
async fn bridge_archive_accepts_an_explicit_app() {
    let host = Host::start().await;
    let client = minicode_client::Client::connect(
        minicode_client::Endpoint::Socket(host.socket.clone()),
        minicode_client::ClientOptions {
            id: "archive-bridge".to_owned(),
            kind: minicode_protocol::ClientKind::Bridge,
            name: "archive bridge".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap();
    let params =
        serde_json::from_value(serde_json::json!({ "app": "minicode", "offset": 0, "limit": 25 }))
            .unwrap();
    let page = client.call::<SessionsArchive>(params).await.unwrap();
    assert_eq!(page.total, 0);
}

#[tokio::test]
async fn archive_pages_are_bounded_counted_and_keep_archived_children_under_their_parent() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("archive-pages", &check).await;
    let fixture = &host.fixture;
    for index in 0..52 {
        let mut value = fixture.session(&format!("archived-{index:02}"), vec![user("u", "saved")]);
        value.archived = true;
        value.updated_at = index;
        fixture
            .save(&value, None, fields(), SaveEvent::Changed)
            .await;
    }
    let mut child = fixture.session("child", vec![user("u", "child message")]);
    child.archived = true;
    child.session.parent_session_id = Some("archived-51".to_owned());
    fixture
        .save(&child, None, fields(), SaveEvent::Changed)
        .await;
    let first = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 0,
            limit: 25,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(first.total, 52);
    assert_eq!(first.sessions.len(), 25);
    assert_eq!(first.sessions[0].id, "archived-51");
    assert_eq!(first.sessions[24].id, "archived-27");
    let second = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 25,
            limit: 25,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(second.total, 52);
    assert_eq!(second.sessions.len(), 25);
    assert_eq!(second.sessions[0].id, "archived-26");
    let last = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 50,
            limit: 25,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(last.sessions.len(), 2);
    assert_eq!(last.sessions[1].id, "archived-00");
    let again = client
        .call::<SessionsArchive>(SessionsArchiveParams {
            offset: 0,
            limit: 25,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(again.sessions, first.sessions);
    check.assert_clean();
}
