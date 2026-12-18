use std::collections::BTreeMap;

use minicode_protocol::AppId;
use minicode_protocol::sessions::{Block, HostProject, HostSession, SessionsCreate};
use minicode_protocol::visuals::VisualBlock;
use serde_json::{Value, json};

use super::agents::{cli, cli_args, reached, release};
use super::{Flow, Follower, command, idle, texts};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;

const TURN: &str = "visuals.turn";
const BOT_TURN: &str = "visuals.bot_turn";

async fn held(
    flow: &Flow,
    client: &TestClient,
    project: &HostProject,
    mode: &str,
    point: &str,
    start: usize,
) -> (String, BTreeMap<String, String>) {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": mode,
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, &format!("create-{point}"), params)
        .await
        .unwrap()
        .session_id;
    reached(flow, point);
    (session, flow.fake.starts()[start - 1].env.clone())
}

fn gate_time() -> Value {
    json!({ "blocks": [
        { "kind": "stats", "tiles": [{ "label": "Gate", "value": "6m 12s", "delta": "-48s",
            "trend": "down", "upIsGood": false, "spark": [7.1, 6.8, 6.2] }] },
        { "kind": "callout", "tone": "note", "text": "Measured on main." }
    ] })
}

fn visuals(value: &HostSession) -> Vec<(usize, VisualBlock)> {
    value
        .session
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| match &**block {
            Block::Visual(visual) => Some((index, visual.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_shows_and_revises_a_visual_that_outlives_its_turn_and_a_restart() {
    let fake = Fake::claude(&["visuals/show.jsonl", "visuals/bot.jsonl"]);
    let mut flow = Flow::with_fake(
        fake,
        &[("MINICODE_TEST_PAUSE", &[TURN, BOT_TURN].join(","))],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held(&flow, &client, &project, "off", TURN, 1).await;
    let mut follower = Follower::new(&client, &session).await;

    let spec_path = flow.daemon.sandbox().root().join("visual.json");
    std::fs::write(&spec_path, gate_time().to_string()).unwrap();
    let spec_arg = spec_path.to_string_lossy().into_owned();
    let args = [
        "visuals",
        "show",
        "--title",
        "Gate time",
        "--spec-file",
        &spec_arg,
    ];
    let (shown, ok) = cli_args(&flow, &env, &args).await;
    assert!(ok, "{shown}");
    let id = shown["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(shown["result"]["revision"], 1, "{shown}");
    assert!(
        shown["result"]["next"]
            .as_str()
            .unwrap()
            .contains("Revise it in place"),
        "{shown}"
    );
    let value = follower
        .until("the visual is in the transcript", |value| {
            visuals(value).len() == 1
        })
        .await;
    let (position, visual) = visuals(value).remove(0);
    assert_eq!((visual.title.as_str(), visual.revision), ("Gate time", 1));
    assert!(matches!(
        &*value.session.blocks[position - 1],
        Block::User(_)
    ));

    let wide = json!({ "blocks": [{ "kind": "chart", "type": "bar", "labels": ["a", "b"],
        "series": (0..7).map(|i| json!({ "name": format!("s{i}"), "values": [1, 2] })).collect::<Vec<_>>() }] });
    let (reply, ok) = cli(
        &flow,
        &env,
        "visuals.show",
        json!({ "title": "Wide", "spec": wide }),
        None,
    )
    .await;
    assert!(!ok);
    assert_eq!(reply["code"], "limit", "{reply}");
    assert!(
        reply.to_string().contains("visual_series=6, asked for 7"),
        "{reply}"
    );
    for kind in ["table", "form", "tabs"] {
        let bad = json!({ "blocks": [{ "kind": kind }] });
        let (reply, ok) = cli(
            &flow,
            &env,
            "visuals.show",
            json!({ "title": kind, "spec": bad }),
            None,
        )
        .await;
        assert!(!ok);
        assert_eq!(reply["code"], "invalid_input", "{reply}");
        assert!(reply.to_string().contains("blocks[0].kind"), "{reply}");
    }

    let revise = json!({ "id": id, "title": "Gate time v2" });
    let (revised, ok) = cli(&flow, &env, "visuals.show", revise, Some("revise-1")).await;
    assert!(ok, "{revised}");
    assert_eq!(revised["result"]["revision"], 2, "{revised}");
    let value = follower
        .until("the revision replaces it in place", |value| {
            visuals(value)
                .first()
                .is_some_and(|(_, visual)| visual.revision == 2)
        })
        .await;
    assert_eq!(visuals(value).len(), 1);
    assert_eq!(visuals(value)[0].0, position);

    let bot = flow.daemon.connect_app(AppId::new("minibot")).await;
    let bot_project = flow.open_project(&bot).await;
    let (_, bot_env) = held(&flow, &bot, &bot_project, "orchestrate", BOT_TURN, 2).await;
    let (bot_shown, ok) = cli(&flow, &bot_env, "visuals.show",
        json!({ "title": "Inbox", "spec": { "blocks": [{ "kind": "callout", "tone": "note", "text": "Clear" }] } }), None).await;
    assert!(ok, "{bot_shown}");
    let (reply, ok) = cli(
        &flow,
        &bot_env,
        "visuals.show",
        json!({ "id": id, "title": "Mine" }),
        None,
    )
    .await;
    assert!(!ok);
    assert_eq!(reply["code"], "not_found", "{reply}");
    release(&flow, BOT_TURN);

    release(&flow, TURN);
    let value = follower
        .until("the turn ends", |value| {
            idle(value) && texts(value, "assistant").len() == 1
        })
        .await;
    assert_eq!(texts(value, "user"), ["Tidy every project"]);
    let roles: Vec<&str> = value
        .session
        .blocks
        .iter()
        .map(|block| match &**block {
            Block::User(_) => "user",
            Block::Visual(_) => "visual",
            Block::Assistant(_) => "assistant",
            _ => "other",
        })
        .filter(|role| *role != "other")
        .collect();
    assert_eq!(roles, ["user", "visual", "assistant"]);

    let (late, ok) = cli(
        &flow,
        &env,
        "visuals.show",
        json!({ "id": id, "title": "Late" }),
        None,
    )
    .await;
    assert!(!ok, "{late}");
    assert_eq!(late["code"], "unauthorized", "{late}");

    drop(follower);
    drop(client);
    drop(bot);
    flow.daemon.kill9();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the session reloads", |value| {
            !value.session.blocks.is_empty()
        })
        .await;
    let kept = visuals(value);
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].0, kept[0].1.revision, kept[0].1.title.as_str()),
        (position, 2, "Gate time v2")
    );
}
