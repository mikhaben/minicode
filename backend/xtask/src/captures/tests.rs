use super::*;

fn t3(harness: &str, name: &str) -> Vec<Record> {
    records(
        &std::fs::read_to_string(crate::workspace_root().join(format!(
            "server/tests/captures/t3code/{name}/{harness}_transcript.ndjson"
        )))
        .unwrap(),
    )
    .unwrap()
}

fn orca(name: &str) -> Vec<Record> {
    records(
        &std::fs::read_to_string(
            crate::workspace_root().join(format!("server/tests/captures/orca/{name}.jsonl")),
        )
        .unwrap(),
    )
    .unwrap()
}

fn verify_inbound(input: &[Record], out: &Converted) {
    for record in input
        .iter()
        .filter(|r| r.value["type"] == "emit_inbound" || r.value["kind"] == "frame")
    {
        let f = frame(record).unwrap();
        let delivered: Vec<&Value> = out
            .steps
            .iter()
            .zip(&out.mappings)
            .filter(|(_, m)| m["sourceLine"] == record.line)
            .filter_map(|(s, _)| {
                ["emit", "respond", "sse_emit", "http_respond"]
                    .iter()
                    .find_map(|k| s.get(k))
            })
            .collect();
        if delivered.is_empty() {
            assert!(
                f["type"] == "sdk.response" || (f.get("id").is_some() && f.get("method").is_none()),
                "lost inbound frame at {}",
                record.line
            );
            let retained = out
                .retained
                .iter()
                .find(|r| r["sourceLine"] == record.line)
                .expect("lost HTTP reply");
            assert_eq!(retained["record"], record.value);
            assert!(
                retained["reason"]
                    .as_str()
                    .unwrap()
                    .contains("unused donor request")
            );
            continue;
        }
        assert_eq!(delivered.len(), 1, "duplicate inbound at {}", record.line);
        let mut actual = delivered[0].clone();
        let mut expected = f.clone();
        if f["type"] == "sdk.event" {
            expected = f["event"].clone();
        } else if f["type"] == "sdk.response" {
            actual = actual["body"].clone();
            expected = f["data"].clone();
        } else if actual["id"] == "$id" {
            actual.as_object_mut().unwrap().remove("id");
            expected.as_object_mut().unwrap().remove("id");
        }
        assert_eq!(actual, expected, "changed payload at {}", record.line);
    }
    let source_event_lines: Vec<_> = input
        .iter()
        .filter(|r| r.value["frame"]["type"] == "sdk.event")
        .map(|r| r.line)
        .collect();
    let emitted_event_lines: Vec<_> = out
        .steps
        .iter()
        .zip(&out.mappings)
        .filter(|(s, _)| s.get("sse_emit").is_some())
        .map(|(_, m)| m["sourceLine"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(
        emitted_event_lines, source_event_lines,
        "SSE event order changed"
    );
}

#[test]
fn all_45_imports_preserve_inbound_payloads_and_sse_order() {
    let mut count = 0;
    for &(harness, names) in INVENTORY {
        for name in names.split_whitespace() {
            let input = t3(harness, name);
            let (out, _) = convert(&input, harness, false)
                .unwrap_or_else(|e| panic!("{harness}/{name}: {e:#}"));
            verify_inbound(&input, &out);
            count += 1;
        }
    }
    for name in ORCA {
        let input = orca(name);
        let (out, _) = convert(&input, "claude", true).unwrap();
        verify_inbound(&input, &out);
        count += 1;
    }
    assert_eq!(count, 45);
}

#[test]
fn claude_cli_version_comes_from_init_not_sdk_header() {
    let input = t3("claude", "claude_background_task_wake");
    assert_eq!(input[0].value["version"], "0.2.111");
    assert_eq!(convert(&input, "claude", false).unwrap().1, "2.1.281");
    let input = t3("claude", "turn_interrupt");
    assert!(
        !input
            .iter()
            .any(|r| r.value["frame"]["claude_code_version"].is_string())
    );
    assert_eq!(convert(&input, "claude", false).unwrap().1, "2.1.111");
}

#[test]
fn conflicting_cli_versions_and_unknown_protocol_versions_fail() {
    let mut input = t3("claude", "simple");
    input.push(Record {
        line: 999,
        value: json!({"type":"emit_inbound","frame":{"claude_code_version":"2.1.281"}}),
        raw: String::new(),
    });
    assert!(
        convert(&input, "claude", false)
            .unwrap_err()
            .to_string()
            .contains("contradictory")
    );
    let mut input = t3("codex", "simple");
    input[0].value["version"] = json!("99.0");
    assert!(convert(&input, "codex", false).is_err());
    input[0].value["version"] = json!("0.156.1");
    input[0].value["protocol"] = json!("made-up");
    assert!(convert(&input, "codex", false).is_err());
}

#[test]
fn codex_response_ids_associate_with_the_captured_method() {
    let input = t3("codex", "simple");
    let (out, _) = convert(&input, "codex", false).unwrap();
    let responses: Vec<_> = out.steps.iter().filter_map(|s| s.get("respond")).collect();
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0]["id"], "$id");
    assert_eq!(responses[0]["result"]["platformOs"], "linux");
    assert_eq!(
        responses[1]["result"]["thread"]["id"],
        "01a0d5eb-f0c0-7481-a417-5e8871805cbc"
    );
    assert!(responses[2]["result"]["turn"].is_object());
    let mut invalid = input.clone();
    invalid
        .iter_mut()
        .find(|r| r.value["frame"]["result"]["turn"].is_object())
        .unwrap()
        .value["frame"]["id"] = json!(900);
    assert!(
        convert(&invalid, "codex", false)
            .unwrap_err()
            .to_string()
            .contains("unassociated Codex response")
    );
}

#[test]
fn pi_state_and_stats_follow_minicode_order_without_donor_discovery() {
    let input = t3("pi", "simple");
    let (out, _) = convert(&input, "pi", false).unwrap();
    let requests: Vec<_> = out
        .steps
        .iter()
        .filter_map(|s| s.get("expect_stdin"))
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    assert_eq!(requests, ["get_state", "prompt", "get_session_stats"]);
    let initial = out.steps.iter().find_map(|s| s.get("respond")).unwrap();
    assert_eq!(initial["command"], "get_state");
    assert_eq!(initial["id"], "$id");
    assert_eq!(initial["data"]["isStreaming"], false);
    let mut invalid = input.clone();
    invalid
        .iter_mut()
        .find(|r| r.value["frame"]["command"] == "get_state")
        .unwrap()
        .value["frame"]["id"] = json!("wrong");
    assert!(
        convert(&invalid, "pi", false)
            .unwrap_err()
            .to_string()
            .contains("command/id mismatch")
    );
}

#[test]
fn opencode_v2_maps_http_and_sse_without_emitting_http_on_stdout() {
    let input = t3("opencode", "opencode2_simple");
    let (out, version) = convert(&input, "opencode", false).unwrap();
    assert_eq!(version, "2.0.18");
    assert!(!out.steps.iter().any(|s| s.get("emit").is_some()));
    let paths: Vec<_> = out
        .steps
        .iter()
        .filter_map(|s| s.get("expect_http"))
        .map(|s| s["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths[0], "/api/info");
    assert_eq!(paths[1], "/api/session");
    let id = "ses_f148cdfa1ffeIFwbC0FCx0fKpk";
    let model = paths
        .iter()
        .position(|s| *s == format!("/api/session/{id}/model"))
        .unwrap();
    let prompt = paths
        .iter()
        .position(|s| *s == format!("/api/session/{id}/prompt"))
        .unwrap();
    assert!(model < prompt);
    assert!(!paths.iter().any(|path| path.contains("/instructions/")));
    assert!(
        out.retained.iter().any(
            |record| record["record"]["frame"]["operation"] == "session.instructions.entry.put"
        )
    );
    assert_eq!(paths.last().unwrap(), &format!("/api/session/{id}/prompt"));
    assert!(
        out.retained
            .iter()
            .any(|r| r["record"]["frame"]["operation"] == "model.list")
    );
    let mut invalid = input.clone();
    invalid
        .iter_mut()
        .find(|r| r.value["frame"]["operation"] == "session.prompt")
        .unwrap()
        .value["frame"]["operation"] = json!("session.interrupt");
    assert!(convert(&invalid, "opencode", false).is_err());
}

#[test]
fn opencode_agent_reply_is_reused_and_post_revert_history_is_not_requested() {
    let input = t3("opencode", "opencode2_permission");
    let source = input
        .iter()
        .find(|r| r.value["frame"]["operation"] == "agent.list")
        .unwrap();
    let (out, _) = convert(&input, "opencode", false).unwrap();
    let answer = out
        .steps
        .iter()
        .zip(&out.mappings)
        .find(|(s, m)| s.get("http_respond").is_some() && m["sourceLine"] == source.line)
        .unwrap()
        .0;
    assert_eq!(
        answer["http_respond"]["body"],
        source.value["frame"]["data"]
    );
    assert!(
        answer["http_respond"]["body"]["data"]
            .as_array()
            .unwrap()
            .len()
            > 1
    );
    let input = t3("opencode", "opencode2_revert");
    let (out, _) = convert(&input, "opencode", false).unwrap();
    let lists = out
        .steps
        .iter()
        .filter(|s| {
            s["expect_http"]["method"] == "GET"
                && s["expect_http"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("/message"))
        })
        .count();
    assert_eq!(
        lists, 2,
        "Minicode reads the two user pages before rewind, not donor post-revert history"
    );
    verify_inbound(&input, &out);
}

#[test]
fn opencode_repeated_prompts_refresh_policy_and_compaction_resets_selection() {
    for (name, models) in [("opencode2_compaction", 3), ("opencode2_revert", 1)] {
        let input = t3("opencode", name);
        let (out, _) = convert(&input, "opencode", false).unwrap();
        let paths: Vec<_> = out
            .steps
            .iter()
            .filter_map(|step| step.get("expect_http"))
            .collect();
        assert_eq!(
            paths
                .iter()
                .filter(|step| step["path"] == "/api/agent")
                .count(),
            2
        );
        assert_eq!(
            paths
                .iter()
                .filter(|step| step["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("/model")))
                .count(),
            models
        );
        assert_eq!(
            paths
                .iter()
                .filter(|step| step["method"] == "PATCH")
                .count(),
            1
        );
        verify_inbound(&input, &out);
    }
}

#[test]
fn unused_rewind_metadata_stays_in_receipts() {
    let input = t3("codex", "thread_rollback");
    let (out, _) = convert(&input, "codex", false).unwrap();
    assert!(
        !out.steps
            .iter()
            .any(|step| step["expect_stdin"]["method"] == "thread/read")
    );
    assert!(
        out.steps
            .iter()
            .any(|step| step["expect_stdin"]["method"] == "thread/turns/list")
    );
    let request = input
        .iter()
        .find(|record| record.value["frame"]["method"] == "thread/read")
        .unwrap();
    let response = input
        .iter()
        .find(|record| {
            record.value["type"] == "emit_inbound"
                && record.value["frame"]["id"] == request.value["frame"]["id"]
        })
        .unwrap();
    for record in [request, response] {
        let retained = out
            .retained
            .iter()
            .find(|retained| retained["sourceLine"] == record.line)
            .unwrap();
        assert_eq!(retained["rawRecord"], record.raw);
    }
    verify_inbound(&input, &out);
}

#[test]
fn orca_cancel_controls_are_explicit_blockers_not_fake_success() {
    let input = orca("claude-lifecycle-capture-cancel-async");
    let (out, version) = convert(&input, "claude", true).unwrap();
    assert_eq!(version, "2.1.280");
    assert_eq!(out.blockers.len(), 1);
    assert!(
        out.retained
            .iter()
            .any(|r| r["record"]["kind"] == "control")
    );
    assert_eq!(
        out.steps
            .iter()
            .filter(|s| s["expect_stdin"]["type"] == "user")
            .count(),
        2
    );
    assert!(
        !out.steps
            .iter()
            .any(|s| s["expect_stdin"]["request"]["subtype"] == "cancel_async_message")
    );
    verify_inbound(&input, &out);
    let input = orca("claude-lifecycle-capture-interrupt-lost");
    let (out, _) = convert(&input, "claude", true).unwrap();
    assert!(
        out.blockers.is_empty(),
        "interrupt can cancel all queued messages when advertised"
    );
    assert!(
        out.steps.iter().any(|s| s["expect_stdin"]["request"]
            == json!({"subtype":"interrupt", "cancel_queued":true}))
    );
    verify_inbound(&input, &out);
}

#[test]
fn numeric_lexemes_survive_emit_and_response_id_remapping() {
    let (_, steps, _) = convert_file(
        &crate::workspace_root(),
        "server/tests/captures/orca/claude-adapter-capture-early-steer.jsonl",
        "unused.jsonl",
        "claude",
        true,
    )
    .unwrap();
    assert!(
        steps.contains("0.045744599999999996"),
        "Orca cost lexeme changed by a Value roundtrip"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("raw.ndjson"), concat!(
            "{\"type\":\"transcript_start\",\"provider\":\"codex\",\"protocol\":\"codex.app-server\",\"version\":\"0.156.1\"}\n",
            "{\"type\":\"expect_outbound\",\"frame\":{\"id\":10,\"method\":\"initialize\"}}\n",
            "{\"type\":\"emit_inbound\",\"frame\":{\"id\":10,\"result\":{\"cost\":0.045744599999999996,\"nested\":[1.2300,9e-09]}}}\n"
        )).unwrap();
    let (_, steps, _) =
        convert_file(root.path(), "raw.ndjson", "unused.jsonl", "codex", false).unwrap();
    assert!(steps.contains("\"id\":\"$id\""));
    assert!(
        steps.contains("0.045744599999999996"),
        "Codex cost changed while remapping only its id"
    );
    assert!(
        steps.contains("[1.2300,9e-09]"),
        "nested captured numbers must retain their spelling"
    );
}

#[test]
fn unsupported_record_is_an_import_error_not_a_silent_drop() {
    let mut input = t3("claude", "simple");
    input.push(Record {
        line: 999,
        value: json!({"type":"new_control","frame":{}}),
        raw: String::new(),
    });
    assert!(convert(&input, "claude", false).is_err());
    assert!(records("[]").is_err());
    assert!(records("{broken}").is_err());
}
