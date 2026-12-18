use minicode_kernel::error::ErrorCode;
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};
use serde_json::{Value, json};

use super::targets::{definition, refused, upsert};
use crate::flow::Flow;
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;
use crate::workspace::fixtures::FakeGh;

fn on_issues(id: &str, cwd: &str) -> Value {
    let mut automation = definition(id, "Triage", "Triage it", cwd, "");
    automation
        .as_object_mut()
        .unwrap()
        .remove("targetSessionId");
    automation["triggers"] = json!([{ "id": "work", "kind": "github", "event": "issue_opened" }]);
    automation
}

async fn opened(flow: &Flow) -> (TestClient, String) {
    let client = flow.daemon.connect_desktop(None).await;
    let cwd = flow.open_project(&client).await.cwd;
    (client, cwd)
}

#[tokio::test(flavor = "multi_thread")]
async fn cl10_an_event_trigger_saves_unless_its_forge_is_surely_unconnected() {
    let signed_out = Flow::start(&[]);
    let (client, cwd) = opened(&signed_out).await;
    let error = refused(upsert(&client, on_issues("triage", &cwd)).await);
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert_eq!(
        error.reason.as_deref(),
        Some("automation_forge_unconnected")
    );
    assert!(
        error.message.contains("GitHub isn't connected") && error.message.contains(&cwd),
        "{error:?}"
    );

    let connected = Flow::with_forge(Fake::claude(&[]), &[]);
    let (client, cwd) = opened(&connected).await;
    upsert(&client, on_issues("triage", &cwd)).await.unwrap();
    let plain = connected.daemon.sandbox().root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let elsewhere = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: plain.to_string_lossy().into_owned(),
            app: None,
        })
        .await
        .unwrap()
        .cwd;
    let error = refused(upsert(&client, on_issues("elsewhere", &elsewhere)).await);
    assert_eq!(
        error.reason.as_deref(),
        Some("automation_forge_unconnected")
    );
    assert!(
        error.message.contains("has no GitHub repository") && error.message.contains(&elsewhere),
        "{error:?}"
    );

    let unanswered: Vec<_> = FakeGh::signed_in()
        .into_iter()
        .filter(|rule| rule.args[0] != "repo")
        .collect();
    let unsure = Flow::with_gh(Fake::claude(&[]), &[], &unanswered);
    let (client, cwd) = opened(&unsure).await;
    upsert(&client, on_issues("triage", &cwd)).await.unwrap();
}
