use super::*;

fn objectives_http(method: &str, path: &str, body: Option<Value>, status: u16) -> Vec<String> {
    let mut request = json!({"method":method,"path":path,
        "headers":{"x-opencode-directory":"$CWD_ENC"},
        "auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"}});
    if let Some(body) = body {
        request["body"] = body;
    }
    vec![
        json!({"expect_http":request}).to_string(),
        json!({"http_respond":{"status":status,"body":{"data":{}}}}).to_string(),
    ]
}

fn objectives_turn(text: &str) -> Vec<String> {
    let mut lines = objectives_http(
        "POST",
        "/api/session/ses_1/prompt",
        Some(json!({"text":text,"files":[]})),
        200,
    );
    lines.push(json!({"sse_emit":{"id":"evt","type":"session.execution.started","data":{"sessionID":"ses_1"}}}).to_string());
    lines.push(json!({"sse_emit":{"id":"evt","type":"session.execution.succeeded","data":{"sessionID":"ses_1"}}}).to_string());
    lines
}

async fn objectives_settled(seen: &mut watch::Receiver<Vec<HarnessSignal>>, count: usize) {
    tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| {
            signals.iter().filter(|signal| is_settled(signal)).count() >= count
        }),
    )
    .await
    .expect("settled in time")
    .expect("signals open");
}

#[tokio::test]
async fn objectives_entries_change_once_survive_compaction_and_reuse_server() {
    const ENTRY: &str = "/api/experimental/session/ses_1/instructions/entries/minicode-objectives";
    let direct = Direct::new();
    let baseline = direct.lab.scenario("01-plain-turn");
    let base: Vec<String> = std::fs::read_to_string(baseline)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let prompt_at = base
        .iter()
        .position(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line.pointer("/expect_http/path").and_then(Value::as_str)
                == Some("/api/session/ses_1/prompt")
        })
        .unwrap();
    let agents_at = base
        .iter()
        .position(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line.pointer("/expect_http/path").and_then(Value::as_str) == Some("/api/agent")
        })
        .unwrap();
    let mut lines = base[..prompt_at].to_vec();
    lines.extend(objectives_turn("before"));
    for (text, block) in [
        ("/command", None),
        ("after", Some("Current objectives")),
        ("unchanged", None),
        ("updated", Some("Updated objectives")),
    ] {
        lines.extend(base[agents_at..agents_at + 2].iter().cloned());
        if let Some(block) = block {
            lines.extend(objectives_http(
                "PUT",
                ENTRY,
                Some(json!({"value":block})),
                200,
            ));
        }
        lines.extend(objectives_turn(text));
    }
    let rewind_base = std::fs::read_to_string(direct.lab.scenario("07-rewind")).unwrap();
    let rewind_lines: Vec<_> = rewind_base.lines().map(String::from).collect();
    let rewind_at = rewind_lines
        .iter()
        .position(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line.pointer("/expect_http/path").and_then(Value::as_str)
                == Some("/api/session/ses_1/message")
        })
        .unwrap();
    lines.extend(rewind_lines[rewind_at..].iter().cloned());
    lines.extend(base[agents_at..agents_at + 2].iter().cloned());
    lines.extend(objectives_turn("edited"));
    lines.extend(objectives_http(
        "POST",
        "/api/session/ses_1/model",
        Some(json!({"model":{"providerID":"openai","id":"gpt-5"}})),
        200,
    ));
    lines.extend(objectives_http(
        "POST",
        "/api/session/ses_1/compact",
        Some(json!({})),
        200,
    ));
    lines.push(json!({"sse_emit":{"id":"evt","type":"session.execution.succeeded","data":{"sessionID":"ses_1"}}}).to_string());
    for (index, text) in ["after compact", "removed", "empty"]
        .into_iter()
        .enumerate()
    {
        lines.extend(base[agents_at..agents_at + 2].iter().cloned());
        if index == 0 {
            lines.extend(objectives_http(
                "POST",
                "/api/session/ses_1/model",
                Some(json!({"model":{"providerID":"openai","id":"gpt-5"}})),
                200,
            ));
            lines.extend(objectives_http(
                "POST",
                "/api/session/ses_1/agent",
                Some(json!({"agent":"build"})),
                200,
            ));
        }
        if text == "removed" {
            lines.extend(objectives_http("DELETE", ENTRY, None, 404));
        }
        lines.extend(objectives_turn(text));
    }
    let path = direct.lab.path("objectives.jsonl");
    std::fs::write(
        &path,
        lines
            .join("\n")
            .replace("$CWD_ENC", &encode(&direct.lab.cwd().to_string_lossy())),
    )
    .unwrap();
    let opened = open(direct.lab.request("direct", &path, model(), Start::Fresh))
        .await
        .unwrap();
    let mut seen = collect(opened.signals);
    let session = opened.session;
    for (index, (text, block)) in [
        ("before", None),
        ("/command", Some("Current objectives")),
        ("after", Some("Current objectives")),
        ("unchanged", Some("Current objectives")),
        ("updated", Some("Updated objectives")),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            session
                .submit(TurnInput {
                    objectives: block.map(String::from),
                    ..prompt(text)
                })
                .await,
            Admission::Accepted
        );
        objectives_settled(&mut seen, index + 1).await;
    }
    assert_eq!(
        session
            .control(SessionControl::Rewind {
                provider_turn_id: None
            })
            .await
            .unwrap(),
        ControlOutcome::Rewound { resume: None }
    );
    assert_eq!(
        session
            .submit(TurnInput {
                objectives: Some("Updated objectives".into()),
                ..prompt("edited")
            })
            .await,
        Admission::Accepted
    );
    objectives_settled(&mut seen, 6).await;
    assert_eq!(
        session
            .control(SessionControl::Compact {
                config: model(),
                instructions: None,
                objectives: Some("Updated objectives".into())
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    objectives_settled(&mut seen, 7).await;
    for (index, (text, block)) in [
        ("after compact", Some("Updated objectives")),
        ("removed", None),
        ("empty", None),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            session
                .submit(TurnInput {
                    objectives: block.map(String::from),
                    ..prompt(text)
                })
                .await,
            Admission::Accepted
        );
        objectives_settled(&mut seen, 8 + index).await;
    }
    session.close().await;
    let log = direct.log();
    assert_eq!(starts(&log).len(), 1);
    let entries: Vec<_> = requests(&log)
        .iter()
        .filter(|request| request.path == ENTRY)
        .map(|request| (request.method.as_str(), request.body.clone()))
        .collect();
    assert_eq!(
        entries,
        vec![
            ("PUT", json!({"value":"Current objectives"})),
            ("PUT", json!({"value":"Updated objectives"})),
            ("DELETE", Value::Null)
        ]
    );
    let prompts: Vec<_> = requests(&log)
        .iter()
        .filter(|request| request.path == "/api/session/ses_1/prompt")
        .map(|request| request.body.clone())
        .collect();
    assert_eq!(
        prompts,
        [
            "before",
            "/command",
            "after",
            "unchanged",
            "updated",
            "edited",
            "after compact",
            "removed",
            "empty"
        ]
        .map(|text| json!({"text":text,"files":[]}))
    );
}

#[tokio::test]
async fn objectives_reopen_seeds_delivery_and_removes_the_entry_once() {
    use sha2::{Digest, Sha256};
    let direct = Direct::new();
    let baseline = direct.lab.scenario("16-resume-adopt");
    let base: Vec<String> = std::fs::read_to_string(baseline)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let prompt_at = base
        .iter()
        .position(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line.pointer("/expect_http/path").and_then(Value::as_str)
                == Some("/api/session/ses_old/prompt")
        })
        .unwrap();
    let agents_at = base
        .iter()
        .position(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line.pointer("/expect_http/path").and_then(Value::as_str) == Some("/api/agent")
        })
        .unwrap();
    let mut lines = base[..prompt_at].to_vec();
    for (index, text) in ["same", "removed", "empty"].into_iter().enumerate() {
        if index > 0 {
            lines.extend(base[agents_at..agents_at + 2].iter().cloned());
        }
        if text == "removed" {
            lines.extend(objectives_http(
                "DELETE",
                "/api/experimental/session/ses_old/instructions/entries/minicode-objectives",
                None,
                404,
            ));
        }
        lines.extend(
            objectives_turn(text)
                .into_iter()
                .map(|line| line.replace("ses_1", "ses_old")),
        );
    }
    let path = direct.lab.path("objectives-reopen.jsonl");
    std::fs::write(
        &path,
        lines
            .join("\n")
            .replace("$CWD_ENC", &encode(&direct.lab.cwd().to_string_lossy())),
    )
    .unwrap();
    let mut request = direct
        .lab
        .request("direct", &path, model(), Start::Resume("ses_old"));
    request.objectives_delivered = Some(hex::encode(Sha256::digest(b"Current objectives")));
    let opened = open(request).await.unwrap();
    let mut seen = collect(opened.signals);
    for (index, (text, block)) in [
        ("same", Some("Current objectives")),
        ("removed", None),
        ("empty", None),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            opened
                .session
                .submit(TurnInput {
                    objectives: block.map(String::from),
                    ..prompt(text)
                })
                .await,
            Admission::Accepted
        );
        objectives_settled(&mut seen, index + 1).await;
    }
    opened.session.close().await;
    let log = direct.log();
    assert_eq!(starts(&log).len(), 1);
    let entries: Vec<_> = requests(&log)
        .iter()
        .filter(|request| request.path.ends_with("/minicode-objectives"))
        .map(|request| (request.method.as_str(), request.body.clone()))
        .collect();
    assert_eq!(entries, vec![("DELETE", Value::Null)]);
}

fn scenario_lines(direct: &Direct, scenario: &str, paths: &[&str]) -> (Vec<String>, Vec<usize>) {
    let lines: Vec<String> = std::fs::read_to_string(direct.lab.scenario(scenario))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let at = paths
        .iter()
        .map(|path| {
            lines
                .iter()
                .position(|line| {
                    let line: Value = serde_json::from_str(line).unwrap();
                    line.pointer("/expect_http/path").and_then(Value::as_str) == Some(path)
                })
                .unwrap()
        })
        .collect();
    (lines, at)
}

fn objectives_entries(log: &[FakeLogRecord]) -> Vec<(String, Value)> {
    requests(log)
        .iter()
        .filter(|request| request.path.ends_with("/minicode-objectives"))
        .map(|request| (request.method.clone(), request.body.clone()))
        .collect()
}

#[tokio::test]
async fn objectives_entry_survives_a_rewind_and_goes_once_removed() {
    const ENTRY: &str = "/api/experimental/session/ses_1/instructions/entries/minicode-objectives";
    const BLOCK: &str = "Current objectives";
    for kept in [false, true] {
        let block = kept.then_some(BLOCK);
        let direct = Direct::new();
        let (base, at) = scenario_lines(
            &direct,
            "01-plain-turn",
            &["/api/session/ses_1/prompt", "/api/agent"],
        );
        let (prompt_at, agents_at) = (at[0], at[1]);
        let (rewind, at) = scenario_lines(&direct, "07-rewind", &["/api/session/ses_1/message"]);
        let mut lines = base[..prompt_at].to_vec();
        lines.extend(objectives_http(
            "PUT",
            ENTRY,
            Some(json!({"value":BLOCK})),
            200,
        ));
        lines.extend(objectives_turn("first"));
        lines.extend(rewind[at[0]..].iter().cloned());
        lines.extend(base[agents_at..agents_at + 2].iter().cloned());
        if !kept {
            lines.extend(objectives_http("DELETE", ENTRY, None, 200));
        }
        lines.extend(objectives_turn("edited"));
        lines.extend(base[agents_at..agents_at + 2].iter().cloned());
        lines.extend(objectives_turn("after"));
        let path = direct.lab.path("objectives-rewind.jsonl");
        std::fs::write(
            &path,
            lines
                .join("\n")
                .replace("$CWD_ENC", &encode(&direct.lab.cwd().to_string_lossy())),
        )
        .unwrap();
        let opened = open(direct.lab.request("direct", &path, model(), Start::Fresh))
            .await
            .unwrap();
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session
                .submit(TurnInput {
                    objectives: Some(BLOCK.into()),
                    ..prompt("first")
                })
                .await,
            Admission::Accepted
        );
        objectives_settled(&mut seen, 1).await;
        assert_eq!(
            session
                .control(SessionControl::Rewind {
                    provider_turn_id: None
                })
                .await,
            Ok(ControlOutcome::Rewound { resume: None })
        );
        for (index, text) in ["edited", "after"].into_iter().enumerate() {
            assert_eq!(
                session
                    .submit(TurnInput {
                        objectives: block.map(String::from),
                        ..prompt(text)
                    })
                    .await,
                Admission::Accepted,
                "kept: {kept}"
            );
            objectives_settled(&mut seen, 2 + index).await;
        }
        session.close().await;
        let mut expected = vec![("PUT".to_owned(), json!({"value":BLOCK}))];
        if !kept {
            expected.push(("DELETE".to_owned(), Value::Null));
        }
        assert_eq!(objectives_entries(&direct.log()), expected, "kept: {kept}");
    }
}

#[tokio::test]
async fn objectives_of_a_moved_session_start_from_the_stored_delivery() {
    use sha2::{Digest, Sha256};
    const BLOCK: &str = "Current objectives";
    for kept in [false, true] {
        let direct = Direct::new();
        let (base, at) =
            scenario_lines(&direct, "17-resume-move", &["/api/session/ses_fork/prompt"]);
        let mut lines = base[..at[0]].to_vec();
        if !kept {
            lines.extend(objectives_http(
                "DELETE",
                "/api/experimental/session/ses_fork/instructions/entries/minicode-objectives",
                None,
                200,
            ));
        }
        lines.extend(
            objectives_turn("first")
                .into_iter()
                .map(|line| line.replace("ses_1", "ses_fork")),
        );
        let path = direct.lab.path("objectives-moved.jsonl");
        std::fs::write(
            &path,
            lines
                .join("\n")
                .replace("$CWD_ENC", &encode(&direct.lab.cwd().to_string_lossy())),
        )
        .unwrap();
        let mut request = direct
            .lab
            .request("direct", &path, model(), Start::Resume("ses_old"));
        request.objectives_delivered = Some(hex::encode(Sha256::digest(BLOCK.as_bytes())));
        let opened = open(request).await.unwrap();
        let mut seen = collect(opened.signals);
        assert_eq!(
            opened
                .session
                .submit(TurnInput {
                    objectives: kept.then(|| BLOCK.to_owned()),
                    ..prompt("first")
                })
                .await,
            Admission::Accepted,
            "kept: {kept}"
        );
        objectives_settled(&mut seen, 1).await;
        opened.session.close().await;
        let expected = if kept {
            Vec::new()
        } else {
            vec![("DELETE".to_owned(), Value::Null)]
        };
        assert_eq!(objectives_entries(&direct.log()), expected, "kept: {kept}");
    }
}
