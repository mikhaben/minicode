use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Stdio};

use minicode_client::Step;
use minicode_protocol::jobs::{
    JobStatus, JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic, JobsStop,
};
use minicode_protocol::sessions::{AgentMessage, AgentMessageStatus, Block, HostSession};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use super::two_daemon::{agent_cli_cmd, link_cli, start_held_session};
use crate::flow::agents::{HELD_TURNS, release};
use crate::flow::{Flow, Follower};
use crate::support::daemon::{TestClient, TestSubscription};

fn job_messages(value: &HostSession) -> Vec<&AgentMessage> {
    let queued = value
        .session
        .queued_messages
        .iter()
        .flat_map(|message| &message.agent_messages);
    let shown = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::User(user) => Some(&user.agent_messages),
            _ => None,
        })
        .flatten();
    queued
        .chain(shown)
        .filter(|message| message.job.is_some())
        .collect()
}

async fn active_until(
    active: &mut TestSubscription<JobsActiveTopic>,
    done: impl Fn(&JobsActiveState) -> bool,
) -> JobsActiveState {
    loop {
        match active.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } if done(&data) => return data,
            Step::Snapshot { .. } | Step::Event { .. } => {}
            other => panic!("jobs.active ended with {other:?}"),
        }
    }
}

fn run_job(flow: &Flow, env: &BTreeMap<String, String>, cli: &Path, label: &str) -> Child {
    agent_cli_cmd(flow, env, cli)
        .args(["jobs", "run", "--label", label, "--", "/bin/sleep", "600"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

async fn stop(client: &TestClient, job_id: &str) {
    client
        .call::<JobsStop>(JobStopParams {
            app: None,
            job_id: job_id.to_owned(),
            by: None,
        })
        .await
        .unwrap();
}

async fn exit_code(mut child: Child) -> Option<i32> {
    tokio::task::spawn_blocking(move || child.wait().unwrap().code())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_that_ran_a_local_job_hears_once_when_the_user_stops_or_unqueues_it() {
    let flow = Flow::with_env(
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();
    let project = flow.open_project(&client).await;
    let (session, env) = start_held_session(
        &flow,
        &client,
        &project,
        "full-access",
        "create-stop-notice",
        0,
    )
    .await;
    let cli = link_cli(flow.daemon.sandbox().root());
    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();

    let running = run_job(&flow, &env, &cli, "running-job");
    let state = active_until(&mut active, |state| {
        state
            .running
            .iter()
            .any(|job| job.status == JobStatus::Running)
    })
    .await;
    let running_id = state.running[0].id.clone();
    let queued = run_job(&flow, &env, &cli, "queued-job");
    let state = active_until(&mut active, |state| !state.queued.is_empty()).await;
    let queued_id = state.queued[0].id.clone();

    stop(&client, &queued_id).await;
    stop(&client, &queued_id).await;
    assert_eq!(exit_code(queued).await, Some(125));
    stop(&client, &running_id).await;
    assert_eq!(exit_code(running).await, Some(143));

    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("both stop notices", |value| job_messages(value).len() >= 2)
        .await;
    let messages = job_messages(value);
    assert_eq!(messages.len(), 2, "{messages:?}");
    let machine = minicode_platform::host_name();
    for (id, title, body) in [
        (
            &queued_id,
            "queued-job",
            format!("The user cancelled job `queued-job` on {machine} before it started."),
        ),
        (
            &running_id,
            "running-job",
            format!("The user stopped job `running-job` on {machine} after "),
        ),
    ] {
        let message = messages
            .iter()
            .find(|message| message.job.as_ref().is_some_and(|job| &job.job_id == id))
            .unwrap_or_else(|| panic!("no notice for {title}: {messages:?}"));
        assert!(message.body.starts_with(&body), "{}", message.body);
        assert!(!message.body.contains("/bin/sleep"));
        assert_eq!(message.status, Some(AgentMessageStatus::Stopped));
        let job = message.job.as_ref().unwrap();
        assert_eq!((job.title.as_str(), &job.machine), (title, &machine));
    }

    release(&flow, HELD_TURNS[0]);
}
