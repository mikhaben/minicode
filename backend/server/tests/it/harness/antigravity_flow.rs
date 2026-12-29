use minicode_client::CallError;
use minicode_protocol::sessions::{
    ApprovalDecision, Block, HostSession, NoticeKind, SessionsAnswer, SessionsApprove,
    SessionsCancel, SessionsCompact, SessionsConfigure, SessionsCreate, TurnState,
};
use serde_json::{Value, json};

use std::path::PathBuf;

use crate::accounts::antigravity::{GOOGLE_CODE_SCENARIOS, sign_in_google};

const MODEL: &str = "gemini-3.5-pro";

fn scenario_path(name: &str) -> PathBuf {
    minicode_testkit::support::scenarios_dir()
        .join("antigravity")
        .join(format!("{name}.jsonl"))
}
use crate::flow::{Flow, Follower, command, idle, send, summary, texts};
use crate::support::daemon::{TestClient, wait_for_file};
use crate::support::fake::{Fake, stdin};
use crate::support::logs::{of, read_folder};
use crate::support::pending_approval;

fn scenario(name: &str) -> Vec<Value> {
    std::fs::read_to_string(scenario_path(name))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn install(fake: &Fake, start: usize, steps: impl IntoIterator<Item = Value>) {
    let text: String = steps.into_iter().map(|step| format!("{step}\n")).collect();
    std::fs::write(fake.scenario_path(start), text).unwrap();
}

fn resume(steps: &mut [Value]) {
    steps[3]["expect_stdin"]["method"] = json!("session/resume");
    steps[3]["expect_stdin"]["params"]["sessionId"] = json!("agy_1");
    steps[4]["respond"]["result"]
        .as_object_mut()
        .unwrap()
        .remove("sessionId");
}

fn install_resume(fake: &Fake, start: usize) {
    let mut steps = scenario("01-plain-turn");
    resume(&mut steps);
    install(fake, start, steps);
}

async fn first_native_turn(flow: &Flow) -> (TestClient, String, Follower) {
    let client = flow.daemon.connect().await;
    let id = create(flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "Start on native slot")
        .await
        .unwrap();
    follower
        .until("the first turn settles", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled]
        })
        .await;
    (client, id, follower)
}

async fn create(flow: &Flow, client: &TestClient, mode: &str) -> String {
    let project = flow.open_project(client).await;
    command::<SessionsCreate>(
        client,
        "create",
        json!({"projectId":project.id,"harness":"antigravity","model":MODEL,"runtimeMode":mode}),
    )
    .await
    .unwrap()
    .session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_stop_before_submit_is_polled_never_writes_the_prompt() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    steps.extend([
        json!({"expect_stdin":{"method":"session/prompt","params":{"sessionId":"agy_1"}}}),
        json!({"respond":{"jsonrpc":"2.0","id":"$id","result":{"stopReason":"end_turn"}}}),
    ]);
    install(&fake, 1, steps);
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "sessions.before_submit_poll,sessions.after_interrupt",
        )],
    );
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    let pause = flow.daemon.sandbox().root().join("pause");
    let release = pause.join("sessions.before_submit_poll.release");
    send(&client, "first", &id, "First").await.unwrap();
    wait_for_file(&pause.join("sessions.before_submit_poll.reached"));
    std::fs::write(&release, "").unwrap();
    follower
        .until("the warm turn settled", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled]
        })
        .await;
    send(&client, "second", &id, "Second").await.unwrap();
    wait_for_file(&pause.join("sessions.before_submit_poll.reached"));
    let run_id = Follower::new(&client, &id).await.value.run_id.unwrap();
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":id,"runId":run_id}))
        .await
        .unwrap();
    wait_for_file(&pause.join("sessions.after_interrupt.reached"));
    std::fs::write(pause.join("sessions.after_interrupt.release"), "").unwrap();
    std::fs::write(release, "").unwrap();
    let stopped = follower
        .until("second turn stopped", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled, TurnState::Stopped]
        })
        .await;
    assert_eq!(stopped.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|frame| frame["method"] == "session/prompt")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_a_delayed_stop_leaves_the_next_warm_turn_running() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    steps.extend([
        json!({"expect_stdin":{"method":"session/prompt","params":{"sessionId":"agy_1"}}}),
        json!({"emit":{"jsonrpc":"2.0","id":"next-question","method":"session/request_permission","params":{
            "sessionId":"agy_1","toolCall":{"toolCallId":"interaction_1","title":"Which branch?","kind":"other"},
            "options":[{"optionId":"native-dev","name":"Dev","kind":"allow_once"}]
        }}}),
        json!({"expect_stdin":{"id":"next-question","result":{"outcome":{"outcome":"selected","optionId":"native-dev"}}}}),
        json!({"respond":{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}}),
    ]);
    install(&fake, 1, steps);
    let mut flow = Flow::with_fake(
        fake,
        &[
            (
                "MINICODE_TEST_PAUSE",
                "sessions.before_submit_poll,sessions.before_interrupt,sessions.after_interrupt",
            ),
            ("MINICODE_LOG", "info"),
        ],
    );
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    let pause = flow.daemon.sandbox().root().join("pause");
    let submit_reached = pause.join("sessions.before_submit_poll.reached");
    let submit_release = pause.join("sessions.before_submit_poll.release");
    send(&client, "warm", &id, "Warm up").await.unwrap();
    wait_for_file(&submit_reached);
    std::fs::write(&submit_release, "").unwrap();
    follower
        .until("the warm-up settled", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled]
        })
        .await;

    send(&client, "stopped", &id, "Stop this before sending")
        .await
        .unwrap();
    wait_for_file(&submit_reached);
    let stopped_id = Follower::new(&client, &id).await.value.run_id.unwrap();
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":id,"runId":stopped_id}))
        .await
        .unwrap();
    wait_for_file(&pause.join("sessions.before_interrupt.reached"));
    std::fs::write(&submit_release, "").unwrap();
    let stopped_turns = |value: &HostSession| -> Vec<_> {
        value
            .session
            .blocks
            .iter()
            .filter_map(|block| match block.as_ref() {
                Block::User(user) if user.id == "stopped" => user.turn.clone(),
                _ => None,
            })
            .collect()
    };
    let recorded_stop = stopped_turns(
        follower
            .until("the stopped run settles with its interrupt held", |value| {
                idle(value) && turn_states(value) == [TurnState::Settled, TurnState::Stopped]
            })
            .await,
    );
    assert_eq!(recorded_stop.len(), 1);
    assert_eq!(recorded_stop[0].run_id, stopped_id);
    assert!(recorded_stop[0].ended_at.is_some());

    send(&client, "next", &id, "Ask me before ending")
        .await
        .unwrap();
    wait_for_file(&submit_reached);
    std::fs::write(&submit_release, "").unwrap();
    let next = follower
        .until("the next warm turn asks a question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let request_id = next
        .session
        .pending_question
        .as_ref()
        .unwrap()
        .request_id
        .clone();
    let next_id = next.run_id.clone().unwrap();
    assert_ne!(next_id, stopped_id);
    std::fs::write(pause.join("sessions.before_interrupt.release"), "").unwrap();
    wait_for_file(&pause.join("sessions.after_interrupt.reached"));
    std::fs::write(pause.join("sessions.after_interrupt.release"), "").unwrap();
    let answer = command::<SessionsAnswer>(&client, "answer-next", json!({
        "sessionId":id,"runId":next_id,"requestId":request_id,"reply":{"kind":"answered","answers":{"interaction_1":["native-dev"]}}
    })).await;
    assert!(
        answer.is_ok(),
        "the next turn's question survives the old interrupt: {answer:?}"
    );
    let done = follower.until("the next warm turn settles", idle).await;
    assert_eq!(
        turn_states(done),
        [TurnState::Settled, TurnState::Stopped, TurnState::Settled]
    );
    assert_eq!(stopped_turns(done), recorded_stop);
    assert_eq!(flow.fake.starts().len(), 1);
    let frames = stdin(&flow.fake.log());
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame["method"] == "session/prompt")
            .count(),
        2
    );
    assert!(
        !frames
            .iter()
            .any(|frame| frame["method"] == "session/cancel")
    );
    drop((follower, client));
    flow.daemon.stop();
    let records = read_folder(&flow.daemon.data("logs"));
    assert_eq!(
        of(&records, "turn.settled")
            .into_iter()
            .filter(|record| record["session_id"] == id && record["turn_id"] == stopped_id)
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_invalid_answer_keeps_native_question_actionable() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    steps.truncate(6);
    steps.extend([
        json!({"emit":{"jsonrpc":"2.0","id":"question","method":"session/request_permission","params":{
            "sessionId":"agy_1","toolCall":{"toolCallId":"interaction_1","title":"Which branch?","kind":"other"},
            "options":[{"optionId":"native-dev","name":"Dev","kind":"allow_once"}]
        }}}),
        json!({"expect_stdin":{"id":"question","result":{"outcome":{"outcome":"selected","optionId":"native-dev"}}}}),
        json!({"respond":{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}}),
    ]);
    install(&fake, 1, steps);
    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "send", &id, "Ask me").await.unwrap();
    let waiting = follower
        .until("native question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let request_id = waiting
        .session
        .pending_question
        .as_ref()
        .unwrap()
        .request_id
        .clone();
    let run_id = waiting.run_id.clone();
    for (command_id, answers) in [
        ("empty", json!({})),
        ("empty-choices", json!({"interaction_1":[]})),
    ] {
        let rejected = command::<SessionsAnswer>(&client, command_id, json!({
            "sessionId":id,"runId":run_id,"requestId":request_id,"reply":{"kind":"answered","answers":answers}
        })).await;
        assert!(
            matches!(rejected, Err(CallError::Server(_))),
            "{rejected:?}"
        );
        let served = Follower::new(&client, &id).await.value;
        assert_eq!(
            served.session.pending_question.unwrap().request_id,
            request_id
        );
    }
    command::<SessionsAnswer>(&client, "answer", json!({
        "sessionId":id,"runId":run_id,"requestId":request_id,"reply":{"kind":"answered","answers":{"interaction_1":["native-dev"]}}
    })).await.unwrap();
    follower
        .until("the original question was answered", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled]
        })
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_form_stays_answerable_and_sends_exact_native_fields() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    steps[1]["expect_stdin"]["params"]["clientCapabilities"]["elicitation"] = json!({"form":{}});
    steps.truncate(6);
    steps.extend([
        json!({"emit":{"jsonrpc":"2.0","id":"native-form","method":"elicitation/create","params":{
            "sessionId":"agy_1","mode":"form","message":"The agent has 2 questions.",
            "requestedSchema":{"type":"object","properties":{
                "q2":{"type":"string","title":"Which package manager?","oneOf":[{"const":"native-pnpm","title":"pnpm"}]},
                "q10":{"type":"array","title":"Which checks?","items":{"anyOf":[{"const":"native-types","title":"Type checking"},{"const":"native-tests","title":"Tests"}]}},
                "q10_other":{"type":"string","title":"Other"}
            }}
        }}}),
        json!({"expect_stdin":{"id":"native-form","result":{"action":"accept","content":{
            "q2":"native-pnpm","q10":["native-tests"],"q10_other":"Check the docs"
        }}}}),
        json!({"emit":{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy_1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Form accepted."}}
        }}}),
        json!({"respond":{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}}),
    ]);
    install(&fake, 1, steps);
    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "send", &id, "Ask me").await.unwrap();
    let waiting = follower
        .until("form or failed turn", |value| {
            value.session.pending_question.is_some() || idle(value) && value.run_id.is_some()
        })
        .await;
    let pending = waiting
        .session
        .pending_question
        .as_ref()
        .unwrap_or_else(|| {
            panic!(
                "no native form reached the client: {:?}",
                waiting.session.blocks
            )
        });
    assert_eq!(
        pending
            .questions
            .iter()
            .map(|question| question.id.as_str())
            .collect::<Vec<_>>(),
        ["q2", "q10"]
    );
    assert!(!pending.questions[0].allow_custom);
    assert!(pending.questions[1].allow_custom && pending.questions[1].multi_select);
    assert!(
        stdin(&flow.fake.log())
            .iter()
            .all(|frame| frame["id"] != "native-form")
    );
    let params = json!({
        "sessionId":id,"runId":waiting.run_id,"requestId":pending.request_id,
        "reply":{"kind":"answered","answers":{"q2":["native-pnpm"],"q10":["native-tests","__custom__"]},"custom":{"q10":"Check the docs"}}
    });
    let mut invalid = params.clone();
    invalid["reply"]["answers"]["q2"] = json!(["pnpm"]);
    assert!(matches!(
        command::<SessionsAnswer>(&client, "invalid-label", invalid).await,
        Err(CallError::Server(_))
    ));
    assert_eq!(
        Follower::new(&client, &id)
            .await
            .value
            .session
            .pending_question
            .as_ref()
            .map(|question| &question.request_id),
        Some(&pending.request_id)
    );
    command::<SessionsAnswer>(&client, "answer", params)
        .await
        .unwrap();
    let done = follower
        .until("accepted form", |value| {
            idle(value) && texts(value, "assistant") == ["Form accepted."]
        })
        .await;
    assert!(done.session.pending_question.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_stop_during_warm_configuration_settles_without_a_second_prompt() {
    let fake = Fake::new("agy", &["antigravity/38-stop-while-configuring.jsonl"])
        .with_catalog("antigravity/11-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "antigravity.config_parked,antigravity.agy_idle,antigravity.stop_before_prompt",
        )],
    );
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "First").await.unwrap();
    follower
        .until("the first turn is settled", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled]
        })
        .await;
    command::<SessionsConfigure>(
        &client,
        "model",
        json!({
            "sessionId":id,"model":"gemini-3.5-flash","runtimeMode":"full-access"
        }),
    )
    .await
    .unwrap();
    send(&client, "second", &id, "Second").await.unwrap();
    let pause = flow.daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join("antigravity.config_parked.reached"));
    let run_id = Follower::new(&client, &id).await.value.run_id.unwrap();
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":id,"runId":run_id}))
        .await
        .unwrap();
    wait_for_file(&pause.join("antigravity.stop_before_prompt.reached"));
    std::fs::write(pause.join("antigravity.stop_before_prompt.release"), "").unwrap();
    std::fs::write(pause.join("antigravity.config_parked.release"), "").unwrap();
    let stopped = follower
        .until("the pending send is stopped", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled, TurnState::Stopped]
        })
        .await;
    assert_eq!(stopped.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(texts(stopped, "assistant"), ["First."]);
    let log = stdin(&flow.fake.log());
    assert_eq!(
        log.iter()
            .filter(|frame| frame["method"] == "session/prompt")
            .count(),
        1
    );
    assert_eq!(flow.fake.starts().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_stop_ends_a_running_compaction_and_the_next_send_works() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    steps.extend([
        json!({"expect_stdin":{"method":"session/prompt","params":{"sessionId":"agy_1",
            "prompt":[{"type":"text","text":"/compact"}]}}}),
        json!({"pause":"agy.compacting"}),
        json!({"expect_stdin":{"method":"session/cancel","params":{"sessionId":"agy_1"}}}),
        json!({"respond":{"jsonrpc":"2.0","id":4,"result":{"stopReason":"cancelled"}}}),
    ]);
    install(&fake, 1, steps);
    install_resume(&fake, 2);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agy.compacting")]);
    let (client, id, mut follower) = first_native_turn(&flow).await;
    command::<SessionsCompact>(&client, "compact", json!({"sessionId":id}))
        .await
        .unwrap();
    let pause = flow.daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join("agy.compacting.reached"));
    std::fs::write(pause.join("agy.compacting.release"), "").unwrap();
    let run_id = Follower::new(&client, &id).await.value.run_id.unwrap();
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":id,"runId":run_id}))
        .await
        .unwrap();
    follower
        .until("the compaction is stopped", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled, TurnState::Stopped]
        })
        .await;
    send(&client, "next", &id, "Carry on").await.unwrap();
    follower
        .until("the next turn settles", |value| {
            idle(value)
                && turn_states(value)
                    == [TurnState::Settled, TurnState::Stopped, TurnState::Settled]
        })
        .await;
}

fn tool_ids(value: &HostSession) -> Vec<(&str, &str, Option<&str>)> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::Tool(tool) => Some((
                tool.id.as_str(),
                tool.call_id.as_deref()?,
                tool.detail.as_deref(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_late_tool_cannot_mark_a_refused_prompt_accepted() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    let tail = steps.split_off(10);
    let completion = steps.pop().unwrap();
    steps.extend(tail);
    steps.extend([
        json!({"expect_stdin":{"method":"session/prompt","params":{"sessionId":"agy_1"}}}),
        completion,
        json!({"respond":{"jsonrpc":"2.0","id":"$id","error":{"code":-32603,"message":"Refused this prompt"}}}),
    ]);
    install(&fake, 1, steps);
    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "First").await.unwrap();
    let first = follower
        .until("the older tool is still open", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled]
        })
        .await;
    let original = tool_ids(first)[0].0.to_owned();
    send(&client, "second", &id, "Second").await.unwrap();
    let failed = follower
        .until("the second prompt is refused", |value| {
            idle(value) && turn_states(value) == [TurnState::Settled, TurnState::Failed]
        })
        .await;
    let turn = failed
        .session
        .blocks
        .iter()
        .find_map(|block| match block.as_ref() {
            Block::User(user) if user.id == "second" => user.turn.as_ref(),
            _ => None,
        })
        .unwrap();
    assert!(
        turn.error
            .as_deref()
            .is_some_and(|error| error.contains("Refused this prompt"))
    );
    assert_eq!(turn.accepted_at, None);
    assert_eq!(
        tool_ids(failed),
        [(original.as_str(), "call_1", Some("# Repo"))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_late_tool_completion_updates_the_original_block_after_reload() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut steps = scenario("01-plain-turn");
    let tail = steps.split_off(10);
    let late = steps.pop().unwrap();
    steps.extend(tail);
    steps.extend([
        json!({"pause":"agy.late_tool"}),
        late,
        json!({"pause":"agy.late_tool_idle"}),
    ]);
    install(&fake, 1, steps);
    let mut flow = Flow::with_fake(
        fake,
        &[("MINICODE_TEST_PAUSE", "agy.late_tool,agy.late_tool_idle")],
    );
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "send", &id, "Read this").await.unwrap();
    let first = follower
        .until("settled before completion", |value| {
            idle(value) && texts(value, "assistant") == ["Hello, world."]
        })
        .await;
    let tools = tool_ids(first);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].1, "call_1");
    assert_eq!(tools[0].2, None);
    let original = tools[0].0.to_owned();
    let run = first.run_id.clone();
    std::fs::write(
        flow.daemon
            .sandbox()
            .root()
            .join("pause/agy.late_tool.release"),
        "",
    )
    .unwrap();
    let updated = follower
        .until("idle completion reaches the subscriber", |value| {
            tool_ids(value).iter().any(|tool| tool.2 == Some("# Repo"))
        })
        .await;
    assert_eq!(
        tool_ids(updated),
        [(original.as_str(), "call_1", Some("# Repo"))]
    );
    assert!(idle(updated));
    assert_eq!(updated.run_id, run);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let reloaded = Follower::new(&client, &id).await.value;
    assert_eq!(
        tool_ids(&reloaded),
        [(original.as_str(), "call_1", Some("# Repo"))]
    );
    assert!(idle(&reloaded));
    assert_eq!(reloaded.run_id, run);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_stop_without_a_prompt_reply_reaps_and_allows_the_next_send() {
    let fake =
        Fake::new("agy", &GOOGLE_CODE_SCENARIOS).with_catalog("antigravity/11-catalog.jsonl");
    let first = GOOGLE_CODE_SCENARIOS.len() + 1;
    let mut halted = scenario("04-interrupt");
    halted.pop().unwrap();
    halted.push(json!({"pause":"agy.stop_no_reply"}));
    install(&fake, first, halted);
    let mut next = scenario("01-plain-turn");
    resume(&mut next);
    install(&fake, first + 1, next);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agy.stop_no_reply")]);
    let client = flow.daemon.connect().await;
    sign_in_google(&client).await;
    let prior_starts = flow.fake.starts().len();
    let id = create(&flow, &client, "full-access").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "Start a turn").await.unwrap();
    let running = follower
        .until("the prompt is acknowledged", |value| {
            texts(value, "assistant") == ["Working on it"]
        })
        .await;
    let run_id = running.run_id.clone().unwrap();
    let pid = flow.fake.starts()[prior_starts].pid;
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":id,"runId":run_id}))
        .await
        .unwrap();
    let stopped = follower
        .until_past_quiet("Stop returns even without a prompt reply", 2, |value| {
            idle(value) && turn_states(value) == [TurnState::Stopped]
        })
        .await;
    assert_eq!(stopped.run_id.as_deref(), Some(run_id.as_str()));
    assert!(!super::process_alive(pid).await.unwrap());
    send(&client, "next", &id, "Send again").await.unwrap();
    let next = follower
        .until("the next send finishes through a fresh process", |value| {
            idle(value) && texts(value, "assistant") == ["Working on it", "Hello, world."]
        })
        .await;
    assert_eq!(turn_states(next), [TurnState::Stopped, TurnState::Settled]);
    assert_eq!(flow.fake.starts().len(), prior_starts + 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_continues_a_conversation_when_the_user_sends_after_restart() {
    let fake = Fake::new("agy", &["antigravity/01-plain-turn.jsonl"])
        .with_catalog("antigravity/11-catalog.jsonl");
    install_resume(&fake, 2);
    let mut flow = Flow::with_fake(fake, &[]);
    let (_client, id, _follower) = first_native_turn(&flow).await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "reopen", &id, "Reopen the old conversation")
        .await
        .unwrap();
    let finished = follower
        .until("the second turn settles", |value| {
            idle(value) && turn_states(value).len() == 2
        })
        .await;
    assert_eq!(
        turn_states(finished),
        [TurnState::Settled, TurnState::Settled]
    );
    assert_eq!(
        finished.session.provider_session_id.as_deref(),
        Some("agy_1")
    );
    let resumed = stdin(&flow.fake.log())
        .iter()
        .filter(|frame| {
            frame["method"] == "session/resume" && frame["params"]["sessionId"] == "agy_1"
        })
        .count();
    assert_eq!(resumed, 1);
    assert_eq!(flow.fake.starts().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_replays_a_conversation_after_a_crash_without_refusing() {
    const HOLD: &str = "agy.hold_before_initialize";
    let fake = Fake::new("agy", &["antigravity/01-plain-turn.jsonl"])
        .with_catalog("antigravity/11-catalog.jsonl");
    install(
        &fake,
        2,
        [
            json!({"expect_args_contain":["acp"]}),
            json!({"pause": HOLD}),
        ],
    );
    install_resume(&fake, 3);
    let mut flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HOLD)]);
    let pause = flow.daemon.sandbox().root().join("pause");
    let (_client, id, _follower) = first_native_turn(&flow).await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    send(&client, "second", &id, "Sent before the crash")
        .await
        .unwrap();
    wait_for_file(&pause.join(format!("{HOLD}.reached")));
    assert_eq!(flow.fake.starts().len(), 2);
    flow.daemon.kill9();
    std::fs::write(pause.join(format!("{HOLD}.release")), b"").unwrap();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &id).await;
    let replayed = follower
        .until("the replayed message settles", |value| {
            idle(value) && turn_states(value).len() == 2
        })
        .await;
    assert_eq!(
        turn_states(replayed),
        [TurnState::Settled, TurnState::Settled]
    );
    assert_eq!(
        texts(replayed, "user").last().map(String::as_str),
        Some("Sent before the crash")
    );
    assert_eq!(
        replayed.session.provider_session_id.as_deref(),
        Some("agy_1")
    );
    assert_eq!(flow.fake.starts().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_continues_a_conversation_across_google_account_sign_in() {
    let [methods, login, check] = GOOGLE_CODE_SCENARIOS;
    let fake = Fake::new(
        "agy",
        &["antigravity/01-plain-turn.jsonl", methods, login, check],
    )
    .with_catalog("antigravity/11-catalog.jsonl");
    install_resume(&fake, 5);
    let mut flow = Flow::with_fake(fake, &[]);
    let (_client, id, _follower) = first_native_turn(&flow).await;
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    sign_in_google(&client).await;
    let started = flow.fake.starts().len();
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "second", &id, "Continue on the Google account")
        .await
        .unwrap();
    let continued = follower
        .until("the Google account resumes the conversation", |value| {
            idle(value) && turn_states(value).len() == 2
        })
        .await;
    assert_eq!(
        turn_states(continued),
        [TurnState::Settled, TurnState::Settled],
        "{:?}",
        texts(continued, "system")
    );
    assert_eq!(
        continued.session.provider_session_id.as_deref(),
        Some("agy_1")
    );
    assert_eq!(flow.fake.starts().len(), started + 1);
}

fn turn_states(value: &HostSession) -> Vec<TurnState> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::User(user) => user.turn.as_ref().map(|turn| turn.state),
            _ => None,
        })
        .collect()
}

fn approval_decisions(value: &HostSession) -> Vec<ApprovalDecision> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::Tool(tool) => tool.approval.as_ref().and_then(|approval| approval.decided),
            Block::Approval(approval) => approval.decided,
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_a_new_allow_after_reload_does_not_rewrite_the_old_deny() {
    let fake =
        Fake::new("agy", &GOOGLE_CODE_SCENARIOS).with_catalog("antigravity/11-catalog.jsonl");
    let first = GOOGLE_CODE_SCENARIOS.len() + 1;
    install(&fake, first, scenario("03-declined-command"));
    let mut next = scenario("02-approved-command");
    for step in &mut next {
        *step = serde_json::from_str(&step.to_string().replace("call_1", "call_2")).unwrap();
    }
    resume(&mut next);
    install(&fake, first + 1, next);
    let mut flow = Flow::with_fake(fake, &[]);
    crate::support::strict_agy_tools(flow.daemon.sandbox().home());
    let client = flow.daemon.connect().await;
    sign_in_google(&client).await;
    let id = create(&flow, &client, "supervised").await;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "Ask before running")
        .await
        .unwrap();
    let asked = follower
        .until("first approval", |value| pending_approval(value).is_some())
        .await;
    let old = pending_approval(asked).unwrap();
    let old_run = asked.run_id.clone();
    command::<SessionsApprove>(
        &client,
        "deny",
        json!({
            "sessionId":id,"runId":old_run,"requestId":old,"decision":"deny"
        }),
    )
    .await
    .unwrap();
    let denied = follower
        .until("first turn ended", |value| {
            idle(value) && texts(value, "assistant") == ["Skipped."]
        })
        .await;
    assert_eq!(approval_decisions(denied), [ApprovalDecision::Deny]);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &id).await;
    assert_eq!(
        approval_decisions(&follower.value),
        [ApprovalDecision::Deny]
    );
    send(&client, "next", &id, "Ask before running again")
        .await
        .unwrap();
    let asked = follower
        .until("second approval", |value| pending_approval(value).is_some())
        .await;
    let new = pending_approval(asked).unwrap();
    assert_ne!(new, old);
    let stale = command::<SessionsApprove>(
        &client,
        "stale-allow",
        json!({"sessionId":id,"runId":asked.run_id,"requestId":old,"decision":"allow"}),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(stale, CallError::Server(error) if error.reason.as_deref() == Some("already_resolved"))
    );
    command::<SessionsApprove>(
        &client,
        "allow",
        json!({
            "sessionId":id,"runId":asked.run_id,"requestId":new,"decision":"allow"
        }),
    )
    .await
    .unwrap();
    let done = follower
        .until("second turn ended", |value| {
            idle(value) && texts(value, "assistant") == ["Skipped.", "One file changed."]
        })
        .await;
    assert_eq!(
        approval_decisions(done),
        [ApprovalDecision::Deny, ApprovalDecision::Allow]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn antigravity_terminal_not_found_warning_marks_turn_and_session_row_failed() {
    let fake = Fake::new("agy", &["antigravity/51-not-found-warning.jsonl"])
        .with_catalog("antigravity/11-catalog.jsonl");
    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let id = command::<SessionsCreate>(
        &client,
        "create",
        json!({"projectId":project.id,"harness":"antigravity","model":MODEL,"runtimeMode":"full-access"}),
    )
    .await
    .unwrap()
    .session_id;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "question", &id, "Check the repo status")
        .await
        .unwrap();
    let settled = follower
        .until("the 404 turn settles", |value| {
            idle(value) && turn_states(value).len() == 1
        })
        .await;
    assert_eq!(turn_states(settled), [TurnState::Failed], "{settled:#?}");
    assert!(
        texts(settled, "assistant").is_empty(),
        "warning leaked into assistant text: {:?}",
        texts(settled, "assistant")
    );
    let turn = settled
        .session
        .blocks
        .iter()
        .find_map(|block| match block.as_ref() {
            Block::User(user) if user.id == "question" => user.turn.as_ref(),
            _ => None,
        })
        .expect("recorded user turn");
    assert!(
        turn.error.as_deref().is_some_and(
            |error| error.contains("NOT_FOUND (code 404): Requested entity was not found.")
        ),
        "{turn:#?}"
    );
    assert!(settled.session.blocks.iter().any(|block| matches!(
        block.as_ref(),
        Block::System(system)
            if system.notice == Some(NoticeKind::Error)
                && system.text.contains("NOT_FOUND (code 404): Requested entity was not found.")
    )));
    assert_eq!(
        tool_ids(settled)
            .into_iter()
            .map(|(_, call_id, _)| call_id)
            .collect::<Vec<_>>(),
        ["call_1", "call_2"]
    );
    let row = summary(&client, &project, &id).await;
    let latest = row.latest_turn.as_ref().expect("latest turn summary");
    assert_eq!(latest.state, TurnState::Failed);
    assert!(
        latest.error.as_deref().is_some_and(
            |error| error.contains("NOT_FOUND (code 404): Requested entity was not found.")
        ),
        "{latest:#?}"
    );
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|frame| frame["method"] == "session/prompt")
            .count(),
        1
    );
}
