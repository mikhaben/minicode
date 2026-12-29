use super::*;

#[tokio::test]
async fn a_negative_interrupt_receipt_does_not_confirm_a_native_stop() {
    use minicode_harness::api::{
        NativeAction, NativeAdmission, NativeAgentOperation, NativeRefusal,
    };
    let direct = Direct::new();
    let path = direct.lab.scenario("43-idle-stop-background");
    let mut steps = qualify_safe_input_scenario(&path);
    let response = steps
        .iter()
        .position(|v| v.pointer("/http_respond/body/interrupted") == Some(&json!(true)))
        .unwrap();
    steps.truncate(response + 1);
    steps[response]["http_respond"]["body"]["interrupted"] = json!(false);
    write_safe_input_scenario(&path, &steps);
    let opened = open(direct.lab.request("negative", &path, model(), Start::Fresh))
        .await
        .unwrap();
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    wait_for(&mut seen, is_settled).await;
    let op = NativeAgentOperation {
        operation_id: "stop".into(),
        agent_key: "ses_child".into(),
        execution_key: "ses_1:call_agent".into(),
        action: NativeAction::Stop,
    };
    let result = session.native_agents().unwrap().execute(op).await;
    assert!(
        matches!(
            result,
            NativeAdmission::Refused {
                reason: NativeRefusal::Stale,
                ..
            }
        ),
        "{result:?}"
    );
    session.close().await;
}

pub(super) fn qualify_safe_input_scenario(scenario: &Path) -> Vec<Value> {
    let source = std::fs::read_to_string(scenario).expect("scenario");
    let mut steps: Vec<Value> = source
        .lines()
        .map(|line| serde_json::from_str(line).expect("step"))
        .collect();
    let mut admission = false;
    for step in &mut steps {
        if step.pointer("/http_respond/body/version").is_some() {
            step["http_respond"]["body"]["version"] = json!("2.6.7");
        }
        if admission && step.get("http_respond").is_some() {
            step["http_respond"]["body"] = json!({"data":{"id":"$inboxId","sessionID":"ses_1","type":"user","delivery":"steer"}});
            admission = false;
        }
        if step
            .pointer("/expect_http/body/delivery")
            .and_then(Value::as_str)
            == Some("steer")
        {
            admission = true;
        }
    }
    steps
}

pub(super) fn write_safe_input_scenario(path: &Path, steps: &[Value]) {
    std::fs::write(
        path,
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .expect("safe-input scenario");
}

#[tokio::test]
async fn safe_input_reconnect_emits_consumption_only_for_exact_projected_identity() {
    for case in [
        SteerGap::Consumed,
        SteerGap::Pending,
        SteerGap::WrongMessage,
    ] {
        let direct = Direct::new();
        let scenario = steer_resync_scenario(&direct, case);
        write_safe_input_scenario(&scenario, &qualify_safe_input_scenario(&scenario));
        let mut req = direct
            .lab
            .request("safe-gap", &scenario, model(), Start::Fresh);
        req.env.0.insert(
            "MINICODE_TEST_PAUSE".into(),
            "opencode.steer-gap,opencode.snapshot-applied,opencode.resync-tail".into(),
        );
        let opened = open(req).await.expect("open");
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session.submit(prompt("contract steer")).await,
            Admission::Accepted
        );
        assert_eq!(
            session
                .safe_input(
                    "host-gap".into(),
                    SteerInput {
                        text: "contract steer more".into(),
                        attachments: vec![]
                    }
                )
                .await,
            InputWrite::Written
        );
        gap_release(&direct, "opencode.steer-gap");
        if matches!(case, SteerGap::Pending) {
            let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, |signal| matches!(signal, HarnessSignal::Event(HarnessEvent::RetryUpdated{text:Some(text)}) if text.contains("Snapshot retained")))).await.expect("pending snapshot");
            assert!(!signals.iter().any(
                |s| matches!(s,HarnessSignal::InputLifecycle{state,..} if state == "started")
            ));
            gap_release(&direct, "opencode.snapshot-applied");
            let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, |signal| matches!(signal,HarnessSignal::Event(HarnessEvent::MessageDelta{text}) if text == "Still pending"))).await.expect("idle cannot consume native pending input");
            assert!(settled(&signals).is_empty());
            gap_release(&direct, "opencode.resync-tail");
        }
        let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
            .await
            .expect("settled");
        let started: Vec<_> = signals.iter().enumerate().filter(|(_,s)| matches!(s,HarnessSignal::InputLifecycle{id,state} if id == "host-gap" && state == "started")).collect();
        if matches!(case, SteerGap::WrongMessage) {
            assert!(started.is_empty());
            assert!(matches!(settled(&signals)[0], TurnOutcome::Failed { .. }));
            assert!(signals.iter().any(|s| matches!(s,HarnessSignal::InputLifecycle{id,state} if id == "host-gap" && state == "completed")));
        } else {
            assert_eq!(started.len(), 1);
            let end = signals.iter().position(is_settled).expect("settlement");
            assert!(started[0].0 < end);
            assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
        }
        session.close().await;
    }
}

#[tokio::test]
async fn safe_input_stop_distinguishes_native_cancel_consumption_and_unconfirmed_delete() {
    for event in [Some("cancelled"), Some("delivered"), None] {
        let direct = Direct::new();
        let source = direct.lab.scenario("37-steer-stop");
        let mut steps = Vec::new();
        for step in qualify_safe_input_scenario(&source) {
            let deletion =
                step.pointer("/expect_http/method").and_then(Value::as_str) == Some("DELETE");
            steps.push(step);
            if deletion && let Some(event) = event {
                steps.push(json!({"sse_emit":{"type":format!("session.inbox.{event}"),"data":{"sessionID":"ses_1","inboxID":"$inboxId"}}}));
                steps.push(json!({"pause":"opencode.safe.cancel"}));
            }
        }
        let path = direct.lab.path("safe-stop.jsonl");
        write_safe_input_scenario(&path, &steps);
        let mut req = direct
            .lab
            .request("safe-stop", &path, model(), Start::Fresh);
        req.env
            .0
            .insert("MINICODE_TEST_PAUSE".into(), "opencode.safe.cancel".into());
        let opened = open(req).await.expect("open");
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session.submit(prompt("contract turn")).await,
            Admission::Accepted
        );
        assert_eq!(
            session
                .safe_input(
                    "host-stop".into(),
                    SteerInput {
                        text: "steer more".into(),
                        attachments: vec![]
                    }
                )
                .await,
            InputWrite::Written
        );
        let stopping = Arc::clone(&session);
        let stop = tokio::spawn(async move { stopping.interrupt().await });
        if let Some(event) = event {
            let state = if event == "delivered" {
                "started"
            } else {
                "cancelled"
            };
            tokio::time::timeout(TIMEOUT,wait_for(&mut seen,|s| matches!(s,HarnessSignal::InputLifecycle{id,state:s} if id == "host-stop" && s == state))).await.expect("exact event survives turn settlement");
            gap_release(&direct, "opencode.safe.cancel");
        }
        tokio::time::timeout(TIMEOUT, stop)
            .await
            .expect("stop finishes")
            .expect("stop task")
            .expect("stop");
        let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
            .await
            .expect("cancelled turn");
        assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
        if event.is_none() {
            assert!(
                !signals.iter().any(
                    |s| matches!(s,HarnessSignal::InputLifecycle{state,..} if state != "queued")
                ),
                "DELETE success is not a cancellation or consumption receipt"
            );
        }
        assert!(matches!(
            session
                .safe_input(
                    "after-stop".into(),
                    SteerInput {
                        text: "must not leak".into(),
                        attachments: vec![]
                    }
                )
                .await,
            InputWrite::Refused { .. }
        ));
        session.close().await;
    }
}

#[tokio::test]
async fn safe_input_ambiguous_http_is_not_refusal_and_requires_authoritative_reconciliation() {
    for bad_identity in [true, false] {
        let direct = Direct::new();
        let scenario = steer_resync_scenario(&direct, SteerGap::Consumed);
        let mut steps = qualify_safe_input_scenario(&scenario);
        let post = steps
            .iter()
            .position(|s| {
                s.pointer("/expect_http/body/delivery")
                    .and_then(Value::as_str)
                    == Some("steer")
            })
            .expect("input POST");
        if bad_identity {
            steps[post + 1]["http_respond"]["body"]["data"]["id"] = json!("msg_wrong");
        } else {
            steps[post + 1]["http_respond"] =
                json!({"status":503,"body":{"error":"response lost after admission"}});
        }
        let gap = steps
            .iter()
            .position(|s| s.get("sse_close").is_some())
            .expect("SSE gap");
        steps.drain(gap - 1..gap + 2);
        let enqueued = steps.remove(post + 2);
        assert_eq!(enqueued["sse_emit"]["type"], "session.inbox.enqueued");
        write_safe_input_scenario(&scenario, &steps);
        let opened = open(
            direct
                .lab
                .request("safe-unknown", &scenario, model(), Start::Fresh),
        )
        .await
        .expect("open");
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session.submit(prompt("contract steer")).await,
            Admission::Accepted
        );
        wait_for(&mut seen, |signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
            )
        })
        .await;
        assert!(matches!(
            session
                .safe_input(
                    "host-unknown".into(),
                    SteerInput {
                        text: "contract steer more".into(),
                        attachments: vec![]
                    }
                )
                .await,
            InputWrite::Unknown { .. }
        ));
        let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
            .await
            .expect("exact history resolves ambiguous write");
        assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
        assert_eq!(signals.iter().filter(|s| matches!(s,HarnessSignal::InputLifecycle{id,state} if id == "host-unknown" && state == "started")).count(),1);
        assert!(!signals.iter().any(|s| matches!(s,HarnessSignal::InputLifecycle{state,..} if state == "queued" || state == "refused")));
        let log = scenario::read_log(&direct.lab.path("safe-unknown.log")).expect("fake log");
        assert_eq!(
            requests(&log)
                .iter()
                .filter(|r| r.body["delivery"] == "steer")
                .count(),
            1,
            "ambiguous admission must not be resent"
        );
        session.close().await;
    }
}

#[tokio::test]
async fn safe_input_close_withdraws_owned_pending_input_before_process_disposal() {
    let direct = Direct::new();
    let scenario = direct.lab.scenario("37-steer-stop");
    write_safe_input_scenario(&scenario, &qualify_safe_input_scenario(&scenario));
    let opened = open(
        direct
            .lab
            .request("safe-close", &scenario, model(), Start::Fresh),
    )
    .await
    .expect("open");
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    assert_eq!(
        session
            .safe_input(
                "host-close".into(),
                SteerInput {
                    text: "steer more".into(),
                    attachments: vec![]
                }
            )
            .await,
        InputWrite::Written
    );
    tokio::time::timeout(TIMEOUT, session.close())
        .await
        .expect("process closes");
    let log = scenario::read_log(&direct.lab.path("safe-close.log")).expect("fake log");
    let requests = requests(&log);
    let deletion = requests
        .iter()
        .position(|r| {
            r.method == "DELETE"
                && r.path == "/api/session/ses_1/inbox/msg_minicode_steer_host-close"
        })
        .expect("owned input withdrawn");
    let abort = requests
        .iter()
        .position(|r| r.method == "POST" && r.path == ABORT_PATH)
        .expect("native execution aborted");
    assert!(deletion < abort);
}
