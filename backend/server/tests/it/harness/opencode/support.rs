use super::*;

pub(super) fn gap_opening(direct: &Direct) -> Vec<Value> {
    let source = direct.lab.scenario("35-resync-idle");
    let text = std::fs::read_to_string(source).expect("scenario");
    let mut steps = Vec::new();
    for line in text.lines() {
        let step: Value = serde_json::from_str(line).expect("step");
        if step.get("pause").is_some() {
            continue;
        }
        let reopened = step.get("sse_wait").is_some() && steps.iter().any(is_sse_close);
        steps.push(step);
        if reopened {
            break;
        }
    }
    steps
}

pub(super) fn is_sse_close(step: &Value) -> bool {
    step.get("sse_close").is_some()
}

pub(super) fn gap_steps(steps: &[Value], direct: &Direct) -> PathBuf {
    let path = direct.lab.path("gap.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&path, lines.join("\n")).expect("gap scenario");
    path
}

pub(super) fn gap_active(direct: &Direct, sessions: Value) -> Vec<Value> {
    gap_http(direct, "/api/session/active", 200, sessions)
}

pub(super) fn gap_page(
    direct: &Direct,
    query: Value,
    data: &[Value],
    next: Option<&str>,
) -> Vec<Value> {
    let mut page = gap_http(direct, "/api/session/ses_1/message", 200, json!(data));
    page[0]["expect_http"]["query"] = query;
    page[1]["http_respond"]["body"]["cursor"] =
        next.map_or_else(|| json!({}), |next| json!({"next": next}));
    page
}

pub(super) fn first_page() -> Value {
    json!({"order": "desc", "limit": "50"})
}

pub(super) fn gap_lists(
    direct: &Direct,
    session: &str,
    permissions: Value,
    forms: Value,
) -> Vec<Value> {
    let mut steps = gap_http(
        direct,
        &format!("/api/session/{session}/permission"),
        200,
        permissions,
    );
    steps.extend(gap_http(
        direct,
        &format!("/api/session/{session}/form"),
        200,
        forms,
    ));
    steps
}

pub(super) fn gap_none(direct: &Direct) -> Vec<Value> {
    gap_lists(direct, "ses_1", json!([]), json!([]))
}

pub(super) fn the_prompt() -> Value {
    json!({"id": "msg_prompt", "type": "user", "text": "contract turn", "time": {"created": 1}})
}

pub(super) fn assistant_said(id: &str, text: &str) -> Value {
    json!({"id": id, "type": "assistant", "agent": "build",
        "model": {"id": "gpt-5", "providerID": "openai"},
        "content": [{"type": "text", "text": text}],
        "time": {"created": 2, "streamed": 3, "completed": 3}})
}

pub(super) fn idle_marker(outcome: &str) -> Value {
    json!({"id": format!("msg_idle_{outcome}"), "type": "idle", "outcome": outcome,
        "time": {"created": 4}})
}

pub(super) fn live_end() -> Value {
    json!({"sse_emit": {"type": "session.execution.succeeded", "data": {"sessionID": "ses_1"}}})
}

pub(super) fn permission_asked(session: &str, id: &str) -> Value {
    json!({"id": id, "sessionID": session, "action": "shell", "resources": ["ls"]})
}

pub(super) fn form_asked(session: &str, id: &str) -> Value {
    json!({"id": id, "sessionID": session, "title": "Questions",
        "fields": [{"key": "color", "type": "string", "title": "Color",
            "options": [{"label": "Red", "value": "red"}]}]})
}

pub(super) fn said(signals: &[HarnessSignal]) -> String {
    events(signals)
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) async fn gap_session(
    direct: &Direct,
    steps: &[Value],
    pauses: &str,
) -> (Arc<dyn HarnessSession>, watch::Receiver<Vec<HarnessSignal>>) {
    let scenario = gap_steps(steps, direct);
    let mut req = direct
        .lab
        .request("direct", &scenario, model(), Start::Fresh);
    if !pauses.is_empty() {
        req.env
            .0
            .insert("MINICODE_TEST_PAUSE".into(), pauses.into());
    }
    let opened = open(req).await.expect("open");
    let seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    (session, seen)
}

pub(super) async fn gap_settled(
    seen: &mut watch::Receiver<Vec<HarnessSignal>>,
) -> Vec<HarnessSignal> {
    tokio::time::timeout(TIMEOUT, wait_for(seen, is_settled))
        .await
        .expect("the turn settles")
}

pub(super) fn last_known(signals: &[HarnessSignal]) -> Option<bool> {
    signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::ExecutionState { known, .. } => Some(*known),
        _ => None,
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) enum SteerGap {
    Consumed,
    Admission,
    Pending,
    Running,
    Permission,
    Missing,
    MalformedInbox,
    WrongMessage,
    FailedLookup,
    LiveDelivery,
}

pub(super) fn gap_http(direct: &Direct, path: &str, status: u16, data: Value) -> Vec<Value> {
    vec![
        json!({"expect_http":{"method":"GET","path":path,
        "headers":{"x-opencode-directory":encode(&direct.lab.cwd().to_string_lossy())},
        "auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"}}}),
        json!({"http_respond":{"status":status,"body":{"data":data}}}),
    ]
}

pub(super) fn gap_release(direct: &Direct, name: &str) {
    let release = direct.lab.path(&format!("pause/{name}.release"));
    std::fs::create_dir_all(release.parent().expect("pause folder")).expect("pause folder");
    std::fs::write(release, b"").expect("release gap");
}

pub(super) fn steer_resync_scenario(direct: &Direct, case: SteerGap) -> PathBuf {
    let source = direct.lab.scenario("04-steer");
    let text = std::fs::read_to_string(source).expect("steer scenario");
    let mut steps: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("step"))
        .collect();
    let enqueued = steps
        .iter()
        .position(|step| {
            step.pointer("/sse_emit/type").and_then(Value::as_str) == Some("session.inbox.enqueued")
        })
        .expect("steer admitted");
    let catalog = steps
        .iter()
        .position(|step| {
            step.pointer("/expect_http/path").and_then(Value::as_str) == Some("/api/agent")
        })
        .expect("catalog");
    let catalog = steps[catalog..catalog + 2].to_vec();
    if matches!(case, SteerGap::Admission) {
        let ack = steps[enqueued - 1].clone();
        assert!(ack.get("http_respond").is_some());
        steps.truncate(enqueued - 1);
        steps.extend([
            json!({"sse_close":{}}),
            json!({"sse_wait":{"path":"/api/event"}}),
            json!({"sse_emit":{"type":"session.text.delta","data":{"sessionID":"ses_1","assistantMessageID":"msg_ack","ordinal":0,"delta":"Admission still pending"}}}),
            json!({"pause":"opencode.admission-gap"}),
            ack,
        ]);
    } else {
        steps.truncate(enqueued + 1);
    }
    if matches!(case, SteerGap::Permission) {
        steps.push(json!({"sse_emit":{"type":"permission.asked","data":{"sessionID":"ses_1","id":"per_gap","action":"shell","resources":["ls"]}}}));
    }
    if !matches!(case, SteerGap::Admission) {
        steps.extend([
            json!({"pause":"opencode.steer-gap"}),
            json!({"sse_close":{}}),
            json!({"sse_wait":{"path":"/api/event"}}),
        ]);
    }
    steps.extend(gap_http(direct, "/api/session/active", 200, json!({})));
    let pending = matches!(case, SteerGap::Pending);
    let failed = matches!(
        case,
        SteerGap::Missing
            | SteerGap::MalformedInbox
            | SteerGap::WrongMessage
            | SteerGap::FailedLookup
    );
    let inbox = if pending {
        json!([{"id":"$inboxId","sessionID":"ses_1","type":"user","delivery":"steer","payload":{"text":"contract steer more"},"time":{"created":1}}])
    } else if matches!(case, SteerGap::MalformedInbox) {
        json!({"unexpected":[]})
    } else {
        json!([])
    };
    steps.extend(gap_http(
        direct,
        "/api/session/ses_1/inbox",
        if matches!(case, SteerGap::FailedLookup) {
            503
        } else {
            200
        },
        inbox,
    ));
    if !pending && !matches!(case, SteerGap::MalformedInbox | SteerGap::FailedLookup) {
        let mut lookup = gap_http(
            direct,
            "/api/session/ses_1/message/$inboxId",
            if matches!(case, SteerGap::Missing) {
                404
            } else {
                200
            },
            json!({"id":if matches!(case, SteerGap::WrongMessage) {"msg_wrong"} else {"$inboxId"},"type":"user","text":"contract steer more","time":{"created":1}}),
        );
        if matches!(case, SteerGap::LiveDelivery) {
            steps.push(lookup.remove(0));
            steps.push(json!({"sse_emit":{"type":"session.inbox.delivered","data":{"sessionID":"ses_1","inboxID":"$inboxId"}}}));
            steps.push(json!({"sse_emit":{"type":"session.text.delta","data":{"sessionID":"ses_1","assistantMessageID":"msg_live","ordinal":0,"delta":"Live delivery"}}}));
            steps.push(json!({"pause":"opencode.lookup-race"}));
        }
        steps.extend(lookup);
    }
    if failed {
        let mut withdraw = gap_http(direct, "/api/session/ses_1/inbox/$inboxId", 200, json!({}));
        withdraw[0]["expect_http"]["method"] = json!("DELETE");
        steps.extend(withdraw);
        let mut abort = gap_http(direct, ABORT_PATH, 200, json!({}));
        abort[0]["expect_http"]["method"] = json!("POST");
        steps.extend(abort);
    } else {
        let active = json!({"ses_1":{"type":"retry","attempt":1,"message":"Snapshot retained"}});
        steps.extend(gap_http(
            direct,
            "/api/session/active",
            200,
            if matches!(
                case,
                SteerGap::Consumed | SteerGap::Admission | SteerGap::LiveDelivery
            ) {
                json!({})
            } else {
                active.clone()
            },
        ));
        let idle = matches!(
            case,
            SteerGap::Consumed | SteerGap::Admission | SteerGap::LiveDelivery
        );
        let history = if idle {
            vec![idle_marker("succeeded"), the_prompt()]
        } else {
            vec![the_prompt()]
        };
        steps.extend(gap_page(direct, first_page(), &history, Some("c2")));
        if matches!(case, SteerGap::Permission) {
            steps.extend(gap_lists(
                direct,
                "ses_1",
                json!([permission_asked("ses_1", "per_gap")]),
                json!([]),
            ));
        } else {
            steps.extend(gap_none(direct));
        }
        if matches!(case, SteerGap::LiveDelivery) {
            steps.extend(gap_http(direct, "/api/session/active", 200, active));
        }
        if !matches!(case, SteerGap::Consumed | SteerGap::Admission) {
            if pending {
                steps.push(json!({"pause":"opencode.snapshot-applied"}));
                steps.push(json!({"sse_emit":{"type":"session.execution.succeeded","data":{"sessionID":"ses_1"}}}));
                steps.push(json!({"sse_emit":{"type":"session.text.delta","data":{"sessionID":"ses_1","assistantMessageID":"msg_hold","ordinal":0,"delta":"Still pending"}}}));
            }
            if matches!(case, SteerGap::Permission) {
                let mut reply = gap_http(
                    direct,
                    "/api/session/ses_1/permission/per_gap/reply",
                    200,
                    json!(true),
                );
                reply[0]["expect_http"]["method"] = json!("POST");
                reply[0]["expect_http"]["body"] = json!({"decision":"once"});
                steps.extend(reply);
            } else {
                steps.push(json!({"pause":"opencode.resync-tail"}));
            }
            if pending {
                steps.push(json!({"sse_emit":{"type":"session.inbox.delivered","data":{"sessionID":"ses_1","inboxID":"$inboxId"}}}));
            }
            steps.push(json!({"sse_emit":{"type":"session.execution.succeeded","data":{"sessionID":"ses_1"}}}));
        }
    }
    steps.extend(catalog);
    steps.push(
        json!({"expect_http":{"method":"POST","path":"/api/session/ses_1/prompt",
        "headers":{"x-opencode-directory":encode(&direct.lab.cwd().to_string_lossy())},
        "auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"},
        "body":{"text":"after gap","files":[]}}}),
    );
    steps.push(json!({"http_respond":{"status":200,"body":{"data":{"id":"msg_after"}}}}));
    steps.push(
        json!({"sse_emit":{"type":"session.execution.succeeded","data":{"sessionID":"ses_1"}}}),
    );
    let path = direct.lab.path("steer-resync.jsonl");
    std::fs::write(
        &path,
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .expect("resync scenario");
    path
}
