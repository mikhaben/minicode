use minicode_protocol::jobs::{JobSubmitParams, JobsSubmit, ProcessRef};
use serde_json::json;

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn machines_list_and_status_report_local_health_and_hide_other_sessions_job_titles() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;

    client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "unrelated-bare-job".to_owned(),
            cwd: project.cwd.clone(),
            title: "secret-unrelated-title".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: ProcessRef {
                pid: std::process::id(),
                started_at: minicode_platform::process::started_at(std::process::id())
                    .unwrap_or_else(|| "self".to_owned()),
            },
            on: None,
            remote: None,
        })
        .await
        .unwrap();

    let (_session_id, env) = held_turn(
        &flow,
        &client,
        &project,
        "create-machines",
        "orchestrate",
        1,
    )
    .await;

    let (listed, ok) = cli(&flow, &env, "machines.list", json!({}), None).await;
    assert!(ok, "{listed}");
    let machines = listed["result"]["machines"].as_array().unwrap();
    assert!(!machines.is_empty());
    assert_eq!(machines[0]["local"], true);

    let (status, ok) = cli(&flow, &env, "machines.status", json!({}), None).await;
    assert!(ok, "{status}");
    let result = &status["result"];
    assert_eq!(result["local"], true);
    assert_eq!(result["stale"], false);
    assert_eq!(result["jobs"]["otherRunningCount"], 1);
    let text = result.to_string();
    assert!(
        !text.contains("secret-unrelated-title"),
        "unrelated job title leaked into machines status: {text}"
    );

    let (missing, ok) = cli(
        &flow,
        &env,
        "machines.status",
        json!({ "name": "nonexistent-machine" }),
        None,
    )
    .await;
    assert!(!ok, "{missing}");

    release(&flow, HELD_TURNS[0]);
}
