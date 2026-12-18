use std::fs::File;
use std::process::Stdio;
use std::time::{Duration, Instant};

use minicode_client::{CallError, Step};
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::Clock;
use minicode_kernel::CommandId;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::backend::{
    BackendReleaseUpdate, BackendReserveUpdate, BackendStatus, BackendStatusTopic, NoParams,
    ReserveUpdateParams,
};
use minicode_protocol::blobs::{BlobReadParams, BlobsRead, BlobsUpload};
use minicode_protocol::sessions::{
    ActorKind, Block, HostSession, LinkedWorkItem, NoticeKind, SessionDeleteParams,
    SessionDeleteResult, SessionStatus, SessionSync, SessionTopic, SessionTopicParams,
    SessionUpdateParams, SessionView, SessionsDelete, SessionsDraft, SessionsSend, SessionsUpdate,
    TurnState, WorkItemKind,
};
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::blobs::{BlobId, BlobLimit, BlobStore, NewBlob};
use minicode_sessions::api::SessionEvent;
use minicode_sessions::media::SessionMedia;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::read::session as read_session;
use minicode_sessions::read::summary as read_summary;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Host, fields, saved_at, user};
use super::{ask_approval, awaits_approval, completed, notices, said, turn_state};
use crate::client::SchemaCheck;
use crate::flow::{
    Flow, Follower, command, create, idle as flow_idle, send as flow_send, summary, texts,
};
use crate::support::daemon::wait_exit;
use crate::support::fake::{Fake, stdin};
use crate::support::pause::{pause_file, wait_for};
use crate::support::sandbox::Sandbox;
use crate::support::test_module::WAIT;

mod deletion;
mod failures;
mod status;
mod turn_endings;
mod updates;

const PROBE: &str = "MINICODE_LIFECYCLE_PROBE";

const PROBE_WAIT: Duration = Duration::from_secs(60);

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn emit(event: HarnessEvent) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(event))
}

fn parked(calls: &[Call]) -> bool {
    calls.iter().any(|call| matches!(call, Call::Park { .. }))
}

fn idle(value: &HostSession) -> bool {
    value.status == SessionStatus::Idle
}

fn in_probe() -> bool {
    std::env::var_os(PROBE).is_some()
}

fn run_probe(module: &str, test: &str, armed: &str, points: &str) {
    let sandbox = Sandbox::new();
    let (_, module) = module.split_once("::").unwrap();
    let out = sandbox.root().join("probe.out");
    let err = sandbox.root().join("probe.err");
    let mut child = sandbox
        .command(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::{test}"),
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(PROBE, "1")
        .env(armed, points)
        .stdout(Stdio::from(File::create(&out).unwrap()))
        .stderr(Stdio::from(File::create(&err).unwrap()))
        .spawn()
        .unwrap();
    let status = wait_exit(&mut child, PROBE_WAIT);
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let stdout = std::fs::read_to_string(&out).unwrap_or_default();
    let stderr = std::fs::read_to_string(&err).unwrap_or_default();
    assert!(
        status.is_some_and(|status| status.success()) && stdout.contains("1 passed"),
        "{test} did not pass in its probe process within {PROBE_WAIT:?}\n{stdout}\n{stderr}"
    );
}

fn update(host: &Host, session: &str, patch: serde_json::Value) -> SessionUpdateParams {
    let mut params = json!({ "projectId": host.fixture.project.id, "sessionId": session });
    params
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    serde_json::from_value(params).unwrap()
}

fn refused<T: std::fmt::Debug>(result: Result<T, CallError>) -> BackendError {
    match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected the server's refusal, got {other:?}"),
    }
}

async fn count(fixture: &Fixture, sql: &str) -> u64 {
    fixture.rows(sql).await[0][0]
        .as_deref()
        .unwrap()
        .parse()
        .unwrap()
}
