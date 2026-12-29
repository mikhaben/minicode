use super::*;

pub(super) fn steer_script(path: &Path, version: &str, tail: &[Value]) {
    let source = std::fs::read_to_string(scenario_path("12-steer")).unwrap();
    let mut steps = source
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .take_while(|step| step.pointer("/expect_stdin/method") != Some(&json!("turn/steer")))
        .collect::<Vec<_>>();
    for step in &mut steps {
        if let Some(agent) = step.pointer_mut("/respond/result/userAgent") {
            *agent = json!(format!("minicode/{version} (macOS)"));
        }
    }
    steps.extend_from_slice(tail);
    std::fs::write(
        path,
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_after_steer_reply_without_recording_keeps_uncertainty_across_restart() {
    let fake = Fake::new("codex", &[]);
    steer_script(
        &fake.scenario_path(1),
        "0.145.0",
        &[
            json!({"expect_stdin":{"method":"turn/steer"}}),
            json!({"respond":{"id":"$id","result":{"turnId":"turn_1"}}}),
            json!({"emit":{"method":"item/agentMessage/delta","params":{"threadId":THREAD,"turnId":"turn_1","itemId":"msg_1","delta":" acknowledged"}}}),
            json!({"expect_stdin":{"method":"turn/interrupt"}}),
            json!({"respond":{"id":"$id","result":{}}}),
            json!({"emit":{"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":"turn_1","status":"interrupted"}}}}),
        ],
    );
    let mut flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<SessionsCreate>(&client,"create",json!({"projectId":project.id,"harness":"codex","model":"codex:gpt-5.6","runtimeMode":"supervised"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    command::<SessionsSend>(&client, "send", json!({"sessionId":session,"text":"Count"}))
        .await
        .unwrap();
    follower
        .until("started", |s| {
            crate::flow::texts(s, "assistant") == ["Working"]
        })
        .await;
    command::<minicode_protocol::sessions::SessionsSteer>(
        &client,
        "more",
        json!({"sessionId":session,"text":"Count twice"}),
    )
    .await
    .unwrap();
    follower
        .until("steer acknowledged", |s| {
            crate::flow::texts(s, "assistant")
                .join("")
                .contains("acknowledged")
        })
        .await;
    command::<minicode_protocol::sessions::SessionsCancel>(
        &client,
        "stop",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    let check = |s: &HostSession| {
        assert!(!s.session.blocks.iter().any(|b|matches!(&**b, Block::User(u) if u.text=="Count twice" && u.accepted_at.is_some())), "RPC reply alone accepted the steer");
        let queued = s
            .session
            .queued_messages
            .iter()
            .find(|q| q.text == "Count twice")
            .unwrap();
        assert_eq!(s.session.uncertain_queue_ids, [queued.id.as_str()]);
    };
    check(follower.until("stopped", idle).await);
    drop(follower);
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    check(follower.until("recovered", idle).await);
    let log = flow.fake.log();
    let writes = sent(&log, "turn/steer");
    assert_eq!(writes.len(), 1);
    assert!(writes[0]["clientUserMessageId"].is_string());
    assert_eq!(sent(&log, "turn/start").len(), 1);
}

#[tokio::test]
async fn safe_input_tracks_only_the_recorded_thread_turn_and_client_even_after_settlement() {
    use minicode_harness::api::InputWrite;
    for case in ["missing", "early", "late", "exit", "declined"] {
        let lab = Lab::new();
        let path = lab.path("receipt.jsonl");
        let echo = |phase: &str, thread: &str, turn: &str, id: &str| json!({"emit":{"method":format!("item/{phase}"),"params":{"threadId":thread,"turnId":turn,"item":{"id":"m","type":"userMessage","clientId":id,"content":[]}}}});
        let mut steps = vec![
            json!({"expect_stdin":{"method":"turn/steer","params":{"expectedTurnId":"turn_1","threadId":THREAD,"clientUserMessageId":"mine"}}}),
            echo("started", "other", "turn_1", "mine"),
            echo("started", THREAD, "wrong", "mine"),
            echo("started", THREAD, "turn_1", "another"),
        ];
        if case == "early" {
            steps.push(echo("started", THREAD, "turn_1", "mine"));
            steps.push(echo("completed", THREAD, "turn_1", "mine"));
        }
        if case == "declined" {
            steps.push(
                json!({"respond":{"id":"$id","error":{"code":-32600,"message":"turn changed"}}}),
            );
        } else {
            steps.push(json!({"respond":{"id":"$id","result":{"turnId":"turn_1"}}}));
        }
        if case == "exit" {
            steps.push(json!({"exit":3}));
        } else {
            steps.push(json!({"emit":{"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":"turn_1","status":"completed"}}}}));
        }
        if case == "late" {
            steps.push(echo("completed", THREAD, "turn_1", "mine"));
            steps.push(echo("started", THREAD, "turn_1", "mine"));
            steps.push(json!({"exit":0}));
        }
        steer_script(&path, "0.180.0", &steps);
        let mut direct = Direct::open(lab.fixture("turn", &path, Start::Fresh).request).await;
        assert_eq!(
            direct.session.submit(prompt("Count")).await,
            Admission::Accepted
        );
        direct.until(|s| s.contains(&delta("Working"))).await;
        let result = direct
            .session
            .safe_input(
                "mine".into(),
                SteerInput {
                    text: "again".into(),
                    attachments: vec![],
                },
            )
            .await;
        assert_eq!(result, InputWrite::Written);
        let signals = direct
            .until(|s| {
                if case == "late" {
                    s.iter().any(|s| matches!(s, HarnessSignal::Exited { .. }))
                } else {
                    !settled(s).is_empty()
                }
            })
            .await;
        let states = signals
            .iter()
            .filter_map(|s| match s {
                HarnessSignal::InputLifecycle { id, state } if id == "mine" => Some(state.as_str()),
                HarnessSignal::TurnSettled { .. } => Some("end"),
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected: &[&str] = match case {
            "early" => &["started", "end"],
            "late" => &["queued", "completed", "end", "started"],
            "declined" => &["declined", "end"],
            _ => &["queued", "completed", "end"],
        };
        assert_eq!(states, expected, "{case}: {signals:?}");
        direct.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_only_and_unconfirmed_steers_leave_the_process_ready_for_the_next_turn() {
    use minicode_protocol::sessions::{SessionsQueueRemove, SessionsQueueResume, SessionsSteer};
    for version in ["0.144.9", "unknown", "0.145.0"] {
        let qualified = version == "0.145.0";
        let fake = Fake::new("codex", &[]);
        let mut tail = Vec::new();
        if qualified {
            tail.extend([
                json!({"expect_stdin":{"method":"turn/steer"}}),
                json!({"respond":{"id":"$id","result":{"turnId":"turn_1"}}}),
            ]);
        }
        tail.push(json!({"pause":"codex.end"}));
        tail.push(json!({"emit":{"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":"turn_1","status":"completed"}}}}));
        for turn in ["turn_2", "turn_3"] {
            tail.extend([
                json!({"expect_stdin":{"method":"turn/start"}}),
                json!({"respond":{"id":"$id","result":{"turn":{"id":turn,"status":"inProgress"}}}}),
                json!({"emit":{"method":"turn/started","params":{"threadId":THREAD,"turn":{"id":turn,"status":"inProgress"}}}}),
                json!({"emit":{"method":"item/agentMessage/delta","params":{"threadId":THREAD,"turnId":turn,"itemId":turn,"delta":turn}}}),
                json!({"emit":{"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":turn,"status":"completed"}}}}),
            ]);
        }
        steer_script(&fake.scenario_path(1), version, &tail);
        let flow = Flow::with_fake(fake, &[(PAUSE_ENV, "codex.end")]);
        let client = flow.daemon.connect().await;
        let project = flow.open_project(&client).await;
        let id=command::<SessionsCreate>(&client,"create",json!({"projectId":project.id,"harness":"codex","model":"codex:gpt-5.6","runtimeMode":"supervised"})).await.unwrap().session_id;
        let mut follower = Follower::new(&client, &id).await;
        command::<SessionsSend>(&client, "first", json!({"sessionId":id,"text":"Count"}))
            .await
            .unwrap();
        follower
            .until("started", |s| {
                crate::flow::texts(s, "assistant") == ["Working"]
            })
            .await;
        command::<SessionsSteer>(
            &client,
            "more",
            json!({"sessionId":id,"text":"Count twice"}),
        )
        .await
        .unwrap();
        if qualified {
            command::<minicode_protocol::sessions::SessionsQueue>(
                &client,
                "next",
                json!({"sessionId":id,"text":"Next","followUp":"queue"}),
            )
            .await
            .unwrap();
        }
        crate::flow::agents::reached(&flow, "codex.end");
        crate::flow::agents::release(&flow, "codex.end");
        if qualified {
            let value = follower
                .until("uncertain", |s| {
                    idle(s) && !s.session.uncertain_queue_ids.is_empty()
                })
                .await;
            command::<SessionsQueueRemove>(
                &client,
                "remove",
                json!({"sessionId":id,"queueId":value.session.uncertain_queue_ids[0]}),
            )
            .await
            .unwrap();
            command::<SessionsQueueResume>(&client, "resume", json!({"sessionId":id}))
                .await
                .unwrap();
        }
        let expected = if qualified { "Next" } else { "Count twice" };
        follower
            .until("second input", |s| {
                idle(s)
                    && s.session.queued_messages.is_empty()
                    && crate::flow::texts(s, "user").iter().any(|t| t == expected)
            })
            .await;
        let log = flow.fake.log();
        assert_eq!(sent(&log, "turn/steer").len(), usize::from(qualified));
        let starts = sent(&log, "turn/start");
        assert!(
            starts.last().unwrap().to_string().contains(expected),
            "{starts:?}"
        );
        assert_eq!(flow.fake.starts().len(), 1);
    }
}

#[tokio::test]
async fn steer_joins_the_running_turn() {
    let run = run(Setup::slot("12-steer", Slot::Steer)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(message_text(signals), "Working, with the steer.");
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnStarted { .. })
        )),
        1
    );
}

#[tokio::test]
async fn a_steer_codex_refuses_is_certainly_refused() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("32-steer-refused"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("finish")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Almost done")))
        .await;
    let steer = SteerInput {
        text: "one more thing".into(),
        attachments: Vec::new(),
    };
    assert_eq!(
        direct.session.steer(steer.clone()).await,
        Ok(Admission::rejected_by(HarnessError::Failed {
            message: "expected active turn id `turn_1` but found none".into()
        }))
    );
    direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(
        direct.session.steer(steer).await,
        Ok(Admission::rejected("no running turn to steer"))
    );
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(sent(&log, "turn/start").len(), 1, "{log:?}");
    assert_eq!(sent(&log, "turn/steer").len(), 1, "{log:?}");
}

#[tokio::test]
async fn compaction_settles_on_turn_completed() {
    let run = run(Setup::slot("13-compact", Slot::Compact)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnStarted { .. })
        )),
        0
    );
    assert_eq!(
        sent(&run.log, "thread/compact/start"),
        [json!({"threadId": THREAD})]
    );
    assert!(
        signals.contains(&event(HarnessEvent::Context {
            used: Some(16_311),
            window: Some(448_400),
        })),
        "{signals:#?}"
    );
}

#[tokio::test]
async fn idle_compaction_uses_the_existing_thread() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("13-compact"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .control(SessionControl::IdleCompact {
                config: model_config(),
                instructions: None,
                objectives: None,
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(
        sent(&log, "thread/compact/start"),
        [json!({"threadId":THREAD})]
    );
    assert!(sent(&log, "turn/start").is_empty());
}
