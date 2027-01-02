use minicode_protocol::AppId;
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams, SessionsCreate};
use serde_json::json;

use super::agents::{cli, reached, release};
use super::{Flow, command};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;
use crate::workspace::fixtures::Repository;

const TURN: &str = "agents.operator_turn";

async fn session_in(client: &TestClient, id: &str, project: &str, tree: &str) -> String {
    let params = json!({ "projectId": project, "harness": "claude", "model": "claude:sonnet-5",
        "runtimeMode": "supervised", "worktreeCwd": tree });
    command::<SessionsCreate>(client, id, params)
        .await
        .unwrap()
        .session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_sees_and_moves_only_its_own_apps_sessions_in_a_worktree() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let tree = repo.sandbox.root().join("shared checkout");
    repo.git(&["worktree", "add", "-qb", "shared", tree.to_str().unwrap()])
        .await;
    let tree = tree.canonicalize().unwrap().display().to_string();
    let mut variables = repo.daemon_env();
    variables.push(("MINICODE_TEST_PAUSE".to_owned(), TURN.to_owned()));
    let variables: Vec<_> = variables
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let flow = Flow::with_fake(Fake::claude(&["agents/operator.jsonl"]), &variables);
    let client = flow.daemon.connect().await;
    let cwd = repo.root.canonicalize().unwrap().display().to_string();
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams { app: None, cwd })
        .await
        .unwrap()
        .id;
    let theirs = session_in(&client, "create-theirs", &project, &tree).await;
    let bot = flow.daemon.connect_app(AppId::new("minibot")).await;
    let own = session_in(&bot, "create-own", &project, &tree).await;
    let params = json!({ "projectId": project, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": "operator",
        "initialMessage": { "text": "Tidy every project" } });
    command::<SessionsCreate>(&bot, "create-operator", params)
        .await
        .unwrap();
    reached(&flow, TURN);
    let env = flow.fake.starts()[0].env.clone();

    let (listed, ok) = cli(&flow, &env, "worktrees.list", json!({}), None).await;
    assert!(ok, "{listed}");
    let in_tree = listed["result"]["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["path"] == tree.as_str())
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(in_tree["sessionIds"], json!([own]), "{listed}");
    let (refused, _) = cli(
        &flow,
        &env,
        "worktrees.remove",
        json!({ "path": tree }),
        None,
    )
    .await;
    assert!(!refused.to_string().contains(&theirs), "{refused}");
    assert_eq!(refused["result"]["removed"], false, "{refused}");
    assert!(std::path::Path::new(&tree).exists());
    let (refused, _) = cli(
        &flow,
        &env,
        "worktrees.remove",
        json!({ "path": tree, "force": true }),
        None,
    )
    .await;
    assert!(!refused.to_string().contains(&theirs), "{refused}");
    assert_eq!(refused["result"]["removed"], false, "{refused}");
    assert!(std::path::Path::new(&tree).exists());

    let solo = repo.sandbox.root().join("solo checkout");
    repo.git(&["worktree", "add", "-qb", "solo", solo.to_str().unwrap()])
        .await;
    let solo = solo.canonicalize().unwrap().display().to_string();
    let users = session_in(&bot, "create-users", &project, &solo).await;
    std::fs::write(format!("{solo}/unsaved.txt"), "local work").unwrap();
    let remove = |input| cli(&flow, &env, "worktrees.remove", input, None);
    let (refused, _) = remove(json!({ "path": solo })).await;
    assert_eq!(refused["result"]["removed"], false, "{refused}");
    assert!(std::path::Path::new(&solo).exists());
    let (removed, ok) = remove(json!({ "path": solo, "force": true })).await;
    assert!(ok, "{removed}");
    assert_eq!(removed["result"]["removed"], true, "{removed}");
    assert_eq!(removed["result"]["sessionIds"], json!([users]), "{removed}");
    assert!(!std::path::Path::new(&solo).exists());
    release(&flow, TURN);
}
