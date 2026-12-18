use super::*;

#[tokio::test]
async fn the_list_upserts_and_removes_and_a_deleted_session_ends() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let project_id = host.fixture.project.id.clone();
    let mut list = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                project_id: project_id.clone(),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::List(data),
        ..
    } = step(&mut list).await
    else {
        panic!("the list opens with a snapshot");
    };
    assert!(data.is_empty());

    let blank = host.fixture.session("blank", vec![]);
    host.publish(&blank, None, fields()).await;
    let Step::Event {
        data: SessionsListEvent::Upsert { session },
        ..
    } = step(&mut list).await
    else {
        panic!("expected an upsert");
    };
    assert_eq!(session.id, "blank");

    let mut sub = client
        .subscribe::<SessionTopic>(subscribe_params("blank"), None)
        .await
        .unwrap();
    sync_step(&mut sub).await;
    host.fixture
        .sql("DELETE FROM sessions WHERE id = 'blank'")
        .await;
    host.module.publish_saved(&next(&blank, |_| {}));
    let Step::Event {
        data: SessionsListEvent::Remove { session_id },
        ..
    } = step(&mut list).await
    else {
        panic!("expected a remove");
    };
    assert_eq!(session_id, "blank");
    let Step::End { reason, .. } = step(&mut sub).await else {
        panic!("expected the deleted session's subscription to end");
    };
    assert_eq!(reason, EndReason::NotFound);

    let inbox = host.fixture.session("inbox", vec![user("u", "triage")]);
    host.fixture
        .save(&inbox, None, fields(), SaveEvent::Changed)
        .await;
    host.fixture
        .sql("UPDATE sessions SET inbox_ask = 1 WHERE id = 'inbox'")
        .await;
    let fresh = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                project_id,
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    let mut fresh = fresh;
    let Step::Snapshot {
        data: SessionsListSnapshot::List(data),
        ..
    } = step(&mut fresh).await
    else {
        panic!("the list opens with a snapshot");
    };
    assert!(data.is_empty(), "{data:?}");
    check.assert_clean();
}

#[tokio::test]
async fn sessions_list_resumes_across_daemon_restart_and_keeps_streaming() {
    use minicode_protocol::sessions::{
        SessionMarkSeenParams, SessionsListResume, SessionsMarkSeen,
    };

    let mut flow = crate::flow::Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session_id = crate::flow::create(&client, "create-list-session", &project).await;
    let params = SessionsListParams {
        project_id: project.id.clone(),
        accept_unchanged: Some(true),
        ..Default::default()
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(params.clone())
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::List(rows),
        cursor,
    } = list.next().await
    else {
        panic!("a new subscription needs the list");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, session_id);
    let boot = client.welcome().boot_id.clone();
    drop((list, client));
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    assert_ne!(client.welcome().boot_id, boot);
    let mut resumed = client
        .subscribe_from::<SessionsListTopic>(params.clone(), Some(cursor.clone()))
        .await
        .unwrap();
    assert!(matches!(resumed.next().await,
        Step::Snapshot { data: SessionsListSnapshot::Resume(SessionsListResume::Unchanged), cursor: current } if current == cursor
    ));
    let mut legacy = client
        .subscribe_from::<SessionsListTopic>(
            SessionsListParams {
                accept_unchanged: None,
                filter: None,
                ..params.clone()
            },
            Some(cursor),
        )
        .await
        .unwrap();
    assert!(matches!(legacy.next().await,
        Step::Snapshot { data: SessionsListSnapshot::List(current), .. } if current == rows
    ));
    let marked = client
        .call::<SessionsMarkSeen>(SessionMarkSeenParams {
            app: None,
            project_id: project.id,
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    let Step::Event {
        data: SessionsListEvent::Upsert { session },
        cursor,
    } = resumed.next().await
    else {
        panic!("an unchanged snapshot must keep following changes");
    };
    assert_eq!(session.id, session_id);
    assert_eq!(session.seen_at, Some(marked.seen_at));
    let mut latest = client
        .subscribe_from::<SessionsListTopic>(params, Some(cursor))
        .await
        .unwrap();
    assert!(matches!(
        latest.next().await,
        Step::Snapshot {
            data: SessionsListSnapshot::Resume(SessionsListResume::Unchanged),
            ..
        }
    ));
}

#[tokio::test]
async fn unknown_targets_end_not_found() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let mut list = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                project_id: "nowhere".to_owned(),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    let mut session = client
        .subscribe::<SessionTopic>(subscribe_params("nobody"), None)
        .await
        .unwrap();
    for reason in [
        match step(&mut list).await {
            Step::End { reason, .. } => reason,
            _ => panic!("an unknown project's list opened"),
        },
        match step(&mut session).await {
            Step::End { reason, .. } => reason,
            _ => panic!("an unknown session opened"),
        },
    ] {
        assert_eq!(reason, EndReason::NotFound);
    }
    check.assert_clean();
}
