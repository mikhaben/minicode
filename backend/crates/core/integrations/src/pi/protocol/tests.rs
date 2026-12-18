use std::path::PathBuf;

use super::*;
use minicode_harness::api::AttachmentKind;
use minicode_harness::shared::attachments::{ATTACHMENT_ONLY_PROMPT, MAX_INLINE_IMAGE_BYTES};

#[test]
fn image_reads_reject_fifos_and_keep_oversized_path_text() {
    let dir = tempfile::tempdir().expect("root");
    let path = dir.path().join("image.png");
    let attachment = crate::test_helpers::png_attachment(&path);
    crate::test_helpers::make_fifo(&path);
    assert!(matches!(
        prompt_content("look", std::slice::from_ref(&attachment)),
        Err(HarnessError::Failed { .. })
    ));
    crate::test_helpers::replace_fifo_with_sparse_file(&path, MAX_INLINE_IMAGE_BYTES + 1);
    let content = prompt_content("look", &[attachment]).expect("path fallback");
    assert_eq!(content.get("images"), None);
    assert_eq!(
        content["message"],
        format!("look\n\nAttached file (read from disk): {}", json!(path))
    );
}

fn args(input: SpawnInput<'_>) -> Vec<String> {
    spawn_args(&input)
}

#[test]
fn only_a_live_session_loads_the_permission_extension() {
    let extension = Path::new("/data/harnesses/pi/minicode-permissions-x.ts");
    let live = args(SpawnInput {
        permission_extension: Some(extension),
        ..SpawnInput::default()
    });
    assert!(
        live.windows(2)
            .any(|pair| pair[0] == "--extension" && Path::new(&pair[1]) == extension),
        "{live:?}"
    );
    assert!(!live.contains(&"--no-extensions".to_owned()));
    let isolated = args(SpawnInput {
        isolated: true,
        permission_extension: Some(extension),
        ..SpawnInput::default()
    });
    assert!(!isolated.contains(&"--extension".to_owned()));
}

#[test]
fn instructions_go_to_the_system_prompt_flag() {
    let instructions = "<minicode kind=\"environment\">context</minicode>";
    assert_eq!(
        args(SpawnInput {
            app_instructions: Some(instructions),
            ..SpawnInput::default()
        }),
        ["--mode", "rpc", "--append-system-prompt", instructions]
    );
}

#[test]
fn spawn_args_follow_what_the_process_is_for() {
    assert_eq!(args(SpawnInput::default()), ["--mode", "rpc"]);
    assert_eq!(
        args(SpawnInput {
            model: Some("anthropic/claude-sonnet-4"),
            ..SpawnInput::default()
        }),
        ["--mode", "rpc", "--model", "anthropic/claude-sonnet-4"]
    );
    assert_eq!(
        args(SpawnInput {
            model: Some("default"),
            ..SpawnInput::default()
        }),
        ["--mode", "rpc"]
    );
    assert_eq!(
        args(SpawnInput {
            resume: Some("abc123"),
            ..SpawnInput::default()
        }),
        ["--mode", "rpc", "--session", "abc123"]
    );
    assert_eq!(
        args(SpawnInput {
            no_session: true,
            ..SpawnInput::default()
        }),
        ["--mode", "rpc", "--no-session"]
    );
    assert_eq!(
        args(SpawnInput {
            isolated: true,
            ..SpawnInput::default()
        }),
        [
            "--mode",
            "rpc",
            "--no-session",
            "--no-extensions",
            "--no-tools",
            "--no-skills",
            "--no-context-files"
        ]
    );
}

#[test]
fn model_refs_need_both_halves() {
    assert_eq!(
        model_ref("anthropic/claude-sonnet-4-20250514"),
        Some(("anthropic", "claude-sonnet-4-20250514"))
    );
    for bare in ["", "sonnet", "/model", "provider/"] {
        assert_eq!(model_ref(bare), None, "{bare}");
    }
}

#[test]
fn prompt_content_inlines_images_and_names_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let image = dir.path().join("shot.png");
    std::fs::write(&image, b"abc").expect("image");
    let attachments = vec![
        TurnAttachment {
            name: "shot.png".into(),
            mime_type: "Image/PNG".into(),
            kind: AttachmentKind::Image,
            path: image,
        },
        TurnAttachment {
            name: "report.pdf".into(),
            mime_type: "application/pdf".into(),
            kind: AttachmentKind::File,
            path: PathBuf::from("/tmp/report.pdf"),
        },
    ];
    let content = prompt_content("look", &attachments).expect("content");
    assert_eq!(
        Value::Object(content),
        json!({
            "message": "look\n\nAttached file (read from disk): \"/tmp/report.pdf\"",
            "images": [{"type": "image", "data": "YWJj", "mimeType": "image/png"}],
        })
    );
    let only = prompt_content("  ", &attachments[1..]).expect("content");
    assert_eq!(
        only["message"],
        format!("{ATTACHMENT_ONLY_PROMPT}\n\nAttached file (read from disk): \"/tmp/report.pdf\"")
    );
    assert!(is_empty_content(
        &prompt_content(" ", &[]).expect("content")
    ));
}

#[test]
fn the_last_fork_entry_is_the_latest_user_message() {
    let data = json!({"messages": [{"entryId": "u1", "text": "first"},
                                       {"text": "no id"},
                                       {"entryId": "u2", "text": "second"}]});
    assert_eq!(last_fork_entry(&data).as_deref(), Some("u2"));
    assert_eq!(last_fork_entry(&json!({})), None);
}

#[test]
fn labels_lose_their_escapes_and_answers_keep_them() {
    let option = "\u{1b}[32mProceed\u{1b}[39m";
    let select = parse_ui_request(&json!({"type": "extension_ui_request",
            "id": "colored-select", "method": "select", "title": "\u{1b}[1mChoose\u{1b}[22m",
            "options": [option]}))
    .expect("parses");
    assert_eq!(select.title(), "Choose");
    assert_eq!(
        select.response(true, Some(option)),
        json!({"type": "extension_ui_response", "id": "colored-select", "value": option})
    );
    let confirm = parse_ui_request(&json!({"type": "extension_ui_request",
            "id": "colored-confirm", "method": "confirm",
            "title": "\u{1b}[38;2;100;150;200mReview\u{1b}[0m",
            "message": "Open \u{1b}]8;;https://example.com\u{1b}\\docs\u{1b}]8;;\u{7}?\n\t[1, 2]"}))
    .expect("parses");
    assert_eq!(confirm.title(), "Review — Open docs?\n\t[1, 2]");
    assert_eq!(strip_ansi("[1/2] done"), "[1/2] done");
}

#[test]
fn dialogs_parse_and_answer_as_pi_reads_them() {
    let confirm = parse_ui_request(&json!({"type": "extension_ui_request", "id": "ui-1",
            "method": "confirm", "title": "Dangerous", "message": "Allow rm?"}))
    .expect("parses");
    assert_eq!(
        confirm,
        UiRequest::Confirm {
            id: "ui-1".into(),
            title: "Dangerous".into(),
            message: "Allow rm?".into()
        }
    );
    assert_eq!(confirm.reply_id(), Some("ui-1"));
    assert_eq!(confirm.title(), "Dangerous — Allow rm?");
    assert_eq!(
        confirm.response(true, None),
        json!({"type": "extension_ui_response", "id": "ui-1", "confirmed": true})
    );
    assert_eq!(
        confirm.response(false, None),
        json!({"type": "extension_ui_response", "id": "ui-1", "confirmed": false})
    );
    let select = parse_ui_request(&json!({"type": "extension_ui_request", "id": "ui-2",
            "method": "select", "title": "Pick", "options": ["a", "b"]}))
    .expect("parses");
    assert_eq!(
        select.response(true, None),
        json!({"type": "extension_ui_response", "id": "ui-2", "cancelled": true})
    );
    assert_eq!(
        select.response(true, Some("b")),
        json!({"type": "extension_ui_response", "id": "ui-2", "value": "b"})
    );
    let notify = parse_ui_request(&json!({"type": "extension_ui_request", "id": "ui-3",
            "method": "notify", "message": "loaded"}))
    .expect("parses");
    assert_eq!(notify.reply_id(), None);
    assert_eq!(notify.title(), "loaded");
    assert_eq!(
        parse_ui_request(&json!({"type": "extension_ui_request", "id": "q",
                                     "method": "cancel"})),
        None
    );
    for method in ["setStatus", "setWidget", "setTitle", "set_editor_text"] {
        assert_eq!(
            parse_ui_request(&json!({"type": "extension_ui_request", "id": "s",
                    "method": method, "statusKey": "k", "statusText": "think:low",
                    "title": "t", "text": "x"})),
            None,
            "{method}"
        );
    }
    let timed = json!({"type": "extension_ui_request", "id": "t", "method": "confirm",
            "title": "Allow?", "timeout": 30000});
    assert_eq!(dialog_timeout(&timed), Some(Duration::from_secs(30)));
    assert_eq!(dialog_timeout(&json!({"timeout": 0})), None);
    assert_eq!(dialog_timeout(&json!({})), None);
}

#[test]
fn a_model_offers_the_thinking_levels_pi_supports_for_it() {
    let levels = |model: Value| {
        let setting = &models_from_rpc_data(&json!({"models": [model]}), None)[0].settings[0];
        let values: Vec<String> = setting.options.iter().map(|o| o.value.clone()).collect();
        (values, setting.default.clone())
    };
    let model = |id: &str, map: Value| json!({"provider": "p", "id": id, "name": id, "reasoning": true, "thinkingLevelMap": map});
    assert_eq!(
        levels(model(
            "astra",
            json!({"off": null, "minimal": "low", "low": "low",
                "medium": "medium", "high": "high", "xhigh": "xhigh", "max": "max"})
        )),
        (
            ["minimal", "low", "medium", "high", "xhigh", "max"]
                .map(String::from)
                .to_vec(),
            "medium".into()
        )
    );
    assert_eq!(
        levels(model(
            "exo",
            json!({"off": null, "minimal": null, "low": null,
                "medium": null, "high": "high", "xhigh": null, "max": null})
        )),
        (vec!["high".to_owned()], "high".into())
    );
    assert_eq!(
        levels(model("low-only", json!({"medium": null, "high": null}))),
        (
            ["off", "minimal", "low"].map(String::from).to_vec(),
            "low".into()
        )
    );
    assert_eq!(
        levels(json!({"provider": "p", "id": "haiku", "name": "haiku", "reasoning": true})),
        (
            ["off", "minimal", "low", "medium", "high"]
                .map(String::from)
                .to_vec(),
            "medium".into()
        )
    );
}

#[test]
fn pis_sign_in_refusals_ask_for_sign_in() {
    assert!(asks_sign_in(
        "No API key found for anthropic.\n\nUse /login to log into a provider via OAuth or API key."
    ));
    assert!(asks_sign_in(
        "Authentication failed for \"openai-codex\". Run '/login openai-codex' to re-authenticate."
    ));
    assert!(asks_sign_in("Not signed in"));
    assert!(!asks_sign_in("Model not found: openai/gpt-9"));
}

#[test]
fn streaming_frames_map_to_deltas_tools_and_turn_ends() {
    let update = |event: Value| json!({"type": "message_update", "assistantMessageEvent": event});
    assert_eq!(
        assistant_delta(&update(json!({"type": "text_delta", "delta": "Hello"}))),
        Some(Delta::Text("Hello"))
    );
    assert_eq!(
        assistant_delta(&update(json!({"type": "thinking_delta", "delta": "hmm"}))),
        Some(Delta::Thinking("hmm"))
    );
    assert_eq!(
        assistant_delta(&update(json!({"type": "text_delta", "delta": "\n\n"}))),
        Some(Delta::Text("\n\n"))
    );
    assert_eq!(
        tool_call_start(&update(json!({"type": "toolcall_start", "contentIndex": 1,
                                            "id": "call_1", "toolName": "write"}))),
        Some(("call_1", "write", 1))
    );
    let start = |args: Value| {
        let frame = json!({"type": "tool_execution_start", "toolCallId": "call_1",
                               "toolName": "bash", "args": args});
        tool_execution_start(&frame)
            .map(|(id, name, input)| (id.to_owned(), name.to_owned(), Value::Object(input)))
    };
    assert_eq!(
        start(json!({"command": "ls -la"})),
        Some(("call_1".into(), "bash".into(), json!({"command": "ls -la"})))
    );
    assert_eq!(
        start(json!("{\"command\":\"pwd\"}")),
        Some(("call_1".into(), "bash".into(), json!({"command": "pwd"})))
    );
    let end = json!({"type": "tool_execution_end", "toolCallId": "call_1", "toolName": "bash",
                         "isError": false, "result": {"content": [{"type": "text", "text": "ok"}]}});
    assert_eq!(
        tool_execution_end(&end),
        Some(("call_1", Some("ok".into()), false))
    );
    assert_eq!(
        agent_end_will_retry(&json!({"type": "agent_end", "willRetry": true})),
        Some(true)
    );
    assert_eq!(
        agent_end_will_retry(&json!({"type": "agent_end"})),
        Some(false)
    );
    assert_eq!(
        agent_end_will_retry(&json!({"type": "agent_settled"})),
        None
    );
}

#[test]
fn a_partial_input_keeps_earlier_keys() {
    let mut input = Map::from_iter([("command".to_owned(), json!("git status -s"))]);
    merge_tool_input(
        &mut input,
        &Map::from_iter([("timeout".to_owned(), json!(30))]),
    );
    assert_eq!(
        Value::Object(input.clone()),
        json!({"command": "git status -s", "timeout": 30})
    );
    merge_tool_input(&mut input, &Map::new());
    assert_eq!(input.len(), 2);
}

#[test]
fn models_are_provider_ids_sorted_by_name() {
    let models = models_from_rpc_data(
        &json!({"models": [
            {"id": "gpt-4o", "name": "GPT-4o", "provider": "openai", "reasoning": false},
            {"id": "claude-sonnet-4-20250514", "name": "Claude Sonnet 4",
             "provider": "anthropic", "reasoning": true, "contextWindow": 200000},
            {"id": "gpt-4o", "name": "again", "provider": "openai"},
            {"id": "no-provider", "name": "Nameless"}
        ]}),
        None,
    );
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["anthropic/claude-sonnet-4-20250514", "openai/gpt-4o"]);
    let settings: Vec<&str> = models[0].settings.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(settings, ["thinking"]);
    assert_eq!(models[0].context_window, Some(200_000));
    assert_eq!(models[0].settings[0].options[4].label, "High");
    assert!(models[1].settings.is_empty());
    assert!(models.iter().all(|model| !model.hidden));
}

#[test]
fn models_carry_their_provider_and_pi_scope() {
    let data = json!({"models": [
        {"id": "gpt-6-luna", "name": "GPT-6 Luna", "provider": "openai-codex"},
        {"id": "gpt-6-luna", "name": "GPT-6 Luna", "provider": "opencode"},
        {"id": "openai/gpt-5", "name": "OpenAI: GPT-5", "provider": "openrouter"},
        {"id": "kimi-k3", "name": "Kimi K3", "provider": "acme-cloud"}
    ]});
    let models = models_from_rpc_data(&data, None);
    let providers: Vec<(&str, &str)> = models
        .iter()
        .filter_map(|m| {
            m.provider
                .as_ref()
                .map(|p| (p.id.as_str(), p.name.as_str()))
        })
        .collect();
    assert_eq!(
        providers,
        [
            ("openai-codex", "OpenAI Codex"),
            ("opencode", "OpenCode Zen"),
            ("acme-cloud", "Acme Cloud"),
            ("openrouter", "OpenRouter")
        ]
    );
    let shown = |patterns: &[&str]| -> Vec<String> {
        let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
        models_from_rpc_data(&data, Some(&patterns))
            .into_iter()
            .filter(|m| !m.hidden)
            .map(|m| m.id)
            .collect()
    };
    assert_eq!(shown(&["gpt-6-luna:high"]), ["openai-codex/gpt-6-luna"]);
    assert_eq!(
        shown(&["*luna", "acme-cloud/*"]),
        [
            "openai-codex/gpt-6-luna",
            "opencode/gpt-6-luna",
            "acme-cloud/kimi-k3"
        ]
    );
    assert_eq!(shown(&["missing"]).len(), 4);
}

#[test]
fn session_ids_and_context_come_from_the_right_fields() {
    let state = session_state(&json!({"sessionId": "abc",
            "sessionFile": "/tmp/session.jsonl", "model": {"contextWindow": 1000}}));
    assert_eq!(state.session_id.as_deref(), Some("abc"));
    assert_eq!(
        state.session_file,
        Some(PathBuf::from("/tmp/session.jsonl"))
    );
    assert_eq!(state.context_window, Some(1000));
    assert_eq!(
        session_state(&json!({"sessionFile": "/tmp/session.jsonl"})).session_id,
        None
    );
    assert_eq!(
        session_state(&json!({"sessionId": "/home/u/.pi/s.jsonl"})).session_id,
        None
    );
    assert!(session_state(&json!({"pendingMessageCount": 1})).busy);
    assert!(!session_state(&json!({"isStreaming": false})).busy);
    assert_eq!(
        context_from_usage(&json!({"usage": {"totalTokens": 120}}), Some(200)),
        Some((Some(120), Some(200)))
    );
    assert_eq!(
        context_from_usage(
            &json!({"type": "message_end", "message": {"role": "assistant",
                        "usage": {"totalTokens": 18014}}}),
            Some(200_000)
        ),
        Some((Some(18014), Some(200_000)))
    );
    assert_eq!(
        context_from_usage(
            &json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta",
                        "partial": {"usage": {"input": 3, "output": 1, "cacheWrite": 18007}}}}),
            Some(200_000)
        ),
        Some((Some(18011), Some(200_000)))
    );
    assert_eq!(
        context_from_usage(
            &json!({"type": "message_end", "message": {"role": "user"}}),
            Some(200_000)
        ),
        None
    );
    assert_eq!(
        context_from_usage(
            &json!({"type": "message_end", "message": {"role": "toolResult",
                        "usage": {"totalTokens": 150}}}),
            Some(200_000)
        ),
        None
    );
    assert_eq!(
        context_from_session_stats(
            &json!({"contextUsage": {"tokens": 60, "contextWindow": 200000, "percent": 30}})
        ),
        Some((Some(60), Some(200_000)))
    );
}

#[test]
fn cache_usage_becomes_turn_metrics() {
    assert_eq!(
        TurnSpent::default().add(
            &json!({"usage": {"input": 100, "output": 20, "cacheRead": 300, "cacheWrite": 50}})
        ),
        Some(TurnMetrics {
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: Some(300),
            cache_write_tokens: Some(50),
            cache_hit_percent: Some(300.0 / 450.0 * 100.0),
        })
    );
    assert_eq!(TurnSpent::default().add(&json!({"usage": {}})), None);
}

#[test]
fn a_turn_error_comes_only_from_a_failed_assistant_message() {
    assert_eq!(
        turn_error(
            &json!({"type": "message_end", "message": {"role": "assistant",
                "content": [], "stopReason": "error",
                "errorMessage": "No API key for provider: openai-codex"}})
        ),
        Some("No API key for provider: openai-codex".into())
    );
    assert_eq!(
        turn_error(&json!({"type": "message_end",
                               "message": {"role": "assistant", "stopReason": "error"}})),
        Some(String::new())
    );
    for healthy in [
        json!({"type": "message_end", "message": {"role": "assistant",
                   "stopReason": "end_turn", "content": [{"type": "text", "text": "hi"}]}}),
        json!({"type": "message_end", "message": {"role": "toolResult",
                   "stopReason": "error", "errorMessage": "tool failed"}}),
        json!({"type": "turn_end", "message": {"role": "assistant",
                   "stopReason": "error", "errorMessage": "boom"}}),
    ] {
        assert_eq!(turn_error(&healthy), None, "{healthy}");
    }
}

#[test]
fn status_lines_for_compaction_retries_and_extension_errors() {
    assert_eq!(
        status(&json!({"type": "compaction_start"})).as_deref(),
        Some("Compacting context…")
    );
    assert_eq!(
        status(&json!({"type": "auto_retry_start", "attempt": 1, "maxAttempts": 3})).as_deref(),
        Some("Retrying (1/3)…")
    );
    assert_eq!(
        status(&json!({"type": "auto_retry_start", "attempt": 0, "maxAttempts": 3})).as_deref(),
        Some("Retrying…")
    );
    assert_eq!(
        status(&json!({"type": "extension_error"})).as_deref(),
        Some("Pi extension error")
    );
    assert_eq!(status(&json!({"type": "agent_end"})), None);
}

#[test]
fn a_blocked_tools_result_reads_as_its_reason() {
    let end = |text: &str| {
        json!({"type": "tool_execution_end",
                "toolCallId": "call_8be22a3d083546a48cfbde915f74feb4|ctc_09bebc6fcabef3ea016ad1496f523c81919b075c39327f5575",
                "toolName": "exec", "isError": true,
                "result": {"content": [{"type": "text", "text": text}], "details": {}}})
    };
    let declined = end(
        "<minicode kind=\"message\" from=\"minicode\" to=\"pi\">\nThe user declined this tool request.\n</minicode>",
    );
    assert_eq!(
        tool_execution_end(&declined).map(|(_, output, failed)| (output, failed)),
        Some((Some("The user declined this tool request.".into()), true))
    );
    let mentions = "grep found <minicode kind=\"message\"> in notes.md";
    assert_eq!(
        tool_execution_end(&end(mentions)).and_then(|(_, output, _)| output),
        Some(mentions.to_owned())
    );
}

#[test]
fn a_finished_compaction_says_so() {
    assert_eq!(
        status(
            &json!({"type": "compaction_end", "reason": "manual", "aborted": false,
                "willRetry": false, "result": {"summary": "s", "tokensBefore": 62196,
                "estimatedTokensAfter": 48520}})
        )
        .as_deref(),
        Some("Compacted context")
    );
    for unfinished in [
        json!({"type": "compaction_end", "reason": "manual", "aborted": false,
                "willRetry": false, "errorMessage": "Compaction failed: Nothing to compact (session too small)"}),
        json!({"type": "compaction_end", "reason": "threshold", "aborted": true, "willRetry": false}),
    ] {
        assert_eq!(status(&unfinished), None, "{unfinished}");
    }
}

#[test]
fn skills_are_the_first_row_of_each_invocation() {
    let data = json!({"commands": [
        {"name": "help", "description": "Help", "source": "builtin"},
        {"name": "skill:architect", "description": "Design before implementation.",
         "source": "skill", "sourceInfo": {"path": "/tmp/architect/SKILL.md"}},
        {"name": "skill:architect", "description": "Duplicate", "source": "skill"},
        {"name": "skill:", "source": "skill"},
        {"name": 42, "source": "skill"},
    ]});
    assert_eq!(
        skills_from_rpc_data(&data),
        Ok(vec![NativeCommand {
            name: "skill:architect".into(),
            description: Some("Design before implementation.".into()),
            hint: None,
        }])
    );
    for malformed in [Value::Null, json!({}), json!({"commands": null})] {
        let error = skills_from_rpc_data(&malformed).expect_err("refused");
        assert!(error.contains("commands"), "{error}");
    }
}

#[test]
fn a_jpg_labelled_image_is_inlined_as_jpeg() {
    let dir = tempfile::tempdir().expect("tempdir");
    let image = dir.path().join("photo.jpg");
    std::fs::write(&image, b"abc").expect("image");
    let attachment = TurnAttachment {
        name: "photo.jpg".into(),
        mime_type: "image/jpg".into(),
        kind: AttachmentKind::Image,
        path: image,
    };
    let content = prompt_content("look", &[attachment]).expect("content");
    assert_eq!(
        content["images"],
        json!([{"type": "image", "data": "YWJj", "mimeType": "image/jpeg"}])
    );
    assert_eq!(content["message"], "look");
}
