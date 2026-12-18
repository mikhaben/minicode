use std::path::Path;
use std::time::{Duration, Instant};

use minicode_protocol::sessions::{
    Block, HostSession, ProjectsOpen, ProjectsOpenParams, SessionStatus, SessionTopic,
    SessionTopicParams, SessionView, SessionsCancel, SessionsCompact, SessionsCreate,
    SessionsSteer, TurnState,
};
use minicode_testkit::scenario::{self, VERSION_ENV};
use serde_json::{Value, json};

use crate::flow::{Follower, command, idle, send, summary, texts};
use crate::support::daemon::{DAEMON_WAIT, Daemon};
use crate::support::fake::Fake;
use crate::support::golden::{Recorder, assert_golden};

const COMPLETE: &str = "capture.golden.complete";
const STEER: &str = "capture.golden.steer";

async fn reached(root: &Path, point: &str) {
    let path = root.join(format!("pause/{point}.reached"));
    let deadline = Instant::now() + DAEMON_WAIT;
    while !path.is_file() {
        assert!(Instant::now() < deadline, "fake never reached {point}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn wire_barriers(harness: &str, steps: &mut Vec<String>) {
    match harness {
        "pi" => super::captures::pi_idle_barriers(steps),
        "opencode" => super::captures::opencode_instructions(steps),
        _ => {}
    }
}

async fn capture(harness: &str, name: &str, golden: &str, expected: &str) {
    let (receipt, records) = super::captures::capture_input(harness, name);
    let drivers = receipt["driverRecords"].as_array().expect("drivers");
    let prompts: Vec<_> = drivers
        .iter()
        .filter(|driver| {
            let record = &driver["record"];
            record["kind"] == "dispatch"
                || record["frame"]["method"] == "turn/start"
                || matches!(
                    record["frame"]["type"].as_str(),
                    Some("prompt" | "session.prompt")
                )
        })
        .collect();
    assert_eq!(prompts.len(), if harness == "claude" { 2 } else { 1 });
    let config = super::captures::capture_config(harness, &receipt, &records);
    let text = |driver: &Value| {
        super::captures::prompt_text(
            &driver["record"],
            driver["sourceLine"].as_u64().expect("line") as usize,
            &records,
        )
    };
    let scenario = receipt["scenario"]
        .as_str()
        .expect("scenario")
        .strip_prefix("server/tests/scenarios/")
        .expect("native scenario");
    let fake = Fake::new(harness, &[scenario]);
    let scenario_path = fake.scenario_path(1);
    let mut steps: Vec<String> = std::fs::read_to_string(&scenario_path)
        .expect("steps")
        .lines()
        .map(str::to_owned)
        .collect();
    if prompts.len() == 2 {
        let line = &prompts[1]["sourceLine"];
        let step = receipt["steps"]
            .as_array()
            .expect("mappings")
            .iter()
            .find(|step| step["sourceLine"] == *line)
            .expect("second dispatch step")["step"]
            .as_u64()
            .expect("step") as usize;
        if let Some(uuid) = prompts[1]["record"]["sentUuid"].as_str() {
            steps.insert(step, json!({"bind_stdin_uuid":uuid}).to_string());
        }
        steps.insert(step - 1, format!(r#"{{"pause":"{STEER}"}}"#));
    }
    wire_barriers(harness, &mut steps);
    steps.push(format!(r#"{{"pause":"{COMPLETE}"}}"#));
    std::fs::write(&scenario_path, format!("{}\n", steps.join("\n"))).expect("gated copy");
    scenario::load(&scenario_path).expect("native gated steps");
    let mut options = fake.options();
    options.env.push((
        scenario::for_name(VERSION_ENV, harness),
        receipt["fakeVersion"]
            .as_str()
            .expect("fake version")
            .to_owned(),
    ));
    options
        .env
        .push(("MINICODE_TEST_PAUSE".into(), format!("{STEER},{COMPLETE}")));
    let daemon = Daemon::start(options);
    let recorder = Recorder::new();
    let sandbox = daemon.sandbox().root();
    recorder.alias(&sandbox.display().to_string(), "<root>");
    recorder.alias(
        &sandbox
            .canonicalize()
            .expect("canonical root")
            .display()
            .to_string(),
        "<root>",
    );
    let project_dir = sandbox.join("project");
    std::fs::create_dir(&project_dir).expect("project");
    recorder.step("connect");
    let client = daemon.connect_observed(recorder.observer()).await;
    let watcher = daemon.connect().await;
    recorder.step("open the project");
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: project_dir.display().to_string(),
        })
        .await
        .expect("project");
    recorder.step("create the captured session");
    let mode = serde_json::to_value(config.runtime_mode).expect("runtime mode");
    let session = command::<SessionsCreate>(
        &client,
        "capture-create",
        json!({
            "projectId":project.id, "harness":harness,
            "model":format!("{harness}:{}", config.model.as_deref().expect("model")),
            "modelSettings":config.model_settings, "runtimeMode":mode,
            "presentation":{"title":format!("Captured {harness} turn")},
        }),
    )
    .await
    .expect("create")
    .session_id;
    let mut follower = Follower::new(&watcher, &session).await;
    assert_eq!(
        follower.value.session.title,
        format!("Captured {harness} turn"),
        "creation must install the fixed title before any send"
    );
    recorder.step("send the recorded prompt");
    send(&client, "capture-send", &session, &text(prompts[0]))
        .await
        .expect("send");
    if prompts.len() == 2 {
        reached(sandbox, STEER).await;
        let dispatch = prompts[1]["sourceLine"].as_u64().expect("line") as usize;
        let call = records[..dispatch - 1]
            .iter()
            .find_map(|record| {
                record["frame"]["message"]["content"]
                    .as_array()?
                    .iter()
                    .find(|part| part["type"] == "tool_use")?["id"]
                    .as_str()
                    .map(str::to_owned)
            })
            .expect("a tool call recorded before the steer");
        follower
            .until("the recorded tool call before the steer", |value| {
                value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::Tool(tool) if tool.call_id.as_deref() == Some(call.as_str()))
                })
            })
            .await;
        recorder.step("steer the recorded prompt");
        command::<SessionsSteer>(
            &client,
            "capture-steer",
            json!({"sessionId":session,"text":text(prompts[1])}),
        )
        .await
        .expect("steer");
        std::fs::write(sandbox.join(format!("pause/{STEER}.release")), b"").expect("release steer");
    }
    follower
        .until("captured provider settlement", |value| {
            idle(value)
                && value.run_id.is_some()
                && texts(value, "assistant").join("").contains(expected)
        })
        .await;
    reached(sandbox, COMPLETE).await;
    let listed = summary(&watcher, &project, &session).await;
    assert_eq!(
        listed
            .latest_turn
            .expect("provider completion recorded")
            .state,
        TurnState::Settled
    );
    assert!(
        texts(&follower.value, "assistant")
            .join("")
            .contains(expected),
        "{:?}",
        follower.value
    );
    assert_eq!(fake.starts().len(), 1, "{}", daemon.output());
    assert!(
        fake.text_starts().is_empty(),
        "a fixed title must not run a title CLI"
    );
    recorder.step("read the captured transcript");
    let mut transcript = client
        .subscribe::<SessionTopic>(SessionTopicParams {
            app: None,
            session_id: session,
            view: SessionView::Full,
            window: None,
        })
        .await
        .expect("session subscription");
    transcript.next().await;
    drop(transcript);
    recorder
        .wait_for("transcript end", 1, |frame| frame["t"] == "end")
        .await;
    assert_golden("harness", golden, &recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_capture_turn_metrics() {
    capture(
        "claude",
        "import-orca-claude-adapter-capture-fold",
        "claude_capture_turn_metrics_g7",
        "FIRST DONE banana",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_simple_v2_d230() {
    capture(
        "codex",
        "import-t3code-simple",
        "codex_simple_v2_d230_g7",
        "fixture simple ok",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode2_simple() {
    capture(
        "opencode",
        "import-t3code-opencode2_simple",
        "opencode2_simple_g7",
        "391 is not prime",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_simple() {
    capture(
        "pi",
        "import-t3code-simple",
        "pi_simple_g7",
        "fixture simple ok",
    )
    .await;
}

enum Act {
    Send {
        line: usize,
        after: Option<&'static str>,
    },
    Steer {
        line: usize,
    },
    Cancel {
        line: usize,
    },
    Compact,
}

fn ended(value: &HostSession, id: &str) -> bool {
    idle(value)
        && value.session.blocks.iter().any(|block| {
            matches!(&**block, Block::User(user) if user.id == id && user.turn.as_ref().is_some_and(|turn| !matches!(turn.state, TurnState::Submitted | TurnState::Running)))
        })
}

async fn replay(
    harness: &str,
    name: &str,
    golden: &str,
    acts: &[Act],
    until: Option<usize>,
    expected: Option<&str>,
) {
    let (receipt, records) = super::captures::capture_input(harness, name);
    let config = super::captures::capture_config(harness, &receipt, &records);
    let step_of = |line: usize| {
        receipt["steps"]
            .as_array()
            .expect("mappings")
            .iter()
            .find(|step| step["sourceLine"].as_u64() == Some(line as u64))
            .expect("the record's native step")["step"]
            .as_u64()
            .expect("step") as usize
    };
    let prompt = |line: usize| {
        let driver = receipt["driverRecords"]
            .as_array()
            .expect("drivers")
            .iter()
            .find(|driver| driver["sourceLine"].as_u64() == Some(line as u64))
            .expect("the driver record");
        super::captures::prompt_text(&driver["record"], line, &records)
    };
    let gate = |line: usize| format!("golden.driver.{line}");
    let first_prompt = receipt["driverRecords"]
        .as_array()
        .expect("drivers")
        .iter()
        .find(|driver| {
            let record = &driver["record"];
            let frame = &record["frame"];
            record["kind"] == "dispatch"
                || matches!(
                    frame["method"].as_str().or_else(|| frame["type"].as_str()),
                    Some("prompt.offer" | "prompt" | "turn/start" | "session.prompt")
                )
        })
        .expect("a first prompt")["sourceLine"]
        .as_u64()
        .expect("line") as usize;
    let scenario = receipt["scenario"]
        .as_str()
        .expect("scenario")
        .strip_prefix("server/tests/scenarios/")
        .expect("native scenario");
    let fake = Fake::new(harness, &[scenario]);
    let scenario_path = fake.scenario_path(1);
    let mut steps: Vec<String> = std::fs::read_to_string(&scenario_path)
        .expect("steps")
        .lines()
        .map(str::to_owned)
        .collect();
    if let Some(line) = until {
        steps.truncate(step_of(line) - 1);
    }
    let mut gates: Vec<(usize, String)> = acts
        .iter()
        .filter_map(|act| match act {
            Act::Send {
                line,
                after: Some(_),
            }
            | Act::Steer { line }
            | Act::Cancel { line } => Some((step_of(*line), gate(*line))),
            _ => None,
        })
        .collect();
    gates.sort();
    for (step, point) in gates.iter().rev() {
        steps.insert(step - 1, format!(r#"{{"pause":"{point}"}}"#));
    }
    if harness == "claude" && receipt["captureHeader"]["protocol"] == "claude-agent-sdk.query" {
        super::captures::claude_sdk_input_barriers(&mut steps);
    }
    wire_barriers(harness, &mut steps);
    let mut pauses: Vec<String> = gates.into_iter().map(|(_, point)| point).collect();
    if until.is_none() {
        steps.push(format!(r#"{{"pause":"{COMPLETE}"}}"#));
        pauses.push(COMPLETE.to_owned());
    }
    std::fs::write(&scenario_path, format!("{}\n", steps.join("\n"))).expect("gated copy");
    scenario::load(&scenario_path).expect("native gated steps");
    let mut options = fake.options();
    options.env.push((
        scenario::for_name(VERSION_ENV, harness),
        receipt["fakeVersion"]
            .as_str()
            .expect("fake version")
            .to_owned(),
    ));
    if !pauses.is_empty() {
        options
            .env
            .push(("MINICODE_TEST_PAUSE".into(), pauses.join(",")));
    }
    let daemon = Daemon::start(options);
    let recorder = Recorder::new();
    let sandbox = daemon.sandbox().root();
    recorder.alias(&sandbox.display().to_string(), "<root>");
    recorder.alias(
        &sandbox
            .canonicalize()
            .expect("canonical root")
            .display()
            .to_string(),
        "<root>",
    );
    let project_dir = sandbox.join("project");
    std::fs::create_dir(&project_dir).expect("project");
    recorder.step("connect");
    let client = daemon.connect_observed(recorder.observer()).await;
    let watcher = daemon.connect().await;
    recorder.step("open the project");
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: project_dir.display().to_string(),
        })
        .await
        .expect("project");
    recorder.step("create the recorded session");
    let mode = serde_json::to_value(config.runtime_mode).expect("runtime mode");
    let session = command::<SessionsCreate>(
        &client,
        "golden-create",
        json!({
            "projectId":project.id, "harness":harness,
            "model":format!("{harness}:{}", config.model.as_deref().expect("model")),
            "modelSettings":config.model_settings, "runtimeMode":mode,
            "presentation":{"title":format!("Recorded {harness} turn")},
        }),
    )
    .await
    .expect("create")
    .session_id;
    let mut follower = Follower::new(&watcher, &session).await;
    recorder.step("send the recorded prompt");
    send(&client, "golden-send-1", &session, &prompt(first_prompt))
        .await
        .expect("send");
    let mut last_turn = "golden-send-1".to_owned();
    for (index, act) in acts.iter().enumerate() {
        let id = format!("golden-act-{}", index + 2);
        match act {
            Act::Send { line, after } => {
                if let Some(after) = after {
                    reached(sandbox, &gate(*line)).await;
                    follower
                        .until("the recorded output before the prompt", |value| {
                            texts(value, "assistant").join("").contains(after)
                        })
                        .await;
                }
                let previous = last_turn.clone();
                follower
                    .until("the previous turn ends", |value| ended(value, &previous))
                    .await;
                recorder.step("send the next recorded prompt");
                send(&client, &id, &session, &prompt(*line))
                    .await
                    .expect("send");
                if after.is_some() {
                    std::fs::write(sandbox.join(format!("pause/{}.release", gate(*line))), b"")
                        .expect("release");
                }
                last_turn = id;
            }
            Act::Steer { line } => {
                reached(sandbox, &gate(*line)).await;
                recorder.step("steer the running turn");
                command::<SessionsSteer>(
                    &client,
                    &id,
                    json!({"sessionId":session,"text":prompt(*line)}),
                )
                .await
                .expect("steer");
                std::fs::write(sandbox.join(format!("pause/{}.release", gate(*line))), b"")
                    .expect("release");
            }
            Act::Cancel { line } => {
                reached(sandbox, &gate(*line)).await;
                let running = follower
                    .until("the running turn", |value| {
                        value.status == SessionStatus::Running && value.run_id.is_some()
                    })
                    .await
                    .run_id
                    .clone()
                    .expect("run");
                recorder.step("stop the running turn");
                command::<SessionsCancel>(
                    &client,
                    &id,
                    json!({"sessionId":session,"runId":running}),
                )
                .await
                .expect("cancel");
                std::fs::write(sandbox.join(format!("pause/{}.release", gate(*line))), b"")
                    .expect("release");
            }
            Act::Compact => {
                let previous = last_turn.clone();
                follower
                    .until("the previous turn ends", |value| ended(value, &previous))
                    .await;
                recorder.step("compact the conversation");
                command::<SessionsCompact>(&client, &id, json!({"sessionId":session}))
                    .await
                    .expect("compact");
                last_turn = id;
            }
        }
    }
    let last = last_turn.clone();
    follower
        .until("the recorded end", |value| {
            ended(value, &last)
                && expected.is_none_or(|text| texts(value, "assistant").join("").contains(text))
        })
        .await;
    if until.is_none() {
        reached(sandbox, COMPLETE).await;
    }
    assert!(
        fake.text_starts().is_empty(),
        "a fixed title must not run a title CLI"
    );
    recorder.step("read the recorded transcript");
    let mut transcript = client
        .subscribe::<SessionTopic>(SessionTopicParams {
            app: None,
            session_id: session,
            view: SessionView::Full,
            window: None,
        })
        .await
        .expect("session subscription");
    transcript.next().await;
    drop(transcript);
    recorder
        .wait_for("transcript end", 1, |frame| frame["t"] == "end")
        .await;
    assert_golden("harness", golden, &recorder);
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_result_is_error_d230() {
    replay(
        "claude",
        "import-t3code-claude_result_is_error",
        "claude_result_is_error_d230_g7",
        &[],
        Some(7),
        None,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_message_steering_turn_metrics() {
    replay(
        "claude",
        "import-t3code-message_steering",
        "claude_message_steering_turn_metrics_g7",
        &[Act::Steer { line: 4 }],
        None,
        Some("steering fixture observed"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_turn_interrupt_mid_tool_cancelled() {
    replay(
        "claude",
        "import-t3code-turn_interrupt_mid_tool",
        "claude_turn_interrupt_mid_tool_cancelled_g7",
        &[Act::Cancel { line: 9 }],
        None,
        None,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_background_task_wake_d230() {
    replay(
        "claude",
        "import-t3code-claude_background_task_wake",
        "claude_background_task_wake_d230_g7",
        &[Act::Send {
            line: 99,
            after: Some("WAKE_DONE"),
        }],
        None,
        Some("USER_REPLY"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode2_interrupt_cancelled() {
    replay(
        "opencode",
        "import-t3code-opencode2_interrupt",
        "opencode2_interrupt_cancelled_g7",
        &[Act::Cancel { line: 28 }],
        None,
        None,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_compaction() {
    replay(
        "pi",
        "import-t3code-pi_compaction",
        "pi_compaction_g7",
        &[Act::Compact],
        Some(55),
        None,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_multi_turn_d230() {
    replay(
        "codex",
        "import-t3code-multi_turn",
        "codex_multi_turn_d230_g7",
        &[Act::Send {
            line: 30,
            after: None,
        }],
        None,
        None,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_turn_interrupt_d230() {
    replay(
        "codex",
        "import-t3code-turn_interrupt",
        "codex_turn_interrupt_d230_g7",
        &[Act::Cancel { line: 19 }],
        None,
        None,
    )
    .await;
}
