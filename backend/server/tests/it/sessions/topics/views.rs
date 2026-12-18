use super::*;

fn chat_params(id: &str) -> SessionTopicParams {
    SessionTopicParams {
        app: None,
        session_id: id.to_owned(),
        view: SessionView::Chat,
        window: None,
    }
}

fn chat_view(value: &HostSession) -> HostSession {
    let mut value = value.clone();
    for block in &mut value.session.blocks {
        if let Block::Tool(tool) = &**block {
            let mut tool = tool.clone();
            if tool.approval.is_none() {
                tool.detail = None;
            }
            if let Some(preview) = &mut tool.preview {
                preview.lines = None;
                preview.output = None;
            }
            *block = Arc::new(Block::Tool(tool));
        }
    }
    value
}

fn saved_next(value: &HostSession, edit: impl FnOnce(&mut HostSession)) -> HostSession {
    next(value, |value| {
        value.updated_at += 1;
        edit(value);
    })
}

fn output_grown(value: &HostSession, id: &str, output: &str) -> HostSession {
    saved_next(value, |value| {
        for block in &mut value.session.blocks {
            if block.id() == id {
                *block = Arc::new(shell(id, output, None));
            }
        }
    })
}

#[tokio::test]
async fn the_chat_view_leaves_out_tool_output_and_nothing_else() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let allowed = ToolApproval {
        request_id: RequestId("perm-1".to_owned()),
        decided: Some(ApprovalDecision::Allow),
    };
    let first = host.fixture.session(
        "s1",
        vec![
            user("u", "Run the tests"),
            reasoning("r", "The tests live in crates/"),
            shell("t", "running 3 tests\ntest result: ok", None),
            shell("p", "removed build/", Some(allowed)),
            assistant("a", "All three pass."),
        ],
    );
    host.publish(&first, None, fields()).await;
    let client = host.client("a", &check).await;
    let mut chat = client
        .subscribe::<SessionTopic>(chat_params("s1"), None)
        .await
        .unwrap();
    let mut full = client
        .subscribe::<SessionTopic>(subscribe_params("s1"), None)
        .await
        .unwrap();
    let (SessionSync::Snapshot { value, .. }, _) = sync_step(&mut chat).await else {
        panic!("a chat subscription opens with a snapshot");
    };
    let expected = chat_view(&first);
    assert_eq!(value, expected);
    let Block::Tool(plain) = &*value.session.blocks[2] else {
        panic!("block order changed");
    };
    assert_eq!(
        (plain.detail.as_deref(), plain.preview.as_ref()),
        (
            None,
            Some(&ToolPreview {
                title: Some("cargo test".to_owned()),
                ..ToolPreview::new(PreviewKind::Shell)
            })
        )
    );
    let Block::Tool(approved) = &*value.session.blocks[3] else {
        panic!("block order changed");
    };
    assert_eq!(
        approved.detail.as_deref(),
        Some("$ cargo test\nremoved build/")
    );
    assert_eq!(apply(None, sync_step(&mut full).await.0), first);
    check.assert_clean();
}

#[tokio::test]
async fn a_save_that_changes_only_tool_output_reaches_only_the_full_view() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let first = host.fixture.session(
        "s1",
        vec![user("u", "Run the tests"), shell("t", "1", None)],
    );
    host.publish(&first, None, fields()).await;
    let client = host.client("a", &check).await;
    let mut chat = client
        .subscribe::<SessionTopic>(chat_params("s1"), None)
        .await
        .unwrap();
    let mut full = client
        .subscribe::<SessionTopic>(subscribe_params("s1"), None)
        .await
        .unwrap();
    let seen_chat = apply(None, sync_step(&mut chat).await.0);
    let mut seen_full = apply(None, sync_step(&mut full).await.0);

    let grown = output_grown(&first, "t", "1\n2");
    host.publish(&grown, Some(&first), changed(&["t"])).await;
    let (sync, _) = sync_step(&mut full).await;
    let SessionSync::Delta {
        base: 1, blocks, ..
    } = &sync
    else {
        panic!("the full view gets the output as a delta: {sync:?}");
    };
    assert_eq!(blocks.len(), 1);
    seen_full = apply(Some(&seen_full), sync);
    assert_eq!(seen_full, grown);

    let replied = saved_next(&grown, |value| {
        value
            .session
            .blocks
            .push(Arc::new(assistant("a", "All pass.")))
    });
    host.publish(&replied, Some(&grown), changed(&["a"])).await;
    let (sync, cursor) = sync_step(&mut chat).await;
    let SessionSync::Delta {
        base: 1,
        blocks,
        value,
        ..
    } = &sync
    else {
        panic!("the chat view's next item is a delta from its own cursor: {sync:?}");
    };
    assert_eq!(value.revision, 3);
    let ids: Vec<&str> = blocks.iter().map(|block| block.id()).collect();
    assert_eq!(ids, ["a"], "the subscriber has the tool call's chat form");
    assert_eq!(apply(Some(&seen_chat), sync), chat_view(&replied));
    let (sync, full_cursor) = sync_step(&mut full).await;
    assert!(
        matches!(sync, SessionSync::Delta { base: 2, .. }),
        "{sync:?}"
    );
    assert_eq!(apply(Some(&seen_full), sync), replied);
    assert_eq!(cursor, full_cursor);
    check.assert_clean();
}

#[tokio::test]
async fn a_cursor_resumes_either_view() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let first = host.fixture.session(
        "s1",
        vec![user("u", "Run the tests"), shell("t", "1", None)],
    );
    host.publish(&first, None, fields()).await;
    let client = host.client("a", &check).await;
    let mut chat = client
        .subscribe::<SessionTopic>(chat_params("s1"), None)
        .await
        .unwrap();
    let (sync, chat_cursor) = sync_step(&mut chat).await;
    let seen_chat = apply(None, sync);
    let mut full = client
        .subscribe::<SessionTopic>(subscribe_params("s1"), None)
        .await
        .unwrap();
    let (sync, full_cursor) = sync_step(&mut full).await;
    let seen_full = apply(None, sync);
    assert_eq!(
        chat_cursor, full_cursor,
        "cursors name revisions, whatever the view"
    );
    drop((chat, full));

    let grown = output_grown(&first, "t", "1\n2");
    host.publish(&grown, Some(&first), changed(&["t"])).await;
    let mut chat = client
        .subscribe::<SessionTopic>(chat_params("s1"), Some(chat_cursor.clone()))
        .await
        .unwrap();
    let (sync, current) = sync_step(&mut chat).await;
    assert!(
        matches!(sync, SessionSync::Delta { base: 1, .. }),
        "{sync:?}"
    );
    assert_eq!(apply(Some(&seen_chat), sync), chat_view(&grown));
    let mut full = client
        .subscribe::<SessionTopic>(subscribe_params("s1"), Some(chat_cursor))
        .await
        .unwrap();
    let (sync, _) = sync_step(&mut full).await;
    assert!(
        matches!(sync, SessionSync::Delta { base: 1, .. }),
        "{sync:?}"
    );
    assert_eq!(apply(Some(&seen_full), sync), grown);
    let mut again = client
        .subscribe::<SessionTopic>(chat_params("s1"), Some(current))
        .await
        .unwrap();
    assert_eq!(
        sync_step(&mut again).await.0,
        SessionSync::Unchanged { revision: 2 }
    );
    check.assert_clean();
}

fn compaction(id: &str, origin: Option<CompactionOrigin>) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: "/compact".to_owned(),
        compaction: origin.map(|origin| Compaction { origin }),
        ..UserBlock::default()
    })
}

fn origins(value: &HostSession) -> Vec<(String, Option<CompactionOrigin>)> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some((
                user.id.clone(),
                user.compaction.as_ref().map(|compaction| compaction.origin),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_idle_compaction_saved_without_its_origin_reads_as_automatic() {
    const IDLE: &str = "idle-compact:5e1f";
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let first = host.fixture.session(
        "s1",
        vec![
            user("u", "Run the tests"),
            compaction(IDLE, None),
            user("sent", "/compact"),
            compaction("manual", Some(CompactionOrigin::User)),
        ],
    );
    host.publish(&first, None, fields()).await;
    let expected = vec![
        ("u".to_owned(), None),
        (IDLE.to_owned(), Some(CompactionOrigin::Automatic)),
        ("sent".to_owned(), None),
        ("manual".to_owned(), Some(CompactionOrigin::User)),
    ];
    let client = host.client("a", &check).await;
    let mut seen = Vec::new();
    for params in [subscribe_params("s1"), chat_params("s1")] {
        let mut session = client
            .subscribe::<SessionTopic>(params.clone(), None)
            .await
            .unwrap();
        let (sync, cursor) = sync_step(&mut session).await;
        assert!(matches!(sync, SessionSync::Snapshot { .. }), "{sync:?}");
        let value = apply(None, sync);
        assert_eq!(origins(&value), expected, "{:?}", params.view);
        seen.push((params, value, cursor));
    }

    let settled = saved_next(&first, |value| {
        let Block::User(idle) = &*value.session.blocks[1] else {
            panic!("the compaction is a user block");
        };
        let idle = UserBlock {
            duration_ms: Some(65_000),
            ..idle.clone()
        };
        value.session.blocks[1] = Arc::new(Block::User(idle));
    });
    host.publish(&settled, Some(&first), changed(&[IDLE])).await;
    for (params, known, cursor) in seen {
        let mut session = client
            .subscribe::<SessionTopic>(params.clone(), Some(cursor))
            .await
            .unwrap();
        let (sync, _) = sync_step(&mut session).await;
        let SessionSync::Delta { blocks, .. } = &sync else {
            panic!("{sync:?}");
        };
        assert_eq!(
            blocks.iter().map(|block| block.id()).collect::<Vec<_>>(),
            [IDLE]
        );
        assert_eq!(
            origins(&apply(Some(&known), sync)),
            expected,
            "{:?}",
            params.view
        );
    }
    let loaded = host.fixture.find("s1").await.unwrap();
    assert_eq!(origins(&loaded), expected);
    check.assert_clean();
}

fn unversioned_cursor(session_id: &str, revision: u64) -> String {
    URL_SAFE_NO_PAD.encode(format!("[{},{revision}]", Value::from(session_id)))
}

#[tokio::test]
async fn a_cursor_from_before_cursor_versions_gets_a_snapshot() {
    const IDLE: &str = "idle-compact:5e1f";
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let held = host.fixture.session(
        "s1",
        vec![user("u", "Run the tests"), compaction(IDLE, None)],
    );
    host.publish(&held, None, fields()).await;
    let client = host.client("a", &check).await;
    let resume = async |params: &SessionTopicParams, cursor: String| {
        let mut session = client
            .subscribe::<SessionTopic>(params.clone(), Some(cursor))
            .await
            .unwrap();
        sync_step(&mut session).await
    };
    let automatic = |value: &HostSession| {
        origins(value).contains(&(IDLE.to_owned(), Some(CompactionOrigin::Automatic)))
    };
    let mut old = Vec::new();
    let mut current = Vec::new();
    for params in [subscribe_params("s1"), chat_params("s1")] {
        let (sync, cursor) = resume(&params, unversioned_cursor("s1", 1)).await;
        old.push((format!("{:?}, unchanged session", params.view), sync));
        current.push((params, cursor));
    }
    let grown = saved_next(&held, |value| {
        value.session.blocks.push(Arc::new(assistant("a", "Done")));
    });
    host.publish(&grown, Some(&held), changed(&["a"])).await;
    for params in [subscribe_params("s1"), chat_params("s1")] {
        let (sync, _) = resume(&params, unversioned_cursor("s1", 1)).await;
        old.push((format!("{:?}, changed session", params.view), sync));
    }
    let stale: Vec<_> = old
        .into_iter()
        .filter(|(_, sync)| {
            !matches!(sync, SessionSync::Snapshot { .. })
                || !automatic(&apply(Some(&held), sync.clone()))
        })
        .collect();
    assert!(stale.is_empty(), "{stale:#?}");
    for (params, cursor) in current {
        let (sync, cursor) = resume(&params, cursor).await;
        let SessionSync::Delta {
            base: 1, blocks, ..
        } = &sync
        else {
            panic!("{:?}: {sync:?}", params.view);
        };
        assert_eq!(
            blocks.iter().map(|block| block.id()).collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(
            resume(&params, cursor).await.0,
            SessionSync::Unchanged { revision: 2 }
        );
    }
    check.assert_clean();
}

#[tokio::test]
async fn without_a_view_the_topic_is_unchanged_and_the_view_is_advertised() {
    let host = Host::start().await;
    let value = host.fixture.session(
        "s1",
        vec![user("u", "Run the tests"), shell("t", "1\n2", None)],
    );
    host.publish(&value, None, fields()).await;
    assert_eq!(
        serde_json::to_value(subscribe_params("s1")).unwrap(),
        json!({"sessionId": "s1"}),
        "a client that names no view sends what it sent before"
    );
    let socket = tokio::net::UnixStream::connect(&host.socket).await.unwrap();
    let mut raw = Raw::over(Box::new(socket)).await;
    raw.send(&hello("views")).await;
    let minicode_protocol::ServerFrame::Welcome(_) = raw.frame().await else {
        panic!("expected the welcome");
    };
    let whole = serde_json::to_value(SessionSync::Snapshot {
        value,
        window: None,
    })
    .unwrap();
    for (id, params) in [
        (1, json!({"sessionId": "s1"})),
        (2, json!({"sessionId": "s1", "view": "full"})),
    ] {
        raw.send(&sub(id, "session", params, None)).await;
        let (data, _) = append_item(&mut raw).await;
        assert_eq!(data, whole);
    }
    raw.send(&sub(
        3,
        "session",
        json!({"sessionId": "s1", "view": "outline"}),
        None,
    ))
    .await;
    let minicode_protocol::ServerFrame::End { id, reason, .. } = raw.frame().await else {
        panic!("an unknown view must end the subscription");
    };
    assert_eq!((id, reason), (3, EndReason::NotFound));
}
