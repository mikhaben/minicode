use minicode_client::RawRequest;
use minicode_protocol::sessions::{
    Block, FallbackReason, HostSession, SessionsCreate, TurnFallback, TurnState,
};
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, idle, send, texts};
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::{Fake, stdin};

const FLASH: &str = "antigravity:gemini-3.5-flash";

fn started(claude: &[&str], agy: &[&str]) -> (Flow, Fake) {
    let claude = Fake::claude(claude).with_catalog("claude/22-catalog.jsonl");
    let agy = Fake::new("agy", agy).with_catalog("antigravity/11-catalog.jsonl");
    let daemon = Daemon::start(Fake::options_all(&[&claude, &agy]));
    crate::support::strict_agy_tools(daemon.sandbox().home());
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let flow = Flow {
        daemon,
        fake: claude,
        project_dir,
    };
    (flow, agy)
}

async fn machine_fallbacks(client: &TestClient, models: Value) {
    client
        .request(RawRequest {
            method: "settings.set".to_owned(),
            params: json!({ "key": "models.fallbacks", "value": models }),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
}

fn turns(value: &HostSession) -> Vec<TurnState> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().map(|turn| turn.state),
            _ => None,
        })
        .collect()
}

fn fallback(value: &HostSession) -> TurnFallback {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref()?.fallback.clone(),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no turn recorded a fallback: {value:#?}"))
}

fn prompts(agy: &Fake) -> Vec<Value> {
    stdin(&agy.log())
        .into_iter()
        .filter(|frame| frame["method"] == "session/prompt")
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_overloaded_claude_turn_continues_on_the_antigravity_model_the_list_names() {
    let (flow, agy) = started(
        &["claude/fallback-overloaded-supervised.jsonl"],
        &["antigravity/42-fallback-target.jsonl"],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    machine_fallbacks(
        &client,
        json!([{ "harness": "antigravity", "model": FLASH }]),
    )
    .await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "hello", &session, "Say hello").await.unwrap();
    let value = follower
        .until("the continue settles on Antigravity", |value| {
            idle(value) && turns(value).len() == 2
        })
        .await
        .clone();
    assert_eq!(
        turns(&value),
        [TurnState::Failed, TurnState::Settled],
        "{value:#?}"
    );
    assert_eq!(value.session.harness.as_str(), "antigravity");
    assert_eq!(value.session.model, FLASH);
    let fell = fallback(&value);
    assert_eq!(fell.reason, FallbackReason::Overloaded);
    assert_eq!(fell.from.id, "claude:sonnet-5");
    assert_eq!(fell.to.id, FLASH);
    assert_eq!(
        texts(&value, "assistant").last().map(String::as_str),
        Some("Continued on Gemini.")
    );
    let prompts = prompts(&agy);
    assert_eq!(prompts.len(), 1, "{prompts:#?}");
    assert!(
        prompts[0]
            .to_string()
            .contains("Continue from where you left off"),
        "{}",
        prompts[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_antigravity_model_agy_withdrew_falls_back_to_the_next_listed_model() {
    let (flow, agy) = started(
        &["claude/fallback-continue-supervised.jsonl"],
        &["antigravity/43-model-withdrawn.jsonl"],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    machine_fallbacks(
        &client,
        json!([
            { "harness": "antigravity", "model": FLASH },
            { "harness": "claude", "model": "claude:sonnet-5" }
        ]),
    )
    .await;
    let session = command::<SessionsCreate>(
        &client,
        "create",
        json!({ "projectId": project.id, "harness": "antigravity", "model": FLASH,
            "runtimeMode": "supervised" }),
    )
    .await
    .unwrap()
    .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "hello", &session, "Say hello").await.unwrap();
    let value = follower
        .until("the continue settles on Claude", |value| {
            idle(value) && turns(value) == [TurnState::Failed, TurnState::Settled]
        })
        .await
        .clone();
    assert_eq!(value.session.harness.as_str(), "claude");
    assert_eq!(value.session.model, "claude:sonnet-5");
    let fell = fallback(&value);
    assert_eq!(fell.reason, FallbackReason::ModelUnavailable);
    assert_eq!(fell.from.id, FLASH);
    assert_eq!(fell.to.id, "claude:sonnet-5");
    assert_eq!(
        texts(&value, "assistant").last().map(String::as_str),
        Some("Continued on Claude.")
    );
    assert!(
        prompts(&agy).is_empty(),
        "agy was prompted on a model it withdrew"
    );
    assert_eq!(flow.fake.starts().len(), 1);
}
