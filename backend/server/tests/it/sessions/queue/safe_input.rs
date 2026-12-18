use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn opencode_safe_steer_preserves_duplicate_text_attachments_and_the_active_tool() {
    opencode_safe_input(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_queued_steer_uses_native_input() {
    opencode_safe_input(false).await;
}

async fn opencode_safe_input(steer: bool) {
    let fake = crate::support::fake::Fake::new("opencode", &["opencode/safe-input.jsonl"]);
    minicode_testkit::scenario::load(&fake.scenario_path(1))
        .expect("valid OpenCode HTTP/SSE fixture");
    let flow = Flow::with_fake(
        fake,
        &[
            ("MINICODE_FAKE_VERSION_OPENCODE", "opencode 2.0.32"),
            (
                "MINICODE_TEST_PAUSE",
                "opencode.safe.consume,opencode.safe.second",
            ),
        ],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(&client, "create", json!({"projectId":project.id,"harness":"opencode","model":"opencode:openai/fixture-model","runtimeMode":"supervised"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "hello").await.unwrap();
    let working = tokio::time::timeout(
        crate::support::daemon::DAEMON_WAIT,
        follower.until("working", |v| {
            texts(v, "assistant") == ["Working"]
                && v.session.blocks.iter().any(
                    |b| matches!(&**b, Block::Tool(t) if t.status.as_deref() == Some("running")),
                )
        }),
    )
    .await;
    assert!(
        working.is_ok(),
        "working input fixture did not start: session={:?}, fake={:?}, daemon={}",
        follower.value,
        flow.fake.log(),
        flow.daemon.output()
    );
    let attachments: Vec<_> = ["a.txt", "b.txt"]
        .into_iter()
        .map(|name| {
            let path = flow.project_dir.join(name);
            let content = b"fixture";
            std::fs::write(&path, content).unwrap();
            json!({"path":path,"name":name,"mimeType":"text/plain","kind":"file","size":content.len()})
        })
        .collect();
    for (index, id) in ["next", "duplicate"].into_iter().enumerate() {
        let params = json!({"sessionId":session,"text":"Next","attachments":[attachments[index]],"followUp":"steer"});
        if steer {
            let mut params = params;
            params.as_object_mut().unwrap().remove("followUp");
            let receipt = command::<SessionsSteer>(&client, id, params.clone())
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "input {index}: {error:?}; fake={:?}; daemon={}",
                        flow.fake.log(),
                        flow.daemon.output()
                    )
                });
            assert_eq!(
                command::<SessionsSteer>(&client, id, params).await.unwrap(),
                receipt
            );
        } else {
            command::<SessionsQueue>(&client, id, params).await.unwrap();
        }
    }
    let admitted = tokio::time::timeout(
        crate::support::daemon::DAEMON_WAIT,
        follower.until("native admission", |v| {
            v.session.queued_messages.len() == 2
                && texts(v, "assistant").iter().any(|t| t.contains("Admitted"))
        }),
    )
    .await
    .expect("OpenCode never admitted ordinary Queue during the running turn");
    assert_eq!(queued(admitted), ["Next", "Next"]);
    assert_eq!(texts(admitted, "user"), ["hello"]);
    assert!(
        admitted
            .session
            .blocks
            .iter()
            .any(|b| matches!(&**b, Block::Tool(t) if t.status.as_deref() == Some("running")))
    );
    let pause = flow.daemon.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause.join("opencode.safe.consume.reached"));
    std::fs::write(
        flow.daemon
            .sandbox()
            .root()
            .join("pause/opencode.safe.consume.release"),
        b"",
    )
    .unwrap();
    let second = follower
        .until("first consumed, second only admitted", |v| {
            texts(v, "assistant")
                .iter()
                .any(|t| t.contains("Second admitted"))
        })
        .await;
    assert_eq!(queued(second), ["Next"]);
    assert_eq!(texts(second, "user"), ["hello", "Next"]);
    assert_eq!(
        second.session.queued_messages[0].attachments[0],
        serde_json::from_value(attachments[1].clone()).unwrap()
    );
    assert!(second.session.blocks.iter().any(|b| matches!(&**b, Block::User(u) if u.text == "Next" && serde_json::to_value(&u.attachments[0]).unwrap() == attachments[0])));
    crate::support::daemon::wait_for_file(&pause.join("opencode.safe.second.reached"));
    std::fs::write(pause.join("opencode.safe.second.release"), b"").unwrap();
    let settled = follower.until("consumed and settled", idle).await;
    assert!(queued(settled).is_empty());
    assert_eq!(texts(settled, "user"), ["hello", "Next", "Next"]);
    assert_eq!(
        texts(settled, "assistant"),
        [
            "Working",
            "Admitted",
            "ConsumedSecond admitted",
            "Both consumed"
        ]
    );
    assert!(
        settled
            .session
            .blocks
            .iter()
            .any(|b| matches!(&**b, Block::Tool(t) if t.status.as_deref() == Some("completed")))
    );
    let requests: Vec<_> = flow
        .fake
        .log()
        .into_iter()
        .filter_map(|r| match r {
            minicode_testkit::scenario::FakeLogRecord::Http { http, .. } => Some(http),
            _ => None,
        })
        .collect();
    let inputs: Vec<_> = requests
        .iter()
        .filter(|r| r.body["delivery"] == "steer")
        .collect();
    assert_eq!(inputs.len(), 2);
    assert_ne!(inputs[0].body["id"], inputs[1].body["id"]);
    for (index, input) in inputs.iter().enumerate() {
        assert_eq!(input.body["text"], "Next");
        let files = input.body["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["name"], attachments[index]["name"]);
        let path = files[0]["uri"]
            .as_str()
            .unwrap()
            .strip_prefix("file://")
            .unwrap();
        assert_eq!(
            std::fs::canonicalize(path).unwrap(),
            std::fs::canonicalize(attachments[index]["path"].as_str().unwrap()).unwrap()
        );
    }
    let blocks = &settled.session.blocks;
    let before = blocks
        .iter()
        .position(|b| matches!(&**b,Block::Assistant(a) if a.text == "Admitted"))
        .unwrap();
    let user = blocks
        .iter()
        .position(|b| matches!(&**b,Block::User(u) if u.text == "Next"))
        .unwrap();
    let after = blocks
        .iter()
        .position(|b| matches!(&**b,Block::Assistant(a) if a.text.starts_with("Consumed")))
        .unwrap();
    assert!(before < user && user < after);
    assert!(requests.iter().all(|r| !r.path.ends_with("/interrupt")));
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_settlement_does_not_fabricate_consumption_or_replay_a_native_admission() {
    let flow = Flow::with_fake(
        crate::support::fake::Fake::new("pi", &["pi/steer.jsonl"]),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(&client,"create",json!({"projectId":project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"full-access"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "A").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["working"])
        .await;
    command::<SessionsSteer>(&client, "steer", json!({"sessionId":session,"text":"S"}))
        .await
        .unwrap();
    let settled = follower
        .until("unresolved native consumption", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(queued(settled), ["S"]);
    assert_eq!(texts(settled, "user"), ["A"]);
    assert!(settled.session.blocks.iter().any(|b|matches!(&**b,Block::System(s) if s.text.contains("Delivery of a queued message is uncertain"))));
    assert!(
        command::<SessionsQueueResume>(&client, "resume", json!({"sessionId":session}))
            .await
            .is_err()
    );
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|l| l["type"] == "prompt")
            .count(),
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_steer_is_in_the_turn_once_pi_starts_its_message() {
    let flow = Flow::with_fake(
        crate::support::fake::Fake::new("pi", &["pi/steer-started.jsonl"]),
        &[("MINICODE_TEST_PAUSE", "pi.steer.consumed")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(&client,"create",json!({"projectId":project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"full-access"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "A").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["working"])
        .await;
    command::<SessionsSteer>(&client, "steer", json!({"sessionId":session,"text":"S"}))
        .await
        .unwrap();
    let steered = follower
        .until("the steer in the running turn", |v| {
            texts(v, "user") == ["A", "S"] && v.status == SessionStatus::Running
        })
        .await;
    assert!(queued(steered).is_empty(), "{:?}", queued(steered));
    let pause = flow.daemon.sandbox().root().join("pause");
    std::fs::write(pause.join("pi.steer.consumed.release"), b"").unwrap();
    let settled = follower.until("settled", idle).await;
    assert_eq!(texts(settled, "user"), ["A", "S"]);
    assert_ne!(settled.session.queue_status, Some(QueueStatus::Paused));
    assert!(
        !texts(settled, "system")
            .iter()
            .any(|text| text.contains("uncertain")),
        "{:?}",
        texts(settled, "system")
    );
    let requests = stdin(&flow.fake.log());
    let steer = requests
        .iter()
        .find(|line| line["streamingBehavior"] == "steer")
        .unwrap();
    assert_eq!(
        steer["message"]
            .as_str()
            .unwrap()
            .split_once("\n\n<minicode kind=\"delivery\"")
            .unwrap()
            .0,
        "S"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_steer_goes_into_a_later_turn_past_an_uncertain_one() {
    let flow = Flow::with_fake(
        crate::support::fake::Fake::new(
            "pi",
            &[
                "pi/steer-past-uncertain.jsonl",
                "pi/steer-past-uncertain-next.jsonl",
            ],
        ),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(&client, "create", json!({"projectId":project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"full-access"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "A").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    command::<SessionsSteer>(&client, "steer", json!({"sessionId":session,"text":"S"}))
        .await
        .unwrap();
    follower
        .until("native admission", |v| {
            texts(v, "assistant").iter().any(|s| s.contains("Receipt"))
        })
        .await;
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":session}))
        .await
        .unwrap();
    let stopped = follower.until("stopped", idle).await;
    assert_eq!(queued(stopped), ["S"]);
    assert_eq!(stopped.session.queue_status, Some(QueueStatus::Paused));
    send(&client, "next", &session, "N").await.unwrap();
    follower
        .until("the next turn", |v| {
            texts(v, "assistant").iter().any(|s| s == "Next")
        })
        .await;
    command::<SessionsSteer>(&client, "later", json!({"sessionId":session,"text":"T"}))
        .await
        .unwrap();
    let settled = follower
        .until("the later steer taken", |v| {
            idle(v) && texts(v, "assistant").iter().any(|s| s == "Took T")
        })
        .await;
    assert_eq!(texts(settled, "user"), ["A", "N", "T"]);
    assert_eq!(
        queued(settled),
        ["S"],
        "the uncertain steer is never resent"
    );
    assert_eq!(settled.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|l| l["type"] == "prompt" && l["streamingBehavior"] == "steer")
            .map(|l| l["message"]
                .as_str()
                .unwrap()
                .split_once("\n\n<minicode kind=\"delivery\"")
                .unwrap()
                .0
                .to_owned())
            .collect::<Vec<_>>(),
        ["S", "T"]
    );
}
