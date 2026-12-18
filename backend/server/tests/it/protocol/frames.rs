use minicode_kernel::error::BackendError;
use minicode_protocol::frames::hello_protocol;
use minicode_protocol::{
    ByeReason, ClientFrame, ClientKind, EndReason, ErrorCode, HarnessId, Hello, HelloClient,
    LimitInfo, Outcome, Part, ServerFrame,
};
use serde_json::{Value, json};

use crate::support::schema::{Schemas, assert_frame};

fn client_frames() -> Vec<(Value, ClientFrame)> {
    vec![
        (
            json!({ "t": "hello", "protocol": 1, "client": { "id": "c1", "kind": "cli", "name": "minicode-host api" } }),
            ClientFrame::Hello(Hello {
                protocol: 1,
                client: HelloClient {
                    id: "c1".to_owned(),
                    kind: ClientKind::Cli,
                    name: "minicode-host api".to_owned(),
                    app: None,
                    device: None,
                    version: None,
                    stamp: None,
                },
                features: Vec::new(),
                grant: None,
                dial: None,
            }),
        ),
        (
            json!({ "t": "req", "id": 7, "method": "sessions.send", "params": { "text": "hi" }, "commandId": "cmd-1", "env": "env-2" }),
            ClientFrame::Req {
                id: 7,
                method: "sessions.send".to_owned(),
                params: json!({ "text": "hi" }),
                command_id: Some("cmd-1".to_owned()),
                env: Some("env-2".to_owned()),
                have: None,
            },
        ),
        (
            json!({ "t": "req", "id": 8, "method": "backend.describe", "params": null }),
            ClientFrame::Req {
                id: 8,
                method: "backend.describe".to_owned(),
                params: Value::Null,
                command_id: None,
                env: None,
                have: None,
            },
        ),
        (
            json!({ "t": "cancel", "id": 7 }),
            ClientFrame::Cancel { id: 7 },
        ),
        (
            json!({ "t": "sub", "id": 9, "topic": "session", "params": { "sessionId": "s1" }, "cursor": "c-5", "env": "env-2" }),
            ClientFrame::Sub {
                id: 9,
                topic: "session".to_owned(),
                params: json!({ "sessionId": "s1" }),
                cursor: Some("c-5".to_owned()),
                env: Some("env-2".to_owned()),
                have: None,
            },
        ),
        (
            json!({ "t": "sub", "id": 10, "topic": "backend.status", "params": {} }),
            ClientFrame::Sub {
                id: 10,
                topic: "backend.status".to_owned(),
                params: json!({}),
                cursor: None,
                env: None,
                have: None,
            },
        ),
        (
            json!({ "t": "unsub", "id": 9 }),
            ClientFrame::Unsub { id: 9 },
        ),
    ]
}

fn server_frames() -> Vec<(Value, ServerFrame)> {
    vec![
        (
            json!({ "t": "res", "id": 7, "ok": { "revision": 3 } }),
            ServerFrame::res(7, Outcome::Ok(json!({ "revision": 3 }))),
        ),
        (
            json!({ "t": "res", "id": 8, "ok": null }),
            ServerFrame::res(8, Outcome::Ok(Value::Null)),
        ),
        (
            json!({ "t": "res", "id": 9, "err": {
                "code": "limit_exceeded", "reason": "too_many", "message": "too many entries: entries=500, asked for 501",
                "retryable": false, "uncertain": true, "limit": { "name": "entries", "max": 500, "actual": 501 }
            } }),
            ServerFrame::res(
                9,
                Outcome::Err(BackendError {
                    code: ErrorCode::LimitExceeded,
                    reason: Some("too_many".to_owned()),
                    message: "too many entries: entries=500, asked for 501".to_owned(),
                    retryable: false,
                    uncertain: true,
                    limit: Some(Box::new(LimitInfo {
                        name: "entries".to_owned(),
                        max: 500,
                        actual: 501,
                    })),
                    current: None,
                }),
            ),
        ),
        (
            json!({ "t": "res", "id": 10, "err": { "code": "not_found", "message": "no session s1", "retryable": false, "uncertain": false } }),
            ServerFrame::res(
                10,
                Outcome::Err(BackendError::new(ErrorCode::NotFound, "no session s1")),
            ),
        ),
        (
            json!({ "t": "snap", "id": 9, "data": { "status": "idle" }, "cursor": "boot.1" }),
            ServerFrame::snap(9, json!({ "status": "idle" }), "boot.1".to_owned()),
        ),
        (
            json!({ "t": "evt", "id": 9, "data": [1, 2], "cursor": "boot.2" }),
            ServerFrame::evt(9, json!([1, 2]), "boot.2".to_owned()),
        ),
        (
            json!({ "t": "end", "id": 9, "reason": "overflow", "resumeCursor": "boot.2" }),
            ServerFrame::End {
                id: 9,
                reason: EndReason::Overflow,
                resume_cursor: Some("boot.2".to_owned()),
                error: None,
            },
        ),
        (
            json!({ "t": "end", "id": 11, "reason": "environment_offline" }),
            ServerFrame::End {
                id: 11,
                reason: EndReason::EnvironmentOffline,
                resume_cursor: None,
                error: None,
            },
        ),
        (
            json!({ "t": "part", "of": 3, "index": 0, "count": 2, "chunk": "{\"t\":\"res\"," }),
            ServerFrame::Part(Part {
                of: 3,
                index: 0,
                count: 2,
                chunk: "{\"t\":\"res\",".to_owned(),
                id: None,
            }),
        ),
        (
            json!({ "t": "bye", "reason": "protocol_mismatch", "message": "this daemon speaks protocol 1", "supported": [1] }),
            ServerFrame::Bye {
                reason: ByeReason::ProtocolMismatch,
                message: "this daemon speaks protocol 1".to_owned(),
                supported: vec![1],
            },
        ),
    ]
}

#[test]
fn every_frame_matches_its_hand_written_json() {
    for (json, frame) in client_frames() {
        assert_eq!(
            serde_json::from_value::<ClientFrame>(json.clone()).unwrap(),
            frame
        );
        assert_eq!(serde_json::to_value(&frame).unwrap(), json);
    }
    for (json, frame) in server_frames() {
        assert_eq!(
            serde_json::from_value::<ServerFrame>(json.clone()).unwrap(),
            frame
        );
        assert_eq!(serde_json::to_value(&frame).unwrap(), json);
    }
}

fn with_unknown_fields(mut json: Value, pointers: &[&str]) -> Value {
    for pointer in pointers {
        json.pointer_mut(pointer)
            .and_then(Value::as_object_mut)
            .unwrap_or_else(|| panic!("no object at {pointer:?}"))
            .insert("fromTheFuture".to_owned(), json!({ "nested": [1] }));
    }
    json
}

#[test]
fn unknown_fields_are_ignored_everywhere() {
    for (json, frame) in client_frames() {
        let pointers: &[&str] = match &frame {
            ClientFrame::Hello(_) => &["", "/client"],
            _ => &[""],
        };
        let json = with_unknown_fields(json, pointers);
        assert_eq!(serde_json::from_value::<ClientFrame>(json).unwrap(), frame);
    }
    for (json, frame) in server_frames() {
        let pointers: &[&str] = match &frame {
            ServerFrame::Res {
                outcome: Outcome::Err(error),
                ..
            } if error.limit.is_some() => &["", "/err", "/err/limit"],
            ServerFrame::Res {
                outcome: Outcome::Err(_),
                ..
            } => &["", "/err"],
            _ => &[""],
        };
        let json = with_unknown_fields(json, pointers);
        assert_eq!(serde_json::from_value::<ServerFrame>(json).unwrap(), frame);
    }
}

#[test]
fn unknown_values_decode_as_unknown() {
    let end: ServerFrame =
        serde_json::from_value(json!({ "t": "end", "id": 1, "reason": "evicted" })).unwrap();
    assert_eq!(
        end,
        ServerFrame::End {
            id: 1,
            reason: EndReason::Unknown,
            resume_cursor: None,
            error: None,
        }
    );
    let bye: ServerFrame = serde_json::from_value(
        json!({ "t": "bye", "reason": "maintenance", "message": "", "supported": [1, 2] }),
    )
    .unwrap();
    assert!(matches!(
        bye,
        ServerFrame::Bye {
            reason: ByeReason::Unknown,
            ..
        }
    ));
    let error: BackendError = serde_json::from_value(json!({
        "code": "quota_exhausted", "message": "", "retryable": true, "uncertain": false
    }))
    .unwrap();
    assert_eq!(error.code, ErrorCode::Unknown);
    let kind: ClientKind = serde_json::from_value(json!("watch")).unwrap();
    assert_eq!(kind, ClientKind::Unknown);
    let harness: HarnessId = serde_json::from_value(json!("cursor")).unwrap();
    assert_eq!(harness, HarnessId::new("cursor"));
}

#[test]
fn a_future_generation_hello_still_names_its_protocol() {
    let text = r#"{"t":"hello","protocol":4,"client":"desktop/2.0","session":{"resume":true}}"#;
    assert!(serde_json::from_str::<ClientFrame>(text).is_err());
    assert_eq!(hello_protocol(text), Some(4));
    assert_eq!(hello_protocol(r#"{"t":"req","id":1,"protocol":1}"#), None);
    assert_eq!(hello_protocol(r#"{"t":"hello","protocol":"1"}"#), None);
}

#[test]
fn every_frame_validates_against_the_schema() {
    for (json, _) in client_frames() {
        assert_frame(&json);
    }
    for (json, _) in server_frames() {
        assert_frame(&json);
    }
}

#[test]
fn the_schema_rejects_broken_frames() {
    let schemas = Schemas::global();
    for broken in [
        json!({ "t": "res", "id": "seven", "ok": 1 }),
        json!({ "t": "res", "id": 7 }),
        json!({ "t": "res", "id": 7, "err": { "code": "not_found" } }),
        json!({ "t": "end", "id": 1 }),
        json!({ "t": "req", "id": 1, "method": 42 }),
        json!({ "t": "hello", "protocol": 1, "client": { "id": "c", "kind": "cli" } }),
        json!({ "t": "welcome", "protocol": 1 }),
        json!({ "t": "nonsense" }),
    ] {
        assert!(
            !schemas.frame_errors(&broken).is_empty(),
            "the schema accepts {broken}"
        );
    }
}
