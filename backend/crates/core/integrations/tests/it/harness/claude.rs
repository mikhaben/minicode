use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use minicode_harness::api::{
    AccountBinding, Admission, AttachmentKind, CatalogContext, Continuity, ControlOutcome,
    FreshReason, Harness, HarnessDescriptor, HarnessError, HarnessEvent, HarnessSession,
    HarnessSignal, InteractionReply, NativeAction, NativeAdmission, NativeAgentOperation,
    NativeRefusal, OpenRequest, OpenedSession, PermissionDecision, QuestionDecision, RestoreState,
    ResumeRef, SIGNAL_CHANNEL_CAPACITY, SessionControl, SteerInput, TextRunRequest, TextRunSignal,
    TextRunner, TurnAttachment, TurnConfig, TurnInput, TurnOutcome, UserQuestionReply,
};
use minicode_kernel::EnvMap;
use minicode_kernel::ProcessIdentity;
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, FallbackReason, NativeControlProfile, NativeExecutionState,
    PreviewKind, RequestId, RuntimeMode, TaskItem, TaskStatus, TasksBlock, TurnMetrics,
    UserQuestion, UserQuestionOption, Wake, WakeReason,
};
use minicode_testkit::contract::{
    self, Case, CaseFixture, ConfigFixture, ContractFixtures, ContractReport, Fixture, Invariant,
    TextRunFixture,
};
use minicode_testkit::scenario::{self, FakeLogRecord, LOG_ENV, LOGGED_ENV_ENV, SCENARIO_ENV};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    HeldEnd, Seen, agent_grant, all_gone, assert_checked, assert_skips_only,
    cli_and_grandchild_gone, end_at_partial, foreign_environment, position, position_of, settled,
    skips, started, watched,
};
use crate::support::fake::stdin;
use crate::support::sandbox::Sandbox;
use crate::support::{fake_exe, guard, scenarios_dir};

mod background;
mod catalog;
mod compaction;
mod contract_cases;
mod live;
mod objectives;
mod questions;
mod replacement;
mod settings;
mod steering;
mod support;
mod tasks;
mod text_runs;
mod turns;
mod updates;

use super::recorder::{Call, Recorded, Recorder, Relay, relay};
use crate::support::requests::{open_request, text_request};
use support::*;

const SESSION_ID: &str = "11111111-1111-4111-8111-111111111111";
const RESUME_ID: &str = "22222222-2222-4222-8222-222222222222";
const MODEL: &str = "claude-sonnet-5";
const ISOLATED_VARS: [(&str, &str); 3] = [
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
    ("CLAUDE_CODE_AUTO_CONNECT_IDE", "0"),
    ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1"),
];
const STATE_EVENTS: (&str, &str) = ("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1");

const TIMEOUT: Duration = Duration::from_secs(10);

fn fake_harness() -> PathBuf {
    fake_exe()
}

fn scenario_dir() -> PathBuf {
    scenarios_dir().join("claude")
}

fn scenario_path(name: &str) -> PathBuf {
    scenario_dir().join(format!("{name}.jsonl"))
}

fn model_config() -> TurnConfig {
    super::model_config(MODEL)
}

fn full_access() -> TurnConfig {
    TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..model_config()
    }
}

#[derive(Clone, Copy)]
enum Start {
    Fresh,
    Resume,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Turn,
    Steer,
    Compact,
    Question,
    Park,
}

impl Slot {
    fn case(self, fixture: Fixture) -> CaseFixture {
        match self {
            Self::Turn => CaseFixture::Turn(fixture),
            Self::Steer => CaseFixture::Steer(fixture),
            Self::Compact => CaseFixture::Compact(fixture),
            Self::Question => CaseFixture::Question(fixture),
            Self::Park => CaseFixture::Park(fixture),
        }
    }

    fn log(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Steer => "steer",
            Self::Compact => "compact",
            Self::Question => "question",
            Self::Park => "park",
        }
    }

    fn default(self) -> &'static str {
        match self {
            Self::Turn | Self::Park => "01-plain-turn-objectives-hook",
            Self::Steer => "10-steer",
            Self::Compact => "11-compact",
            Self::Question => "15-question-full-access",
        }
    }

    fn config(self) -> TurnConfig {
        match self {
            Self::Question => full_access(),
            _ => model_config(),
        }
    }
}

pub(super) struct Lab {
    sandbox: Sandbox,
}

impl Lab {
    pub(super) fn new() -> Self {
        Self {
            sandbox: Sandbox::new(),
        }
    }

    fn root(&self) -> &Path {
        self.sandbox.root()
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.root().join(name)
    }

    fn fixture(&self, name: &str, scenario: &Path, binary: &Path, start: Start) -> Fixture {
        let resolved;
        let scenario =
            if scenario.file_name() == Some(OsStr::new("01-plain-turn-objectives-hook.jsonl")) {
                let file = self
                    .path("state")
                    .join("objectives")
                    .join(format!("session-{name}.md"));
                let quoted = format!("{}", file.display()).replace('\'', "'\"'\"'");
                let encoded = serde_json::to_string(&quoted).unwrap();
                let encoded = &encoded[1..encoded.len() - 1];
                resolved = self.scenario(
                    &format!("{name}-objectives-hook"),
                    &[std::fs::read_to_string(scenario)
                        .unwrap()
                        .replace("$objectivesFile", encoded)],
                );
                resolved.as_path()
            } else {
                scenario
            };
        let log = self.path(&format!("{name}.log"));
        let (resume, new_session_id) = match start {
            Start::Fresh => (None, Some(SESSION_ID.into())),
            Start::Resume => (Some(ResumeRef(RESUME_ID.into())), None),
        };
        Fixture {
            request: OpenRequest {
                resume,
                new_session_id,
                user_hooks: true,
                ..open_request(
                    &format!("session-{name}"),
                    self.root().to_owned(),
                    binary.to_owned(),
                    self.env(scenario, &log),
                    model_config(),
                    self.path("state"),
                )
            },
            fake_log: Some(log),
        }
    }

    fn slot_fixture(&self, slot: Slot, scenario: &Path, binary: &Path, start: Start) -> Fixture {
        let mut fixture = self.fixture(slot.log(), scenario, binary, start);
        fixture.request.config = slot.config();
        fixture
    }

    fn text_run(&self, scenario: &Path) -> TextRunFixture {
        let log = self.path("text.log");
        TextRunFixture {
            request: text_request(
                self.root().to_owned(),
                fake_harness(),
                self.env(scenario, &log),
                "contract text run",
                None,
                TIMEOUT,
                self.path("state"),
            ),
            fake_log: Some(log),
        }
    }

    fn env(&self, scenario: &Path, log: &Path) -> EnvMap {
        let mut env = self.sandbox.env();
        env.0.insert(SCENARIO_ENV.into(), scenario.into());
        env.0.insert(LOG_ENV.into(), log.into());
        let logged: Vec<&str> = ISOLATED_VARS
            .iter()
            .chain([&STATE_EVENTS])
            .map(|(name, _)| *name)
            .collect();
        env.0.insert(LOGGED_ENV_ENV.into(), logged.join(",").into());
        env
    }

    fn scenario(&self, name: &str, lines: &[String]) -> PathBuf {
        let path = self.path(&format!("{name}.jsonl"));
        std::fs::write(&path, lines.join("\n")).expect("write scenario");
        path
    }

    fn scenarios(&self, name: &str, starts: &[Vec<String>]) -> PathBuf {
        let dir = self.path(name);
        std::fs::create_dir(&dir).expect("create the scenario folder");
        for (index, lines) in starts.iter().enumerate() {
            std::fs::write(dir.join(format!("{}.jsonl", index + 1)), lines.join("\n"))
                .expect("write scenario");
        }
        dir
    }

    fn log_env(request: &mut OpenRequest, names: &[&str]) {
        let logged = request
            .env
            .0
            .get(OsStr::new(LOGGED_ENV_ENV))
            .map(|logged| logged.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut all: Vec<&str> = logged.split(',').filter(|name| !name.is_empty()).collect();
        all.extend(names);
        request
            .env
            .0
            .insert(LOGGED_ENV_ENV.into(), all.join(",").into());
    }

    fn flood(&self) -> Fixture {
        let mut lines = vec![
            r#"{"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}"#
                .to_owned(),
            r#"{"emit": {"type": "control_response", "response": {"subtype": "success", "request_id": "mc_1", "response": {}}}}"#.to_owned(),
            r#"{"expect_stdin": {"type": "user"}}"#.to_owned(),
            r#"{"ignore_sigterm": {}}"#.to_owned(),
            r#"{"spawn_grandchild": {"setsid": true}}"#.to_owned(),
            format!(
                r#"{{"emit": {{"type": "system", "subtype": "session_state_changed", "state": "running", "session_id": "{SESSION_ID}"}}}}"#
            ),
        ];
        for n in 0..SIGNAL_CHANNEL_CAPACITY + 100 {
            lines.push(format!(
                r#"{{"emit": {{"type": "stream_event", "session_id": "{SESSION_ID}", "event": {{"type": "content_block_delta", "index": 0, "delta": {{"type": "text_delta", "text": "token {n} "}}}}}}}}"#
            ));
        }
        let path = self.scenario("flood", &lines);
        self.fixture("flood", &path, &fake_harness(), Start::Fresh)
    }
}

struct Setup {
    watch: PathBuf,
    slot: Slot,
    start: Start,
    config: TurnConfig,
    action: Action,
    binary: Option<fn(&Lab) -> PathBuf>,
    whole_suite: bool,
}

impl Setup {
    fn turn(watch: &str, action: Action) -> Self {
        Self::at(scenario_path(watch), action)
    }

    fn at(watch: PathBuf, action: Action) -> Self {
        Self {
            watch,
            slot: Slot::Turn,
            start: Start::Fresh,
            config: model_config(),
            action,
            binary: None,
            whole_suite: false,
        }
    }

    fn slot(watch: &str, slot: Slot) -> Self {
        Self {
            slot,
            config: slot.config(),
            ..Self::turn(watch, Action::Watch)
        }
    }

    fn config(mut self, config: TurnConfig) -> Self {
        self.config = config;
        self
    }

    fn start(mut self, start: Start) -> Self {
        self.start = start;
        self
    }

    fn whole_suite(mut self) -> Self {
        self.whole_suite = true;
        self
    }
}

#[derive(Clone)]
enum Action {
    Watch,
    Approve(PermissionDecision),
    InterruptOnFirstText,
    Reply(Vec<UserQuestionReply>),
    ReplyOnStatus {
        status: String,
        request: String,
        reply: UserQuestionReply,
    },
    ApproveWithdrawn,
}

struct Driven {
    inner: Box<dyn Harness>,
    log: PathBuf,
    action: Action,
    recorded: Recorder,
}

impl Driven {
    fn new(log: &Path, action: Action) -> Self {
        Self {
            inner: minicode_integrations::claude::harness(),
            log: log.to_owned(),
            action,
            recorded: Recorder::default(),
        }
    }
}

#[async_trait]
impl Harness for Driven {
    fn descriptor(&self) -> &HarnessDescriptor {
        self.inner.descriptor()
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let watched = req.env.0.get(OsStr::new(LOG_ENV)) == Some(&self.log.as_os_str().to_owned());
        let opened = self.inner.open(req).await?;
        if !watched {
            return Ok(opened);
        }
        let session = Arc::downgrade(&opened.session);
        let (action, recorded) = (self.action.clone(), self.recorded.clone());
        Ok(self.recorded.opened(opened, move |inner, outer| {
            forward(inner, outer, session, action, recorded)
        }))
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        Some(self)
    }
}

#[async_trait]
impl TextRunner for Driven {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let runner = self.inner.text_runner().expect("Claude runs text");
        self.recorded.text_run(runner, req, signals).await
    }
}

async fn forward(
    inner: mpsc::Receiver<HarnessSignal>,
    outer: mpsc::Sender<HarnessSignal>,
    session: Weak<dyn HarnessSession>,
    action: Action,
    recorded: Recorder,
) {
    let mut interrupted = false;
    let mut replies = match &action {
        Action::Reply(replies) => replies.clone().into_iter(),
        _ => Vec::new().into_iter(),
    };
    let mode = Relay {
        hold_settled: matches!(action, Action::InterruptOnFirstText),
        interrupt_in_line: false,
    };
    relay(
        inner,
        outer,
        session,
        recorded,
        mode,
        move |signal| match (&action, signal) {
            (
                Action::Approve(decision),
                HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. }),
            ) => Some(Call::Respond(
                request_id.clone(),
                InteractionReply::Approval(decision.clone()),
            )),
            (
                Action::ApproveWithdrawn,
                HarnessSignal::Event(HarnessEvent::ApprovalResolved {
                    request_id,
                    decision: ApprovalDecision::Cancelled,
                }),
            ) => Some(Call::RespondThenSteer(
                request_id.clone(),
                InteractionReply::Approval(PermissionDecision::Allow),
            )),
            (
                Action::Reply(_),
                HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. }),
            ) => replies
                .next()
                .map(|reply| Call::Respond(request_id.clone(), InteractionReply::Answer(reply))),
            (
                Action::ReplyOnStatus {
                    status,
                    request,
                    reply,
                },
                HarnessSignal::Event(HarnessEvent::Status { text }),
            ) if text == status => Some(Call::Respond(
                RequestId(request.clone()),
                InteractionReply::Answer(reply.clone()),
            )),
            (
                Action::InterruptOnFirstText,
                HarnessSignal::Event(HarnessEvent::MessageDelta { .. }),
            ) if !interrupted => {
                interrupted = true;
                Some(Call::Interrupt)
            }
            _ => None,
        },
    )
    .await;
}

struct Run {
    recorded: Recorded,
    log: Vec<FakeLogRecord>,
    text_log: Vec<FakeLogRecord>,
    home: PathBuf,
}

async fn run(setup: Setup) -> Run {
    let lab = Lab::new();
    run_in(&lab, setup).await
}

async fn run_in(lab: &Lab, setup: Setup) -> Run {
    let fake = fake_harness();
    let harness = Driven::new(
        &lab.path(&format!("{}.log", setup.slot.log())),
        setup.action.clone(),
    );
    let binary = setup
        .binary
        .map_or_else(|| fake.clone(), |write| write(lab));
    let slot_fixture = |slot: Slot| {
        if slot == setup.slot {
            let mut fixture = lab.fixture(slot.log(), &setup.watch, &binary, setup.start);
            fixture.request.config = setup.config.clone();
            return fixture;
        }
        lab.slot_fixture(slot, &scenario_path(slot.default()), &fake, Start::Fresh)
    };
    if !setup.whole_suite {
        let case = setup.slot.case(slot_fixture(setup.slot));
        contract::run_cases(&harness, vec![case], TIMEOUT)
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", setup.watch.display()));
        let recorded = harness.recorded.take();
        return Run {
            recorded,
            log: scenario::read_log(&lab.path(&format!("{}.log", setup.slot.log())))
                .expect("watched log"),
            text_log: Vec::new(),
            home: lab.sandbox.home().to_owned(),
        };
    }
    let fixtures = ContractFixtures {
        turn: slot_fixture(Slot::Turn),
        crash: lab.fixture("crash", &scenario_path("06-crash"), &fake, Start::Fresh),
        flood: lab.flood(),
        unacknowledged: None,
        steer: Some(slot_fixture(Slot::Steer)),
        compact: Some(slot_fixture(Slot::Compact)),
        question: Some(slot_fixture(Slot::Question)),
        rewind: None,
        text_run: Some(lab.text_run(&scenario_path("27-isolated-text"))),
        park: Some(slot_fixture(Slot::Park)),
        resume: None,
        lost_resume: None,
        config: None,
        environment: None,
        timeout: TIMEOUT,
    };
    let report = contract::run(&harness, fixtures)
        .await
        .unwrap_or_else(|error| panic!("{}: {error}", setup.watch.display()));
    assert_full_report(&report);
    let recorded = harness.recorded.take();
    Run {
        recorded,
        log: scenario::read_log(&lab.path(&format!("{}.log", setup.slot.log())))
            .expect("watched log"),
        text_log: scenario::read_log(&lab.path("text.log")).expect("text run log"),
        home: lab.sandbox.home().to_owned(),
    }
}

fn assert_full_report(report: &ContractReport) {
    assert_checked(
        report,
        &[
            Invariant::BoundFirst,
            Invariant::NoSettleOnOpen,
            Invariant::TurnSettlesOnce,
            Invariant::ExitedLast,
            Invariant::DeathFailsTurn,
            Invariant::TerminateWhileFull,
            Invariant::CloseLeavesNoDescendant,
            Invariant::SteerAddsNoTurn,
            Invariant::RequestsSettle,
            Invariant::SubagentParentKnown,
            Invariant::CompactIsOneTurn,
            Invariant::TurnStartedOncePerTurn,
            Invariant::DeadlineOnlyForOpenQuestion,
            Invariant::TextRunEnds,
            Invariant::ParkLeavesNoDescendant,
            Invariant::AccessEnforced,
        ],
    );
    assert_skips_only(
        report,
        &[
            Case::Unacknowledged,
            Case::Rewind,
            Case::Resume,
            Case::LostResume,
            Case::Config,
            Case::Environment,
        ],
    );
}

fn event(event: HarnessEvent) -> HarnessSignal {
    HarnessSignal::Event(event)
}

fn delta(text: &str) -> HarnessSignal {
    event(HarnessEvent::MessageDelta { text: text.into() })
}

struct Direct {
    session: Arc<dyn HarnessSession>,
    seen: tokio::sync::watch::Receiver<Seen>,
}

impl Direct {
    async fn open(request: OpenRequest) -> Self {
        let opened = tokio::time::timeout(
            TIMEOUT,
            minicode_integrations::claude::harness().open(request),
        )
        .await
        .expect("open in time")
        .expect("open");
        Self {
            session: opened.session,
            seen: watched(opened.signals),
        }
    }

    async fn until(&mut self, done: impl Fn(&[HarnessSignal]) -> bool) -> Vec<HarnessSignal> {
        let seen = tokio::time::timeout(TIMEOUT, self.seen.wait_for(|seen| done(&seen.signals)))
            .await
            .expect("the signals in time")
            .expect("the signal stream");
        seen.signals.clone()
    }

    async fn until_exited(&mut self) {
        let signals = self
            .until(|signals| {
                signals
                    .iter()
                    .any(|s| matches!(s, HarnessSignal::Exited { .. }))
            })
            .await;
        assert_eq!(
            signals.last(),
            Some(&HarnessSignal::Exited {
                code: Some(0),
                signal: None
            }),
            "{signals:#?}"
        );
    }

    async fn close(self) {
        tokio::time::timeout(TIMEOUT, self.session.close())
            .await
            .expect("close in time");
    }
}

fn prompt(text: &str) -> TurnInput {
    super::prompt(text, model_config())
}

pub(super) fn every_case(lab: &Lab) -> ContractFixtures {
    let fake = fake_harness();
    let slot_fixture =
        |slot: Slot| lab.slot_fixture(slot, &scenario_path(slot.default()), &fake, Start::Fresh);
    let mut resume = lab.fixture("resume", &scenario_path("05-resume"), &fake, Start::Resume);
    resume.request.restore = Some(restored_tasks(RESUME_ID));
    let lost = lab.fixture(
        "lost",
        &scenario_path("29-resume-lost-notice"),
        &missing_transcript_cli(lab),
        Start::Resume,
    );
    let per_start = scenario_dir().join("35-turns");
    let plain = std::fs::read_to_string(per_start.join("default.jsonl")).unwrap();
    let plain: Vec<String> = plain.lines().map(String::from).collect();
    let mut live = plain[..8].to_vec();
    for (id, request, turn) in [
        (
            "mc_2",
            json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"high","ultracode":false,"fastMode":false}}),
            2,
        ),
        (
            "mc_3",
            json!({"subtype":"set_permission_mode","mode":"acceptEdits"}),
            3,
        ),
    ] {
        live.extend(live_control(id, request, true));
        live.extend(plain[2 + (turn - 1) * 6..2 + turn * 6].iter().cloned());
    }
    let config_dir = lab.scenarios("live-config-turns", &[plain.clone(), live, plain]);
    let config = lab.fixture("config", &config_dir, &fake, Start::Fresh);
    let base = model_config();
    let opus = TurnConfig {
        model: Some("claude-opus-5-5".into()),
        ..base.clone()
    };
    let effort = TurnConfig {
        model_settings: [("effort".to_owned(), "high".to_owned())].into(),
        ..opus.clone()
    };
    let edits = TurnConfig {
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        ..effort.clone()
    };
    let turns = vec![
        (opus, None),
        (effort, None),
        (edits.clone(), None),
        (edits, Some("Operator context".to_owned())),
    ];
    let mut environment = lab.fixture("environment", &per_start, &fake, Start::Fresh);
    foreign_environment(
        &mut environment,
        &[
            ("ANTHROPIC_API_KEY", "sk-ant-foreign"),
            ("CLAUDE_CONFIG_DIR", "/elsewhere/.claude"),
        ],
        agent_grant(|name| lab.path(name)),
    );
    environment.request.account = Some(work_place(lab));
    ContractFixtures {
        turn: slot_fixture(Slot::Turn),
        crash: lab.fixture("crash", &scenario_path("06-crash"), &fake, Start::Fresh),
        flood: lab.flood(),
        unacknowledged: None,
        steer: Some(slot_fixture(Slot::Steer)),
        compact: Some(slot_fixture(Slot::Compact)),
        question: Some(slot_fixture(Slot::Question)),
        rewind: None,
        text_run: Some(lab.text_run(&scenario_path("27-isolated-text"))),
        park: Some(slot_fixture(Slot::Park)),
        resume: Some(resume),
        lost_resume: Some(lost),
        config: Some(ConfigFixture {
            fixture: config,
            turns,
        }),
        environment: Some(environment),
        timeout: TIMEOUT,
    }
}

#[test]
fn every_scenario_has_a_test() {
    let source = [
        include_str!("claude.rs"),
        include_str!("claude/background.rs"),
        include_str!("claude/catalog.rs"),
        include_str!("claude/compaction.rs"),
        include_str!("claude/contract_cases.rs"),
        include_str!("claude/live.rs"),
        include_str!("claude/objectives.rs"),
        include_str!("claude/questions.rs"),
        include_str!("claude/settings.rs"),
        include_str!("claude/steering.rs"),
        include_str!("claude/support.rs"),
        include_str!("claude/tasks.rs"),
        include_str!("claude/text_runs.rs"),
        include_str!("claude/turns.rs"),
        include_str!("claude/updates.rs"),
    ]
    .concat();
    let fallback = std::fs::read_to_string(
        crate::support::backend_root().join("server/tests/it/harness/antigravity_fallback.rs"),
    )
    .expect("antigravity_fallback.rs");
    for entry in std::fs::read_dir(scenario_dir()).expect("scenarios") {
        let name = entry.expect("entry").file_name();
        let name = name.to_string_lossy();
        let stem = name.trim_end_matches(".jsonl");
        assert!(
            source.contains(&format!("\"{stem}\""))
                || fallback.contains(&format!("\"claude/{name}\""))
                || minicode_testkit::captures::covers("claude", stem),
            "no test plays {stem}"
        );
    }
}
