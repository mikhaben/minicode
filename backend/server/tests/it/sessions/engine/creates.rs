use super::*;

async fn submitted(harness: &ScriptedHarness, count: usize) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while submits(&harness.calls()).len() < count {
        assert!(tokio::time::Instant::now() < deadline, "no submit");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn lost_create_and_send_receipts_replay_without_a_second_effect() {
    let host = Host::with(ScriptedHarness::new(vec![submit()])).await;
    let check = SchemaCheck::default();
    let params = create_params(&host.fixture, Some(message("First message")));
    let first = host.client("client-a", &check).await;
    let receipt = first
        .command::<SessionsCreate>(CommandId("create-and-send".to_owned()), params.clone())
        .await
        .unwrap();
    submitted(&host.harness, 1).await;
    drop(first);

    let second = host.client("client-b", &check).await;
    let replayed = second
        .command::<SessionsCreate>(CommandId("create-and-send".to_owned()), params.clone())
        .await
        .unwrap();
    assert_eq!(replayed, receipt);
    let sessions = host.fixture.rows("SELECT id FROM sessions").await;
    assert_eq!(sessions, vec![vec![Some(receipt.session_id.clone())]]);
    let value = host.fixture.find(&receipt.session_id).await.unwrap();
    assert_eq!(user_ids(&value), ["create-and-send"]);
    assert_eq!(submits(&host.harness.calls()).len(), 1);

    let changed = create_params(&host.fixture, Some(message("Different")));
    let refused = second
        .command::<SessionsCreate>(CommandId("create-and-send".to_owned()), changed)
        .await
        .unwrap_err();
    let minicode_client::CallError::Server(error) = refused else {
        panic!("expected the server's refusal, got {refused:?}");
    };
    assert_eq!(error.code, ErrorCode::Conflict);
    check.assert_clean();
}

#[tokio::test]
async fn a_create_whose_first_turn_is_refused_leaves_nothing() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let mut events = host.events();
    let upload = minicode_protocol::sessions::Attachment {
        blob_id: Some("00000000-0000-4000-8000-000000000000".to_owned()),
        path: None,
        name: "missing".to_owned(),
        mime_type: "text/plain".to_owned(),
        kind: minicode_protocol::sessions::AttachmentKind::File,
        size: 1,
        origin: None,
    };
    let mut bad = message("bad");
    bad.attachments = vec![upload];
    let refused = client
        .command::<SessionsCreate>(
            CommandId("bad".to_owned()),
            create_params(&host.fixture, Some(bad)),
        )
        .await
        .unwrap_err();
    let minicode_client::CallError::Server(error) = refused else {
        panic!("expected the server's refusal, got {refused:?}");
    };
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(
        host.fixture
            .rows("SELECT id FROM sessions")
            .await
            .is_empty()
    );
    assert!(
        host.fixture
            .rows("SELECT command_id FROM receipts")
            .await
            .is_empty()
    );

    let good = client
        .command::<SessionsCreate>(
            CommandId("good".to_owned()),
            create_params(&host.fixture, None),
        )
        .await
        .unwrap();
    loop {
        if let SessionEvent::Changed { session_id, .. } = events.recv().await.unwrap() {
            assert_eq!(
                session_id.0, good.session_id,
                "the refused create was published"
            );
            break;
        }
    }
    check.assert_clean();
}
