use minicode_client::{CallError, RawRequest};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{
    AutomationIdParams, AutomationRunStatus, AutomationsDelete, AutomationsRunNow,
    AutomationsRunsList, AutomationsUpsert,
};
use minicode_protocol::sessions::{
    AgentModeSetting, AttrValue, HostProject, ProjectsOpen, ProjectsOpenParams,
};
use minicode_protocol::{AppId, Method};
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, summary};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;
use crate::workspace::fixtures::Repository;

fn definition(id: &str, cwd: &str) -> Value {
    json!({
        "id": id, "name": "Nightly", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }],
    })
}

async fn upsert(client: &TestClient, automation: Value) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: AutomationsUpsert::NAME.to_owned(),
            params: json!({ "automation": automation }),
            command_id: None,
            env: None,
        })
        .await
}

fn refused<T: std::fmt::Debug>(
    answer: Result<T, CallError>,
) -> minicode_kernel::error::BackendError {
    match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn run_session(client: &TestClient, id: &str) -> String {
    let run = command::<AutomationsRunNow>(client, &format!("run-{id}"), json!({ "id": id }))
        .await
        .unwrap();
    run.session_id.expect("the run's session")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_starts_its_session_with_each_option_the_definition_chose() {
    let repo = Repository::new().await;
    repo.write("base.txt", "only on the base branch\n");
    repo.commit_all("on main").await;
    repo.git(&["branch", "the-base"]).await;
    repo.write("later.txt", "after the base\n");
    repo.commit_all("after the base").await;
    let fake = Fake::claude(&[
        "automations/options-worktree.jsonl",
        "automations/options-off.jsonl",
    ]);
    let mut options = fake.options();
    options.env.extend(repo.daemon_env());
    let daemon = crate::support::daemon::Daemon::start(options);
    let flow = Flow {
        daemon,
        fake,
        project_dir: repo.root.clone(),
    };
    let client = flow.daemon.connect_desktop(None).await;
    let project: HostProject = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: repo.root.to_string_lossy().into_owned(),
            app: None,
        })
        .await
        .unwrap();
    let mut worktree = definition("worktree", &project.cwd);
    worktree["workspaceMode"] = json!("worktree");
    worktree["worktreeBase"] = json!("the-base");
    worktree["title"] = json!("Nightly check");
    worktree["mascot"] = json!("robot");
    worktree["agentMode"] = json!("off");
    worktree["modelSettings"] = json!({ "effort": "high" });
    worktree["creatorSessionId"] = json!("some-session");
    let saved = upsert(&client, worktree).await.unwrap();
    for (field, value) in [
        ("worktreeBase", json!("the-base")),
        ("title", json!("Nightly check")),
        ("mascot", json!("robot")),
        ("agentMode", json!("off")),
        ("creatorSessionId", json!("some-session")),
    ] {
        assert_eq!(saved[field], value, "{field}: {saved}");
    }

    let session = run_session(&client, "worktree").await;
    let row = summary(&client, &project, &session).await;
    assert_eq!(row.title, "Nightly check");
    assert_eq!(
        row.attributes
            .get("app:minicode")
            .and_then(|app| app.get("mascot")),
        Some(&AttrValue::Text("robot".to_owned()))
    );
    let value = Follower::new(&client, &session).await.value;
    assert_eq!(value.agent_mode, Some(AgentModeSetting::Off));
    assert_eq!(
        value
            .session
            .model_settings
            .get("effort")
            .map(String::as_str),
        Some("high")
    );
    let cwd = std::path::PathBuf::from(&value.session.cwd);
    assert_ne!(cwd, repo.root, "the run works in its new worktree");
    assert!(cwd.join("base.txt").exists(), "{cwd:?}");
    assert!(
        !cwd.join("later.txt").exists(),
        "the worktree started at the base: {cwd:?}"
    );

    upsert(&client, definition("plain", &project.cwd))
        .await
        .unwrap();
    let session = run_session(&client, "plain").await;
    assert_eq!(
        summary(&client, &project, &session).await.title,
        "claude · Nightly"
    );
    let value = Follower::new(&client, &session).await.value;
    assert_ne!(value.agent_mode, Some(AgentModeSetting::Off));
    let runs = client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: "plain".to_owned(),
        })
        .await
        .unwrap();
    assert_ne!(runs[0].status, AutomationRunStatus::Failed, "{runs:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_option_a_session_could_not_take_is_refused_at_save() {
    let flow = Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    for (field, value) in [
        ("mascot", json!("Not A Mascot")),
        ("mascot", json!("")),
        ("title", json!("  ")),
        ("worktreeBase", json!(" ")),
        ("agentMode", json!("operator")),
        ("agentMode", json!("newer-mode")),
    ] {
        let mut automation = definition("refused", &project.cwd);
        automation[field] = value;
        let error = refused(upsert(&client, automation).await);
        assert_eq!(error.code, ErrorCode::BadRequest, "{field}: {error:?}");
    }
    let mut long = definition("refused", &project.cwd);
    long["title"] = json!("t".repeat(201));
    let error = refused(upsert(&client, long).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{error:?}");
    assert!(
        error
            .message
            .ends_with("session_title_chars=200, asked for 201"),
        "{error:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_keeps_a_hundred_automations_and_may_still_edit_them() {
    let flow = Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    for index in 0..100 {
        let mut automation = definition(&format!("a{index}"), &project.cwd);
        automation["enabled"] = json!(index % 2 == 0);
        upsert(&client, automation).await.unwrap();
    }
    let error = refused(upsert(&client, definition("a100", &project.cwd)).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{error:?}");
    assert!(
        error
            .message
            .ends_with("max_automations=100, asked for 101"),
        "{error:?}"
    );
    let mut edited = definition("a7", &project.cwd);
    edited["name"] = json!("Edited at the limit");
    let saved = upsert(&client, edited).await.unwrap();
    assert_eq!(saved["name"], "Edited at the limit");

    let bot = flow.daemon.connect_app(AppId::new("minibot")).await;
    let bot_project = flow.open_project(&bot).await;
    upsert(&bot, definition("bot-1", &bot_project.cwd))
        .await
        .unwrap();

    client
        .call::<AutomationsDelete>(AutomationIdParams {
            app: None,
            id: "a7".to_owned(),
        })
        .await
        .unwrap();
    upsert(&client, definition("a100", &project.cwd))
        .await
        .unwrap();
}
