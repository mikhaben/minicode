use minicode_harness::api::AttachmentKind;
use std::path::PathBuf;

use minicode_protocol::sessions::TaskStatus;

use super::*;
use minicode_harness::shared::attachments::{FOLDER_MIME, MAX_INLINE_IMAGE_BYTES};

#[test]
fn web_search_keeps_its_web_kind_and_existing_title() {
    let started = first(
        "item/started",
        json!({"item": {"id": "web_1", "type": "webSearch", "query": "Rust", "status": "inProgress"}}),
    );
    assert!(
        matches!(started, HarnessEvent::ToolStarted { kind: Some(kind), title, .. }
            if kind == "web" && title == "Find Rust")
    );
}

#[test]
fn background_news_says_how_the_command_ended() {
    let news = |status: &str, exit: Value| {
        let item = json!({"type": "commandExecution", "id": "cmd_1", "command": "npm test",
                "status": status, "exitCode": exit, "aggregatedOutput": null});
        background_news(&json!({ "item": item }), None)
    };
    assert_eq!(
        news("completed", json!(0)),
        "Background command completed (exit 0): npm test"
    );
    assert_eq!(
        news("failed", json!(1)),
        "Background command failed (exit 1): npm test"
    );
    assert_eq!(
        news("failed", Value::Null),
        "Background command failed: npm test"
    );
    assert_eq!(
        news("declined", Value::Null),
        "Background command failed: npm test"
    );
}

#[test]
fn remote_request_refusals_preserve_authentication_causes() {
    for (message, data) in [
        (
            "provider refusal",
            Some(json!({"codexErrorInfo":"unauthorized"})),
        ),
        (
            "provider refusal",
            Some(json!({"error":{"codexErrorInfo":"unauthorized"}})),
        ),
        ("not signed in", None),
    ] {
        assert!(matches!(
            remote_refusal(message.into(), data.as_ref()),
            HarnessError::NotAuthenticated { .. }
        ));
    }
    assert!(matches!(
        remote_refusal("network down".into(), None),
        HarnessError::Failed { .. }
    ));
}

#[test]
fn image_reads_reject_fifos_and_keep_oversized_local_paths() {
    let dir = tempfile::tempdir().expect("root");
    let path = dir.path().join("image.png");
    let attachment = crate::test_helpers::png_attachment(&path);
    crate::test_helpers::make_fifo(&path);
    assert!(matches!(
        input_items("look", std::slice::from_ref(&attachment)),
        Err(HarnessError::Failed { .. })
    ));
    crate::test_helpers::replace_fifo_with_sparse_file(&path, MAX_INLINE_IMAGE_BYTES + 1);
    assert_eq!(
        input_items("look", &[attachment]).expect("path fallback"),
        [
            json!({"type":"text", "text":"look"}),
            json!({"type":"localImage", "path":path})
        ]
    );
}

fn turn<'a>(mode: RuntimeMode, input: Vec<Value>) -> TurnStart<'a> {
    TurnStart {
        thread: "t",
        runtime_mode: mode,
        controls_agents: false,
        input,
        model: None,
        effort: None,
        service_tier: None,
        instructions: None,
    }
}

fn text(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn first(method: &str, params: Value) -> HarnessEvent {
    map_notification(method, &params)
        .events
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{method} {params} maps to nothing"))
}

fn mode_config(mode: RuntimeMode) -> Value {
    let config = runtime_mode_config(mode, false);
    json!({
        "approvalPolicy": config.approval_policy,
        "sandbox": config.sandbox,
        "approvalsReviewer": config.reviewer,
        "sandboxPolicy": config.sandbox_policy,
    })
}

#[test]
fn app_instructions_travel_outside_the_user_text() {
    let instructions = "<minicode kind=\"environment\">context</minicode>";
    let params = turn_start_params(TurnStart {
        instructions: Some(instructions),
        ..turn(RuntimeMode::Auto, vec![text("hello")])
    });
    assert_eq!(
        params["additionalContext"],
        json!({"minicode": {"kind": "application", "value": instructions}})
    );
    assert_eq!(params["input"], json!([{"type": "text", "text": "hello"}]));
    assert_eq!(
        params["collaborationMode"]["settings"]["developer_instructions"],
        Value::Null
    );
    let without = turn_start_params(turn(RuntimeMode::Auto, vec![text("hello")]));
    assert_eq!(without.get("additionalContext"), None);
}

#[test]
fn each_runtime_mode_has_todays_sandbox() {
    assert_eq!(
        mode_config(RuntimeMode::Supervised),
        json!({"approvalPolicy": "untrusted", "sandbox": "read-only", "approvalsReviewer": "user",
                "sandboxPolicy": {"type": "readOnly"}})
    );
    assert_eq!(
        mode_config(RuntimeMode::AutoAcceptEdits),
        json!({"approvalPolicy": "on-request", "sandbox": "workspace-write", "approvalsReviewer": "user",
                "sandboxPolicy": {"type": "workspaceWrite"}})
    );
    assert_eq!(
        mode_config(RuntimeMode::Auto),
        json!({"approvalPolicy": "on-request", "sandbox": "workspace-write",
                "approvalsReviewer": "auto_review", "sandboxPolicy": {"type": "workspaceWrite"}})
    );
    assert_eq!(
        mode_config(RuntimeMode::FullAccess),
        json!({"approvalPolicy": "on-request", "sandbox": "danger-full-access",
                "approvalsReviewer": "user", "sandboxPolicy": {"type": "dangerFullAccess"}})
    );
}

#[test]
fn only_a_lead_opens_the_sandbox_network() {
    for mode in [
        RuntimeMode::Supervised,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
    ] {
        let policy = runtime_mode_config(mode, false).sandbox_policy;
        assert_eq!(policy.get("networkAccess"), None, "{mode:?}");
        let lead = runtime_mode_config(mode, true).sandbox_policy;
        assert_eq!(lead["networkAccess"], true, "{mode:?}");
    }
    assert_eq!(
        runtime_mode_config(RuntimeMode::FullAccess, true).sandbox_policy,
        json!({"type": "dangerFullAccess"})
    );
}

#[test]
fn a_leads_turns_keep_the_network_grant() {
    let lead = turn_start_params(TurnStart {
        controls_agents: true,
        ..turn(RuntimeMode::Auto, Vec::new())
    })["sandboxPolicy"]
        .clone();
    assert_eq!(
        lead,
        json!({"type": "workspaceWrite", "networkAccess": true})
    );
    assert_eq!(
        turn_start_params(turn(RuntimeMode::Auto, Vec::new()))["sandboxPolicy"]
            .get("networkAccess"),
        None
    );
}

#[test]
fn only_a_session_without_subagents_turns_multi_agent_off() {
    assert_eq!(app_server_args(false), ["app-server"]);
    assert_eq!(
        app_server_args(true),
        ["-c", "features.multi_agent=false", "app-server"]
    );
}

#[test]
fn a_thread_starts_with_the_checklist_and_its_model() {
    let start = ThreadStart {
        cwd: Path::new("/tmp/proj"),
        runtime_mode: RuntimeMode::Supervised,
        controls_agents: false,
        model: Some("gpt-5.4"),
        service_tier: Some("default"),
        ephemeral: false,
    };
    let params = thread_start_params(&start);
    assert_eq!(params["config"], json!({"tools.update_plan.enabled": true}));
    assert_eq!(params["cwd"], "/tmp/proj");
    assert_eq!(params["model"], "gpt-5.4");
    assert_eq!(params["approvalPolicy"], "untrusted");
    assert_eq!(params["serviceTier"], "default");
    assert_eq!(params.get("ephemeral"), None);
    assert_eq!(params.get("excludeTurns"), None);
    let resumed = thread_resume_params("thr_1", &start);
    assert_eq!(resumed["threadId"], "thr_1");
    assert_eq!(resumed["config"], params["config"]);
    assert_eq!(resumed["serviceTier"], "default");
    assert_eq!(resumed["excludeTurns"], true);
    let untiered = ThreadStart {
        service_tier: None,
        ..start
    };
    assert_eq!(thread_start_params(&untiered).get("serviceTier"), None);
}

#[test]
fn only_a_new_thread_asks_to_keep_nothing() {
    let start = ThreadStart {
        cwd: Path::new("/tmp/proj"),
        runtime_mode: RuntimeMode::Supervised,
        controls_agents: false,
        model: None,
        service_tier: None,
        ephemeral: true,
    };
    assert_eq!(thread_start_params(&start)["ephemeral"], true);
    assert_eq!(thread_resume_params("thr_1", &start).get("ephemeral"), None);
    assert!(is_ephemeral_thread(
        &json!({"thread": {"id": "t", "ephemeral": true}})
    ));
    for kept in [
        json!({"thread": {"id": "t", "ephemeral": false}}),
        json!({"thread": {"id": "t"}}),
        json!({"thread": {"id": "t", "ephemeral": "true"}}),
    ] {
        assert!(!is_ephemeral_thread(&kept), "{kept}");
    }
}

#[test]
fn initialize_opts_out_of_turn_diffs() {
    assert_eq!(
        initialize_params()["capabilities"],
        json!({"experimentalApi": true, "optOutNotificationMethods": ["turn/diff/updated"]})
    );
}

#[test]
fn an_archived_thread_is_recognized() {
    for archived in [
        "session 019a-77 is archived",
        "Thread error: Session thr_1 is archived. Run `codex unarchive thr_1`.",
        "(session abc is archived)",
        "cannot resume: run codex unarchive first",
    ] {
        assert!(is_archived_resume_error(archived), "{archived}");
    }
    for other in [
        "thread not found: thr_old",
        "subsession abc is archived",
        "session abc is archivedx",
        "codex unarchived it",
        "session is archived",
    ] {
        assert!(!is_archived_resume_error(other), "{other}");
    }
}

#[test]
fn compactions_are_noticed_and_instructions_go_back_as_a_developer_message() {
    assert!(is_compaction("thread/compacted", &json!({"threadId": "t"})));
    assert!(is_compaction(
        "item/completed",
        &json!({"threadId": "t", "item": {"id": "c", "type": "contextCompaction"}})
    ));
    assert!(!is_compaction(
        "item/started",
        &json!({"threadId": "t", "item": {"id": "c", "type": "contextCompaction"}})
    ));
    assert!(!is_compaction(
        "item/completed",
        &json!({"threadId": "t", "item": {"id": "m", "type": "agentMessage"}})
    ));
    assert_eq!(
        inject_instructions_params("thr_1", "context"),
        json!({"threadId": "thr_1", "items": [{"type": "message", "role": "developer",
                "content": [{"type": "input_text", "text": "context"}]}]})
    );
}

#[test]
fn background_terminals_are_tracked_and_listed() {
    let started = json!({"threadId": "child", "item": {"id": "cmd_1",
            "type": "commandExecution", "command": "npm run dev", "processId": "4242",
            "status": "inProgress"}});
    assert_eq!(
        terminal_change("item/started", &started, "root"),
        Some(TerminalChange::Started(Terminal {
            thread: "child".into(),
            item: "cmd_1".into(),
            process: "4242".into(),
            command: Some("npm run dev".into()),
        }))
    );
    let rootless = json!({"item": {"id": "cmd_2", "type": "commandExecution",
            "command": "make", "processId": "7"}});
    assert!(matches!(
        terminal_change("item/started", &rootless, "root"),
        Some(TerminalChange::Started(Terminal { thread, .. })) if thread == "root"
    ));
    assert_eq!(
        terminal_change(
            "item/completed",
            &json!({"threadId": "child", "item": {"id": "cmd_1", "type": "commandExecution"}}),
            "root"
        ),
        Some(TerminalChange::Ended {
            thread: "child".into(),
            item: "cmd_1".into()
        })
    );
    for ignored in [
        json!({"item": {"id": "c", "type": "commandExecution", "command": "ls"}}),
        json!({"item": {"id": "c", "type": "commandExecution", "processId": "1",
                "status": "completed"}}),
        json!({"item": {"id": "c", "type": "fileChange", "processId": "1"}}),
    ] {
        assert_eq!(terminal_change("item/started", &ignored, "root"), None);
    }
    assert!(terminal_terminated(&json!({"terminated": true})));
    assert!(!terminal_terminated(&json!({"terminated": false})));
    assert_eq!(
        terminal_page(
            &json!({"data": [{"processId": "1"}], "nextCursor": "c2"}),
            "4242"
        ),
        (false, Some("c2"))
    );
    assert_eq!(
        terminal_page(
            &json!({"data": [{"processId": "4242"}], "nextCursor": null}),
            "4242"
        ),
        (true, None)
    );
}

#[test]
fn every_turn_asks_for_detailed_summaries() {
    let params = turn_start_params(turn(RuntimeMode::Auto, Vec::new()));
    assert_eq!(params["summary"], "detailed");
}

#[test]
fn a_turn_carries_its_text_image_and_settings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let shot = dir.path().join("shot.png");
    std::fs::write(&shot, b"img").expect("image");
    let attachment = TurnAttachment {
        name: "shot.png".into(),
        mime_type: "image/png".into(),
        kind: AttachmentKind::Image,
        path: shot,
    };
    let input = input_items("hello", &[attachment]).expect("input");
    let params = turn_start_params(TurnStart {
        thread: "thr_1",
        model: Some("gpt-5.4"),
        effort: Some("high"),
        service_tier: Some("fast"),
        ..turn(RuntimeMode::AutoAcceptEdits, input)
    });
    assert_eq!(params["threadId"], "thr_1");
    assert_eq!(params["effort"], "high");
    assert_eq!(params["serviceTier"], "fast");
    assert_eq!(
        params["input"],
        json!([
            {"type": "text", "text": "hello"},
            {"type": "image", "url": format!("data:image/png;base64,{}", STANDARD.encode(b"img"))},
        ])
    );
    assert_eq!(params["sandboxPolicy"], json!({"type": "workspaceWrite"}));
    assert_eq!(
        params["collaborationMode"],
        json!({"mode": "default", "settings": {"model": "gpt-5.4", "reasoning_effort": "high",
                "developer_instructions": null}})
    );
}

#[test]
fn a_turn_names_the_standard_tier_and_needs_a_model_for_its_mode() {
    let standard = turn_start_params(TurnStart {
        model: Some("gpt-5.6-luna"),
        service_tier: Some("default"),
        ..turn(RuntimeMode::Supervised, vec![text("hi")])
    });
    assert_eq!(standard["serviceTier"], "default");
    assert_eq!(
        standard["collaborationMode"]["settings"]["model"],
        "gpt-5.6-luna"
    );
    let modelless = turn_start_params(TurnStart {
        effort: Some("low"),
        ..turn(RuntimeMode::Supervised, vec![text("hi")])
    });
    assert_eq!(modelless.get("collaborationMode"), None);
    assert_eq!(modelless.get("model"), None);
    assert_eq!(modelless.get("serviceTier"), None);
    assert_eq!(modelless["effort"], "low");
}

#[test]
fn a_steer_names_the_turn_it_expects() {
    let input = input_items("focus on tests", &[]).expect("input");
    assert_eq!(
        turn_steer_params("thr_1", "turn_9", input, None),
        json!({"threadId": "thr_1", "expectedTurnId": "turn_9",
                "input": [{"type": "text", "text": "focus on tests"}]})
    );
}

#[test]
fn a_steer_keeps_the_application_context_key() {
    assert_eq!(
        turn_steer_params("thr_1", "turn_9", vec![], Some("Fixed environment")),
        json!({"threadId":"thr_1","expectedTurnId":"turn_9","input":[],
                "additionalContext":{"minicode":{"kind":"application","value":"Fixed environment"}}})
    );
    assert!(
        turn_steer_params("thr_1", "turn_9", vec![], Some(" "))
            .get("additionalContext")
            .is_none()
    );
}

#[test]
fn attachments_follow_todays_shapes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let small = dir.path().join("shot.jpg");
    std::fs::write(&small, b"img").expect("small");
    let large = dir.path().join("large.png");
    std::fs::write(&large, vec![0u8; (MAX_INLINE_IMAGE_BYTES + 1) as usize]).expect("large");
    let pdf = dir.path().join("report.pdf");
    std::fs::write(&pdf, b"%PDF").expect("pdf");
    let attach = |name: &str, mime: &str, kind, path: PathBuf| TurnAttachment {
        name: name.into(),
        mime_type: mime.into(),
        kind,
        path,
    };
    let quoted = |path: &Path| Value::String(path.display().to_string()).to_string();
    let items = input_items(
        " Review ",
        &[
            attach("shot.jpg", "image/jpg", AttachmentKind::Image, small),
            attach(
                "large.png",
                "image/png",
                AttachmentKind::Image,
                large.clone(),
            ),
            attach(
                "report.pdf",
                "application/pdf",
                AttachmentKind::File,
                pdf.clone(),
            ),
            attach(
                "src",
                FOLDER_MIME,
                AttachmentKind::Folder,
                dir.path().to_owned(),
            ),
        ],
    )
    .expect("items");
    assert_eq!(
        items,
        [
            text("Review"),
            json!({"type": "image", "url": format!("data:image/jpeg;base64,{}", STANDARD.encode(b"img"))}),
            json!({"type": "localImage", "path": large.to_string_lossy()}),
            text(&format!("Attached file (read from disk): {}", quoted(&pdf))),
            text(&format!(
                "Attached folder (list or read the files inside from this path): {}",
                quoted(dir.path())
            )),
        ]
    );
    let only = input_items(
        "",
        &[attach(
            "report.pdf",
            "application/pdf",
            AttachmentKind::File,
            pdf,
        )],
    )
    .expect("items");
    assert_eq!(only[0], text(attachments::ATTACHMENT_ONLY_PROMPT));
    let missing = input_items(
        "x",
        &[attach(
            "report.pdf",
            "application/pdf",
            AttachmentKind::File,
            PathBuf::new(),
        )],
    );
    assert_eq!(
            missing,
            Err(HarnessError::Failed { message: "Cannot attach \"report.pdf\": no local file path is available. Attach the file again.".into() })
        );
    let gone = input_items(
        "x",
        &[attach(
            "gone.png",
            "image/png",
            AttachmentKind::Image,
            dir.path().join("gone.png"),
        )],
    );
    assert!(
        matches!(&gone, Err(reason) if reason.to_string().starts_with("attachment gone.png is unreadable: ")),
        "{gone:?}"
    );
}

#[test]
fn a_missing_thread_is_recognized() {
    assert!(is_recoverable_resume_error("Thread thr_x not found"));
    assert!(is_recoverable_resume_error("unknown thread id"));
    assert!(!is_recoverable_resume_error("rate limited"));
    assert!(!is_recoverable_resume_error("network down"));
}

#[test]
fn deltas_map_as_they_come() {
    assert_eq!(
        map_notification("item/agentMessage/delta", &json!({"delta": "Hello"})).events,
        [HarnessEvent::MessageDelta {
            text: "Hello".into()
        }]
    );
    assert_eq!(
        map_notification("item/agentMessage/delta", &json!({"delta": "\n\n"})).events,
        [HarnessEvent::MessageDelta {
            text: "\n\n".into()
        }]
    );
    assert_eq!(
        map_notification(
            "item/reasoning/summaryTextDelta",
            &json!({"delta": "thinking…"})
        )
        .events,
        [HarnessEvent::ReasoningDelta {
            text: "thinking…".into()
        }]
    );
}

#[test]
fn task_progress_preserves_step_text_without_adopting_todo_fields() {
    let tasks = map_notification(
        "turn/plan/updated",
        &json!({"plan": [
            {"step": "  Inspect  ", "id": 7, "status": "SKIP-PED"},
            {"step": " ", "content": "Not a step", "status": "done"},
            {"content": "Not a step"},
            {"step": "Ship", "status": "future_status"}
        ]}),
    );
    let [HarnessEvent::TasksUpdated { items, .. }] = tasks.events.as_slice() else {
        panic!("not a task list: {:?}", tasks.events);
    };
    assert_eq!(
        items,
        &[
            TaskItem {
                id: None,
                text: "  Inspect  ".into(),
                status: TaskStatus::Cancelled
            },
            TaskItem {
                id: None,
                text: "Ship".into(),
                status: TaskStatus::Pending
            },
        ]
    );
}

#[test]
fn task_progress_keeps_its_statuses() {
    let tasks = map_notification(
        "turn/plan/updated",
        &json!({"turnId": "turn_1", "explanation": "The inspection is done.",
                "plan": [{"step": "Inspect", "status": "completed"}, {"step": "Implement", "status": "inProgress"}]}),
    );
    assert_eq!(
        tasks.events,
        [HarnessEvent::TasksUpdated {
            key: Some("turn_1".into()),
            explanation: Some("The inspection is done.".into()),
            merge: false,
            authoritative: false,
            provider_session_id: None,
            items: vec![
                TaskItem {
                    id: None,
                    text: "Inspect".into(),
                    status: TaskStatus::Completed,
                },
                TaskItem {
                    id: None,
                    text: "Implement".into(),
                    status: TaskStatus::InProgress,
                },
            ],
        }]
    );
}

#[test]
fn a_completed_image_generation_is_an_image() {
    let item = json!({"id": "image_1", "type": "imageGeneration", "result": "aW1hZ2U=",
            "revisedPrompt": "A clean product photo", "savedPath": "/tmp/image_1.png"});
    assert!(
        map_notification("item/started", &json!({"item": item}))
            .events
            .is_empty()
    );
    assert_eq!(
        map_notification("item/completed", &json!({"item": item})).events,
        [HarnessEvent::ImageGenerated {
            item_id: "image_1".into(),
            name: "generated-image".into(),
            alt: Some("A clean product photo".into()),
            image: GeneratedImage::Inline {
                data: "aW1hZ2U=".into()
            },
        }]
    );
    let empty = json!({"item": {"id": "image_2", "type": "imageGeneration", "result": ""}});
    assert!(map_notification("item/completed", &empty).events.is_empty());
}

#[test]
fn echoed_user_messages_map_to_nothing() {
    let item = json!({"id": "msg_1", "type": "userMessage",
            "content": [{"type": "text", "text": "hey are you there"}]});
    for method in ["item/started", "item/completed"] {
        assert!(
            map_notification(method, &json!({"item": item}))
                .events
                .is_empty()
        );
    }
}

#[test]
fn sub_agent_activity_is_a_live_agent_row() {
    let started = first(
        "item/completed",
        json!({"item": {"id": "sa_1", "type": "subAgentActivity", "kind": "started",
                "agentPath": "/root/explore-auth", "agentThreadId": "thr_child"}}),
    );
    assert!(
        matches!(&started, HarnessEvent::ToolStarted { call_id, kind, status, title, .. }
                if call_id == "sa_1" && kind.as_deref() == Some("agent")
                    && status.as_deref() == Some("in_progress") && title == "Explore Auth subagent"),
        "{started:?}"
    );
    let interrupted = first(
        "item/completed",
        json!({"item": {"id": "sa_1", "type": "subAgentActivity", "kind": "interrupted",
                "agentPath": "/root/explore-auth"}}),
    );
    assert!(
        matches!(&interrupted, HarnessEvent::ToolUpdated { call_id, kind, status, detail, .. }
                if call_id == "sa_1" && kind.as_deref() == Some("agent")
                    && status.as_deref() == Some("failed")
                    && detail.as_deref() == Some("Subagent interrupted.")),
        "{interrupted:?}"
    );
}

#[test]
fn sleep_items_publish_a_foreground_wait_until_completion() {
    let params = json!({"item": {"id": "sleep_1", "type": "sleep", "durationMs": 60000}});
    let started = first("item/started", params.clone());
    assert!(
        matches!(&started, HarnessEvent::ToolStarted { call_id, title, kind, status, background: false, .. }
            if call_id == "sleep_1" && title == "Wait"
                && kind.as_deref() == Some("wait") && status.as_deref() == Some("in_progress")),
        "{started:?}"
    );
    let completed = first("item/completed", params);
    assert!(
        matches!(&completed, HarnessEvent::ToolUpdated { call_id, title, kind, status, .. }
            if call_id == "sleep_1" && title.as_deref() == Some("Wait")
                && kind.as_deref() == Some("wait") && status.as_deref() == Some("completed")),
        "{completed:?}"
    );
}

#[test]
fn collab_agent_calls_keep_their_model_and_failures() {
    let spawn = first(
        "item/completed",
        json!({"item": {"id": "spawn", "type": "collabAgentToolCall", "tool": "spawnAgent",
                "model": "gpt-5.6-sol", "status": "completed"}}),
    );
    assert!(
        matches!(&spawn, HarnessEvent::ToolUpdated { kind, agent_model, .. }
                if kind.as_deref() == Some("agent") && agent_model.as_deref() == Some("gpt-5.6-sol")),
        "{spawn:?}"
    );
    let wait = first(
        "item/started",
        json!({"item": {"id": "collab_1", "type": "collabAgentToolCall", "tool": "wait",
                "status": "inProgress", "receiverThreadIds": ["thr_a", "thr_b"], "agentsStates": {}}}),
    );
    assert!(
        matches!(&wait, HarnessEvent::ToolStarted { call_id, title, kind, status, background: false, .. }
                if call_id == "collab_1" && title == "Wait for 2 subagents"
                    && kind.as_deref() == Some("wait") && status.as_deref() == Some("in_progress")),
        "{wait:?}"
    );
    let failed = first(
        "item/completed",
        json!({"item": {"id": "collab_1", "type": "collabAgentToolCall", "tool": "wait",
                "status": "completed", "receiverThreadIds": ["thr_a", "thr_b"],
                "agentsStates": {"thr_a": {"status": "completed", "message": "done"},
                    "thr_b": {"status": "errored", "message": "worker disconnected"}}}}),
    );
    assert!(
        matches!(&failed, HarnessEvent::ToolUpdated { call_id, kind, status, detail, .. }
                if call_id == "collab_1" && kind.as_deref() == Some("wait")
                    && status.as_deref() == Some("failed")
                    && detail.as_deref() == Some("worker disconnected")),
        "{failed:?}"
    );
}

#[test]
fn a_completed_message_does_not_end_the_turn() {
    let mapped = map_notification(
        "item/completed",
        &json!({"item": {"id": "msg_2", "type": "agentMessage", "text": "I'll inspect the changelog first."}}),
    );
    assert_eq!(mapped.turn_completed, None);
    assert_eq!(mapped.active_turn_id, None);
    assert_eq!(
        mapped.events,
        [
            HarnessEvent::MessageSnapshot {
                text: "I'll inspect the changelog first.".into()
            },
            HarnessEvent::MessageCompleted,
        ]
    );
}

#[test]
fn turn_ends_complete_the_stream_and_clear_the_turn() {
    let completed = map_notification(
        "turn/completed",
        &json!({"turn": {"id": "turn_1", "status": "completed"}}),
    );
    assert_eq!(
        completed.turn_completed.map(|end| end.status),
        Some(TurnStatus::Completed)
    );
    assert_eq!(completed.active_turn_id, Some(None));
    assert!(completed.events.contains(&HarnessEvent::MessageCompleted));
    assert!(completed.events.contains(&HarnessEvent::ReasoningCompleted));
    let aborted = map_notification("turn/aborted", &json!({"turn": {"id": "turn_1"}}));
    assert_eq!(
        aborted.turn_completed.map(|end| end.status),
        Some(TurnStatus::Interrupted)
    );
    assert_eq!(aborted.active_turn_id, Some(None));
}

#[test]
fn unknown_methods_map_to_nothing() {
    assert_eq!(
        map_notification("future/unknown", &json!({"x": 1})),
        Mapped::default()
    );
}

#[test]
fn approval_requests_map_with_their_call_and_title() {
    let id = RequestId("7".into());
    let (kind, event) = map_approval_request(
        "item/commandExecution/requestApproval",
        &json!({"itemId": "cmd_1", "command": "rm -rf /", "reason": "cleanup"}),
        &id,
    )
    .expect("an approval");
    assert_eq!(kind, ApprovalKind::Command);
    assert!(
        matches!(&event, HarnessEvent::ApprovalRequested { request_id, call_id, kind, title, .. }
                if *request_id == id && call_id.as_deref() == Some("cmd_1")
                    && kind.as_deref() == Some("execute") && title == "rm -rf / — cleanup"),
        "{event:?}"
    );
    let (_, readable) = map_approval_request(
        "item/commandExecution/requestApproval",
        &json!({"itemId": "cmd_read", "command": "/bin/zsh -lc \"cat src/App.tsx\"",
                "cwd": "/Users/me/project", "reason": "Inspect the app",
                "commandActions": [{"type": "read", "command": "cat src/App.tsx", "name": "App.tsx",
                    "path": "/Users/me/project/src/App.tsx"}]}),
        &RequestId("8".into()),
    )
    .expect("an approval");
    let HarnessEvent::ApprovalRequested {
        title,
        kind,
        preview: Some(preview),
        ..
    } = readable
    else {
        panic!("{readable:?}");
    };
    assert_eq!(title, "Read src/App.tsx");
    assert_eq!(kind.as_deref(), Some("execute"));
    assert_eq!(preview.kind, PreviewKind::Shell);
    assert_eq!(
        preview.path.as_deref(),
        Some("/Users/me/project/src/App.tsx")
    );
    assert_eq!(preview.file_name.as_deref(), Some("App.tsx"));
    assert_eq!(
        preview.command.as_deref(),
        Some("/bin/zsh -lc \"cat src/App.tsx\"")
    );
    for command in [
        "find /work -name '*.md' -delete",
        "  echo first\nfind /work -delete\n",
    ] {
        let (_, event) = map_approval_request(
            "item/commandExecution/requestApproval",
            &json!({"command":command}),
            &id,
        )
        .unwrap();
        assert!(
            matches!(event, HarnessEvent::ApprovalRequested { preview: Some(preview), .. } if preview.command.as_deref() == Some(command))
        );
    }
    for params in [json!({}), json!({"command":""}), json!({"command":"  "})] {
        let (_, event) =
            map_approval_request("item/commandExecution/requestApproval", &params, &id).unwrap();
        assert!(
            matches!(event, HarnessEvent::ApprovalRequested { preview: Some(preview), .. } if preview.command.is_none())
        );
    }
    let (kind, event) = map_approval_request(
        "item/fileChange/requestApproval",
        &json!({"itemId": "fc_1", "reason": "Write config"}),
        &RequestId("3".into()),
    )
    .expect("an approval");
    assert_eq!(kind, ApprovalKind::FileChange);
    assert!(
        matches!(&event, HarnessEvent::ApprovalRequested { title, .. } if title == "Write config"),
        "{event:?}"
    );
    assert_eq!(approval_decision(true), "accept");
    assert_eq!(approval_decision(false), "decline");
}

fn child_bash(status: &str, output: Option<&str>) -> Vec<HarnessEvent> {
    let mut item = json!({"id": "cmd_1", "type": "commandExecution", "command": "npm test",
            "status": status});
    if let Some(output) = output {
        item["aggregatedOutput"] = output.into();
    }
    map_subagent_steps(
        "agent-1",
        "item/completed",
        &json!({"threadId": "thr_1", "item": item}),
    )
}

#[test]
fn only_a_failed_child_tool_keeps_its_output() {
    let failed = child_bash("failed", Some("Tests failed: assertion error"));
    assert!(
        matches!(&failed[..], [HarnessEvent::AgentStep { call_id, step_id, kind, text, status, detail, .. }]
                if call_id == "agent-1" && step_id == "cmd_1" && *kind == AgentStepKind::Tool
                    && text == "npm test" && status.as_deref() == Some("failed")
                    && detail.as_deref() == Some("Tests failed: assertion error")),
        "{failed:?}"
    );
    let settled = child_bash("completed", Some("12 passed"));
    assert!(
        matches!(&settled[..], [HarnessEvent::AgentStep { detail: None, .. }]),
        "{settled:?}"
    );
}

#[test]
fn child_messages_reasoning_and_model_have_their_own_steps() {
    let message = map_subagent_steps(
        "row",
        "item/completed",
        &json!({"item": {"id": "child_msg", "type": "agentMessage", "text": "No regressions."}}),
    );
    assert!(
        matches!(&message[..], [HarnessEvent::AgentStep { step_id, kind: AgentStepKind::Message, text, .. }]
                if step_id == "child_msg:text" && text == "No regressions."),
        "{message:?}"
    );
    let reasoning = map_subagent_steps(
        "row",
        "item/completed",
        &json!({"item": {"id": "rs", "type": "reasoning", "summary": ["Thinking."]}}),
    );
    assert!(
        matches!(&reasoning[..], [HarnessEvent::AgentStep { step_id, kind: AgentStepKind::Reasoning, .. }]
                if step_id == "rs:reasoning"),
        "{reasoning:?}"
    );
    let model = map_subagent_steps(
        "row",
        "thread/started",
        &json!({"thread": {"id": "thr_child", "model": "gpt-5.6-sol"}}),
    );
    assert!(
        matches!(&model[..], [HarnessEvent::ToolUpdated { call_id, agent_model, .. }]
                if call_id == "row" && agent_model.as_deref() == Some("gpt-5.6-sol")),
        "{model:?}"
    );
    let delta = map_subagent_steps(
        "row",
        "item/agentMessage/delta",
        &json!({"itemId": "child_msg", "delta": "No"}),
    );
    assert!(delta.is_empty());
}

mod commands;

mod errors;

mod usage;
