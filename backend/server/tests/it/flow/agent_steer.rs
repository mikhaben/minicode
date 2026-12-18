use minicode_protocol::sessions::{
    AgentMessageKind, HostSession, QueueStatus, SessionStatus, SessionsCancel, SessionsQueue,
    SessionsQueueRemove, SessionsQueueResume,
};
use minicode_protocol::settings::FollowUpBehavior;
use serde_json::{Value, json};

use super::agents::{agent_blocks, cli_args, reached, release};
use super::{Flow, Follower, command, create, idle, send, texts};
use crate::support::daemon::Daemon;
use crate::support::fake::{Fake, stdin};

#[derive(Clone, Copy)]
enum Child {
    Pi,
    Claude,
}

fn queued(value: &HostSession) -> Vec<String> {
    value
        .session
        .queued_messages
        .iter()
        .filter(|message| message.agent_messages.is_empty())
        .map(|message| message.text.clone())
        .collect()
}

fn queued_agent_bodies(value: &HostSession) -> Vec<String> {
    value
        .session
        .queued_messages
        .iter()
        .flat_map(|message| &message.agent_messages)
        .map(|message| message.body.clone())
        .collect()
}

fn report_steer(line: &Value) -> bool {
    line["type"] == "user"
        && line["priority"] == "next"
        && line.to_string().contains(r#"kind=\"outcome\""#)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_message_steers_a_running_pi_child_past_a_paused_queue() {
    agent_message_steers(Child::Pi).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_message_steers_a_running_claude_child_past_a_paused_queue() {
    agent_message_steers(Child::Claude).await;
}

async fn agent_message_steers(child: Child) {
    let mut fakes = vec![
        match child {
            Child::Pi => Fake::claude(&["agents/steer-parent-notice.jsonl"]),
            Child::Claude => Fake::claude(&[
                "agents/steer-parent-notice.jsonl",
                "agents/steer-child-claude.jsonl",
            ]),
        }
        .with_catalog("claude/22-catalog.jsonl"),
    ];
    if matches!(child, Child::Pi) {
        fakes.push(
            Fake::new(
                "pi",
                &[
                    "agents/steer-child-pi.jsonl",
                    "agents/steer-child-pi-next.jsonl",
                ],
            )
            .with_catalog("pi/catalog.jsonl"),
        );
    }
    let mut options = Fake::options_all(&fakes.iter().collect::<Vec<_>>());
    options.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "agents.parent_turn,agents.child_steered".to_owned(),
    ));
    let daemon = Daemon::start(options);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let claude = fakes.remove(0);
    let flow = Flow {
        daemon,
        fake: claude,
        project_dir,
    };
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    let mut parent_follower = Follower::new(&client, &parent).await;
    send(&client, "send-parent", &parent, "Coordinate the check")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let env = flow.fake.starts()[0].env.clone();

    let mut start = vec!["sessions", "start", "--prompt", "Check the files"];
    if matches!(child, Child::Pi) {
        start.extend(["--harness", "pi", "--model", "pi:openai/gpt-5"]);
    }
    let (started, ok) = cli_args(&flow, &env, &start).await;
    assert!(ok, "{started}");
    let child_id = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let mut follower = Follower::new(&client, &child_id).await;
    follower
        .until("the child's first turn", |v| {
            texts(v, "assistant") == ["Working"]
        })
        .await;

    command::<SessionsQueue>(
        &client,
        "mine",
        json!({"sessionId": child_id, "text": "Mine", "followUp": "queue"}),
    )
    .await
    .unwrap();
    command::<SessionsCancel>(&client, "stop", json!({"sessionId": child_id}))
        .await
        .unwrap();
    let stopped = follower
        .until("the user's stop", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(queued(stopped), ["Mine"]);

    let send_to = |prompt: &'static str| {
        let child_id = child_id.clone();
        let env = env.clone();
        let flow = &flow;
        async move {
            cli_args(
                flow,
                &env,
                &[
                    "sessions",
                    "send",
                    "--sessionId",
                    &child_id,
                    "--prompt",
                    prompt,
                ],
            )
            .await
        }
    };
    let (sent, ok) = send_to("Second task").await;
    assert!(ok, "{sent}");
    assert_eq!(sent["result"]["steered"], false, "{sent}");
    assert!(
        sent["result"]["next"]
            .as_str()
            .unwrap()
            .starts_with("Queued behind the user's pause"),
        "{sent}"
    );
    let waiting = follower
        .until("the agent's task in the paused queue", |v| {
            queued_agent_bodies(v) == ["Second task"]
        })
        .await;
    assert!(idle(waiting));
    assert_eq!(waiting.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(queued(waiting), ["Mine"]);

    send(&client, "send-child", &child_id, "Go on")
        .await
        .unwrap();
    let running = follower
        .until("the child's second turn", |v| {
            v.status == SessionStatus::Running
                && texts(v, "assistant").iter().any(|t| t == "Busy again")
        })
        .await;
    assert_eq!(running.session.queue_status, Some(QueueStatus::Paused));

    let (steered, ok) = send_to("Steer this").await;
    assert!(ok, "{steered}");
    assert_eq!(steered["result"]["steered"], true, "{steered}");
    assert!(
        steered["result"]["next"]
            .as_str()
            .unwrap()
            .starts_with("Steered into its running turn"),
        "{steered}"
    );
    let steered = follower
        .until("the agent's message in the running turn", |v| {
            v.status == SessionStatus::Running
                && agent_blocks(v)
                    .iter()
                    .any(|block| block.agent_messages[0].body == "Steer this")
        })
        .await;
    assert_eq!(queued(steered), ["Mine"]);
    assert_eq!(
        queued_agent_bodies(steered),
        ["Second task"],
        "the agent's steer is in the turn, not a queued row"
    );
    assert_eq!(steered.session.queue_status, Some(QueueStatus::Paused));
    let block = agent_blocks(steered)
        .into_iter()
        .find(|block| block.agent_messages[0].body == "Steer this")
        .unwrap();
    assert_eq!(block.agent_messages[0].kind, AgentMessageKind::Message);
    assert_eq!(block.agent_messages[0].from, parent);

    flow.fake
        .wait("the stop's report steered into the running parent", |log| {
            stdin(log).iter().any(report_steer)
        })
        .await;

    release(&flow, "agents.child_steered");
    let settled = follower.until("the child settles", idle).await;
    assert_eq!(queued(settled), ["Mine"]);
    assert_eq!(queued_agent_bodies(settled), ["Second task"]);
    assert_eq!(settled.session.queue_status, Some(QueueStatus::Paused));
    assert!(
        !texts(settled, "system")
            .iter()
            .any(|text| text.contains("uncertain")),
        "{:?}",
        texts(settled, "system")
    );
    if matches!(child, Child::Pi) {
        let pi = &fakes[0];
        let steers: Vec<Value> = stdin(&pi.log())
            .into_iter()
            .filter(|line| line["type"] == "prompt" && line["streamingBehavior"] == "steer")
            .collect();
        assert_eq!(steers.len(), 1, "{steers:?}");
        assert!(
            steers[0]["message"]
                .as_str()
                .unwrap()
                .contains("Steer this")
        );
    } else {
        let steers: Vec<Value> = stdin(&flow.fake.log())
            .into_iter()
            .filter(|line| line["priority"] == "next" && !report_steer(line))
            .collect();
        assert_eq!(steers.len(), 1, "{steers:?}");
        assert!(steers[0].to_string().contains("Steer this"));
        assert!(
            stdin(&flow.fake.log())
                .iter()
                .all(|line| line["priority"] != "now"),
            "a safe Steer, never a Force steer"
        );
    }

    release(&flow, "agents.parent_turn");
    let heard = parent_follower
        .until("the parent's turn ends", |v| {
            idle(v)
                && texts(v, "assistant")
                    .iter()
                    .any(|t| t.contains("Heard all three"))
        })
        .await;
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|line| report_steer(line))
            .count(),
        2
    );
    let reports = agent_blocks(heard);
    assert_eq!(
        reports
            .iter()
            .map(|block| block
                .agent_messages
                .iter()
                .map(|message| message.kind)
                .collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        [
            vec![AgentMessageKind::Outcome],
            vec![AgentMessageKind::Notice, AgentMessageKind::Outcome]
        ],
        "{reports:?}"
    );
    assert!(
        heard.session.queued_messages.is_empty(),
        "{:?}",
        heard.session.queued_messages
    );
}

struct Started {
    flow: Flow,
    fakes: Vec<Fake>,
    client: crate::support::daemon::TestClient,
    env: std::collections::BTreeMap<String, String>,
    child: String,
    follower: Follower,
}

impl Started {
    async fn new(child: Child, scenarios: &[&str], pauses: &str) -> Started {
        let mut claude = vec!["agents/steer-parent.jsonl"];
        let mut fakes = Vec::new();
        match child {
            Child::Claude => claude.extend(scenarios),
            Child::Pi => fakes.push(Fake::new("pi", scenarios).with_catalog("pi/catalog.jsonl")),
        }
        fakes.insert(
            0,
            Fake::claude(&claude).with_catalog("claude/22-catalog.jsonl"),
        );
        let mut options = Fake::options_all(&fakes.iter().collect::<Vec<_>>());
        options.env.push((
            "MINICODE_TEST_PAUSE".to_owned(),
            format!("agents.parent_turn,{pauses}"),
        ));
        let daemon = Daemon::start(options);
        let project_dir = daemon.sandbox().root().join("project");
        std::fs::create_dir(&project_dir).unwrap();
        let flow = Flow {
            daemon,
            fake: fakes.remove(0),
            project_dir,
        };
        let client = flow.daemon.connect().await;
        let project = flow.open_project(&client).await;
        let parent = create(&client, "create-parent", &project).await;
        send(&client, "send-parent", &parent, "Coordinate the check")
            .await
            .unwrap();
        reached(&flow, "agents.parent_turn");
        let env = flow.fake.starts()[0].env.clone();
        let mut start = vec!["sessions", "start", "--prompt", "Check the files"];
        if matches!(child, Child::Pi) {
            start.extend(["--harness", "pi", "--model", "pi:openai/gpt-5"]);
        }
        let (started, ok) = cli_args(&flow, &env, &start).await;
        assert!(ok, "{started}");
        let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
        let mut follower = Follower::new(&client, &child).await;
        follower
            .until("the child's first turn", |v| {
                texts(v, "assistant")
                    .iter()
                    .any(|t| t.starts_with("Working"))
            })
            .await;
        Started {
            flow,
            fakes,
            client,
            env,
            child,
            follower,
        }
    }

    async fn send(&self, prompt: &str) -> Value {
        let (sent, ok) = cli_args(
            &self.flow,
            &self.env,
            &[
                "sessions",
                "send",
                "--sessionId",
                &self.child,
                "--prompt",
                prompt,
            ],
        )
        .await;
        assert!(ok, "{sent}");
        sent["result"].clone()
    }
}

fn next(result: &Value) -> &str {
    result["next"].as_str().unwrap()
}

fn queued_id(value: &HostSession, body: &str) -> String {
    value
        .session
        .queued_messages
        .iter()
        .find(|message| message.agent_messages.iter().any(|sent| sent.body == body))
        .map(|message| message.id.clone())
        .unwrap()
}

fn wire(value: &HostSession, field: &str) -> Value {
    serde_json::to_value(&value.session).unwrap()[field].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_user_discards_an_uncertain_agent_steer_and_resumes_the_queue_past_it() {
    let mut run = Started::new(
        Child::Pi,
        &[
            "agents/uncertain-child-pi.jsonl",
            "agents/uncertain-child-pi-next.jsonl",
        ],
        "agents.child_continued",
    )
    .await;
    let steered = run.send("Steer this").await;
    assert_eq!(steered["steered"], true, "{steered}");
    run.follower
        .until("Pi took the steer into its own queue", |v| {
            texts(v, "assistant").iter().any(|t| t.contains("on it"))
        })
        .await;
    command::<SessionsCancel>(&run.client, "stop", json!({"sessionId": run.child}))
        .await
        .unwrap();
    let stopped = run
        .follower
        .until("the user's stop", |v| {
            idle(v) && v.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    let uncertain = queued_id(stopped, "Steer this");
    assert_eq!(wire(stopped, "uncertainQueueIds"), json!([uncertain]));
    assert!(
        command::<SessionsQueueResume>(
            &run.client,
            "resume-early",
            json!({"sessionId": run.child})
        )
        .await
        .is_err(),
        "the queue doesn't resume past a message whose delivery is uncertain"
    );

    let waits = run.send("Second task").await;
    assert_eq!(waits["steered"], false, "{waits}");
    assert!(
        next(&waits).starts_with(
            "Queued: this session's queue is paused because an earlier message's delivery is \
             uncertain"
        ),
        "{waits}"
    );
    run.follower
        .until("the task waits behind it", |v| {
            queued_agent_bodies(v) == ["Steer this", "Second task"]
        })
        .await;

    command::<SessionsQueueRemove>(
        &run.client,
        "discard",
        json!({"sessionId": run.child, "queueId": uncertain}),
    )
    .await
    .unwrap();
    let discarded = run
        .follower
        .until("the uncertain steer discarded", |v| {
            queued_agent_bodies(v) == ["Second task"]
        })
        .await;
    assert_eq!(wire(discarded, "uncertainQueueIds"), Value::Null);
    assert_eq!(discarded.session.queue_status, Some(QueueStatus::Paused));
    command::<SessionsQueueResume>(&run.client, "resume", json!({"sessionId": run.child}))
        .await
        .unwrap();
    let resumed = run
        .follower
        .until("the resumed queue's turn", |v| {
            texts(v, "assistant").iter().any(|t| t == "Continued")
        })
        .await;
    assert_eq!(resumed.session.queue_status, Some(QueueStatus::Resuming));
    assert_eq!(queued_agent_bodies(resumed), ["Second task"]);
    let pi = &run.fakes[0];
    assert_eq!(
        stdin(&pi.log())
            .iter()
            .filter(|line| line["type"] == "prompt" && line["streamingBehavior"] == "steer")
            .count(),
        1,
        "the uncertain steer is never sent again"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_message_waits_for_the_next_turn_of_a_claude_without_native_input() {
    let mut run = Started::new(
        Child::Claude,
        &["agents/legacy-child-claude.jsonl"],
        "agents.child_running",
    )
    .await;
    reached(&run.flow, "agents.child_running");
    let waits = run.send("Steer this").await;
    assert_eq!(waits["steered"], false, "{waits}");
    assert!(
        next(&waits).starts_with(
            "Queued: this session's harness has no safe way to take a message into a running \
             turn"
        ),
        "{waits}"
    );
    let queued = run
        .follower
        .until("the message in the queue", |v| {
            queued_agent_bodies(v) == ["Steer this"]
        })
        .await;
    assert_eq!(
        queued.session.queued_messages[0].follow_up,
        Some(FollowUpBehavior::Queue)
    );
    release(&run.flow, "agents.child_running");
    let took = run
        .follower
        .until("the next turn takes it", |v| {
            idle(v) && texts(v, "assistant").iter().any(|t| t == "Took it")
        })
        .await;
    assert!(queued_agent_bodies(took).is_empty());
    let child: Vec<Value> = stdin(&run.flow.fake.log())
        .into_iter()
        .filter(|line| line["type"] == "user" && line.to_string().contains("Steer this"))
        .collect();
    assert_eq!(child.len(), 1, "{child:?}");
    assert!(
        stdin(&run.flow.fake.log())
            .iter()
            .all(|line| line["priority"] != "now"),
        "never an interrupt"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_agent_steer_waits_for_the_next_turn_and_says_why() {
    let mut run = Started::new(
        Child::Claude,
        &["agents/refused-child-claude.jsonl"],
        "agents.child_refused",
    )
    .await;
    let steered = run.send("Steer this").await;
    assert_eq!(steered["steered"], true, "{steered}");
    let refused = run
        .follower
        .until("the harness refused it", |v| {
            texts(v, "system")
                .iter()
                .any(|t| t.contains("did not accept"))
        })
        .await;
    let row = refused
        .session
        .queued_messages
        .iter()
        .find(|message| {
            message
                .agent_messages
                .iter()
                .any(|m| m.body == "Steer this")
        })
        .unwrap();
    assert_eq!(row.follow_up, Some(FollowUpBehavior::Queue));
    assert_eq!(refused.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(wire(refused, "queuePause"), "refused");

    let another = run.send("Another").await;
    assert_eq!(another["steered"], true, "{another}");
    reached(&run.flow, "agents.child_refused");
    let steers: Vec<String> = stdin(&run.flow.fake.log())
        .into_iter()
        .filter(|line| line["priority"] == "next" && !report_steer(line))
        .map(|line| line.to_string())
        .collect();
    assert_eq!(steers.len(), 2, "{steers:?}");
    assert!(steers[0].contains("Steer this") && steers[1].contains("Another"));
    release(&run.flow, "agents.child_refused");
    let ended = run.follower.until("the turn ends", idle).await;
    assert_eq!(queued_agent_bodies(ended), ["Steer this"]);
    assert_eq!(ended.session.queue_status, Some(QueueStatus::Paused));

    let waits = run.send("Third").await;
    assert_eq!(waits["steered"], false, "{waits}");
    assert!(
        next(&waits).starts_with(
            "Queued: this session's queue is paused because its harness didn't take a queued \
             message"
        ),
        "{waits}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_steer_refused_after_its_turn_settled_is_no_longer_uncertain() {
    let mut run = Started::new(
        Child::Pi,
        &["agents/late-refusal-child-pi.jsonl"],
        "agents.child_settled,agents.child_continued",
    )
    .await;
    let steered = run.send("Steer this").await;
    assert_eq!(steered["steered"], true, "{steered}");
    reached(&run.flow, "agents.child_settled");
    let settled = run
        .follower
        .until("the settle made the unanswered steer uncertain", |v| {
            idle(v)
                && wire(v, "uncertainQueueIds")
                    .as_array()
                    .is_some_and(|ids| ids.len() == 1)
        })
        .await;
    let row = queued_id(settled, "Steer this");
    release(&run.flow, "agents.child_settled");
    let refused = run
        .follower
        .until("Pi's late refusal", |v| {
            texts(v, "system")
                .iter()
                .any(|t| t.contains("did not accept"))
        })
        .await;
    assert_eq!(
        wire(refused, "uncertainQueueIds"),
        Value::Null,
        "certainly undelivered"
    );
    assert_eq!(wire(refused, "queuePause"), "refused");
    assert_eq!(refused.session.queue_status, Some(QueueStatus::Paused));
    let message = refused
        .session
        .queued_messages
        .iter()
        .find(|message| message.id == row)
        .unwrap();
    assert_eq!(message.follow_up, Some(FollowUpBehavior::Queue));
    command::<SessionsQueueResume>(&run.client, "resume", json!({"sessionId": run.child}))
        .await
        .unwrap();
    run.follower
        .until("the resumed queue's turn", |v| {
            texts(v, "assistant").iter().any(|t| t == "Continued")
        })
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_daemon_shows_an_unanswered_steer_as_uncertain_and_continues() {
    let codex = Fake::new(
        "codex",
        &[
            "codex/steer-unanswered.jsonl",
            "codex/steer-unanswered-resumed.jsonl",
        ],
    )
    .with_catalog("codex/23-catalog.jsonl");
    let daemon = Daemon::start(codex.options());
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let mut flow = Flow {
        daemon,
        fake: codex,
        project_dir,
    };
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "codex",
        "model": "codex:gpt-5.6", "runtimeMode": "supervised" });
    let id = command::<minicode_protocol::sessions::SessionsCreate>(&client, "create", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "Work").await.unwrap();
    follower
        .until("the turn is accepted", |value| {
            value.status == SessionStatus::Running && value.session.provider_session_id.is_some()
        })
        .await;
    let params = json!({ "sessionId": id, "text": "Also this" });
    command::<minicode_protocol::sessions::SessionsSteer>(&client, "steer", params)
        .await
        .unwrap();
    let steers = |fake: &Fake| {
        stdin(&fake.log())
            .iter()
            .filter(|line| line["method"] == "turn/steer")
            .count()
    };
    let deadline = std::time::Instant::now() + crate::support::daemon::DAEMON_WAIT;
    while steers(&flow.fake) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the steer never reached the harness"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    drop(follower);
    drop(client);
    flow.daemon.kill9();

    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &id).await;
    let value = follower
        .until("the continue settles", |value| {
            value.status == SessionStatus::Idle
                && texts(value, "user")
                    .iter()
                    .any(|text| text.starts_with("Continue from"))
        })
        .await;
    let shown = texts(value, "system");
    let notice = shown
        .iter()
        .position(|text| text.contains("is uncertain"))
        .unwrap_or_else(|| panic!("{shown:?}"));
    assert!(shown[notice + 1].contains("interrupted"), "{shown:?}");
    assert_eq!(steers(&flow.fake), 1, "the steer was sent again");
}
