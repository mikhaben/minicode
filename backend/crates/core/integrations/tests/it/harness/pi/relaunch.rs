use super::*;

#[tokio::test]
async fn a_supervised_turn_replaces_a_full_access_process() {
    let lab = Lab::new();
    let mut first = vec![expect_args(&["--mode", "rpc"])];
    first.extend(state_lines("pi-s1", MODEL, "medium"));
    first.extend(turn_lines("first"));
    let mut second = vec![expect_args(&["--session", "pi-s1"])];
    second.extend(state_lines("pi-s1", MODEL, "medium"));
    second.extend([
        r#"{"expect_stdin": {"type": "prompt", "message": "denied"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "prompt", "success": true, "data": {"disposition": "started"}}}"#.to_owned(),
        r#"{"emit": {"type": "extension_ui_request", "id": "permission", "method": "confirm", "title": "Allow write?", "message": "{\"path\": \"mutation\"}"}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "extension_ui_response", "id": "permission", "confirmed": false}}"#.to_owned(),
        r#"{"emit": {"type": "agent_end", "willRetry": false}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "get_state"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "get_state", "success": true, "data": {"isStreaming": false, "isCompacting": false, "pendingMessageCount": 0}}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "get_session_stats"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "get_session_stats", "success": true, "data": {}}}"#.to_owned(),
    ]);
    let dir = lab.scenarios("modes", &[first, second]);
    let mut run = open(&lab, "turn", &dir, full_access()).await;
    assert_eq!(
        run.submit(input("first", full_access())).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert_eq!(
        run.submit(input("denied", config())).await,
        Admission::Accepted
    );
    run.until("the permission request", |signals| {
        events(signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::ApprovalRequested { .. }))
    })
    .await;
    let starts = lab.starts("turn");
    assert_eq!(starts.len(), 2);
    assert!(!starts[0].0.contains(&"--extension".to_owned()));
    assert_eq!(starts[0].1.get(MODE_ENV), None);
    assert_eq!(
        starts[1].1.get(MODE_ENV).map(String::as_str),
        Some("supervised")
    );
    let at = starts[1]
        .0
        .iter()
        .position(|arg| arg == "--extension")
        .expect("--extension");
    let extension = PathBuf::from(&starts[1].0[at + 1]);
    assert_eq!(extension.parent(), Some(lab.state_dir().as_path()));
    let name = extension
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    assert!(
        name.starts_with("minicode-permissions-") && name.ends_with(".ts"),
        "{name}"
    );
    let written = std::fs::read_to_string(&extension).expect("the extension Pi loads");
    assert!(written.contains("process.env.MINICODE_PI_PERMISSION_MODE"));
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&extension)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    run.session
        .respond(
            RequestId("permission".into()),
            InteractionReply::Approval(PermissionDecision::Deny { message: None }),
        )
        .await
        .expect("answered");
    run.settled(2).await;
    run.close().await;
    assert!(!extension.exists(), "the extension outlived its process");
}

#[tokio::test]
async fn a_compaction_replaces_a_process_launched_for_another_mode() {
    let lab = Lab::new();
    let mut first = state_lines("pi-s1", MODEL, "medium").to_vec();
    first.extend(turn_lines("first"));
    let mut second = vec![expect_args(&["--session", "pi-s1", "--model", MODEL])];
    second.extend(state_lines("pi-s1", MODEL, "medium"));
    second.extend([
        r#"{"expect_stdin": {"type": "compact"}}"#.to_owned(),
        r#"{"emit": {"type": "compaction_start", "reason": "manual"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "compact", "success": true, "data": {}}}"#.to_owned(),
    ]);
    let dir = lab.scenarios("compact-modes", &[first, second]);
    let mut run = open(&lab, "turn", &dir, full_access()).await;
    assert_eq!(
        run.submit(input("first", full_access())).await,
        Admission::Accepted
    );
    run.settled(1).await;
    let compact = SessionControl::Compact {
        config: config(),
        instructions: None,
        objectives: None,
    };
    assert_eq!(
        run.session.control(compact).await,
        Ok(ControlOutcome::Compaction(Admission::Accepted))
    );
    run.settled(2).await;
    run.close().await;
    let starts = lab.starts("turn");
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[1].1.get(MODE_ENV).map(String::as_str),
        Some("supervised")
    );
}

#[tokio::test]
async fn idle_compaction_requires_explicit_native_readiness() {
    for state in [
        json!({}),
        json!({"isStreaming":true,"isCompacting":false,"pendingMessageCount":0}),
        json!({"isStreaming":false,"isCompacting":true,"pendingMessageCount":0}),
        json!({"isStreaming":false,"isCompacting":false,"pendingMessageCount":1}),
    ] {
        let lab = Lab::new();
        let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
        lines.push(json!({"expect_stdin":{"type":"get_state"}}).to_string());
        lines.push(json!({"respond":{"type":"response","id":"$id","command":"get_state","success":true,"data":state}}).to_string());
        let scenario = lab.scenario("idle-not-ready", &lines);
        let run = open(&lab, "turn", &scenario, config()).await;
        assert!(matches!(
            run.session
                .control(SessionControl::IdleCompact {
                    config: config(),
                    instructions: None,
                    objectives: None,
                })
                .await,
            Ok(ControlOutcome::Compaction(Admission::Rejected { .. }))
        ));
        run.close().await;
        assert!(
            !lab.stdin("turn")
                .iter()
                .any(|line| line["type"] == "compact")
        );
        assert_eq!(lab.starts("turn").len(), 1);
    }
}
