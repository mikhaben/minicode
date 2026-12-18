use serde_json::json;

use super::*;
use minicode_kernel::error::{BackendError, ErrorCode};

struct NoItems;

impl LinkedItemCheck for NoItems {
    fn parse(&self, _url: &str) -> Option<minicode_protocol::sessions::LinkedWorkItem> {
        None
    }
}

fn parsed(method: &str, params: Value) -> ParsedCommand {
    parse_command(method, params).unwrap_or_else(|error| panic!("{method}: {error}"))
}

#[test]
fn signature_ignores_map_order_and_absent_optionals() {
    let create = |settings: Value, extra: Value| {
        let mut params = json!({
            "projectId": "p1",
            "harness": "claude",
            "model": "claude:sonnet",
            "modelSettings": settings,
            "runtimeMode": "supervised",
        });
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        command_signature(&parsed(SessionsCreate::NAME, params))
    };
    let ordered = create(json!({ "effort": "high", "thinking": "on" }), json!({}));
    assert_eq!(
        ordered,
        create(json!({ "thinking": "on", "effort": "high" }), json!({}))
    );
    assert_eq!(
        create(json!({}), json!({})),
        create(json!({}), json!({ "initialMessage": null }))
    );
    assert_ne!(
        ordered,
        create(json!({ "effort": "low", "thinking": "on" }), json!({}))
    );

    let send = |params: Value| command_signature(&parsed(SessionsSend::NAME, params));
    let plain = send(json!({ "sessionId": "s1", "text": "hi" }));
    assert_eq!(
        plain,
        send(json!({ "text": "hi", "attachments": [], "sessionId": "s1" }))
    );
    assert_ne!(plain, send(json!({ "sessionId": "s1", "text": "hi!" })));

    let ids = SessionCancelParams {
        app: None,
        session_id: "s1".into(),
        run_id: Some("r1".into()),
        agents: None,
    };
    assert_ne!(
        signature(SessionsCancel::NAME, &ids),
        signature("sessions.other", &ids)
    );
}

#[test]
fn a_selector_changes_the_signature_and_its_resolution_does_not() {
    let plain = json!({ "projectId": "p1", "harness": "claude", "model": "m",
        "runtimeMode": "supervised" });
    let unselected = command_signature(&parsed(SessionsCreate::NAME, plain.clone()));
    let mut selected = plain;
    selected["worktreeCwd"] = json!("/repo-feature");
    let mut command = parsed(SessionsCreate::NAME, selected);
    let requested = command_signature(&command);
    assert_ne!(requested, unselected);
    let ParsedCommand::Create(create) = &mut command else {
        panic!("a create parses as a create");
    };
    create.selected = Some(SelectedCheckout {
        project_cwd: "/repo".to_owned(),
        cwd: "/repo-feature".to_owned(),
    });
    assert_eq!(command_signature(&command), requested);
}

#[test]
fn question_replies_accept_long_harness_keys_and_request_ids() {
    let key = "界".repeat(600);
    for reply in [
        json!({"kind": "answered", "answers": {(&key): ["yes"]}}),
        json!({"kind": "answered", "answers": {}, "custom": {(&key): "my answer"}}),
    ] {
        parsed(
            SessionsAnswer::NAME,
            json!({
                "sessionId": "s1", "runId": "r1", "requestId": key, "reply": reply
            }),
        );
    }
    parsed(
        SessionsKeepQuestionOpen::NAME,
        json!({
            "sessionId": "s1", "runId": "r1", "requestId": key
        }),
    );
    parsed(
        SessionsApprove::NAME,
        json!({
            "sessionId": "s1", "runId": "r1", "requestId": key, "decision": "allow"
        }),
    );
    let many: serde_json::Map<String, Value> = (0..51)
        .map(|index| (format!("q{index}"), json!(vec!["option"; 51])))
        .collect();
    parsed(
        SessionsAnswer::NAME,
        json!({"sessionId": "s1", "runId": "r1", "requestId": "request",
        "reply": {"kind": "answered", "answers": many}}),
    );
    parsed(
        SessionsAnswer::NAME,
        json!({"sessionId": "s1", "runId": "r1", "requestId": "opaque\0id",
        "reply": {"kind": "skipped"}}),
    );
}

#[test]
fn question_reply_keys_are_bounded_by_harness_records() {
    for length in [HARNESS_ID_CHARS, HARNESS_ID_CHARS + 1] {
        for written in [false, true] {
            let key = "q".repeat(length as usize);
            let reply = if written {
                QuestionReply::Answered {
                    answers: BTreeMap::new(),
                    custom: BTreeMap::from([(key, "yes".into())]),
                    files: BTreeMap::new(),
                }
            } else {
                QuestionReply::Answered {
                    answers: BTreeMap::from([(key, vec!["yes".into()])]),
                    custom: BTreeMap::new(),
                    files: BTreeMap::new(),
                }
            };
            let result = super::validate::reply(&reply);
            if length == HARNESS_ID_CHARS {
                result.unwrap();
            } else {
                let error = BackendError::from(result.unwrap_err());
                assert_eq!(error.code, ErrorCode::LimitExceeded);
                let limit = error.limit.unwrap();
                assert_eq!(limit.name, "answer_key_chars");
                assert_eq!(limit.max, HARNESS_ID_CHARS);
                assert_eq!(limit.actual, length);
                assert!(error.message.ends_with(&format!(
                    "answer_key_chars={HARNESS_ID_CHARS}, asked for {length}"
                )));
            }
        }
    }
}

#[test]
fn invalid_commands_are_refused_with_their_code() {
    let create = json!({ "projectId": "p1", "harness": "claude", "model": "m",
        "runtimeMode": "supervised" });
    let with = |base: &Value, patch: Value| {
        let mut params = base.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        params
    };
    let send = json!({ "sessionId": "s1", "text": "hi" });
    let answer = json!({ "sessionId": "s1", "runId": "r1", "requestId": "q1",
        "reply": { "kind": "skipped" } });
    let settings: serde_json::Map<String, Value> =
        (0..21).map(|n| (format!("k{n}"), json!("v"))).collect();

    let cases: Vec<(&str, Value, ErrorCode, Option<&str>)> = vec![
        (
            "sessions.rename",
            json!({ "sessionId": "s1" }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsSend::NAME,
            json!({ "sessionId": "s1", "text": "  " }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsSend::NAME,
            json!({ "sessionId": "s1", "text": "a\u{0}b" }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsSend::NAME,
            json!({ "sessionId": "", "text": "hi" }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsSend::NAME,
            with(&send, json!({ "text": "x".repeat(256_001) })),
            ErrorCode::LimitExceeded,
            Some("prompt_chars"),
        ),
        (
            SessionsSend::NAME,
            with(&send, json!({ "sessionId": "s".repeat(129) })),
            ErrorCode::LimitExceeded,
            Some("session_id_chars"),
        ),
        (
            SessionsSend::NAME,
            with(
                &send,
                json!({ "attachments": [{ "blobId": "b1", "path": "/tmp/a",
            "name": "a", "mimeType": "text/plain", "kind": "file", "size": 1 }] }),
            ),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsSend::NAME,
            with(
                &send,
                json!({ "attachments": [{ "path": "relative/a",
            "name": "a", "mimeType": "text/plain", "kind": "file", "size": 1 }] }),
            ),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "harness": "Cursor!" })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "runtimeMode": "yolo" })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "agentMode": "boss" })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "model": "m".repeat(201) })),
            ErrorCode::LimitExceeded,
            Some("model_chars"),
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "modelSettings": settings })),
            ErrorCode::LimitExceeded,
            Some("model_settings"),
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "modelSettings": { "1x": "v" } })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "initialMessage": { "text": "" } })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "worktreeCwd": "/repo\u{0}x" })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsCreate::NAME,
            with(&create, json!({ "worktreeCwd": "/".repeat(4097) })),
            ErrorCode::LimitExceeded,
            Some("worktree_cwd_chars"),
        ),
        (
            SessionsCancel::NAME,
            json!({ "runId": "r1" }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsApprove::NAME,
            json!({ "sessionId": "s1", "runId": "r1", "requestId": "q1",
            "decision": "cancelled" }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsAnswer::NAME,
            with(&answer, json!({ "reply": { "kind": "later" } })),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsAnswer::NAME,
            with(
                &answer,
                json!({ "reply": { "kind": "answered", "answers": {}, "custom": {"q": "a".repeat(10_001)} } }),
            ),
            ErrorCode::LimitExceeded,
            Some("answer_chars"),
        ),
    ];
    let unregistered = parsed(
        SessionsCreate::NAME,
        with(&create, json!({ "harness": "cursor" })),
    );
    let refused = BackendError::from(
        check_registered(&unregistered, &NoItems, &|id| id.as_str() == "claude")
            .expect_err("cursor is registered by no integration"),
    );
    assert_eq!(refused.code, ErrorCode::BadRequest, "{}", refused.message);
    for (method, params, code, limit) in cases {
        let error = BackendError::from(
            parse_command(method, params.clone())
                .expect_err(&format!("{method} {params:.200} was admitted")),
        );
        assert_eq!(
            error.code, code,
            "{method} {params:.200}: {}",
            error.message
        );
        assert_eq!(
            error.limit.as_ref().map(|limit| limit.name.as_str()),
            limit,
            "{method} {params:.200}"
        );
    }

    parsed(
        SessionsCreate::NAME,
        with(
            &create,
            json!({ "modelSettings": { "effort": "high" },
        "initialMessage": { "text": "hi" } }),
        ),
    );
    parsed(
        SessionsSend::NAME,
        with(
            &send,
            json!({ "text": "", "attachments": [{ "blobId": "b1",
        "name": "a.png", "mimeType": "image/png", "kind": "image", "size": 1 }] }),
        ),
    );
    parsed(
        SessionsCancel::NAME,
        json!({ "sessionId": "s1", "runId": "r1" }),
    );
    parsed(SessionsCancel::NAME, json!({ "sessionId": "s1" }));
    parsed(
        SessionsApprove::NAME,
        json!({ "sessionId": "s1", "runId": "r1", "requestId": "q1", "decision": "deny" }),
    );
    parsed(
        SessionsAnswer::NAME,
        with(
            &answer,
            json!({ "reply": { "kind": "answered",
        "answers": { "q": ["a"] }, "custom": { "q": "mine" } } }),
        ),
    );
}

#[test]
fn phase_two_commands_check_their_params() {
    let note = json!({ "id": "n", "slug": "n", "title": "N", "body": "B" });
    let refused: Vec<(&str, Value, ErrorCode, Option<&str>)> = vec![
        (
            SessionsDraft::NAME,
            json!({ "sessionId": "s1", "text": " " }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsSend::NAME,
            json!({ "sessionId": "s1", "text": "", "presentation": { "ciContext": "x" } }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsUsageLimitUpdate::NAME,
            json!({ "sessionId": "s1" }),
            ErrorCode::BadRequest,
            None,
        ),
        (
            SessionsKeepQuestionOpen::NAME,
            json!({ "sessionId": "s1", "runId": "r1" }),
            ErrorCode::BadRequest,
            None,
        ),
    ];
    for (method, params, code, limit) in refused {
        let error = BackendError::from(
            parse_command(method, params.clone())
                .expect_err(&format!("{method} {params:.200} was admitted")),
        );
        assert_eq!(error.code, code, "{method}: {}", error.message);
        assert_eq!(
            error.limit.as_ref().map(|limit| limit.name.as_str()),
            limit,
            "{method}"
        );
    }

    parsed(
        SessionsSend::NAME,
        json!({ "sessionId": "s1", "text": "", "presentation": { "noteCard": note } }),
    );
    parsed(
        SessionsSend::NAME,
        json!({ "sessionId": "s1", "text": "", "draftBlockId": "d" }),
    );
    parsed(
        SessionsUsageLimitUpdate::NAME,
        json!({ "sessionId": "s1", "dismiss": true }),
    );
}

fn client(kind: ClientKind, device: Option<&str>) -> ClientInfo {
    ClientInfo {
        id: minicode_kernel::ClientId("client".to_owned()),
        kind,
        name: "test".to_owned(),
        app: Some(AppId::MINICODE),
        features: Vec::new(),
        connected_at: 0,
        focused_at: None,
        window: None,
        via: minicode_runtime::Via::Socket,
        device: device.map(str::to_owned),
    }
}

#[test]
fn a_connections_origin_is_its_hello_kind_and_paired_device() {
    let origin = |kind, device_id: Option<&str>| {
        Some(AttachmentOrigin {
            kind,
            device_id: device_id.map(str::to_owned),
        })
    };
    let cases = [
        (ClientKind::Desktop, None, origin(DeviceKind::Desktop, None)),
        (
            ClientKind::Mobile,
            Some("phone"),
            origin(DeviceKind::Mobile, Some("phone")),
        ),
        (
            ClientKind::Web,
            Some("tab"),
            origin(DeviceKind::Web, Some("tab")),
        ),
        (ClientKind::Cli, None, None),
        (ClientKind::Agent, None, None),
        (ClientKind::Bridge, None, None),
        (ClientKind::Unknown, None, None),
        (
            ClientKind::Unknown,
            Some("new"),
            origin(DeviceKind::Unknown, Some("new")),
        ),
    ];
    for (kind, device, expected) in cases {
        assert_eq!(origin_of(&client(kind, device)), expected, "{kind:?}");
    }
}

fn commands_with_a_file() -> [(&'static str, Value); 9] {
    let file = json!({ "path": "/repo/a.txt", "name": "a.txt", "mimeType": "text/plain",
        "kind": "file", "size": 1, "origin": { "kind": "desktop", "deviceId": "forged" } });
    let message = json!({ "sessionId": "s1", "text": "Look", "attachments": [file] });
    let mut queue_update = message.clone();
    queue_update["queueId"] = json!("q1");
    let reply = json!({ "kind": "answered", "answers": { "q": [] }, "custom": { "q": "See" },
        "files": { "q": [file] } });
    [
        (
            SessionsCreate::NAME,
            json!({ "projectId": "p1", "harness": "claude", "model": "claude:sonnet",
                "runtimeMode": "supervised", "initialMessage": message }),
        ),
        (SessionsSend::NAME, message.clone()),
        (SessionsDraft::NAME, message.clone()),
        (SessionsEditLastTurn::NAME, message.clone()),
        (SessionsQueue::NAME, message.clone()),
        (SessionsSteer::NAME, message),
        (SessionsQueueUpdate::NAME, queue_update),
        (
            SessionsAnswer::NAME,
            json!({ "sessionId": "s1", "runId": "r1", "requestId": "q1", "reply": reply }),
        ),
        (
            SessionsNativeAgentsAnswer::NAME,
            json!({ "sessionId": "s1", "agentId": "a1", "executionId": "e1",
                "requestId": "q1", "reply": reply }),
        ),
    ]
}

#[test]
fn every_file_a_command_brings_in_takes_its_connections_origin() {
    let phone = AttachmentOrigin {
        kind: DeviceKind::Mobile,
        device_id: Some("phone".to_owned()),
    };
    for (method, params) in commands_with_a_file() {
        for origin in [Some(&phone), None] {
            let mut command = parsed(method, params.clone());
            assert_eq!(command.attachments().len(), 1, "{method}");
            command.stamp_origin(origin);
            assert!(
                command
                    .attachments()
                    .iter()
                    .all(|file| file.origin.as_ref() == origin),
                "{method} {origin:?}"
            );
        }
    }
}

#[test]
fn a_forwarded_commands_files_carry_the_callers_origin_and_nothing_else() {
    let desktop = AttachmentOrigin {
        kind: DeviceKind::Desktop,
        device_id: None,
    };
    let callers = [
        (client(ClientKind::Desktop, None), Some(&desktop)),
        (client(ClientKind::Cli, None), None),
    ];
    for (method, params) in commands_with_a_file() {
        for (caller, origin) in &callers {
            let command = parsed(method, forwarded_with_origin(caller, params.clone()));
            assert_eq!(command.attachments().len(), 1, "{method}");
            assert!(
                command
                    .attachments()
                    .iter()
                    .all(|file| file.origin.as_ref() == *origin),
                "{method} {:?}",
                caller.kind
            );
        }
    }
}

#[test]
fn only_a_bridges_files_keep_the_origin_they_carry() {
    let carried = AttachmentOrigin {
        kind: DeviceKind::Desktop,
        device_id: Some("forged".to_owned()),
    };
    let phone = AttachmentOrigin {
        kind: DeviceKind::Mobile,
        device_id: Some("phone".to_owned()),
    };
    let cases = [
        (Some(client(ClientKind::Bridge, None)), Some(&carried)),
        (
            Some(client(ClientKind::Mobile, Some("phone"))),
            Some(&phone),
        ),
        (Some(client(ClientKind::Cli, None)), None),
        (None, None),
    ];
    for (method, params) in commands_with_a_file() {
        for (caller, origin) in &cases {
            let mut command = parsed(method, params.clone());
            command.stamp_origin_from(caller.as_ref());
            assert!(
                command
                    .attachments()
                    .iter()
                    .all(|file| file.origin.as_ref() == *origin),
                "{method} {:?}",
                caller.as_ref().map(|caller| caller.kind)
            );
        }
    }
}
