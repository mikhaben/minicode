use super::*;

#[derive(Default)]
struct MarkingPreparer {
    prepared: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl PromptPreparer for MarkingPreparer {
    async fn prepare(
        &self,
        _session_id: &SessionId,
        text: &str,
        _ctx: &PromptContext,
    ) -> Result<String, BackendError> {
        self.prepared.lock().unwrap().push(text.to_owned());
        Ok(format!("<prepared>{text}"))
    }
}

#[tokio::test]
async fn notices_ride_a_handoff_turn_after_the_handoff_and_go_unprepared() {
    let claude = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let codex = {
        use minicode_harness::api::Harness as _;
        let harness = ScriptedHarness::new(vec![submit(), completed()]);
        let mut descriptor = harness.descriptor().clone();
        descriptor.id = minicode_protocol::HarnessId::new("codex");
        harness.with_descriptor(descriptor)
    };
    let preparer = Arc::new(MarkingPreparer::default());
    let engine = Engine::wired(
        Fixture::with_agents().await,
        claude,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            also: vec![codex.clone()],
            preparer: Some(preparer.clone()),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("create-parent").await;
    engine.send(&parent, "first", "First").await.unwrap();
    engine
        .until(&parent, "the parent's first turn", |value| {
            !value.session.busy && value.status == SessionStatus::Idle
        })
        .await;
    let a = child(&engine, &parent, "create-a").await;
    task(&engine, &parent, &a, "build", "Build it").await;
    engine
        .until(&a, "a's task turn", |value| value.session.busy)
        .await;
    engine
        .command(SessionsCancel::NAME, "stop-a", json!({ "sessionId": a }))
        .await
        .unwrap();
    engine
        .until(&a, "a stopped", |value| !value.session.busy)
        .await;
    let waiting = report_states(&engine, &parent).await;
    assert!(!waiting.is_empty());
    assert!(waiting.iter().all(|(_, state)| state == "pending"));
    engine
        .command(
            "sessions.configure",
            "switch",
            json!({ "sessionId": parent, "harness": "codex", "model": "codex:test",
                "runtimeMode": "supervised" }),
        )
        .await
        .unwrap();
    let note = json!({ "id": "note", "slug": "design", "title": "Design",
        "body": "Saved note body" });
    engine
        .command(
            SessionsSend::NAME,
            "handoff-turn",
            json!({ "sessionId": parent, "text": "Go on",
                "presentation": { "noteCard": note } }),
        )
        .await
        .unwrap();
    engine
        .until(&parent, "the handoff turn ended", |value| {
            !value.session.busy && !submits(&codex.calls()).is_empty()
        })
        .await;
    let calls = codex.calls();
    let sent = submits(&calls);
    assert_eq!(sent.len(), 1);
    let text = &sent[0].text;
    let (handoff, rest) = minicode_transcript::handoff::split_handoff(text)
        .unwrap_or_else(|| panic!("the turn starts with its handoff: {text}"));
    assert!(handoff.contains("[user]\nFirst"), "{handoff}");
    let (context, prepared) = rest
        .split_once("\n\n<prepared>")
        .unwrap_or_else(|| panic!("the prepared prompt follows the context: {rest}"));
    for (delivery, _) in &waiting {
        let attribute = format!("deliveryId=\"{delivery}\"");
        assert_eq!(text.matches(&attribute).count(), 1, "{delivery} in {text}");
        assert!(context.contains(&attribute), "{delivery} in {context}");
    }
    assert!(prepared.contains("Saved note body"), "{prepared}");
    assert!(prepared.contains("Go on"), "{prepared}");
    let sources = preparer.prepared.lock().unwrap().clone();
    let source = sources
        .iter()
        .find(|source| source.contains("Saved note body"))
        .expect("the turn was prepared");
    assert!(
        !source.contains("deliveryId="),
        "a notice was prepared: {source}"
    );
    assert!(
        !source.contains("kind=\"handoff\""),
        "the handoff was prepared: {source}"
    );
    let states = report_states(&engine, &parent).await;
    assert!(
        states.iter().all(|(_, state)| state == "accepted"),
        "{states:?}"
    );
    engine.stop().await;
}

#[tokio::test]
async fn the_users_setting_changes_reach_the_parent_once_as_their_net_change() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    let (sonnet, opus) = ("claude:sonnet-5", "claude:opus-5");
    configure(&engine, &child, "c1", opus, json!({})).await;
    assert_eq!(waiting(&engine, &parent, "configure").await, 1);
    configure(&engine, &child, "c2", sonnet, json!({})).await;
    assert_eq!(
        waiting(&engine, &parent, "configure").await,
        0,
        "a change back still tells the parent"
    );
    configure(&engine, &child, "c3", sonnet, json!({ "effort": "high" })).await;
    configure(&engine, &child, "c4", opus, json!({ "effort": "high" })).await;
    configure(&engine, &child, "c4", opus, json!({ "effort": "high" })).await;
    assert_eq!(waiting(&engine, &parent, "configure").await, 2);
    let listed = summary(&engine, &child).await.last_user_change.unwrap();
    assert_eq!(
        listed.changes,
        [minicode_protocol::sessions::SettingChange {
            kind: minicode_protocol::sessions::SettingKind::Model,
            key: None,
            from: Some(sonnet.to_owned()),
            to: Some(opus.to_owned()),
        }]
    );
    assert!(!engine.fixture.find(&parent).await.unwrap().session.busy);

    engine.send(&parent, "parent-turn", "Go").await.unwrap();
    let told = engine
        .until(&parent, "the notices rode the parent's turn", |value| {
            !value.session.busy && received(value).len() == 2
        })
        .await;
    let bodies: Vec<&str> = received(&told)
        .iter()
        .map(|message| message.body.as_str())
        .collect();
    assert_eq!(
        bodies,
        [
            format!(
                "The user changed session {child}'s effort from its default to high. It applies \
                 from that session's next turn; a turn it runs now goes on unchanged."
            ),
            format!(
                "The user changed session {child}'s model from {sonnet} to {opus}. It applies \
                 from that session's next turn; a turn it runs now goes on unchanged."
            ),
        ]
    );
    engine.send(&child, "child-turn", "Work").await.unwrap();
    engine
        .until(&child, "the child's next turn", |value| !value.session.busy)
        .await;
    assert_eq!(summary(&engine, &child).await.last_user_change, None);
    engine.stop().await;
}

#[tokio::test]
async fn archiving_a_child_tells_its_parent_once_with_the_sessions_below() {
    let engine = engine(ScriptedHarness::new(Vec::new())).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    attached(&engine, &child, 2, "create-grandchild").await;
    for archived in [true, false] {
        engine
            .core()
            .update_session(
                AppId::MINICODE,
                &SessionId(child.clone()),
                SessionPatch {
                    archived: Some(archived),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap();
        let row = summary(&engine, &child).await;
        assert_eq!(row.archived_at.is_some(), archived, "{row:?}");
    }
    assert_eq!(
        engine
            .fixture
            .rows(
                "SELECT watcher_id, json_extract(messages, '$[0].action'), \
                 CAST(json_extract(messages, '$[0].affected') AS TEXT) FROM agent_batches \
                 WHERE kind = 'notice' ORDER BY rowid",
            )
            .await,
        [
            [
                Some(parent.clone()),
                Some("archive".to_owned()),
                Some("1".to_owned())
            ],
            [
                Some(parent.clone()),
                Some("unarchive".to_owned()),
                Some("1".to_owned())
            ],
        ]
    );
    assert!(submits(&engine.harness.calls()).is_empty());
    engine.stop().await;
}
