use super::*;
use crate::flow::texts;
use crate::support::fake::stdin;

const FLASH: &str = "antigravity:gemini-3.5-flash";

struct Delegating {
    flow: Flow,
    agy: Fake,
    client: TestClient,
    env: BTreeMap<String, String>,
    parent: String,
}

async fn delegating_parent(parent: &str, children: &[&str]) -> Delegating {
    let claude = Fake::claude(&[parent]).with_catalog("claude/22-catalog.jsonl");
    let agy = Fake::new("agy", children).with_catalog("antigravity/11-catalog.jsonl");
    let mut options = Fake::options_all(&[&claude, &agy]);
    options.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "agents.parent_turn,agents.attention_turn".to_owned(),
    ));
    let daemon = crate::support::daemon::Daemon::start(options);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let flow = Flow {
        daemon,
        fake: claude,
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
    Delegating {
        flow,
        agy,
        client,
        env,
        parent,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_help_names_every_harness_this_machine_runs() {
    let run = delegating_parent("agents/steer-parent.jsonl", &[]).await;
    let (help, ok) = cli_args(&run.flow, &run.env, &["help"]).await;
    assert!(ok, "{help}");
    let harnesses: Vec<String> = help["result"]["launch"]["harnesses"]
        .as_array()
        .unwrap_or_else(|| panic!("{help}"))
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect();
    assert!(harnesses.iter().any(|id| id == "antigravity"), "{help}");
    for command in [
        ["help", "sessions", "start"],
        ["help", "automations", "save"],
    ] {
        let (described, ok) = cli_args(&run.flow, &run.env, &command).await;
        assert!(ok, "{described}");
        let field = described["result"]["fields"]["--harness"]
            .as_str()
            .unwrap_or_else(|| panic!("{described}"));
        for id in &harnesses {
            assert!(
                field.contains(id.as_str()),
                "{command:?} omits {id}: {field}"
            );
        }
    }
    release(&run.flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_antigravity_child_takes_its_model_and_effort_and_never_more_access_than_its_parent() {
    let run = delegating_parent("agents/steer-parent.jsonl", &[]).await;
    let (listed, ok) = cli_args(
        &run.flow,
        &run.env,
        &["models", "list", "--harness", "antigravity"],
    )
    .await;
    assert!(ok, "{listed}");
    let flash = listed["result"]["models"]
        .as_array()
        .unwrap_or_else(|| panic!("{listed}"))
        .iter()
        .find(|model| model["id"] == FLASH)
        .cloned()
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(
        flash["effort"],
        json!({ "default": "medium", "options": ["low", "medium", "high"] }),
        "{flash}"
    );

    let start = |effort: &'static str| {
        [
            "sessions",
            "start",
            "--prompt",
            "Check the files",
            "--harness",
            "antigravity",
            "--model",
            FLASH,
            "--effort",
            effort,
        ]
    };
    let (refused, ok) = cli_args(&run.flow, &run.env, &start("max")).await;
    assert!(!ok, "{refused}");
    assert_eq!(refused["code"], "invalid_input", "{refused}");

    let (started, ok) = cli_args(&run.flow, &run.env, &start("high")).await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let mut follower = Follower::new(&run.client, &child).await;
    let settled = follower
        .until("the child's refused first turn", |value| {
            idle(value)
                && texts(value, "system")
                    .iter()
                    .any(|text| text.contains("toolPermission"))
        })
        .await
        .clone();
    let session = &settled.session;
    assert_eq!(session.harness.as_str(), "antigravity");
    assert_eq!(session.model, FLASH);
    assert_eq!(
        session.model_settings.get("effort").map(String::as_str),
        Some("high")
    );
    assert_eq!(
        session.parent_session_id.as_deref(),
        Some(run.parent.as_str())
    );
    assert_eq!(
        session.runtime_mode,
        minicode_protocol::sessions::RuntimeMode::Supervised,
        "an attached child keeps its parent's access"
    );
    assert!(
        !matches!(
            settled.agent_mode,
            Some(AgentModeSetting::Orchestrate | AgentModeSetting::Operator)
        ),
        "{:?}",
        settled.agent_mode
    );
    assert!(
        !stdin(&run.agy.log())
            .iter()
            .any(|frame| frame["method"] == "session/prompt"),
        "agy got a prompt it could not be made to ask before acting on"
    );
    release(&run.flow, "agents.parent_turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_antigravity_child_runs_its_turn_on_its_model_and_effort_and_reports_to_its_parent() {
    let run = delegating_parent(
        "agents/parent.jsonl",
        &["antigravity/41-delegated-child.jsonl"],
    )
    .await;
    crate::support::strict_agy_tools(run.flow.daemon.sandbox().home());
    let (started, ok) = cli_args(
        &run.flow,
        &run.env,
        &[
            "sessions",
            "start",
            "--prompt",
            "Check the files",
            "--harness",
            "antigravity",
            "--model",
            FLASH,
            "--effort",
            "high",
        ],
    )
    .await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let mut follower = Follower::new(&run.client, &child).await;
    let asked = follower
        .until("the supervised child asks for permission", |value| {
            pending_approval(value).is_some()
        })
        .await;
    assert!(texts(asked, "assistant").is_empty());
    let mut parent = Follower::new(&run.client, &run.parent).await;
    release(&run.flow, "agents.parent_turn");
    reached(&run.flow, "agents.attention_turn");
    command::<SessionsApprove>(
        &run.client,
        "approve-child-once",
        json!({
            "sessionId":child,"runId":asked.run_id,
            "requestId":pending_approval(asked).unwrap(),"decision":"allow"
        }),
    )
    .await
    .unwrap();
    let settled = follower
        .until("the child's first turn settles", |value| {
            idle(value) && texts(value, "assistant") == ["Checked: two files."]
        })
        .await
        .clone();
    let session = &settled.session;
    assert_eq!(session.model, FLASH);
    assert_eq!(
        session.model_settings.get("effort").map(String::as_str),
        Some("high")
    );
    assert_eq!(
        session.runtime_mode,
        minicode_protocol::sessions::RuntimeMode::Supervised
    );

    let frames = stdin(&run.agy.log());
    let position = |method: &str, config: Option<(&str, &str)>| {
        frames.iter().position(|frame| {
            frame["method"] == method
                && config.is_none_or(|(id, value)| {
                    frame["params"]["configId"] == id && frame["params"]["value"] == value
                })
        })
    };
    let model = position(
        "session/set_config_option",
        Some(("model", "gemini-3.5-flash")),
    )
    .unwrap_or_else(|| panic!("agy was never given the model: {frames:#?}"));
    let effort = position("session/set_config_option", Some(("thinking", "high")))
        .unwrap_or_else(|| panic!("agy was never given the thinking level: {frames:#?}"));
    let prompt = position("session/prompt", None)
        .unwrap_or_else(|| panic!("agy never got the prompt: {frames:#?}"));
    assert!(model < prompt && effort < prompt, "{frames:#?}");
    assert!(frames[prompt + 1..].iter().any(|frame| {
        frame["id"] == "delegated-approval"
            && frame["result"]["outcome"]["optionId"] == "proceed_once"
    }));
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame["method"] == "session/prompt")
            .count(),
        1
    );
    assert!(
        frames[prompt].to_string().contains("Check the files"),
        "{}",
        frames[prompt]
    );

    release(&run.flow, "agents.attention_turn");
    let reported = parent
        .until("the child's outcome reaching the parent", |value| {
            idle(value)
                && agent_blocks(value).len() == 2
                && texts(value, "assistant")
                    .iter()
                    .any(|text| text == "The checker finished.")
        })
        .await;
    let blocks = agent_blocks(reported);
    assert_eq!(
        blocks[0].agent_messages[0].kind,
        AgentMessageKind::Attention
    );
    let outcome = &blocks[1].agent_messages[0];
    assert_eq!(outcome.kind, AgentMessageKind::Outcome);
    assert_eq!(outcome.status, Some(AgentMessageStatus::Settled));
    assert_eq!(outcome.from, child);
    assert!(
        outcome.body.contains("Checked: two files."),
        "{}",
        outcome.body
    );
}
