use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Stdio};

use minicode_client::{ClientOptions, Endpoint, Step};
use minicode_protocol::ClientKind;
use minicode_protocol::jobs::{
    JobFinishedParams, JobGetParams, JobOutcome, JobStartedParams, JobStatus, JobStopBy,
    JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic, JobsFinished, JobsGet,
    JobsStarted, JobsStop, JobsSubmit,
};
use minicode_protocol::sessions::{AgentMessage, AgentMessageStatus, Block, HostSession};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use super::two_daemon::{agent_cli_cmd, link_cli, start_held_session};
use super::{owner, submit};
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

async fn connect_agent(env: &BTreeMap<String, String>) -> TestClient {
    TestClient::connect(
        Endpoint::Socket(env["MINICODE_CLI_ENDPOINT"].clone().into()),
        ClientOptions {
            id: "stop-notice-agent".to_owned(),
            kind: ClientKind::Agent,
            name: "minicode-cli".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: Some(env["MINICODE_CLI_TOKEN"].clone()),
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap()
}

async fn submit_as_agent(agent: &TestClient, flow: &Flow, job_id: &str) -> bool {
    let cwd = flow.project_dir.display().to_string();
    agent
        .call::<JobsSubmit>(submit(job_id, &cwd, vec![]))
        .await
        .unwrap()
        .admitted
}

async fn start_as_agent(agent: &TestClient, job_id: &str) {
    agent
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: job_id.to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();
}

async fn finish_as_agent(agent: &TestClient, job_id: &str, outcome: JobOutcome) {
    agent
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: job_id.to_owned(),
            outcome,
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_stop_notice_says_whether_the_job_had_started_and_what_became_of_it() {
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
        "create-notice-wording",
        0,
    )
    .await;
    let agent = connect_agent(&env).await;

    assert!(submit_as_agent(&agent, &flow, "timed").await);
    start_as_agent(&agent, "timed").await;
    stop(&client, "timed").await;
    let stopped = JobOutcome::Stopped {
        by: JobStopBy::User,
    };
    finish_as_agent(&agent, "timed", stopped).await;

    assert!(submit_as_agent(&agent, &flow, "lost").await);
    start_as_agent(&agent, "lost").await;
    assert!(!submit_as_agent(&agent, &flow, "waiting").await);
    stop(&client, "waiting").await;
    stop(&client, "lost").await;
    let lost = JobOutcome::Lost {
        message: "no exit status".to_owned(),
    };
    finish_as_agent(&agent, "lost", lost).await;

    let timed = client
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: "timed".to_owned(),
        })
        .await
        .unwrap()
        .job;
    let seconds = (timed.ended_at.unwrap() - timed.started_at.unwrap()) / 1000;
    let machine = minicode_platform::host_name();
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the three stop notices", |value| {
            job_messages(value).len() >= 3
        })
        .await;
    let messages = job_messages(value);
    assert_eq!(messages.len(), 3, "{messages:?}");
    for (id, status, body) in [
        (
            "timed",
            AgentMessageStatus::Stopped,
            format!("The user stopped job `test timed` on {machine} after {seconds}s."),
        ),
        (
            "waiting",
            AgentMessageStatus::Stopped,
            format!("The user cancelled job `test waiting` on {machine} before it started."),
        ),
        (
            "lost",
            AgentMessageStatus::Failed,
            format!(
                "The user asked to stop job `test lost` on {machine}. Its result was lost: no exit status"
            ),
        ),
    ] {
        let message = messages
            .iter()
            .find(|message| message.job.as_ref().is_some_and(|job| job.job_id == id))
            .unwrap_or_else(|| panic!("no notice for {id}: {messages:?}"));
        assert_eq!(message.body, body);
        assert_eq!(message.status, Some(status));
    }

    release(&flow, HELD_TURNS[0]);
}
