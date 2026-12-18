use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use minicode_harness::api::{
    Admission, CatalogContext, Continuity, ControlOutcome, ExitReceipt, FreshReason, Harness,
    HarnessDescriptor, HarnessError, HarnessEvent, HarnessSession, HarnessSignal, InteractionReply,
    NativeCommand, OpenRequest, OpenedSession, ParkReceipt, PermissionDecision, QuestionDecision,
    ResumeRef, SessionControl, SteerInput, SteerOutcome, TextRunRequest, TextRunSignal, TextRunner,
    TurnConfig, TurnInput, TurnOutcome, UserQuestionReply,
};
use minicode_kernel::EnvMap;
use minicode_kernel::ProcessIdentity;
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, RequestId, RuntimeMode, TaskStatus, Wake, WakeReason,
};
use minicode_testkit::contract::{
    self, Case, ConfigFixture, ContractFixtures, Fixture, Invariant, TextRunFixture, process_alive,
};
use minicode_testkit::scenario::{self, FakeLogRecord, LOG_ENV, LOGGED_ENV_ENV, SCENARIO_ENV};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::{
    Seen, agent_grant, assert_checked, events, foreign_environment, settled as outcomes, skips,
    watched,
};
use crate::support::FAKE;
use crate::support::guard;
use crate::support::requests::{open_request, text_request};
use crate::support::sandbox::Sandbox;

mod contract_cases;
mod extensions;
mod models;
mod objectives;
mod processes;
mod relaunch;
mod replacement;
mod resume;
mod settling;
mod stops;
mod text_runs;
mod wakes;

const TIMEOUT: Duration = Duration::from_secs(25);

const MODEL: &str = "anthropic/claude-sonnet-5";

const MODE_ENV: &str = "MINICODE_PI_PERMISSION_MODE";

fn fake_harness() -> PathBuf {
    PathBuf::from(FAKE)
}

fn scenario_path(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios/pi");
    let file = dir.join(format!("{name}.jsonl"));
    if file.is_file() { file } else { dir.join(name) }
}

fn harness() -> Box<dyn Harness> {
    minicode_integrations::pi::harness()
}

fn config() -> TurnConfig {
    TurnConfig {
        model: Some(MODEL.into()),
        ..TurnConfig::default()
    }
}

fn full_access() -> TurnConfig {
    TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..config()
    }
}

fn input(text: &str, config: TurnConfig) -> TurnInput {
    TurnInput {
        run_id: format!("run-{text}"),
        text: text.into(),
        attachments: Vec::new(),
        config,
        instructions: None,
        objectives: None,
    }
}

struct Lab {
    sandbox: Sandbox,
}

impl Lab {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let lab = Self {
            sandbox: Sandbox::new(),
        };
        std::fs::create_dir(lab.state_dir()).expect("state folder");
        std::fs::set_permissions(lab.state_dir(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        lab
    }

    fn root(&self) -> &Path {
        self.sandbox.root()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root().join(name)
    }

    fn state_dir(&self) -> PathBuf {
        self.path("state")
    }

    fn log(&self, name: &str) -> PathBuf {
        self.path(&format!("{name}.log"))
    }

    fn env(&self, scenario: &Path, log: &Path) -> EnvMap {
        let mut env = self.sandbox.env();
        env.0.insert(SCENARIO_ENV.into(), scenario.into());
        env.0.insert(LOG_ENV.into(), log.into());
        env.0.insert(LOGGED_ENV_ENV.into(), MODE_ENV.into());
        env
    }

    fn request(&self, name: &str, scenario: &Path, config: TurnConfig) -> OpenRequest {
        open_request(
            &format!("session-{name}"),
            self.root().to_owned(),
            fake_harness(),
            self.env(scenario, &self.log(name)),
            config,
            self.state_dir(),
        )
    }

    fn fixture(&self, name: &str, scenario: &Path, config: TurnConfig) -> Fixture {
        Fixture {
            request: self.request(name, scenario, config),
            fake_log: Some(self.log(name)),
        }
    }

    fn text_request(&self, name: &str, scenario: &Path) -> TextRunRequest {
        text_request(
            self.root().to_owned(),
            fake_harness(),
            self.env(scenario, &self.log(name)),
            "question",
            Some("anthropic/claude-haiku-4-5"),
            TIMEOUT,
            self.state_dir(),
        )
    }

    fn scenario(&self, name: &str, lines: &[String]) -> PathBuf {
        let path = self.path(&format!("{name}.jsonl"));
        std::fs::write(&path, lines.join("\n")).expect("write scenario");
        path
    }

    fn scenarios(&self, name: &str, starts: &[Vec<String>]) -> PathBuf {
        let dir = self.path(name);
        std::fs::create_dir(&dir).expect("scenario folder");
        for (index, lines) in starts.iter().enumerate() {
            std::fs::write(dir.join(format!("{}.jsonl", index + 1)), lines.join("\n"))
                .expect("write scenario");
        }
        dir
    }

    fn records(&self, name: &str) -> Vec<FakeLogRecord> {
        scenario::read_log(&self.log(name)).expect("read the fake log")
    }

    fn starts(&self, name: &str) -> Vec<(Vec<String>, BTreeMap<String, String>)> {
        self.records(name)
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Started { args, env, .. } => Some((args, env)),
                _ => None,
            })
            .collect()
    }

    fn stdin(&self, name: &str) -> Vec<Value> {
        self.records(name)
            .into_iter()
            .filter_map(|record| match record {
                FakeLogRecord::Stdin { stdin, .. } => serde_json::from_str(&stdin).ok(),
                _ => None,
            })
            .collect()
    }
}

fn state_lines(session: &str, model: &str, thinking: &str) -> [String; 2] {
    let (provider, id) = model.split_once('/').expect("provider/model");
    [
        r#"{"expect_stdin": {"type": "get_state"}}"#.to_owned(),
        json!({"respond": {"type": "response", "id": "$id", "command": "get_state",
            "success": true, "data": {"sessionId": session,
            "model": {"provider": provider, "id": id, "contextWindow": 200000},
            "thinkingLevel": thinking, "isStreaming": false, "isCompacting": false,
            "pendingMessageCount": 0}}})
        .to_string(),
    ]
}

fn turn_lines(text: &str) -> Vec<String> {
    vec![
        json!({"expect_stdin": {"type": "prompt", "message": text}}).to_string(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "prompt", "success": true, "data": {"disposition": "started"}}}"#.to_owned(),
        json!({"emit": {"type": "message_end", "message": {"role": "assistant",
            "content": [{"type": "text", "text": format!("answer to {text}")}]}}})
        .to_string(),
        r#"{"emit": {"type": "agent_end", "willRetry": false}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "get_state"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "get_state", "success": true, "data": {"isStreaming": false, "isCompacting": false, "pendingMessageCount": 0}}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "get_session_stats"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "get_session_stats", "success": true, "data": {}}}"#.to_owned(),
    ]
}

fn expect_args(args: &[&str]) -> String {
    json!({ "expect_args_contain": args }).to_string()
}

struct Run {
    session: Arc<dyn HarnessSession>,
    seen: watch::Receiver<Seen>,
    process: ProcessIdentity,
    continuity: Continuity,
}

impl Run {
    async fn open(harness: &dyn Harness, request: OpenRequest) -> Run {
        let opened = tokio::time::timeout(TIMEOUT, harness.open(request))
            .await
            .expect("open returned")
            .unwrap_or_else(|error| panic!("open failed: {error}"));
        Run {
            session: opened.session,
            seen: watched(opened.signals),
            process: opened.process.expect("a process"),
            continuity: opened.continuity,
        }
    }

    fn signals(&self) -> Vec<HarnessSignal> {
        self.seen.borrow().signals.clone()
    }

    async fn until(
        &mut self,
        what: &str,
        done: impl Fn(&[HarnessSignal]) -> bool,
    ) -> Vec<HarnessSignal> {
        let wait = self.seen.wait_for(|seen| seen.ended || done(&seen.signals));
        let reached = matches!(tokio::time::timeout(TIMEOUT, wait).await, Ok(Ok(_)));
        let signals = self.signals();
        assert!(reached && done(&signals), "never {what}: {signals:?}");
        signals
    }

    async fn settled(&mut self, count: usize) -> Vec<HarnessSignal> {
        self.until(&format!("{count} turn(s) settled"), |signals| {
            outcomes(signals).len() >= count
        })
        .await
    }

    async fn submit(&self, input: TurnInput) -> Admission {
        tokio::time::timeout(TIMEOUT, self.session.submit(input))
            .await
            .expect("submit returned")
    }

    async fn close(mut self) -> Vec<HarnessSignal> {
        tokio::time::timeout(TIMEOUT, self.session.close())
            .await
            .expect("close returned");
        drop(self.session);
        let wait = self.seen.wait_for(|seen| seen.ended);
        let ended = matches!(tokio::time::timeout(TIMEOUT, wait).await, Ok(Ok(_)));
        assert!(ended, "the stream never ended");
        self.seen.borrow().signals.clone()
    }
}

fn text(signals: &[HarnessSignal]) -> String {
    events(signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn statuses(signals: &[HarnessSignal]) -> Vec<&str> {
    events(signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::Status { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn completed() -> TurnOutcome {
    TurnOutcome::Completed
}

async fn open(lab: &Lab, name: &str, scenario: &Path, config: TurnConfig) -> Run {
    Run::open(harness().as_ref(), lab.request(name, scenario, config)).await
}
