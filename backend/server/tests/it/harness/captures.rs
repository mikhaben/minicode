use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_harness::api::stream_text::join_stream_text;
use minicode_harness::api::{
    HarnessEvent, HarnessSignal, InteractionReply, PermissionDecision, SteerInput, TurnConfig,
    TurnInput, TurnOutcome, UserQuestionReply,
};
use minicode_protocol::sessions::RuntimeMode;
use minicode_testkit::contract::{self, CaptureAction, CaptureScenario, Fixture, Invariant};
use minicode_testkit::scenario::{self, LOG_ENV, SCENARIO_ENV, VERSION_ENV};
use serde_json::{Value, json};

use crate::support::FAKE;
use crate::support::requests::open_request;
use crate::support::sandbox::Sandbox;

const TIMEOUT: Duration = Duration::from_secs(25);
const COMPLETE: &str = "capture.complete";

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace")
        .to_owned()
}

pub(super) fn capture_input(harness: &str, name: &str) -> (Value, Vec<Value>) {
    let root = repository();
    let receipt: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(format!(
            "server/tests/captures/receipts/{harness}-{name}.json"
        )))
        .expect("receipt"),
    )
    .expect("receipt JSON");
    let records = std::fs::read_to_string(root.join(receipt["source"].as_str().expect("source")))
        .expect("primary recording")
        .lines()
        .map(|line| serde_json::from_str(line).expect("primary record"))
        .collect();
    (receipt, records)
}

async fn replay(harness_id: &str, name: &str) {
    let (receipt, records) = capture_input(harness_id, name);
    let source = repository().join(receipt["scenario"].as_str().expect("scenario path"));
    scenario::load(&source).expect("native steps");
    let config = capture_config(harness_id, &receipt, &records);
    let sandbox = Sandbox::new();
    let state_dir = sandbox.root().join("state");
    std::fs::create_dir(&state_dir).expect("state");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700))
        .expect("private state");
    let binary = sandbox.root().join(harness_id);
    std::os::unix::fs::symlink(FAKE, &binary).expect("named fake");
    let path = sandbox.root().join("capture.jsonl");
    let mut steps: Vec<String> = std::fs::read_to_string(&source)
        .expect("scenario")
        .lines()
        .map(str::to_owned)
        .collect();
    let mut actions = Vec::new();
    let mut turns = 0;
    let mut gates = Vec::new();
    for driver in receipt["driverRecords"].as_array().expect("drivers") {
        let record = &driver["record"];
        let line = driver["sourceLine"].as_u64().expect("driver source line") as usize;
        let frame = &record["frame"];
        let kind = frame["method"]
            .as_str()
            .or_else(|| frame["type"].as_str())
            .unwrap_or("");
        let prompt = record["kind"] == "dispatch"
            || matches!(
                kind,
                "prompt.offer"
                    | "prompt"
                    | "turn/start"
                    | "turn/steer"
                    | "session.prompt"
                    | "session.promptAsync"
            );
        let steer = kind == "turn/steer"
            || frame["streamingBehavior"] == "steer"
            || frame["message"]["priority"] == "now"
            || (name.ends_with("claude_background_subagent_lifecycle")
                && record["label"] == "prompt.offer:2")
            || (record["kind"] == "dispatch" && turns > 0);
        let interrupted = record["kind"] == "control"
            || matches!(
                kind,
                "query.interrupt" | "turn/interrupt" | "abort" | "session.interrupt"
            )
            || (kind == "session.abort"
                && !record["label"].as_str().expect("label").contains("cleanup"));
        if steer || interrupted {
            let step = receipt["steps"]
                .as_array()
                .expect("step mappings")
                .iter()
                .find(|step| step["sourceLine"].as_u64() == Some(line as u64))
                .expect("driver native step")["step"]
                .as_u64()
                .expect("step index") as usize;
            let point = format!("capture.driver.{line}");
            gates.push((step - 1, format!(r#"{{"pause":"{point}"}}"#)));
            actions.push(CaptureAction::Checkpoint {
                reached: sandbox.root().join(format!("pause/{point}.reached")),
                release: sandbox.root().join(format!("pause/{point}.release")),
            });
        }
        if prompt {
            let text = prompt_text(record, line, &records);
            if steer {
                actions.push(CaptureAction::Steer(SteerInput {
                    text,
                    attachments: Vec::new(),
                }));
            } else if text == "/compact" {
                actions.push(CaptureAction::Settled(turns));
                actions.push(CaptureAction::Compact {
                    config: config.clone(),
                    instructions: None,
                });
                turns += 1;
            } else {
                if turns > 0 {
                    actions.push(CaptureAction::Settled(turns));
                }
                turns += 1;
                actions.push(CaptureAction::Submit(TurnInput {
                    run_id: format!("capture-turn-{turns}"),
                    text,
                    attachments: Vec::new(),
                    config: config.clone(),
                    instructions: None,
                    objectives: None,
                }));
            }
        } else if interrupted {
            if name.ends_with("turn_interrupt_mid_tool") || name.ends_with("opencode2_interrupt") {
                actions.push(CaptureAction::ToolStarted);
            }
            actions.push(CaptureAction::Interrupt);
        } else if matches!(kind, "compact" | "session.compact") {
            actions.push(CaptureAction::Settled(turns));
            actions.push(CaptureAction::Compact {
                config: config.clone(),
                instructions: None,
            });
            turns += 1;
        } else if matches!(kind, "thread/revert" | "session.revert.stage") {
            actions.push(CaptureAction::Settled(turns));
            actions.push(CaptureAction::Rewind);
        } else if record["label"] == "item/tool/requestUserInput" {
            let answers = frame["result"]["answers"]
                .as_object()
                .expect("captured answers")
                .iter()
                .map(|(id, answer)| {
                    (
                        id.clone(),
                        answer["answers"]
                            .as_array()
                            .expect("answer labels")
                            .iter()
                            .map(|label| label.as_str().expect("label").to_owned())
                            .collect(),
                    )
                })
                .collect();
            actions.push(CaptureAction::Reply(InteractionReply::Answer(
                UserQuestionReply::Answered {
                    answers,
                    custom: BTreeMap::new(),
                },
            )));
        } else if record["label"] == "item/commandExecution/requestApproval"
            || kind == "permission.reply"
        {
            let decision = frame["result"]["decision"]
                .as_str()
                .or_else(|| frame["input"]["decision"].as_str())
                .or_else(|| frame["input"]["reply"].as_str())
                .expect("captured decision");
            let reply = match decision {
                "accept" | "once" => PermissionDecision::Allow,
                "reject" => PermissionDecision::Deny { message: None },
                _ => panic!("unsupported captured decision {decision}"),
            };
            actions.push(CaptureAction::Reply(InteractionReply::Approval(reply)));
        } else if kind == "session.form.reply" {
            let answers = frame["input"]["answer"]
                .as_object()
                .expect("form answers")
                .iter()
                .map(|(id, answer)| {
                    (
                        id.clone(),
                        vec![answer.as_str().expect("form option").to_owned()],
                    )
                })
                .collect();
            actions.push(CaptureAction::Reply(InteractionReply::Answer(
                UserQuestionReply::Answered {
                    answers,
                    custom: BTreeMap::new(),
                },
            )));
        }
    }
    gates.sort_by_key(|(step, _)| *step);
    let pauses = gates
        .iter()
        .map(|(_, line)| {
            serde_json::from_str::<Value>(line).expect("pause JSON")["pause"]
                .as_str()
                .expect("point")
                .to_owned()
        })
        .chain(std::iter::once(COMPLETE.to_owned()))
        .collect::<Vec<_>>()
        .join(",");
    for (step, gate) in gates.into_iter().rev() {
        steps.insert(step, gate);
    }
    if harness_id == "pi" {
        pi_idle_barriers(&mut steps);
    }
    steps.push(format!(r#"{{"pause":"{COMPLETE}"}}"#));
    std::fs::write(&path, format!("{}\n", steps.join("\n"))).expect("synchronized scenario");
    actions.push(CaptureAction::Settled(turns));
    let mut outcomes = vec![TurnOutcome::Completed; turns];
    if name.contains("interrupt") {
        *outcomes.last_mut().expect("turn") = TurnOutcome::Cancelled;
    }
    if name.ends_with("claude_result_is_error") {
        outcomes[0] = TurnOutcome::Failed {
            message: "Failed to authenticate. API Error: 401 Invalid authentication credentials"
                .into(),
            auth_required: true,
            unavailable: None,
        };
    }
    if name.ends_with("capture-auth-failed") {
        outcomes[0] = TurnOutcome::Failed {
            message: "Not logged in · Please run /login".into(),
            auth_required: true,
            unavailable: None,
        };
    }
    if name.ends_with("pi_compaction") {
        outcomes[1] = TurnOutcome::Failed {
            message: "Nothing to compact (session too small)".into(),
            auth_required: false,
            unavailable: None,
        };
    }
    let fake_log = sandbox.root().join("capture.log");
    let mut env = sandbox.env();
    for (key, value) in [
        (
            scenario::for_name(SCENARIO_ENV, harness_id),
            path.as_os_str(),
        ),
        (
            scenario::for_name(LOG_ENV, harness_id),
            fake_log.as_os_str(),
        ),
        (
            scenario::for_name(VERSION_ENV, harness_id),
            std::ffi::OsStr::new(receipt["fakeVersion"].as_str().expect("version")),
        ),
        ("MINICODE_TEST_PAUSE".into(), std::ffi::OsStr::new(&pauses)),
    ] {
        env.0.insert(key.into(), value.into());
    }
    let request = open_request(
        &format!("capture-{harness_id}"),
        sandbox.root().to_owned(),
        binary,
        env,
        config.clone(),
        state_dir,
    );
    let harness = match harness_id {
        "claude" => minicode_integrations::claude::harness(),
        "codex" => minicode_integrations::codex::harness(),
        "opencode" => minicode_integrations::opencode::harness(),
        "pi" => minicode_integrations::pi::harness(),
        _ => panic!("unknown harness {harness_id}"),
    };
    let report = contract::replay_capture(
        harness.as_ref(),
        CaptureScenario {
            fixture: Fixture {
                request,
                fake_log: Some(fake_log.clone()),
            },
            path,
            actions,
            errors: Vec::new(),
            outcomes,
            completion_point: sandbox.root().join(format!("pause/{COMPLETE}.reached")),
            timeout: TIMEOUT,
        },
    )
    .await
    .unwrap_or_else(|error| {
        panic!(
            "{harness_id}/{name}: {error}; fake log: {:?}",
            scenario::read_log(&fake_log)
        )
    });
    for invariant in [
        Invariant::BoundFirst,
        Invariant::NoSettleOnOpen,
        Invariant::TurnSettlesOnce,
        Invariant::ExitedLast,
        Invariant::RequestsSettle,
        Invariant::SubagentParentKnown,
        Invariant::CloseLeavesNoDescendant,
    ] {
        assert!(report.checked.contains(&invariant), "{invariant:?}");
    }
    assert_shown(harness_id, name, &shown(&report.signals), &records);
}

pub(super) fn claude_sdk_input_barriers(steps: &mut Vec<String>) {
    let is_init = |line: &String| {
        let value: Value = serde_json::from_str(line).expect("step JSON");
        value["emit"]["type"] == "system" && value["emit"]["subtype"] == "init"
    };
    let Some(init) = steps.iter().position(is_init) else {
        return;
    };
    let offered: Vec<_> = steps[..init]
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            let value: Value = serde_json::from_str(line).expect("step JSON");
            (value["expect_stdin"]["type"] == "user").then_some(i)
        })
        .skip(1)
        .collect();
    let mut pending = Vec::new();
    for i in offered.into_iter().rev() {
        pending.push(steps.remove(i));
    }
    let init = steps
        .iter()
        .position(is_init)
        .expect("native init retained");
    steps.splice(init + 1..init + 1, pending.into_iter().rev());
}

#[test]
fn sdk_offers_do_not_block_init_or_reorder_native_frames_and_inputs() {
    let first = r#"{"expect_stdin":{"type":"user","message":"first"}}"#.to_owned();
    let second = r#"{"expect_stdin":{"type":"user","message":"second"}}"#.to_owned();
    let third = r#"{"expect_stdin":{"type":"user","message":"third"}}"#.to_owned();
    let hook = r#"{"emit":{"type":"system","subtype":"hook_started"}}"#.to_owned();
    let init = r#"{"emit":{"type":"system","subtype":"init"}}"#.to_owned();
    let result = r#"{"emit":{"type":"result","is_error":true}}"#.to_owned();
    let gate = r#"{"pause":"driver"}"#.to_owned();
    let mut steps = vec![
        first.clone(),
        gate.clone(),
        second.clone(),
        third.clone(),
        hook.clone(),
        init.clone(),
        result.clone(),
    ];
    claude_sdk_input_barriers(&mut steps);
    assert_eq!(
        steps,
        vec![
            first.clone(),
            gate,
            hook.clone(),
            init.clone(),
            second,
            third,
            result.clone()
        ]
    );
    let single = vec![first, hook, init, result];
    let mut steps = single.clone();
    claude_sdk_input_barriers(&mut steps);
    assert_eq!(steps, single);
}

pub(super) fn pi_idle_barriers(steps: &mut Vec<String>) {
    let stats: Vec<_> = steps
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let value: Value = serde_json::from_str(line).expect("step JSON");
            (value["expect_stdin"]["type"] == "get_session_stats").then_some(index)
        })
        .collect();
    for index in stats.into_iter().rev() {
        steps.splice(index..index, [
            r#"{"expect_stdin":{"type":"get_state"}}"#.into(),
            r#"{"respond":{"type":"response","id":"$id","command":"get_state","success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":0}}}"#.into(),
        ]);
    }
}

pub(super) fn opencode_instructions(steps: &mut Vec<String>) {
    let prompt = steps.iter().position(|line| {
        let value: Value = serde_json::from_str(line).expect("step JSON");
        value["expect_http"]["method"] == "POST"
            && value["expect_http"]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("/prompt"))
    });
    let Some(index) = prompt else {
        return;
    };
    let mut expect: Value = serde_json::from_str(&steps[index]).expect("step JSON");
    let path = expect["expect_http"]["path"].as_str().expect("path");
    let session = path
        .strip_prefix("/api/session/")
        .and_then(|rest| rest.strip_suffix("/prompt"))
        .expect("a prompt path")
        .to_owned();
    expect["expect_http"]["method"] = "PUT".into();
    expect["expect_http"]["path"] =
        format!("/api/experimental/session/{session}/instructions/entries/minicode").into();
    if let Some(fields) = expect["expect_http"].as_object_mut() {
        fields.remove("body");
    }
    steps.splice(
        index..index,
        [
            expect.to_string(),
            r#"{"http_respond":{"status":200,"body":{"data":true}}}"#.into(),
        ],
    );
}

fn shown(signals: &[HarnessSignal]) -> Value {
    #[derive(Default)]
    struct Turn {
        messages: Vec<String>,
        message: String,
        tools: Vec<(String, String, Option<String>)>,
    }
    impl Turn {
        fn end_message(&mut self) {
            if !self.message.is_empty() {
                self.messages.push(std::mem::take(&mut self.message));
            }
        }
        fn is_empty(&self) -> bool {
            self.messages.is_empty() && self.message.is_empty() && self.tools.is_empty()
        }
        fn into_value(mut self) -> Value {
            self.end_message();
            let tools: Vec<Value> = self
                .tools
                .into_iter()
                .map(|(id, title, status)| json!({"id": id, "title": title, "status": status}))
                .collect();
            json!({"messages": self.messages, "tools": tools})
        }
    }
    let mut turns = Vec::new();
    let mut turn = Turn::default();
    for signal in signals {
        match signal {
            HarnessSignal::Event(HarnessEvent::MessageDelta { text }) => {
                turn.message = join_stream_text(&turn.message, text);
            }
            HarnessSignal::Event(HarnessEvent::MessageCompleted) => turn.end_message(),
            HarnessSignal::Event(HarnessEvent::ToolStarted {
                call_id,
                title,
                status,
                ..
            }) => match turn.tools.iter_mut().find(|(id, ..)| id == call_id) {
                Some(row) => {
                    row.1.clone_from(title);
                    if status.is_some() {
                        row.2.clone_from(status);
                    }
                }
                None => {
                    turn.end_message();
                    turn.tools
                        .push((call_id.clone(), title.clone(), status.clone()));
                }
            },
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id,
                title,
                status,
                ..
            }) => {
                if let Some(row) = turn.tools.iter_mut().find(|(id, ..)| id == call_id) {
                    if let Some(title) = title {
                        row.1.clone_from(title);
                    }
                    if status.is_some() {
                        row.2.clone_from(status);
                    }
                }
            }
            HarnessSignal::TurnSettled { .. } => turns.push(std::mem::take(&mut turn).into_value()),
            _ => {}
        }
    }
    if !turn.is_empty() {
        turns.push(turn.into_value());
    }
    Value::Array(turns)
}

fn recorded_strings(records: &[Value]) -> std::collections::HashSet<&str> {
    fn walk<'a>(value: &'a Value, into: &mut std::collections::HashSet<&'a str>) {
        match value {
            Value::String(text) => {
                into.insert(text);
            }
            Value::Array(items) => items.iter().for_each(|item| walk(item, into)),
            Value::Object(fields) => fields.values().for_each(|value| walk(value, into)),
            _ => {}
        }
    }
    let mut strings = std::collections::HashSet::new();
    records.iter().for_each(|record| walk(record, &mut strings));
    strings
}

fn made_of(text: &str, recorded: &std::collections::HashSet<&str>) -> bool {
    let pieces: Vec<&str> = recorded
        .iter()
        .copied()
        .filter(|piece| !piece.is_empty() && text.contains(piece))
        .collect();
    let mut reached = vec![false; text.len() + 1];
    reached[0] = true;
    for at in 0..text.len() {
        if reached[at] {
            for piece in &pieces {
                if text[at..].starts_with(piece) {
                    reached[at + piece.len()] = true;
                }
            }
        }
    }
    reached[text.len()]
}

fn assert_shown(harness: &str, name: &str, actual: &Value, records: &[Value]) {
    let expected_name = match (harness, name) {
        ("pi", "import-t3code-message_steering") => "import-t3code-message_steering-split-messages",
        ("claude", "import-t3code-claude_background_subagent_lifecycle") => {
            "import-t3code-claude_background_subagent_lifecycle-wake-turns"
        }
        _ => name,
    };
    let path = repository().join(format!(
        "server/tests/captures/expected/{harness}-{expected_name}.json"
    ));
    let expected: Value = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).expect("expected JSON"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            assert!(
                std::env::var_os("MINICODE_UPDATE_GOLDENS").is_some_and(|value| value == "1"),
                "{} is missing; MINICODE_UPDATE_GOLDENS=1 records it",
                path.display()
            );
            std::fs::create_dir_all(path.parent().expect("folder")).expect("expected folder");
            let text = serde_json::to_string_pretty(actual).expect("JSON");
            std::fs::write(&path, text + "\n").expect("record expected");
            eprintln!("recorded {} for approval", path.display());
            return;
        }
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    };
    let recorded = recorded_strings(records);
    for turn in expected.as_array().expect("turns") {
        for message in turn["messages"].as_array().expect("messages") {
            let message = message.as_str().expect("message");
            assert!(
                made_of(message, &recorded),
                "{harness}/{name}: the approved message {message:?} isn't made of the recording's strings"
            );
        }
        for tool in turn["tools"].as_array().expect("tools") {
            let id = tool["id"].as_str().expect("call id");
            let own = id.rsplit(':').next().unwrap_or(id);
            assert!(
                recorded.contains(id) || recorded.contains(own),
                "{harness}/{name}: the approved tool call {id} names no call of the recording"
            );
        }
    }
    assert_eq!(
        actual,
        &expected,
        "{harness}/{name}: the session showed\n{}",
        serde_json::to_string_pretty(actual).expect("JSON")
    );
}

pub(super) fn capture_config(harness: &str, receipt: &Value, records: &[Value]) -> TurnConfig {
    let drivers = receipt["driverRecords"].as_array().expect("drivers");
    let first = |kind: &str| {
        drivers
            .iter()
            .find(|driver| {
                let frame = &driver["record"]["frame"];
                frame["method"] == kind || frame["type"] == kind
            })
            .expect("captured request")["record"]["frame"]
            .clone()
    };
    let (model, mode, model_settings) = match harness {
        "claude" => {
            let model = records
                .iter()
                .find_map(|record| {
                    let frame = &record["frame"];
                    (frame["type"] == "system" && frame["subtype"] == "init")
                        .then(|| frame["model"].as_str())
                        .flatten()
                })
                .or_else(|| receipt["captureHeader"]["metadata"]["model"].as_str())
                .unwrap_or("claude-sonnet-4-6");
            let permission = records
                .iter()
                .find_map(|record| record["frame"]["permissionMode"].as_str())
                .or_else(|| {
                    drivers.iter().find_map(|driver| {
                        driver["record"]["frame"]["options"]["permissionMode"].as_str()
                    })
                });
            let mode = if permission == Some("default") {
                RuntimeMode::Supervised
            } else {
                RuntimeMode::FullAccess
            };
            (model.to_owned(), mode, BTreeMap::new())
        }
        "codex" => {
            let frame = first("turn/start");
            let params = &frame["params"];
            let mode = match params["sandboxPolicy"]["type"]
                .as_str()
                .expect("sandbox type")
            {
                "dangerFullAccess" => RuntimeMode::FullAccess,
                "workspaceWrite" => RuntimeMode::AutoAcceptEdits,
                "readOnly" => RuntimeMode::Supervised,
                other => panic!("unsupported captured sandbox {other}"),
            };
            (
                params["model"].as_str().expect("captured model").to_owned(),
                mode,
                BTreeMap::new(),
            )
        }
        "pi" => {
            let model = records
                .iter()
                .find_map(|record| {
                    (record["frame"]["command"] == "get_state")
                        .then_some(&record["frame"]["data"]["model"])
                })
                .expect("recorded Pi state");
            (
                format!(
                    "{}/{}",
                    model["provider"].as_str().expect("provider"),
                    model["id"].as_str().expect("model id")
                ),
                RuntimeMode::FullAccess,
                BTreeMap::new(),
            )
        }
        "opencode" => {
            let model = records
                .iter()
                .find_map(|record| {
                    let frame = &record["frame"];
                    if frame["operation"] == "session.create" {
                        Some(&frame["data"]["data"]["model"])
                    } else {
                        None
                    }
                })
                .expect("recorded OpenCode session model");
            let settings = model["variant"]
                .as_str()
                .map(|variant| [("variant".into(), variant.into())].into())
                .unwrap_or_default();
            (
                format!(
                    "{}/{}",
                    model["providerID"].as_str().expect("provider"),
                    model["id"].as_str().expect("model")
                ),
                RuntimeMode::Supervised,
                settings,
            )
        }
        _ => panic!("unknown harness {harness}"),
    };
    TurnConfig {
        model: Some(model),
        runtime_mode: mode,
        model_settings,
    }
}

pub(super) fn prompt_text(record: &Value, source_line: usize, records: &[Value]) -> String {
    let frame = &record["frame"];
    if let Some(text) = record["text"]
        .as_str()
        .or_else(|| frame["message"]["message"]["content"].as_str())
        .or_else(|| frame["message"].as_str())
    {
        return text.to_owned();
    }
    if let Some(parts) = frame["params"]["input"]
        .as_array()
        .or_else(|| frame["input"]["parts"].as_array())
    {
        return parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    records[source_line..]
        .iter()
        .find_map(|record| {
            let response = &record["frame"];
            (response["operation"] == "session.prompt")
                .then(|| response["data"]["data"]["payload"]["text"].as_str())
                .flatten()
        })
        .expect("recorded prompt payload")
        .to_owned()
}

macro_rules! capture_tests {
    ($registry:ident, $harness:literal; $($test:ident => $name:literal),+ $(,)?) => {
        pub(super) const $registry: &[&str] = &[$($name),+];
        $(#[tokio::test]
        async fn $test() { replay($harness, $name).await; })+
    };
}

capture_tests!(CLAUDE, "claude";
    claude_claude_adapter_capture_early_steer => "import-orca-claude-adapter-capture-early-steer",
    claude_claude_adapter_capture_fold => "import-orca-claude-adapter-capture-fold",
    claude_claude_adapter_capture_miss => "import-orca-claude-adapter-capture-miss",
    claude_claude_lifecycle_capture_auth_failed => "import-orca-claude-lifecycle-capture-auth-failed",
    claude_claude_lifecycle_capture_interrupt_lost => "import-orca-claude-lifecycle-capture-interrupt-lost",
    claude_claude_background_subagent_lifecycle => "import-t3code-claude_background_subagent_lifecycle",
    claude_claude_background_task_wake => "import-t3code-claude_background_task_wake",
    claude_claude_compact_after_peer_turn => "import-t3code-claude_compact_after_peer_turn",
    claude_claude_local_bash_task => "import-t3code-claude_local_bash_task",
    claude_claude_mcp_tool_presentation => "import-t3code-claude_mcp_tool_presentation",
    claude_claude_result_is_error => "import-t3code-claude_result_is_error",
    claude_message_steering => "import-t3code-message_steering",
    claude_multi_turn => "import-t3code-multi_turn",
    claude_queued_turn => "import-t3code-queued_turn",
    claude_simple => "import-t3code-simple",
    claude_subagent => "import-t3code-subagent",
    claude_turn_interrupt => "import-t3code-turn_interrupt",
    claude_turn_interrupt_mid_tool => "import-t3code-turn_interrupt_mid_tool"
);

capture_tests!(CODEX, "codex";
    codex_message_steering => "import-t3code-message_steering",
    codex_multi_turn => "import-t3code-multi_turn",
    codex_simple => "import-t3code-simple",
    codex_subagent => "import-t3code-subagent",
    codex_subagent_v2 => "import-t3code-subagent_v2",
    codex_subagent_v2_approval => "import-t3code-subagent_v2_approval",
    codex_thread_rollback => "import-t3code-thread_rollback",
    codex_todo_list => "import-t3code-todo_list",
    codex_turn_interrupt => "import-t3code-turn_interrupt",
    codex_turn_interrupt_mid_tool => "import-t3code-turn_interrupt_mid_tool",
    codex_web_search => "import-t3code-web_search"
);

capture_tests!(OPENCODE, "opencode";
    opencode_opencode2_compaction => "import-t3code-opencode2_compaction",
    opencode_opencode2_interrupt => "import-t3code-opencode2_interrupt",
    opencode_opencode2_permission => "import-t3code-opencode2_permission",
    opencode_opencode2_question => "import-t3code-opencode2_question",
    opencode_opencode2_revert => "import-t3code-opencode2_revert",
    opencode_opencode2_simple => "import-t3code-opencode2_simple",
    opencode_opencode2_subagent => "import-t3code-opencode2_subagent"
);

capture_tests!(PI, "pi";
    pi_message_steering => "import-t3code-message_steering",
    pi_multi_turn => "import-t3code-multi_turn",
    pi_pi_compaction => "import-t3code-pi_compaction",
    pi_simple => "import-t3code-simple",
    pi_turn_interrupt_mid_tool => "import-t3code-turn_interrupt_mid_tool"
);

pub(super) const EXCLUDED: &[(&str, &str)] = &[
    ("claude", "import-orca-claude-lifecycle-capture-batch-lead"),
    (
        "claude",
        "import-orca-claude-lifecycle-capture-cancel-async",
    ),
    ("claude", "import-t3code-tool_call_denied_write"),
    ("pi", "import-t3code-thread_rollback"),
];

pub(super) fn covers(harness: &str, name: &str) -> bool {
    let replayed = match harness {
        "claude" => CLAUDE,
        "codex" => CODEX,
        "opencode" => OPENCODE,
        "pi" => PI,
        _ => panic!("unknown harness {harness}"),
    };
    replayed.contains(&name) || EXCLUDED.contains(&(harness, name))
}

#[test]
fn capture_inventory_has_41_full_flows_and_four_named_exclusions() {
    let root = repository();
    let paths: Vec<_> = std::fs::read_dir(root.join("server/tests/captures/receipts"))
        .expect("receipts")
        .map(|entry| entry.expect("receipt").path())
        .collect();
    assert_eq!(paths.len(), 45);
    assert_eq!(CLAUDE.len() + CODEX.len() + OPENCODE.len() + PI.len(), 41);
    assert_eq!(EXCLUDED.len(), 4);
    for path in paths {
        let receipt: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("receipt")).expect("JSON");
        let scenario = Path::new(receipt["scenario"].as_str().expect("path"));
        let name = scenario.file_stem().expect("stem").to_str().expect("UTF-8");
        let harness = receipt["harness"].as_str().expect("harness");
        assert!(
            covers(harness, name),
            "no full flow or D112 exclusion for {}",
            path.display()
        );
        assert!(root.join(scenario).is_file());
        assert!(
            root.join(receipt["source"].as_str().expect("source"))
                .is_file()
        );
    }
}
