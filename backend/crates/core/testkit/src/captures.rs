use std::collections::BTreeMap;

use minicode_harness::api::TurnConfig;
use minicode_protocol::sessions::RuntimeMode;
use serde_json::Value;

use crate::support::backend_root;

pub const CLAUDE: &[&str] = &[
    "import-orca-claude-adapter-capture-early-steer",
    "import-orca-claude-adapter-capture-fold",
    "import-orca-claude-adapter-capture-miss",
    "import-orca-claude-lifecycle-capture-auth-failed",
    "import-orca-claude-lifecycle-capture-interrupt-lost",
    "import-t3code-claude_background_subagent_lifecycle",
    "import-t3code-claude_background_task_wake",
    "import-t3code-claude_compact_after_peer_turn",
    "import-t3code-claude_local_bash_task",
    "import-t3code-claude_mcp_tool_presentation",
    "import-t3code-claude_result_is_error",
    "import-t3code-message_steering",
    "import-t3code-multi_turn",
    "import-t3code-queued_turn",
    "import-t3code-simple",
    "import-t3code-subagent",
    "import-t3code-turn_interrupt",
    "import-t3code-turn_interrupt_mid_tool",
];

pub const CODEX: &[&str] = &[
    "import-t3code-message_steering",
    "import-t3code-multi_turn",
    "import-t3code-simple",
    "import-t3code-subagent",
    "import-t3code-subagent_v2",
    "import-t3code-subagent_v2_approval",
    "import-t3code-thread_rollback",
    "import-t3code-todo_list",
    "import-t3code-turn_interrupt",
    "import-t3code-turn_interrupt_mid_tool",
    "import-t3code-web_search",
];

pub const OPENCODE: &[&str] = &[
    "import-t3code-opencode2_compaction",
    "import-t3code-opencode2_interrupt",
    "import-t3code-opencode2_permission",
    "import-t3code-opencode2_question",
    "import-t3code-opencode2_revert",
    "import-t3code-opencode2_simple",
    "import-t3code-opencode2_subagent",
];

pub const PI: &[&str] = &[
    "import-t3code-message_steering",
    "import-t3code-multi_turn",
    "import-t3code-pi_compaction",
    "import-t3code-simple",
    "import-t3code-turn_interrupt_mid_tool",
];

pub const EXCLUDED: &[(&str, &str)] = &[
    ("claude", "import-orca-claude-lifecycle-capture-batch-lead"),
    (
        "claude",
        "import-orca-claude-lifecycle-capture-cancel-async",
    ),
    ("claude", "import-t3code-tool_call_denied_write"),
    ("pi", "import-t3code-thread_rollback"),
];

pub fn covers(harness: &str, name: &str) -> bool {
    let replayed = match harness {
        "claude" => CLAUDE,
        "codex" => CODEX,
        "opencode" => OPENCODE,
        "pi" => PI,
        _ => panic!("unknown harness {harness}"),
    };
    replayed.contains(&name) || EXCLUDED.contains(&(harness, name))
}

pub fn capture_input(harness: &str, name: &str) -> (Value, Vec<Value>) {
    let root = backend_root();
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

pub fn claude_sdk_input_barriers(steps: &mut Vec<String>) {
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

pub fn pi_idle_barriers(steps: &mut Vec<String>) {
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

pub fn opencode_instructions(steps: &mut Vec<String>) {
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

pub fn capture_config(harness: &str, receipt: &Value, records: &[Value]) -> TurnConfig {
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

pub fn prompt_text(record: &Value, source_line: usize, records: &[Value]) -> String {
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
