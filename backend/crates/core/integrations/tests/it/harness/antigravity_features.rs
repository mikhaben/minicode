use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use minicode_harness::api::{
    Admission, AttachmentKind, CatalogContext, ControlOutcome, GeneratedImage, GeneratedMediaSink,
    HarnessEvent, HarnessSignal, InteractionReply, NativeCommand, OpenRequest, PermissionDecision,
    ResumeRef, SavedImage, SessionControl, SteerInput, TurnAttachment, TurnConfig, TurnInput,
    TurnOutcome,
};
use minicode_integrations::antigravity;
use minicode_kernel::SessionId;
use minicode_protocol::sessions::{ApprovalDecision, RuntimeMode};
use serde_json::{Value, json};

use super::antigravity::{
    MODEL, TIMEOUT, approval, new_lab, open_run, prompts, scenario_path, text, unenforceable,
};
use super::{agent_grant, events, model_config, prompt, settled};
use crate::support::{fake_exe, guard};

fn mode(runtime_mode: RuntimeMode) -> TurnConfig {
    TurnConfig {
        runtime_mode,
        ..model_config(MODEL)
    }
}

fn init_frame(caps: Value) -> String {
    json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {
        "protocolVersion": 1,
        "agentInfo": {"name": "Antigravity ACP Server", "version": "1.6.4"},
        "agentCapabilities": caps,
        "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]
    }}})
    .to_string()
}

fn modes_result(session_id: &str, current: &str, offered: &[&str]) -> Value {
    let options: Vec<Value> = offered
        .iter()
        .map(|value| json!({"value": value, "name": value}))
        .collect();
    json!({
        "sessionId": session_id,
        "configOptions": [
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": MODEL, "options": [{"value": MODEL, "name": "Gemini 3.5 Pro"}]},
            {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": current, "options": options}
        ]
    })
}

#[tokio::test]
async fn auto_mode_works_without_strict_and_escalates_permissions_to_the_user() {
    let lab = new_lab();
    lab.tool_permission(None);
    let steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(json!({
            "loadSession": true,
            "sessionCapabilities": {"resume": {}},
            "_meta": {"antigravity": {"autoReview": true}}
        })),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_auto", "default", &["default", "accept-edits", "auto", "plan"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/set_config_option", "params": {"sessionId": "agy_auto", "configId": "mode", "value": "auto"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_auto", "update": {"sessionUpdate": "current_mode_update", "currentModeId": "auto"}}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_auto"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "id": 0, "method": "session/request_permission", "params": {
            "sessionId": "agy_auto",
            "toolCall": {
                "toolCallId": "call_esc",
                "title": "Edit a.rs",
                "kind": "edit",
                "locations": [{"path": "$work/a.rs"}],
                "_meta": {"antigravity": {"autoReview": {"trigger": "policy"}}}
            },
            "options": [
                {"optionId": "proceed_once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "cancel", "name": "Deny", "kind": "reject_once"}
            ]
        }}}).to_string(),
        json!({"expect_stdin": {"id": 0, "result": {"outcome": {"outcome": "selected", "optionId": "proceed_once"}}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_auto", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}}}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "end_turn"}}}).to_string(),
    ];
    let raw = lab.path("auto-escalate.jsonl");
    std::fs::write(&raw, steps.join("\n") + "\n").expect("scenario");
    let scenario = lab.in_work(&raw);
    let config = mode(RuntimeMode::Auto);
    let mut run = open_run(lab.request_at("auto-escalate", &scenario, config.clone()))
        .await
        .expect("auto opens without strict toolPermission");
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Run it", config)))
        .await
        .expect("submit");
    assert_eq!(admitted, Admission::Accepted);
    let asked = run.until(|signals| approval(signals).is_some()).await;
    let request = approval(&asked).expect("escalated request becomes approval card");
    run.session
        .respond(
            request.clone(),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .expect("respond");
    let signals = run.settled().await;
    assert!(events(&signals).iter().any(|event| matches!(
        event,
        HarnessEvent::ApprovalResolved { request_id, decision }
            if *request_id == request && *decision == ApprovalDecision::Allow
    )));
    assert_eq!(text(&signals), "Done.");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    run.close().await;
}

#[tokio::test]
async fn auto_mode_refuses_when_account_does_not_offer_auto() {
    let lab = new_lab();
    lab.tool_permission(None);
    let steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(json!({"loadSession": true, "sessionCapabilities": {"resume": {}}})),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_no_auto", "default", &["default", "accept-edits", "plan"])}}).to_string(),
    ];
    let scenario = lab.path("auto-missing.jsonl");
    std::fs::write(&scenario, steps.join("\n") + "\n").expect("scenario");
    let error = open_run(lab.request_at("auto-missing", &scenario, mode(RuntimeMode::Auto)))
        .await
        .map(|_| ())
        .expect_err("account without Auto must fail closed");
    let message = unenforceable(&error).unwrap_or_else(|| panic!("{error:?}"));
    assert!(message.contains("Auto mode"), "{message}");
    assert!(message.contains("default, accept-edits, plan"), "{message}");
    assert_eq!(prompts(&lab, "auto-missing"), 0);
}

#[tokio::test]
async fn auto_mode_adds_bypass_sandbox_hint_only_with_minicode_cli_and_tracks_mode_switches() {
    const RULES: &str = "Follow the rules.";
    let lab = new_lab();
    let ends =
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}})
            .to_string();
    let caps = json!({
        "loadSession": true,
        "sessionCapabilities": {"resume": {}},
        "_meta": {"antigravity": {"systemPrompt": {"append": true}}}
    });
    let set_mode = |value: &str| {
        [
            json!({"expect_stdin": {"method": "session/set_config_option", "params": {"sessionId": "agy_cli", "configId": "mode", "value": value}}}).to_string(),
            json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}).to_string(),
        ]
    };
    let steps = vec![
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps.clone()),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_cli", "default", &["default", "accept-edits", "auto"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cli"}}}).to_string(),
        ends.clone(),
        set_mode("auto")[0].clone(),
        set_mode("auto")[1].clone(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cli"}}}).to_string(),
        ends.clone(),
        set_mode("default")[0].clone(),
        set_mode("default")[1].clone(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cli"}}}).to_string(),
        ends.clone(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cli"}}}).to_string(),
        ends.clone(),
        set_mode("auto")[0].clone(),
        set_mode("auto")[1].clone(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cli"}}}).to_string(),
        ends.clone(),
    ];
    let scenario = lab.path("auto-cli-switch.jsonl");
    std::fs::write(&scenario, steps.join("\n") + "\n").expect("scenario");
    let mut run = open_run(OpenRequest {
        instructions: Some(RULES.into()),
        grant: Some(agent_grant(|name| lab.path(name))),
        ..lab.request_at("auto-cli-switch", &scenario, mode(RuntimeMode::Supervised))
    })
    .await
    .expect("open supervised with cli");

    let mut turn_count = 0usize;
    for (text_in, target_mode) in [
        ("One", RuntimeMode::Supervised),
        ("Two", RuntimeMode::Auto),
        ("Three", RuntimeMode::Supervised),
    ] {
        let admitted = tokio::time::timeout(
            TIMEOUT,
            run.session.submit(prompt(text_in, mode(target_mode))),
        )
        .await
        .expect("submit");
        assert_eq!(admitted, Admission::Accepted, "{text_in}");
        turn_count += 1;
        let signals = run
            .until(|signals| settled(signals).len() == turn_count)
            .await;
        assert_eq!(settled(&signals)[turn_count - 1], &TurnOutcome::Completed);
    }

    let op = SessionControl::Compact {
        config: mode(RuntimeMode::Supervised),
        instructions: None,
        objectives: None,
    };
    assert!(matches!(
        run.session.control(op).await.expect("compact"),
        ControlOutcome::Compaction(Admission::Accepted)
    ));
    turn_count += 1;
    run.until(|signals| settled(signals).len() == turn_count)
        .await;

    let admitted = tokio::time::timeout(
        TIMEOUT,
        run.session.submit(prompt("Four", mode(RuntimeMode::Auto))),
    )
    .await
    .expect("submit after compact");
    assert_eq!(admitted, Admission::Accepted);
    turn_count += 1;
    run.until(|signals| settled(signals).len() == turn_count)
        .await;
    run.close().await;

    let frames = lab.stdin("auto-cli-switch");
    let new_req = frames
        .iter()
        .find(|f| f["method"] == "session/new")
        .expect("session/new");
    let appended = new_req
        .pointer("/params/_meta/antigravity/systemPrompt/append")
        .and_then(Value::as_str)
        .expect("append");
    assert_eq!(appended, RULES);
    assert!(!appended.contains("BypassSandbox"));

    let sent_prompts: Vec<String> = frames
        .iter()
        .filter(|f| f["method"] == "session/prompt")
        .map(|f| f["params"]["prompt"].to_string())
        .collect();
    assert_eq!(sent_prompts.len(), 5, "{sent_prompts:#?}");
    assert!(
        !sent_prompts[0].contains("BypassSandbox"),
        "turn 1 supervised"
    );
    assert!(
        sent_prompts[1].contains("BypassSandbox: true"),
        "turn 2 entered Auto: {}",
        sent_prompts[1]
    );
    assert!(
        sent_prompts[2].contains("no longer Auto"),
        "turn 3 left Auto: {}",
        sent_prompts[2]
    );
    assert!(
        sent_prompts[4].contains(RULES) && sent_prompts[4].contains("BypassSandbox: true"),
        "turn 4 after compact in Auto: {}",
        sent_prompts[4]
    );

    let no_cli_steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_no_cli", "auto", &["default", "auto"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_no_cli"}}}).to_string(),
        ends,
    ];
    let no_cli_scenario = lab.path("auto-no-cli.jsonl");
    std::fs::write(&no_cli_scenario, no_cli_steps.join("\n") + "\n").expect("scenario");
    let mut no_cli = open_run(OpenRequest {
        instructions: Some(RULES.into()),
        grant: None,
        ..lab.request_at("auto-no-cli", &no_cli_scenario, mode(RuntimeMode::Auto))
    })
    .await
    .expect("open auto without cli");
    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            no_cli.session.submit(prompt("Hi", mode(RuntimeMode::Auto))),
        )
        .await
        .expect("submit"),
        Admission::Accepted
    );
    no_cli.settled().await;
    no_cli.close().await;
    let no_cli_frames = lab.stdin("auto-no-cli");
    assert!(
        !no_cli_frames
            .iter()
            .any(|f| f.to_string().contains("BypassSandbox")),
        "without minicode-cli grant, BypassSandbox must not be sent: {no_cli_frames:#?}"
    );
}

#[tokio::test]
async fn commands_discover_reads_available_commands_update_and_closes_empty_session() {
    let lab = new_lab();
    let harness = antigravity::harness();
    let commands = harness.commands().expect("antigravity lists commands");
    assert!(!commands.replaces_file_skills());
    let found = commands
        .discover(CatalogContext {
            binary: fake_exe(),
            env: lab.env(&scenario_path("52-commands"), &lab.log("commands")),
            cwd: lab.path("work"),
            guard: guard(),
            state_dir: lab.path("state"),
        })
        .await
        .expect("discover commands");
    assert_eq!(
        found,
        [
            NativeCommand {
                name: "goal".into(),
                description: Some("Run until done.".into()),
                hint: None,
            },
            NativeCommand {
                name: "usage".into(),
                description: Some("Show session token usage and account quota".into()),
                hint: None,
            },
            NativeCommand {
                name: "mine".into(),
                description: Some("User skill already listed by Minicode".into()),
                hint: None,
            },
        ]
    );
    let frames = lab.stdin("commands");
    assert!(
        frames
            .iter()
            .any(|frame| frame["method"] == "session/close"),
        "empty probe session must be closed: {frames:#?}"
    );
    assert!(
        !frames
            .iter()
            .any(|frame| frame["method"] == "session/prompt"),
        "command discovery must not send a prompt: {frames:#?}"
    );
}

#[tokio::test]
async fn prompt_and_steer_neutralize_minicode_text_while_keeping_user_slash_commands() {
    let lab = new_lab();
    let caps = json!({"loadSession": true, "sessionCapabilities": {"resume": {}}});
    let steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_cmd", "default", &["default", "auto"])}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_cmd", "update": {"sessionUpdate": "available_commands_update", "availableCommands": [
            {"name": "compact"},
            {"name": "plan"},
            {"name": "goal"},
            {"name": "schedule"},
            {"name": "boost"},
            {"name": "test"}
        ]}}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cmd"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_cmd", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Quota 90%"}}}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cmd"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_cmd", "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Working"}}}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_cmd"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "end_turn"}}}).to_string(),
    ];
    let scenario = lab.path("cmd-neutralize.jsonl");
    std::fs::write(&scenario, steps.join("\n") + "\n").expect("scenario");
    let attachment = lab.path("my /plan");
    std::fs::create_dir_all(attachment.parent().expect("parent")).expect("dir");
    std::fs::write(&attachment, "hello").expect("attachment");

    let mut run = open_run(OpenRequest {
        instructions: Some(
            "Write to /tmp, /Volumes, /plan.txt or /custom and never run /plan, /plan. or /compact automatically.".into(),
        ),
        ..lab.request_at("cmd-neutralize", &scenario, mode(RuntimeMode::Supervised))
    })
    .await
    .expect("open");

    let bare = TurnInput {
        run_id: "r1".into(),
        text: "/usage".into(),
        attachments: Vec::new(),
        config: mode(RuntimeMode::Supervised),
        instructions: None,
        objectives: Some("Do not call /goal yet.".into()),
    };
    assert_eq!(
        tokio::time::timeout(TIMEOUT, run.session.submit(bare))
            .await
            .expect("submit bare"),
        Admission::Accepted
    );
    run.until(|signals| settled(signals).len() == 1).await;

    let main_turn = TurnInput {
        run_id: "r2".into(),
        text: concat!(
            "<minicode kind=\"handoff\" from=\"claude\">\n[user]\nWrite to /tmp and /plan old\n</minicode>\n\n",
            "/plan ship it\n\n---\nReferenced note \"Ops\":\n\nKeep /tmp and avoid /boost"
        )
        .into(),
        attachments: vec![TurnAttachment {
            name: "my /plan".into(),
            mime_type: "text/plain".into(),
            kind: AttachmentKind::File,
            path: attachment,
        }],
        config: mode(RuntimeMode::Supervised),
        instructions: None,
        objectives: Some("Remember /schedule rules for /tmp.".into()),
    };
    assert_eq!(
        tokio::time::timeout(TIMEOUT, run.session.submit(main_turn))
            .await
            .expect("submit main"),
        Admission::Accepted
    );
    run.until(|signals| {
        events(signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::ReasoningDelta { .. }))
    })
    .await;
    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            run.session.steer(SteerInput {
                text:
                    "<minicode kind=\"message\" from=\"p\">\nCheck /tmp and /test\n</minicode>\n\n/plan next"
                        .into(),
                attachments: Vec::new(),
            })
        )
        .await
        .expect("steer")
        .expect("steer ok"),
        Admission::Accepted
    );
    run.until(|signals| settled(signals).len() == 2).await;
    run.close().await;

    let sent_prompts: Vec<Value> = lab
        .stdin("cmd-neutralize")
        .into_iter()
        .filter(|frame| frame["method"] == "session/prompt")
        .map(|frame| frame["params"]["prompt"].clone())
        .collect();
    assert_eq!(sent_prompts.len(), 3, "{sent_prompts:#?}");

    let bare_blocks = sent_prompts[0].as_array().expect("bare blocks");
    assert_eq!(bare_blocks.len(), 1, "{bare_blocks:#?}");
    assert_eq!(bare_blocks[0]["text"], "/usage");

    let turn_text: String = sent_prompts[1]
        .as_array()
        .expect("main blocks")
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n<<<BLOCK>>>\n");
    assert!(
        turn_text.contains(
            "Write to /tmp, /Volumes, /plan.txt or /custom and never run \u{2060}/plan, \u{2060}/plan. or \u{2060}/compact"
        ),
        "{turn_text}"
    );
    assert!(
        turn_text.contains("\u{2060}/schedule rules for /tmp."),
        "{turn_text}"
    );
    assert!(turn_text.contains("\\/plan\""), "{turn_text}");
    assert!(
        turn_text.contains("Write to /tmp and \u{2060}/plan old"),
        "{turn_text}"
    );
    assert!(
        turn_text.contains("Keep /tmp and avoid \u{2060}/boost"),
        "{turn_text}"
    );
    assert!(
        turn_text.contains("\n\n/plan ship it\n\n---"),
        "{turn_text}"
    );
    assert!(!turn_text.contains("\u{2060}/tmp"), "{turn_text}");
    assert!(!turn_text.contains("\u{2060}/custom"), "{turn_text}");
    assert!(!turn_text.contains("\u{2060}/plan ship"), "{turn_text}");

    let steer_text = sent_prompts[2][0]["text"].as_str().expect("steer text");
    assert!(
        steer_text.contains("Check /tmp and \u{2060}/test"),
        "{steer_text}"
    );
    assert!(steer_text.ends_with("\n\n/plan next"), "{steer_text}");
    assert!(!steer_text.contains("\u{2060}/tmp"), "{steer_text}");
    assert!(!steer_text.contains("\u{2060}/plan next"), "{steer_text}");
}

const PAUSE_ENV: &str = "MINICODE_TEST_PAUSE";
const JPEG_BYTES: [u8; 6] = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];

#[derive(Debug)]
struct SavedRecord {
    _session: String,
    _name: String,
    _mime: &'static str,
    _bytes: Vec<u8>,
}

#[derive(Debug, Default)]
struct SniffingMedia {
    saved: Mutex<Vec<SavedRecord>>,
}

#[async_trait]
impl GeneratedMediaSink for SniffingMedia {
    async fn save_image(
        &self,
        _session_id: &SessionId,
        _data: &str,
        _name: &str,
    ) -> Result<SavedImage, String> {
        Err("unexpected base64 call".into())
    }

    async fn save_image_bytes(
        &self,
        session_id: &SessionId,
        bytes: Vec<u8>,
        name: &str,
    ) -> Result<SavedImage, String> {
        let mime_type = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            "image/jpeg"
        } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']) {
            "image/png"
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            "image/webp"
        } else {
            return Err("not a supported image".into());
        };
        let size = bytes.len() as u64;
        let mut saved = self.saved.lock().expect("saved");
        saved.push(SavedRecord {
            _session: session_id.0.clone(),
            _name: name.to_owned(),
            _mime: mime_type,
            _bytes: bytes,
        });
        Ok(SavedImage {
            blob_id: format!("blob-{}", saved.len()),
            mime_type,
            size,
        })
    }

    async fn discard(&self, _session_id: &SessionId, _blob_ids: &[String]) {}
}

#[tokio::test]
async fn generated_images_are_swept_once_sniffed_by_bytes_and_ignore_symlinks() {
    let lab = new_lab();
    let point = "agy.img";
    let conv = lab
        .sandbox
        .home()
        .join(".gemini/antigravity-cli/brain/agy_img");
    std::fs::create_dir_all(conv.join("scratch")).expect("conv");
    std::fs::write(conv.join("preexisting.jpg"), JPEG_BYTES).expect("preexisting");

    let caps = json!({"loadSession": true, "sessionCapabilities": {"resume": {}}});
    let steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_img", "default", &["default"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_img"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img", "update": {"sessionUpdate": "tool_call", "toolCallId": "call_img", "name": "invoke_subagent", "kind": "other", "title": "Run invoke_subagent", "status": "in_progress", "rawInput": {"Role": "Image Generator", "TypeName": "image-generator"}}}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_img", "status": "completed"}}}}).to_string(),
        json!({"pause": point}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Here is your circle."}}}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_img"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Second turn."}}}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
    ];
    let scenario = lab.path("images.jsonl");
    std::fs::write(&scenario, steps.join("\n") + "\n").expect("scenario");
    let media = Arc::new(SniffingMedia::default());
    let mut req = lab.request_at("images", &scenario, mode(RuntimeMode::Supervised));
    req.env.0.insert(PAUSE_ENV.into(), point.into());
    req.media = Some(media.clone());
    let mut run = open_run(req).await.expect("open");

    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            run.session
                .submit(prompt("Draw a red circle", mode(RuntimeMode::Supervised)))
        )
        .await
        .expect("submit 1"),
        Admission::Accepted
    );
    minicode_testkit::pause::wait_for(&lab.path("pause").join(format!("{point}.reached")), true)
        .await;
    std::fs::write(conv.join("red_circle_1798616769899.jpg"), JPEG_BYTES).expect("jpeg");
    std::fs::write(conv.join("wrong_ext.png"), JPEG_BYTES).expect("wrong ext");
    std::fs::write(conv.join("scratch/nested.jpg"), JPEG_BYTES).expect("nested");
    std::fs::write(conv.join("notes.md"), "# Notes\n").expect("notes");
    let outside = lab.path("outside.jpg");
    std::fs::write(&outside, JPEG_BYTES).expect("outside");
    std::os::unix::fs::symlink(&outside, conv.join("link.jpg")).expect("symlink");
    std::fs::write(lab.path("pause").join(format!("{point}.release")), b"").expect("release");

    let signals = run.until(|signals| settled(signals).len() == 1).await;
    let first_settled = signals
        .iter()
        .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        .expect("settled");
    let images: Vec<(&str, &str)> = signals[..first_settled]
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ImageGenerated {
                name,
                image: GeneratedImage::Saved { mime_type, .. },
                ..
            }) => Some((name.as_str(), mime_type.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        images,
        [
            ("red_circle_1798616769899.jpg", "image/jpeg"),
            ("wrong_ext.jpg", "image/jpeg"),
        ],
        "{signals:#?}"
    );

    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            run.session
                .submit(prompt("Follow up", mode(RuntimeMode::Supervised)))
        )
        .await
        .expect("submit 2"),
        Admission::Accepted
    );
    let after_second = run.until(|signals| settled(signals).len() == 2).await;
    let total_images = events(&after_second)
        .into_iter()
        .filter(|event| matches!(event, HarnessEvent::ImageGenerated { .. }))
        .count();
    assert_eq!(
        total_images, 2,
        "second turn must not repeat turn 1 images: {after_second:#?}"
    );
    run.close().await;
}

#[tokio::test]
async fn failed_generation_leaves_no_image_and_unreadable_image_reports_without_failing_turn() {
    let lab = new_lab();
    let point = "agy.img_err";
    let conv = lab
        .sandbox
        .home()
        .join(".gemini/antigravity-cli/brain/agy_img_err");
    std::fs::create_dir_all(&conv).expect("conv");

    let caps = json!({"loadSession": true, "sessionCapabilities": {"resume": {}}});
    let steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_img_err", "default", &["default"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_img_err"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img_err", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Image generation failed (503)."}}}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_img_err"}}}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img_err", "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Generating"}}}}}).to_string(),
        json!({"pause": point}).to_string(),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_img_err", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Generated."}}}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
    ];
    let scenario = lab.path("images-err.jsonl");
    std::fs::write(&scenario, steps.join("\n") + "\n").expect("scenario");
    let media = Arc::new(SniffingMedia::default());
    let mut req = lab.request_at("images-err", &scenario, mode(RuntimeMode::Supervised));
    req.env.0.insert(PAUSE_ENV.into(), point.into());
    req.media = Some(media);
    let mut run = open_run(req).await.expect("open");

    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            run.session
                .submit(prompt("Try draw", mode(RuntimeMode::Supervised)))
        )
        .await
        .expect("submit 1"),
        Admission::Accepted
    );
    let first = run.until(|signals| settled(signals).len() == 1).await;
    assert!(
        !events(&first).iter().any(|event| matches!(
            event,
            HarnessEvent::ImageGenerated { .. } | HarnessEvent::Error { .. }
        )),
        "{first:#?}"
    );

    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            run.session
                .submit(prompt("Draw again", mode(RuntimeMode::Supervised)))
        )
        .await
        .expect("submit 2"),
        Admission::Accepted
    );
    minicode_testkit::pause::wait_for(&lab.path("pause").join(format!("{point}.reached")), true)
        .await;
    let locked = conv.join("locked.jpg");
    std::fs::write(&locked, JPEG_BYTES).expect("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    std::fs::write(lab.path("pause").join(format!("{point}.release")), b"").expect("release");

    let second = run.until(|signals| settled(signals).len() == 2).await;
    let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600));
    assert_eq!(
        settled(&second),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    assert!(
        events(&second).iter().any(|event| matches!(
            event,
            HarnessEvent::Error { message, continues: true, .. }
                if message.starts_with("Could not save generated image: locked.jpg:")
        )),
        "{second:#?}"
    );
    run.close().await;
}

#[tokio::test]
async fn full_access_leaves_auto_on_warm_switch_and_on_resume() {
    let lab = new_lab();
    lab.tool_permission(None);
    let caps = json!({"loadSession": true, "sessionCapabilities": {"resume": {}}});
    let ends =
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}})
            .to_string();

    let warm_steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps.clone()),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_warm", "auto", &["default", "auto"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_warm"}}}).to_string(),
        ends.clone(),
        json!({"expect_stdin": {"method": "session/set_config_option", "params": {"sessionId": "agy_warm", "configId": "mode", "value": "default"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_warm"}}}).to_string(),
        ends.clone(),
    ];
    let warm_scenario = lab.path("warm-auto-to-full.jsonl");
    std::fs::write(&warm_scenario, warm_steps.join("\n") + "\n").expect("scenario");
    let mut warm = open_run(OpenRequest {
        grant: Some(agent_grant(|name| lab.path(name))),
        ..lab.request_at("warm-auto-to-full", &warm_scenario, mode(RuntimeMode::Auto))
    })
    .await
    .expect("open warm");
    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            warm.session.submit(prompt("One", mode(RuntimeMode::Auto)))
        )
        .await
        .expect("submit 1"),
        Admission::Accepted
    );
    warm.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            warm.session
                .submit(prompt("Two", mode(RuntimeMode::FullAccess)))
        )
        .await
        .expect("submit 2"),
        Admission::Accepted
    );
    warm.until(|signals| settled(signals).len() == 2).await;
    warm.close().await;

    let warm_frames = lab.stdin("warm-auto-to-full");
    assert!(
        warm_frames.iter().any(|f| {
            f["method"] == "session/set_config_option" && f["params"]["value"] == "default"
        }),
        "switching Auto -> FullAccess must leave auto mode: {warm_frames:#?}"
    );
    let warm_prompts: Vec<String> = warm_frames
        .iter()
        .filter(|f| f["method"] == "session/prompt")
        .map(|f| f["params"]["prompt"].to_string())
        .collect();
    assert!(
        warm_prompts[1].contains("no longer Auto"),
        "leaving Auto -> FullAccess sends the left-auto hint: {warm_prompts:#?}"
    );

    let resume_steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps),
        json!({"expect_stdin": {"method": "session/resume", "params": {"sessionId": "agy_resumed_auto"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_resumed_auto", "auto", &["default", "auto"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/set_config_option", "params": {"sessionId": "agy_resumed_auto", "configId": "mode", "value": "default"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_resumed_auto"}}}).to_string(),
        ends,
    ];
    let resume_scenario = lab.path("resume-auto-as-full.jsonl");
    std::fs::write(&resume_scenario, resume_steps.join("\n") + "\n").expect("scenario");
    let mut resumed = open_run(OpenRequest {
        resume: Some(ResumeRef("agy_resumed_auto".into())),
        ..lab.request_at(
            "resume-auto-as-full",
            &resume_scenario,
            mode(RuntimeMode::FullAccess),
        )
    })
    .await
    .expect("open resumed");
    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            resumed
                .session
                .submit(prompt("Go", mode(RuntimeMode::FullAccess)))
        )
        .await
        .expect("submit resumed"),
        Admission::Accepted
    );
    resumed.settled().await;
    resumed.close().await;
    let resume_frames = lab.stdin("resume-auto-as-full");
    assert!(
        resume_frames.iter().any(|f| {
            f["method"] == "session/set_config_option" && f["params"]["value"] == "default"
        }),
        "resuming an auto session in FullAccess must switch back to default: {resume_frames:#?}"
    );
}

#[tokio::test]
async fn new_session_reuses_harness_last_commands_before_its_own_update_arrives() {
    let lab = new_lab();
    let harness = antigravity::harness();
    let discovered = harness
        .commands()
        .expect("antigravity lists commands")
        .discover(CatalogContext {
            binary: fake_exe(),
            env: lab.env(&scenario_path("52-commands"), &lab.log("reuse-probe")),
            cwd: lab.path("work"),
            guard: guard(),
            state_dir: lab.path("state"),
        })
        .await
        .expect("discover");
    assert!(!discovered.is_empty());

    let caps = json!({"loadSession": true, "sessionCapabilities": {"resume": {}}});
    let steps = [
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        init_frame(caps),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": modes_result("agy_early", "default", &["default"])}}).to_string(),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_early"}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}).to_string(),
    ];
    let scenario = lab.path("reuse-early.jsonl");
    std::fs::write(&scenario, steps.join("\n") + "\n").expect("scenario");
    let opened = harness
        .open(OpenRequest {
            instructions: Some("Keep /custom and /goal.txt, neutralize /goal.".into()),
            ..lab.request_at("reuse-early", &scenario, mode(RuntimeMode::Supervised))
        })
        .await
        .expect("open");
    assert_eq!(
        tokio::time::timeout(
            TIMEOUT,
            opened
                .session
                .submit(prompt("Hi", mode(RuntimeMode::Supervised)))
        )
        .await
        .expect("submit"),
        Admission::Accepted
    );
    tokio::time::timeout(TIMEOUT, opened.session.close())
        .await
        .expect("close");
    let sent = lab
        .stdin("reuse-early")
        .into_iter()
        .find(|frame| frame["method"] == "session/prompt")
        .expect("prompt");
    let first_block = sent["params"]["prompt"][0]["text"]
        .as_str()
        .expect("instructions text");
    assert!(
        first_block.contains("Keep /custom and /goal.txt, neutralize \u{2060}/goal."),
        "must reuse harness's last-seen command list before available_commands_update: {first_block}"
    );
}
