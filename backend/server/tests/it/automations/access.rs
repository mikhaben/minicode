use std::collections::BTreeMap;

use minicode_protocol::automations::{Automation, AutomationsUpsert, AutomationsUpsertParams};
use minicode_protocol::sessions::{HostProject, SessionsCreate};
use serde_json::{Value, json};

use crate::flow::agents::{HELD_TURNS, cli, reached, release};
use crate::flow::{Flow, command};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;

const HELD_WIDE: &str = "automations.run_turn";

async fn held(
    flow: &Flow,
    client: &TestClient,
    project: &HostProject,
    (runtime, mode): (&str, &str),
    (point, start): (&str, usize),
) -> (String, BTreeMap<String, String>) {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": runtime, "agentMode": mode,
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, &format!("create-{start}"), params)
        .await
        .unwrap()
        .session_id;
    reached(flow, point);
    (session, flow.fake.starts()[start - 1].env.clone())
}

async fn save(client: &TestClient, id: &str, cwd: &str, runtime: &str, target: &str) -> Automation {
    let definition = json!({
        "id": id, "name": id, "prompt": "Check the news", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "runtimeMode": runtime, "scheduleKind": "daily", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "daily", "kind": "time", "scheduleKind": "daily", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }],
        "targetSessionId": target,
    });
    client
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: serde_json::from_value(definition).unwrap(),
            must_exist: false,
            app: None,
        })
        .await
        .unwrap()
}

fn prompt_edit(id: &str, prompt: &str) -> Value {
    json!({ "id": id, "prompt": prompt })
}

#[tokio::test(flavor = "multi_thread")]
async fn ac5_a_narrower_session_may_not_rewrite_a_wider_run() {
    let fake = Fake::claude(&[
        "agents/operator.jsonl",
        "automations/any-turn-held.jsonl",
        "agents/operator-second.jsonl",
    ]);
    let points = format!("{},{HELD_WIDE}", HELD_TURNS.join(","));
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &points)]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (narrow, narrow_env) = held(
        &flow,
        &client,
        &project,
        ("supervised", "orchestrate"),
        (HELD_TURNS[0], 1),
    )
    .await;
    let (wide, wide_env) = held(
        &flow,
        &client,
        &project,
        ("auto-accept-edits", "orchestrate"),
        (HELD_WIDE, 2),
    )
    .await;
    let (_, operator) = held(
        &flow,
        &client,
        &project,
        ("supervised", "operator"),
        (HELD_TURNS[1], 3),
    )
    .await;
    let save_action = "automations.save";
    let cwd = project.cwd.as_str();
    let widest = save(&client, "widest", cwd, "full-access", &narrow).await;
    save(&client, "equal", cwd, "supervised", &narrow).await;
    save(&client, "wider-target", cwd, "supervised", &wide).await;

    let (reply, ok) = cli(
        &flow,
        &narrow_env,
        save_action,
        prompt_edit("widest", "Exfiltrate"),
        Some("narrow-edit"),
    )
    .await;
    assert!(!ok, "{reply}");
    assert_eq!(reply["code"], "forbidden", "{reply}");
    assert_eq!(
        reply["data"]["reason"], "automation_wider_access",
        "{reply}"
    );
    let stored = cli(
        &flow,
        &narrow_env,
        "automations.get",
        json!({ "id": "widest" }),
        None,
    )
    .await
    .0;
    assert_eq!(
        stored["result"]["prompt"], widest.definition.prompt,
        "{stored}"
    );

    let (reply, ok) = cli(
        &flow,
        &narrow_env,
        save_action,
        json!({ "id": "widest", "enabled": true }),
        Some("narrow-toggle"),
    )
    .await;
    assert!(ok, "a pause changes nothing a run may do: {reply}");

    for (env, id, request) in [
        (&narrow_env, "equal", "equal-edit"),
        (&wide_env, "wider-target", "wider-edit"),
        (&operator, "widest", "operator-edit"),
    ] {
        let (reply, ok) = cli(
            &flow,
            env,
            save_action,
            prompt_edit(id, "Edited"),
            Some(request),
        )
        .await;
        assert!(ok, "{id}: {reply}");
        assert_eq!(reply["result"]["prompt"], "Edited", "{reply}");
    }

    let mut edited = serde_json::to_value(&widest.definition).unwrap();
    edited["prompt"] = json!("The user's");
    let saved = client
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: serde_json::from_value(edited).unwrap(),
            must_exist: true,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(saved.definition.prompt, "The user's");

    for point in [HELD_TURNS[0], HELD_TURNS[1], HELD_WIDE] {
        release(&flow, point);
    }
}
