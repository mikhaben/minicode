use minicode_client::CallError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    Block, HostSession, ModelsList, ModelsListParams, NoticeKind, SessionsAnswer, SessionsApprove,
    SessionsConfigure, TurnState,
};
use minicode_testkit::scenario::args_contain;
use serde_json::json;

use super::{Flow, Follower, command, create, idle, send, summary, texts};
use crate::support::daemon::{DAEMON_WAIT, TestClient};
use crate::support::fake::{grandchildren, stdin, user_texts};
use crate::support::pending_approval;
use crate::support::{alive, gone_within};

const CONTINUE: &str = "Continue from where you left off.";

const CONVERSATION: &str = "11111111-1111-4111-8111-111111111111";

fn settled_hello(value: &HostSession) -> bool {
    idle(value) && texts(value, "assistant") == ["Hello, world."]
}

async fn plain_turn(flow: &Flow, client: &TestClient) {
    let project = flow.open_project(client).await;
    let session = create(client, "create-1", &project).await;
    let mut follower = Follower::new(client, &session).await;
    let receipt = send(client, "send-1", &session, "Say hello").await.unwrap();
    assert_eq!(receipt.session_id, session);
    let value = follower
        .until("the turn to settle idle with the reply", settled_hello)
        .await;
    assert_eq!(texts(value, "user"), ["Say hello"]);
    let user = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => Some(user.clone()),
            _ => None,
        });
    assert_eq!(
        user.unwrap().id,
        "send-1",
        "the user block's id is the commandId"
    );
    assert!(
        value.session.blocks.iter().all(|block| match &**block {
            Block::Assistant(assistant) => !assistant.streaming,
            _ => true,
        }),
        "the reply still streams after the turn settled"
    );
    assert_eq!(
        value.session.provider_session_id.as_deref(),
        Some(CONVERSATION)
    );
    let listed = summary(client, &project, &session).await;
    let latest = listed.latest_turn.expect("the list shows the latest turn");
    assert_eq!(latest.state, TurnState::Settled);
    assert_eq!(Some(latest.run_id), value.run_id);

    let log = flow.fake.log();
    let starts = crate::support::fake::starts(&log);
    assert_eq!(starts.len(), 1, "{log:#?}");
    for wanted in [
        &["--output-format", "stream-json", "--verbose"][..],
        &["--input-format", "stream-json"],
        &["--permission-prompt-tool", "stdio"],
        &["--model", "claude-sonnet-5", "--permission-mode", "default"],
    ] {
        let wanted: Vec<String> = wanted.iter().map(|arg| (*arg).to_owned()).collect();
        assert!(
            args_contain(&starts[0].args, &wanted),
            "{:?}",
            starts[0].args
        );
    }
    assert_eq!(user_texts(&log), ["Say hello"]);
    let at = starts[0]
        .args
        .iter()
        .position(|arg| arg == "--settings")
        .expect("the settings");
    let mut expected: serde_json::Value = serde_json::from_str(&expected_settings(flow)).unwrap();
    expected["hooks"] = json!({"SessionStart":[{"matcher":"compact","hooks":[{
        "type":"command","command":format!("cat '{}'", flow.daemon.data(&format!("harnesses/claude/objectives/{session}.md")).display())
    }]}]});
    assert_eq!(starts[0].args[at + 1], expected.to_string());
}

fn expected_settings(flow: &Flow) -> String {
    if cfg!(target_os = "macos") {
        let socket = json!(flow.daemon.data("server/host.sock").display().to_string());
        format!(
            r#"{{"showThinkingSummaries":true,"sandbox":{{"network":{{"allowUnixSockets":[{socket}]}}}}}}"#
        )
    } else {
        r#"{"showThinkingSummaries":true}"#.to_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn objectives_hook_file_is_removed_with_the_session() {
    use minicode_protocol::sessions::SessionsDelete;
    let mut flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-objectives", &project).await;
    let child = create(&client, "create-child", &project).await;
    let sibling = create(&client, "create-sibling", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-objectives", &session, "Say hello")
        .await
        .unwrap();
    follower.until("the turn to settle", settled_hello).await;
    let path = flow
        .daemon
        .data(&format!("harnesses/claude/objectives/{session}.md"));
    assert!(path.is_file());
    let child_path = flow
        .daemon
        .data(&format!("harnesses/claude/objectives/{child}.md"));
    let sibling_path = flow
        .daemon
        .data(&format!("harnesses/claude/objectives/{sibling}.md"));
    std::fs::write(&child_path, "child objectives").unwrap();
    std::fs::write(&sibling_path, "sibling objectives").unwrap();
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        for member in [&child, &sibling] {
            db.execute("INSERT INTO agent_creations (session_id,creator_id,creator_harness,parent_id,kind,depth,may_orchestrate,reports_at_creation) VALUES (?1,?2,'claude',?2,'attached',1,0,0)", rusqlite::params![member,session]).unwrap();
        }
        db.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'delete refused'); END").unwrap();
    }
    let failed = command::<SessionsDelete>(
        &client,
        "failed-delete-objectives",
        json!({"sessionId":session,"projectId":project.id}),
    )
    .await;
    assert!(failed.is_err());
    assert!(
        path.is_file(),
        "a refused delete must retain the compact hook file"
    );
    assert!(child_path.is_file());
    assert!(sibling_path.is_file());
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.execute_batch("DROP TRIGGER refuse_delete").unwrap();
    }
    command::<SessionsDelete>(
        &client,
        "delete-objectives",
        json!({
            "sessionId":session, "projectId":project.id,
        }),
    )
    .await
    .unwrap();
    assert!(!path.exists());
    assert!(
        !child_path.exists() && !sibling_path.exists(),
        "the attached children deleted with the session must lose their hook files"
    );
    drop(follower);
    drop(client);
    flow.daemon.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_turn_over_the_socket() {
    let mut flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow.daemon.connect().await;
    plain_turn(&flow, &client).await;
    drop(client);
    flow.daemon.stop();
    let fake = flow.fake.starts()[0].pid;
    assert!(
        gone_within(fake, DAEMON_WAIT),
        "the warm Claude process {fake} outlived the daemon's stop"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_clis_context_report_after_the_turn_settled_reaches_the_session() {
    let flow = Flow::start(&["flow/context_after_settle.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower.until("the turn to settle", settled_hello).await;
    let value = follower
        .until("the CLI's window to reach the session", |value| {
            value.session.context.as_ref().and_then(|c| c.window) == Some(500_000)
        })
        .await;
    assert!(idle(value));
    assert_eq!(value.session.context.as_ref().map(|c| c.used), Some(45_900));
    let listed = summary(&client, &project, &session).await;
    assert_eq!(
        listed.context.map(|c| (c.used, c.window)),
        Some((45_900, Some(500_000)))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_flow_over_the_ticket_path() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow
        .daemon
        .connect_webview("tauri://localhost")
        .await
        .unwrap();
    plain_turn(&flow, &client).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_turn_answers_an_approval() {
    let flow = Flow::start(&["flow/approval.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "List the files")
        .await
        .unwrap();
    let waiting = follower
        .until("the permission request", |value| {
            pending_approval(value).is_some()
        })
        .await;
    let request = pending_approval(waiting).unwrap();
    assert_eq!(request, "perm_1");
    let run = waiting.run_id.clone().unwrap();
    let params = json!({ "sessionId": session, "runId": run, "requestId": request,
        "decision": "allow" });
    command::<SessionsApprove>(&client, "approve-1", params)
        .await
        .unwrap();
    let value = follower
        .until("the turn to settle idle", |value| {
            idle(value) && texts(value, "assistant").contains(&"Two entries.".to_owned())
        })
        .await;
    assert_eq!(pending_approval(value), None);

    let log = flow.fake.log();
    let responses: Vec<serde_json::Value> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "control_response")
        .collect();
    assert_eq!(responses.len(), 1, "{responses:#?}");
    assert_eq!(responses[0]["response"]["request_id"], "perm_1");
    assert_eq!(responses[0]["response"]["response"]["behavior"], "allow");
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_literal_command_reaches_a_real_daemon_client() {
    let flow = Flow::start(&["flow/literal_approval.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Show a command")
        .await
        .unwrap();
    let waiting = follower
        .until("the literal command approval", |value| {
            pending_approval(value).is_some()
        })
        .await;
    let tool = waiting
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Tool(tool) if tool.approval.is_some() => Some(tool),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        tool.preview.as_ref().unwrap().command.as_deref(),
        Some("find /work -name '*.md' -delete")
    );
    command::<SessionsApprove>(
        &client,
        "approve-1",
        json!({"sessionId":session,"runId":waiting.run_id,"requestId":"perm_1","decision":"allow"}),
    )
    .await
    .unwrap();
    follower
        .until("the approved turn to finish", |value| {
            idle(value) && texts(value, "assistant") == ["Done."]
        })
        .await;
    let log = flow.fake.log();
    let replies: Vec<_> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "control_response")
        .collect();
    assert_eq!(
        replies[0]["response"]["response"]["updatedInput"]["command"],
        "find /work -name '*.md' -delete"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_answers_a_question_keyed_by_its_long_prompt() {
    let prompt = "Before we change the database schema, should we preserve the existing records and add an explicit validation step for each imported account? ".repeat(5);
    assert!(prompt.chars().count() > 600);
    let prompt = prompt.trim();
    let input = json!({"questions": [{"question": prompt, "header": "Records",
        "options": [{"label": "Preserve", "description": "Keep the records"}]}]});
    claude_question_round_trip(
        input,
        vec![vec!["Preserve".into()]],
        Default::default(),
        json!({(prompt): "Preserve"}),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_question_keys_and_long_answers_survive_without_normalization() {
    let prompts = [
        "a".repeat(200),
        "a".repeat(201),
        "Which records should we preserve?\nReview every imported account before deciding.\n"
            .repeat(12),
        "Який варіант? 界🙂🚀 \"Keep\", don't delete; [a/b]?!".into(),
        "Keep the records?".into(),
        " Keep the records? ".into(),
    ];
    let long_label = "Keep these records. ".repeat(600);
    let custom = "界🙂'\"\n".repeat(1200);
    let input = json!({"questions": prompts.iter().enumerate().map(|(index, prompt)| {
        json!({"question": prompt, "header": "Records", "multiSelect": index == 3,
            "options": [{"label": &long_label}, {"label": "Other"}]})
    }).collect::<Vec<_>>()});
    let selections = (0..prompts.len())
        .map(|index| {
            if index == 3 {
                vec![long_label.trim().into(), "Other".into()]
            } else {
                vec![long_label.trim().into()]
            }
        })
        .collect();
    let expected: serde_json::Map<String, serde_json::Value> = prompts
        .iter()
        .enumerate()
        .map(|(index, prompt)| {
            let answer = if index == 3 {
                format!("{}, {}", long_label.trim(), custom.trim())
            } else {
                long_label.trim().into()
            };
            (prompt.clone(), json!(answer))
        })
        .collect();
    claude_question_round_trip(input, selections, [(3, custom)].into(), expected.into()).await;
}

async fn claude_question_round_trip(
    input: serde_json::Value,
    selections: Vec<Vec<String>>,
    written: std::collections::BTreeMap<usize, String>,
    expected: serde_json::Value,
) {
    let fake = crate::support::fake::Fake::claude(&[]);
    let steps = [
        json!({"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}),
        json!({"emit": {"type": "control_response", "response": {"subtype": "success", "request_id": "mc_1", "response": {}}}}),
        json!({"expect_stdin": {"type": "user"}}),
        json!({"emit": {"type": "control_request", "request_id": "question-1", "request": {
            "subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": input}}}),
        json!({"expect_stdin": {"type": "control_response", "response": {
            "subtype": "success", "request_id": "question-1", "response": {
                "behavior": "allow", "updatedInput": {"questions": input["questions"],
                    "answers": expected}}}}}),
        json!({"emit": {"type": "assistant", "message": {"id": "answered", "role": "assistant",
            "content": [{"type": "text", "text": "Records preserved."}]}}}),
        json!({"emit": {"type": "result", "subtype": "success", "is_error": false}}),
    ];
    std::fs::write(
        fake.scenario_path(1),
        steps
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-question", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "ask-question", &session, "Check the records")
        .await
        .unwrap();
    let waiting = follower
        .until("the long question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let question = waiting.session.pending_question.as_ref().unwrap();
    for (question, native) in question
        .questions
        .iter()
        .zip(input["questions"].as_array().unwrap())
    {
        assert_eq!(question.prompt, native["question"]);
    }
    let answers: serde_json::Map<String, serde_json::Value> = question
        .questions
        .iter()
        .zip(selections)
        .map(|(question, choices)| (question.id.clone(), json!(choices)))
        .collect();
    let custom: serde_json::Map<String, serde_json::Value> = written
        .into_iter()
        .map(|(index, text)| (question.questions[index].id.clone(), json!(text)))
        .collect();
    let max = 64 * 1024 * 1024_u64;
    let stream = tokio::net::UnixStream::connect(flow.daemon.endpoint().socket)
        .await
        .unwrap();
    let mut raw = crate::transport::Raw::over(Box::new(stream)).await;
    raw.hello("oversized-question-answer").await;
    let mut header = vec![0x81, 0xff];
    header.extend_from_slice(&(max + 1).to_be_bytes());
    header.extend_from_slice(&[0; 4]);
    tokio::io::AsyncWriteExt::write_all(raw.ws.get_mut(), &header)
        .await
        .unwrap();
    let (reason, message, code) = raw.bye().await;
    assert_eq!((reason.as_str(), code), ("limit_exceeded", Some(4400)));
    assert!(
        message.ends_with(&format!("ws_message_bytes={max}, asked for {}", max + 1)),
        "{message}"
    );
    let client = flow.daemon.connect().await;
    let reconnected = Follower::new(&client, &session).await;
    assert_eq!(
        reconnected.value.session.pending_question.as_ref(),
        Some(question)
    );
    command::<SessionsAnswer>(
        &client,
        "answer-question",
        json!({
            "sessionId": session, "runId": waiting.run_id, "requestId": question.request_id,
            "reply": {"kind": "answered", "answers": answers, "custom": custom}
        }),
    )
    .await
    .unwrap();
    let answered = follower
        .until("Claude to consume the exact answer key", |value| {
            idle(value) && texts(value, "assistant") == ["Records preserved."]
        })
        .await;
    assert!(answered.session.pending_question.is_none());
    let responses: Vec<_> = stdin(&flow.fake.log())
        .into_iter()
        .filter(|line| line["type"] == "control_response")
        .collect();
    assert_eq!(responses.len(), 1);
    assert_eq!(
        responses[0]["response"]["response"]["updatedInput"]["answers"],
        expected
    );
}

fn interrupted(value: &HostSession) -> bool {
    value.session.blocks.iter().any(|block| match &**block {
        Block::System(system) => system.notice == Some(NoticeKind::Interrupt),
        _ => false,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn kill9_mid_turn_interrupts_and_continues() {
    let mut flow = Flow::start(&["flow/midturn.jsonl", "flow/continue.jsonl"]);
    let session = {
        let client = flow.daemon.connect().await;
        let project = flow.open_project(&client).await;
        let session = create(&client, "create-1", &project).await;
        let mut follower = Follower::new(&client, &session).await;
        send(&client, "send-1", &session, "Count").await.unwrap();
        follower
            .until("the counting to stream", |value| {
                texts(value, "assistant") == ["Counting: 1, 2,"]
            })
            .await;
        session
    };
    let log = flow
        .fake
        .wait("the grandchild", |log| grandchildren(log).len() == 1)
        .await;
    let fake = crate::support::fake::starts(&log)[0].pid;
    let grandchild = grandchildren(&log)[0];
    assert!(
        alive(grandchild),
        "the grandchild must run before the kill, or this case proves nothing"
    );

    flow.daemon.kill9();
    for pid in [fake, grandchild] {
        assert!(
            gone_within(pid, DAEMON_WAIT),
            "pid {pid} of the harness tree survived the daemon's kill"
        );
    }

    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the continue to settle idle", |value| {
            idle(value) && texts(value, "assistant").last().map(String::as_str) == Some("3, 4, 5.")
        })
        .await;
    assert!(interrupted(value), "no interrupted notice: {value:#?}");
    assert_eq!(texts(value, "user"), ["Count", CONTINUE]);
    assert_eq!(
        texts(value, "assistant"),
        ["Counting: 1, 2,", "3, 4, 5."],
        "the history from before the kill is gone"
    );

    let log = flow.fake.log();
    let starts = crate::support::fake::starts(&log);
    assert_eq!(starts.len(), 2, "{log:#?}");
    let resume = ["--resume".to_owned(), CONVERSATION.to_owned()];
    assert!(
        args_contain(&starts[1].args, &resume),
        "{:?}",
        starts[1].args
    );
    assert_eq!(user_texts(&log), ["Count", CONTINUE]);
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_command_replays_its_receipt() {
    let flow = Flow::start(&["flow/two_turns.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    let (first, second) = tokio::join!(
        send(&client, "send-1", &session, "First"),
        send(&client, "send-1", &session, "First"),
    );
    let first = first.unwrap();
    assert_eq!(second.unwrap(), first);
    follower
        .until("the first turn to settle", |value| {
            idle(value) && texts(value, "assistant") == ["One."]
        })
        .await;
    let again = send(&client, "send-1", &session, "First").await.unwrap();
    assert_eq!(again, first, "a retry answers with the stored receipt");

    send(&client, "send-2", &session, "Second").await.unwrap();
    let value = follower
        .until("the second turn to settle", |value| {
            idle(value) && texts(value, "assistant") == ["One.", "Two."]
        })
        .await;
    assert_eq!(texts(value, "user"), ["First", "Second"]);
    assert_eq!(user_texts(&flow.fake.log()), ["First", "Second"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_payload_under_one_command_id_conflicts() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower.until("the turn to settle", settled_hello).await;
    match send(&client, "send-1", &session, "Something else").await {
        Err(CallError::Server(error)) => {
            assert_eq!(error.code, ErrorCode::Conflict, "{error:?}");
            assert_eq!(error.reason.as_deref(), Some("command_signature_mismatch"));
        }
        other => panic!("a reused id with other input must conflict, got {other:?}"),
    }
    assert_eq!(user_texts(&flow.fake.log()), ["Say hello"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn harness_children_see_no_agent_or_herdr_markers() {
    let flow = Flow::with_env(
        &["flow/turn.jsonl"],
        &[("CLAUDECODE", "1"), ("HERDR_PANE_ID", "x")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower.until("the turn to settle", settled_hello).await;
    let starts = flow.fake.starts();
    let env = &starts[0].env;
    assert_eq!(env.get("CLAUDECODE"), None, "{env:?}");
    assert_eq!(env.get("HERDR_PANE_ID"), None, "{env:?}");
    assert_eq!(env.get("MINICODE_HOST").map(String::as_str), Some("1"));
    assert_eq!(
        env.get("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS")
            .map(String::as_str),
        Some("1")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn models_list_serves_claudes_catalog() {
    let flow = Flow::with_fake(
        crate::support::fake::Fake::claude(&[]).with_catalog("claude/22-catalog.jsonl"),
        &[],
    );
    let client = flow.daemon.connect().await;
    let params = || ModelsListParams {
        project_id: None,
        harnesses: Some(vec![HarnessId::new("claude")]),
    };
    let first = client.call::<ModelsList>(params()).await.unwrap();
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    let ids: Vec<(&str, Option<&str>)> = first.models[&HarnessId::new("claude")]
        .iter()
        .map(|model| (model.id.as_str(), model.native_id.as_deref()))
        .collect();
    assert_eq!(
        ids,
        [
            ("claude:opus", Some("opus")),
            ("claude:sonnet", Some("sonnet")),
            ("claude:haiku", Some("haiku")),
        ]
    );
    let second = client.call::<ModelsList>(params()).await.unwrap();
    assert_eq!(second, first);
    assert_eq!(
        flow.fake.catalog_starts().len(),
        1,
        "the catalog wasn't kept"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_process_logs_its_session() {
    use crate::support::logs::{of, read_folder};

    let mut flow = Flow::start(&["flow/turn.jsonl", "flow/replaced.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower.until("the first turn", settled_hello).await;
    let configure = json!({ "sessionId": session, "model": "claude:opus-5",
        "runtimeMode": "supervised" });
    command::<SessionsConfigure>(&client, "configure-1", configure)
        .await
        .unwrap();
    send(&client, "send-2", &session, "Say hello again")
        .await
        .unwrap();
    follower
        .until("the turn on the replacement", |value| {
            idle(value) && texts(value, "assistant").contains(&"Hello again.".to_owned())
        })
        .await;
    let starts = flow.fake.starts();
    assert_eq!(starts.len(), 2);
    let pid = rustix::process::Pid::from_raw(starts[1].pid as i32).unwrap();
    let group = rustix::process::getpgid(Some(pid))
        .unwrap()
        .as_raw_nonzero()
        .get() as u32;
    drop((follower, client));
    flow.daemon.stop();

    let records = read_folder(&flow.daemon.data("logs"));
    let spawned = of(&records, "process.spawned");
    let replacement = spawned
        .iter()
        .find(|record| record["pgid"] == group)
        .unwrap_or_else(|| panic!("no spawn in group {group}: {spawned:#?}"));
    assert_eq!(replacement["session_id"], session.as_str());
    assert_eq!(replacement["harness"], "claude");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_joins_its_records_from_command_to_process_and_keeps_no_text() {
    use crate::support::logs::{of, read_folder};

    const PROMPT: &str = "Say hello PROMPT-SENTINEL-51c";
    let mut flow = Flow::with_env(&["flow/turn_sentinel.jsonl"], &[("MINICODE_LOG", "trace")]);
    let client = flow.daemon.connect().await;
    let connection_id = client.welcome().connection_id.clone().unwrap();
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, PROMPT).await.unwrap();
    let run_id = follower
        .until("the turn to settle idle with the reply", settled_hello)
        .await
        .run_id
        .clone()
        .unwrap();
    let pid = flow.fake.starts()[0].pid;
    let group = rustix::process::getpgid(Some(rustix::process::Pid::from_raw(pid as i32).unwrap()))
        .unwrap()
        .as_raw_nonzero()
        .get() as u32;
    drop((follower, client));
    flow.daemon.stop();

    let records = read_folder(&flow.daemon.data("logs"));
    let one = |event: &str, matches: &dyn Fn(&serde_json::Value) -> bool| {
        of(&records, event)
            .into_iter()
            .find(|record| matches(record))
            .unwrap_or_else(|| panic!("no matching {event}: {records:#?}"))
    };
    let command = one("command.completed", &|record| {
        record["command_id"] == "send-1"
    });
    assert_eq!(command["connection_id"], connection_id.as_str());
    assert_eq!(command["method"], "sessions.send");
    let in_turn = |event: &str| {
        one(event, &|record| {
            record["session_id"] == session.as_str() && record["turn_id"] == run_id.as_str()
        })
    };
    for event in ["turn.dispatched", "turn.accepted", "turn.settled"] {
        assert_eq!(in_turn(event)["harness"], "claude", "{event}");
    }
    assert_eq!(in_turn("turn.accepted")["outcome"], "accepted");
    assert_eq!(in_turn("turn.settled")["outcome"], "completed");
    let spawned = one("process.spawned", &|record| record["pgid"] == group);
    assert_eq!(spawned["session_id"], session.as_str());
    assert_eq!(spawned["harness"], "claude");
    let launch = spawned["launch_id"].as_str().unwrap();
    let exited = one("process.exited", &|record| record["launch_id"] == launch);
    assert_eq!(exited["session_id"], session.as_str());
    one("harness.opened", &|record| {
        record["session_id"] == session.as_str()
    });

    let mut text = String::new();
    for name in ["host.log", "host.log.1", "host.log.2", "host.log.3"] {
        text.push_str(
            &std::fs::read_to_string(flow.daemon.data("logs").join(name)).unwrap_or_default(),
        );
    }
    assert!(
        !text.contains("PROMPT-SENTINEL"),
        "the prompt reached the log"
    );
    assert!(!text.contains("Hello, world."), "the reply reached the log");
    assert!(!text.contains("\"t\":\"req\""), "a frame reached the log");
}
