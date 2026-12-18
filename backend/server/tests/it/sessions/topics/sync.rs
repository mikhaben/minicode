use super::*;

#[tokio::test]
async fn two_clients_and_a_resumed_client_converge() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let first = host.fixture.session(
        "s1",
        vec![
            assistant("text", "Hello"),
            tool("tool", "before"),
            assistant("removed", "temporary"),
        ],
    );
    host.publish(&first, None, fields()).await;

    let a = host.client("a", &check).await;
    let b = host.client("b", &check).await;
    let mut sub_a = a
        .subscribe::<SessionTopic>(subscribe_params("s1"), None)
        .await
        .unwrap();
    let mut sub_b = b
        .subscribe::<SessionTopic>(subscribe_params("s1"), None)
        .await
        .unwrap();
    let (sync, _) = sync_step(&mut sub_a).await;
    let mut seen_a = apply(None, sync);
    let (sync, cursor_b) = sync_step(&mut sub_b).await;
    let seen_b = apply(None, sync);
    assert_eq!(seen_a, seen_b);
    assert_eq!(seen_a, first);
    drop(sub_b);
    drop(b);

    let renamed = next(&first, |value| {
        value.session.title = "Renamed".to_owned();
        value.archived = true;
    });
    host.publish(&renamed, Some(&first), fields()).await;
    let reordered = next(&renamed, |value| {
        value.session.blocks = vec![
            Arc::new(tool("tool", "after")),
            Arc::new(assistant("text", "Hello world")),
        ];
    });
    host.publish(&reordered, Some(&renamed), changed(&["tool", "text"]))
        .await;
    while seen_a.revision < reordered.revision {
        let (sync, _) = sync_step(&mut sub_a).await;
        seen_a = apply(Some(&seen_a), sync);
    }
    assert_eq!(seen_a, reordered);

    let resumed = host.client("resumed", &check).await;
    let mut sub_resumed = resumed
        .subscribe::<SessionTopic>(subscribe_params("s1"), Some(cursor_b))
        .await
        .unwrap();
    let (sync, _) = sync_step(&mut sub_resumed).await;
    assert!(
        matches!(sync, SessionSync::Delta { base: 1, .. }),
        "{sync:?}"
    );
    let recovered = apply(Some(&seen_b), sync);
    assert_eq!(recovered, seen_a);
    assert_eq!(recovered.session.title, "Renamed");
    assert!(recovered.archived);
    let ids: Vec<&str> = recovered
        .session
        .blocks
        .iter()
        .map(|block| block.id())
        .collect();
    assert_eq!(ids, ["tool", "text"]);
    check.assert_clean();
}

#[tokio::test]
async fn expired_cursors_reset_with_a_snapshot_while_coalesced_updates_are_cumulative() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let first = host.fixture.session("s1", vec![user("u", "hi")]);
    host.publish(&first, None, fields()).await;
    let client = host.client("a", &check).await;
    let mut sub = client
        .subscribe::<SessionTopic>(subscribe_params("s1"), None)
        .await
        .unwrap();
    let (sync, old_cursor) = sync_step(&mut sub).await;
    let seen = apply(None, sync);

    let titled = next(&first, |value| value.session.title = "Changed".to_owned());
    let archived = next(&titled, |value| value.archived = true);
    let (both, previous) = ((titled.clone(), archived.clone()), first.clone());
    SessionStore::write(&host.fixture.store, move |tx| {
        SessionStore::save(
            tx,
            &both.0,
            Some(&previous),
            &fields(),
            &SaveEvent::Changed,
            None,
        )?;
        SessionStore::save(
            tx,
            &both.1,
            Some(&both.0),
            &fields(),
            &SaveEvent::Changed,
            None,
        )
    })
    .await
    .unwrap();
    host.module.publish_saved(&titled);
    host.module.publish_saved(&archived);

    let (sync, _) = sync_step(&mut sub).await;
    assert!(
        matches!(sync, SessionSync::Delta { base: 1, .. }),
        "{sync:?}"
    );
    let seen = apply(Some(&seen), sync);
    assert_eq!(seen, archived);

    let later = next(&archived, |value| value.session.title = "Later".to_owned());
    host.publish(&later, Some(&archived), fields()).await;
    let (sync, _) = sync_step(&mut sub).await;
    assert!(
        matches!(sync, SessionSync::Delta { base: 3, .. }),
        "the coalesced revisions came one by one: {sync:?}"
    );

    let far = next(&later, |value| {
        value
            .session
            .blocks
            .push(Arc::new(assistant("big", &"x".repeat(4 * 1024 * 1024))));
    });
    host.publish(&far, Some(&later), changed(&["big"])).await;
    let other = host.client("b", &check).await;
    let mut resumed = other
        .subscribe::<SessionTopic>(subscribe_params("s1"), Some(old_cursor))
        .await
        .unwrap();
    assert!(matches!(
        sync_step(&mut resumed).await.0,
        SessionSync::Snapshot { .. }
    ));
    check.assert_clean();
}
