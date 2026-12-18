use std::collections::BTreeMap;

use minicode_client::RawRequest;
use minicode_kernel::CommandId;
use minicode_protocol::automations::{AutomationsGrant, AutomationsGrantParams};
use minicode_protocol::sessions::HostProject;
use serde_json::{Value, json};

use super::agents::{HELD_TURNS, cli, cli_args, release};
use super::{Flow, create, held_full_turn};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;

const SAVE: &str = "automations.save";

struct Agent {
    flow: Flow,
    client: TestClient,
    project: HostProject,
    session: String,
    env: BTreeMap<String, String>,
}

impl Agent {
    async fn new() -> Agent {
        Agent::started("operator", &["agents/operator-full.jsonl"]).await
    }

    async fn started(mode: &str, scenarios: &[&str]) -> Agent {
        let fake = Fake::claude(scenarios).with_catalog("claude/22-catalog.jsonl");
        let flow = Flow::with_forge(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
        let client = flow.daemon.connect_desktop(None).await;
        let project = flow.open_project(&client).await;
        let (session, env) =
            held_full_turn(&flow, &client, &project, "create-agent", mode, 1).await;
        Agent {
            flow,
            client,
            project,
            session,
            env,
        }
    }

    async fn saved(&self, input: Value, request: &str) -> Value {
        let (reply, ok) = cli(&self.flow, &self.env, SAVE, input, Some(request)).await;
        assert!(ok, "{request}: {reply}");
        reply["result"].clone()
    }

    async fn refused(&self, action: &str, input: Value, request: &str) -> (String, String) {
        let (reply, ok) = cli(&self.flow, &self.env, action, input, Some(request)).await;
        assert!(!ok, "{request}: {reply}");
        (
            reply["code"].as_str().unwrap().to_owned(),
            reply["error"].as_str().unwrap().to_owned(),
        )
    }

    async fn archive(&self, session: &str) {
        self.client
            .request(RawRequest {
                method: "sessions.update".to_owned(),
                params: json!({ "projectId": self.project.id, "sessionId": session,
                    "archived": true }),
                command_id: Some(CommandId(format!("archive-{session}"))),
                env: None,
            })
            .await
            .unwrap();
    }

    fn done(self) {
        release(&self.flow, HELD_TURNS[0]);
    }
}

fn brief() -> Value {
    json!({ "name": "Brief", "prompt": "Summarize", "scheduleKind": "daily", "time": "09:00" })
}

fn with(mut input: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        input[key] = value.clone();
    }
    input
}

#[tokio::test(flavor = "multi_thread")]
async fn cl1_cl8_cl9_cl16_cl17_a_new_automation_needs_three_fields_and_a_change_keeps_the_rest() {
    let agent = Agent::new().await;
    let saved = agent.saved(brief(), "cl1").await;
    assert_eq!(saved.get("targetSessionId"), None, "{saved}");
    assert_eq!(saved["status"], "ok", "{saved}");
    assert!(saved["nextRunAt"].is_i64(), "{saved}");
    assert_eq!(saved["enabled"], true, "{saved}");
    assert_eq!(saved["workspaceMode"], "current", "{saved}");
    assert_eq!(saved["cwd"], json!(agent.project.cwd), "{saved}");

    let (code, error) = agent
        .refused(SAVE, json!({ "name": "N", "prompt": "P" }), "cl8-none")
        .await;
    assert_eq!(code, "invalid_input");
    assert!(
        error.contains("--scheduleKind") && error.contains("--triggers"),
        "{error}"
    );
    let both = with(
        brief(),
        json!({ "triggers": [{ "kind": "time", "scheduleKind": "daily", "time": "09:00" }] }),
    );
    let (_, error) = agent.refused(SAVE, both, "cl8-both").await;
    assert!(
        error.contains("--triggers") && error.contains("--scheduleKind"),
        "{error}"
    );

    for (field, value, request) in [
        ("cron", json!("not a cron"), "cl9-cron"),
        ("time", json!("25:99"), "cl9-time"),
        ("dayOfWeek", json!(9), "cl9-day"),
    ] {
        let input = match field {
            "cron" => with(brief(), json!({ "scheduleKind": "cron", "cron": value })),
            "dayOfWeek" => with(brief(), json!({ "scheduleKind": "weekly", field: value })),
            _ => with(brief(), json!({ field: value })),
        };
        let (code, error) = agent.refused(SAVE, input, request).await;
        assert_eq!(code, "invalid_input", "{field}: {error}");
        let quoted = match &value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        assert!(
            error.contains(field) && error.contains(&quoted) && error.contains("e.g."),
            "{field}: {error}"
        );
    }

    let id = saved["id"].clone();
    let fallbacks = json!([{ "harness": "claude", "model": "claude:haiku" }]);
    agent
        .saved(
            json!({ "id": id, "fallbackModels": fallbacks }),
            "cl16-list",
        )
        .await;
    let renamed = agent
        .saved(json!({ "id": id, "name": "Renamed" }), "cl16-rename")
        .await;
    assert_eq!(renamed["name"], "Renamed");
    for field in [
        "prompt",
        "time",
        "scheduleKind",
        "triggers",
        "enabled",
        "model",
        "cwd",
    ] {
        assert_eq!(renamed[field], saved[field], "{field}: {renamed}");
    }
    assert_eq!(renamed["fallbackModels"], fallbacks, "{renamed}");

    let (code, error) = agent
        .refused(SAVE, json!({ "id": id, "bogus": 1 }), "cl17")
        .await;
    assert_eq!(code, "invalid_input");
    assert!(error.contains("bogus"), "{error}");
    agent.done();
}

#[tokio::test(flavor = "multi_thread")]
async fn cl11_cl12_options_no_run_could_use_are_refused_before_saving() {
    let agent = Agent::new().await;
    let model = |model: &str| json!({ "harness": "claude", "model": model });
    for (fallbacks, needle, request) in [
        (json!([model("claude:nope")]), "claude:nope", "cl11-unknown"),
        (
            json!([model("claude:haiku"), model("claude:haiku")]),
            "twice",
            "cl11-twice",
        ),
    ] {
        let input = with(brief(), json!({ "fallbackModels": fallbacks }));
        let (code, error) = agent.refused(SAVE, input, request).await;
        assert_eq!(code, "invalid_input", "{request}: {error}");
        assert!(
            error.contains(needle) && error.contains("models list"),
            "{request}: {error}"
        );
    }
    let six: Vec<Value> = (0..6).map(|_| model("claude:haiku")).collect();
    let (_, error) = agent
        .refused(
            SAVE,
            with(brief(), json!({ "fallbackModels": six })),
            "cl11-six",
        )
        .await;
    assert!(error.contains("5"), "{error}");
    let (_, error) = agent
        .refused(
            SAVE,
            with(brief(), json!({ "model": "claude:nope" })),
            "cl11-model",
        )
        .await;
    assert!(error.contains("models list"), "{error}");

    let folder = agent.project.cwd.clone();
    let (_, error) = agent
        .refused(
            SAVE,
            with(brief(), json!({ "workspaceMode": "worktree" })),
            "cl12-git",
        )
        .await;
    assert!(error.contains(&folder), "{error}");
    let (_, error) = agent
        .refused(
            SAVE,
            with(
                brief(),
                json!({ "workspaceMode": "existing", "worktreeCwd": "/tmp/not-a-worktree" }),
            ),
            "cl12-existing",
        )
        .await;
    assert!(error.contains("/tmp/not-a-worktree"), "{error}");
    let (_, error) = agent
        .refused(
            SAVE,
            with(brief(), json!({ "projectCwd": "/no/such/folder" })),
            "cl12-folder",
        )
        .await;
    assert!(error.contains("/no/such/folder"), "{error}");
    agent.done();
}

#[tokio::test(flavor = "multi_thread")]
async fn cl2_cl3_cl15_s42_a_target_is_named_with_the_way_out_when_it_cannot_take_runs() {
    let agent = Agent::new().await;
    let archived = create(&agent.client, "create-archived", &agent.project).await;
    agent.archive(&archived).await;
    let (_, error) = agent
        .refused(SAVE, with(brief(), json!({ "target": archived })), "cl2")
        .await;
    assert!(
        error.contains(&format!("sessions unarchive --sessionId {archived}"))
            && error.contains("--target new"),
        "{error}"
    );

    let (code, error) = agent
        .refused(SAVE, with(brief(), json!({ "target": "no-such" })), "cl3")
        .await;
    assert_eq!(code, "not_found", "{error}");
    assert!(error.contains("no-such"), "{error}");

    let target = create(&agent.client, "create-target", &agent.project).await;
    let saved = agent
        .saved(with(brief(), json!({ "target": target })), "s42")
        .await;
    assert_eq!(
        saved["targetSession"]["sessionId"],
        json!(target),
        "{saved}"
    );
    let title = saved["targetSession"]["title"].as_str().unwrap().to_owned();
    assert!(saved["nextRunAt"].is_i64(), "{saved}");
    agent.archive(&target).await;
    let id = saved["id"].clone();
    for (action, input, request) in [
        (SAVE, json!({ "id": id, "enabled": true }), "cl15-enable"),
        ("automations.run", json!({ "id": id }), "cl15-run"),
    ] {
        let (_, error) = agent.refused(action, input, request).await;
        assert!(
            error.contains(&title) && error.contains("--target"),
            "{request}: {error}"
        );
    }
    agent.done();
}

fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for character in command.chars() {
        match character {
            '\'' => quoted = !quoted,
            ' ' if !quoted => words.extend((!word.is_empty()).then(|| std::mem::take(&mut word))),
            other => word.push(other),
        }
    }
    words.extend((!word.is_empty()).then_some(word));
    words
}

#[tokio::test(flavor = "multi_thread")]
async fn s43_every_example_of_help_automations_works_as_written() {
    let agent = Agent::started(
        "orchestrate",
        &["agents/operator-full.jsonl", "automations/any-turn.jsonl"],
    )
    .await;
    let (help, ok) = cli_args(&agent.flow, &agent.env, &["help", "automations"]).await;
    assert!(ok, "{help}");
    let examples: Vec<String> = help["result"]["examples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|example| example.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(examples.len(), 8, "{help}");
    let mut id: Option<String> = None;
    for example in &examples {
        let command = match &id {
            Some(id) => example.replace("<id>", id),
            None => example.clone(),
        };
        let words = words(command.strip_prefix("minicode-cli ").unwrap());
        let args: Vec<&str> = words.iter().map(String::as_str).collect();
        let (reply, ok) = cli_args(&agent.flow, &agent.env, &args).await;
        assert!(ok, "{example}: {reply}");
        if id.is_none() {
            id = reply["result"]["id"].as_str().map(str::to_owned);
        }
    }
    agent.done();
}

#[tokio::test(flavor = "multi_thread")]
async fn m4_m9_s46_grants_reach_every_automation_named_and_no_other() {
    let agent = Agent::started("orchestrate", &["agents/operator-full.jsonl"]).await;
    for id in ["named", "second", "other"] {
        agent
            .client
            .request(RawRequest {
                method: "automations.upsert".to_owned(),
                params: json!({ "automation": {
                    "id": id, "name": id, "prompt": "Say hello", "harness": "claude",
                    "model": "claude:sonnet-5", "cwd": agent.project.cwd,
                    "workspaceMode": "current", "scheduleKind": "hourly", "minute": 0,
                    "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 0,
                    "enabled": false, "triggers": [{ "id": "hourly", "kind": "time",
                        "scheduleKind": "hourly", "minute": 0, "time": "09:00",
                        "dayOfWeek": 1 }] } }),
                command_id: None,
                env: None,
            })
            .await
            .unwrap();
    }
    let get = |id: &str| json!({ "id": id });
    let (code, _) = agent
        .refused("automations.get", get("named"), "m9-before")
        .await;
    assert_eq!(code, "not_found");
    for id in ["named", "second"] {
        agent
            .client
            .call::<AutomationsGrant>(AutomationsGrantParams {
                id: id.to_owned(),
                session_id: agent.session.clone(),
                app: None,
            })
            .await
            .unwrap();
    }
    for id in ["named", "second"] {
        let (reply, ok) = cli(&agent.flow, &agent.env, "automations.get", get(id), None).await;
        assert!(ok, "{id}: {reply}");
    }
    let (code, _) = agent
        .refused("automations.get", get("other"), "m4-other")
        .await;
    assert_eq!(code, "not_found");
    agent.done();
}
