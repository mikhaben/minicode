use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use minicode_harness::api::QuestionDecision;
use minicode_harness::api::stream_text::join_stream_text;
use minicode_harness::api::{
    Admission, CatalogContext, Continuity, ControlOutcome, ExitReceipt, FreshReason, Harness,
    HarnessDescriptor, HarnessError, HarnessEvent, HarnessSession, HarnessSignal, InputWrite,
    InteractionReply, OpenRequest, OpenedSession, PermissionDecision, ResumeRef,
    SIGNAL_CHANNEL_CAPACITY, SessionControl, SteerInput, SteerOutcome, TextRunRequest,
    TextRunSignal, TextRunner, TurnConfig, TurnInput, TurnOutcome, UserQuestionReply,
};
use minicode_kernel::EnvMap;
use minicode_protocol::sessions::ApprovalDecision;
use minicode_protocol::sessions::{AgentStepKind, RequestId, RuntimeMode, Wake, WakeReason};
use minicode_testkit::contract::{
    self, Case, CaseFixture, ConfigFixture, ContractError, ContractFixtures, Fixture, Invariant,
    TextRunFixture,
};
use minicode_testkit::scenario::{
    self, FakeLogRecord, HttpRecord, LOG_ENV, LOGGED_ENV_ENV, SCENARIO_ENV, VERSION_ENV,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::{
    agent_grant, assert_checked, assert_full_report, events, foreign_environment, settled, skips,
};
use crate::support::FAKE;
use crate::support::sandbox::Sandbox;

mod background;
mod contract_cases;
mod gaps;
mod objectives;
mod recovery;
mod requests;
mod safe_input;
mod server;
mod settings;
mod steer_resync;
mod streams;
mod support;
mod text_runs;
mod turns;

use super::recorder::{Call, Recorded, Recorder, Relay, relay};
use crate::support::guard;
use crate::support::requests::{open_request, text_request};
use support::*;

const MODEL: &str = "openai/gpt-5";
const PASSWORDS: [&str; 2] = ["OPENCODE_SERVER_PASSWORD", "OPENCODE_PASSWORD"];
const TIMEOUT: Duration = Duration::from_secs(10);
const REWIND_PAUSE: &str = "opencode.rewind";
const CRASH_PAUSE: &str = "opencode.crash";

const TEXT_RUN: (&str, &str) = ("MINICODE_TEXT_RUN", "1");

const VERSION: &str = "opencode v2.0.22";
const CREATE_PATH: &str = "/api/session";
const ABORT_PATH: &str = "/api/session/ses_1/interrupt";

fn fake_harness() -> PathBuf {
    PathBuf::from(FAKE)
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes
            .get(at + 1..at + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                at += 1;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn model() -> TurnConfig {
    TurnConfig {
        model: Some(MODEL.into()),
        ..TurnConfig::default()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Start {
    Fresh,
    Resume(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Turn,
    Steer,
    Compact,
    Question,
    Rewind,
    Park,
}

impl Slot {
    fn case(self, fixture: Fixture) -> CaseFixture {
        match self {
            Slot::Turn => CaseFixture::Turn(fixture),
            Slot::Steer => CaseFixture::Steer(fixture),
            Slot::Compact => CaseFixture::Compact(fixture),
            Slot::Question => CaseFixture::Question(fixture),
            Slot::Rewind => CaseFixture::Rewind(fixture),
            Slot::Park => CaseFixture::Park(fixture),
        }
    }

    fn log(self) -> &'static str {
        match self {
            Slot::Turn => "turn",
            Slot::Steer => "steer",
            Slot::Compact => "compact",
            Slot::Question => "question",
            Slot::Rewind => "rewind",
            Slot::Park => "park",
        }
    }

    fn default(self) -> &'static str {
        match self {
            Slot::Turn | Slot::Park => "01-plain-turn",
            Slot::Steer => "04-steer",
            Slot::Compact => "05-compact",
            Slot::Question => "06-question",
            Slot::Rewind => "07-rewind",
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Slot::Turn => "contract turn",
            Slot::Steer => "contract steer",
            Slot::Compact => "contract compact",
            Slot::Question => "contract question",
            Slot::Rewind => "contract rewind",
            Slot::Park => "contract park",
        }
    }
}

struct Lab {
    sandbox: Sandbox,
}

impl Lab {
    fn new() -> Lab {
        let sandbox = Sandbox::new();
        for sub in ["work", "other", "state"] {
            std::fs::create_dir(sandbox.root().join(sub)).expect("lab folder");
        }
        Lab { sandbox }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.sandbox.root().join(name)
    }

    fn cwd(&self) -> PathBuf {
        self.path("work")
    }

    fn scenario(&self, name: &str) -> PathBuf {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/scenarios/opencode/v2")
            .join(format!("{name}.jsonl"));
        let text = std::fs::read_to_string(&source)
            .unwrap_or_else(|e| panic!("{}: {e}", source.display()));
        let json_text = |path: PathBuf| {
            let quoted = serde_json::to_string(&path.to_string_lossy()).expect("json");
            quoted[1..quoted.len() - 1].to_owned()
        };
        let cwd = self.cwd();
        let filled: Vec<String> = text
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| {
                line.replace("$CWD_ENC", &encode(&cwd.to_string_lossy()))
                    .replace("$CWD", &json_text(cwd.clone()))
                    .replace("$OTHER", &json_text(self.path("other")))
            })
            .collect();
        let path = self.path(&format!("v2-{name}.jsonl"));
        std::fs::write(&path, filled.join("\n")).expect("write scenario");
        path
    }

    fn prompting(&self, scenario: &Path, text: &str) -> PathBuf {
        let plain = std::fs::read_to_string(scenario).expect("scenario");
        let path = scenario.with_extension(format!("{}.jsonl", text.replace(' ', "-")));
        std::fs::write(&path, plain.replace("contract turn", text)).expect("write scenario");
        path
    }

    fn env(&self, scenario: &Path, log: &Path) -> EnvMap {
        let mut env = self.sandbox.env();
        env.0.insert(SCENARIO_ENV.into(), scenario.into());
        env.0.insert(LOG_ENV.into(), log.into());
        env.0.insert(VERSION_ENV.into(), VERSION.into());
        env.0
            .insert(LOGGED_ENV_ENV.into(), PASSWORDS.join(",").into());
        env
    }

    fn request(
        &self,
        label: &str,
        scenario: &Path,
        config: TurnConfig,
        start: Start,
    ) -> OpenRequest {
        let log = self.path(&format!("{label}.log"));
        OpenRequest {
            resume: match start {
                Start::Fresh => None,
                Start::Resume(id) => Some(ResumeRef(id.into())),
            },
            ..open_request(
                &format!("session-{label}"),
                self.cwd(),
                fake_harness(),
                self.env(scenario, &log),
                config,
                self.path("state"),
            )
        }
    }

    fn fixture(&self, label: &str, scenario: &Path, config: TurnConfig, start: Start) -> Fixture {
        Fixture {
            request: self.request(label, scenario, config, start),
            fake_log: Some(self.path(&format!("{label}.log"))),
        }
    }

    fn slot_fixture(
        &self,
        slot: Slot,
        scenario: &Path,
        config: TurnConfig,
        start: Start,
    ) -> Fixture {
        let mut fixture = self.fixture(slot.log(), scenario, config, start);
        if slot == Slot::Rewind {
            arm(&mut fixture, REWIND_PAUSE);
        }
        fixture
    }

    fn crash(&self) -> Fixture {
        let scenario = self.scenario("02-crash");
        let mut fixture = self.fixture("crash", &scenario, model(), Start::Fresh);
        arm(&mut fixture, CRASH_PAUSE);
        fixture
    }

    fn text_run(&self) -> TextRunFixture {
        let log = self.path("text.log");
        let scenario = self.scenario("08-isolated");
        let mut env = self.env(&scenario, &log);
        env.0.insert(TEXT_RUN.0.into(), TEXT_RUN.1.into());
        TextRunFixture {
            request: text_request(
                self.cwd(),
                fake_harness(),
                env,
                "contract isolated",
                Some(MODEL),
                TIMEOUT,
                self.path("state"),
            ),
            fake_log: Some(log),
        }
    }

    fn flood(&self) -> Fixture {
        let template = self.prompting(&self.scenario("01-plain-turn"), "contract flood");
        let text = std::fs::read_to_string(&template).expect("plain turn");
        let prompt = "/api/session/ses_1/prompt";
        let mut lines: Vec<String> = Vec::new();
        let mut through_prompt = false;
        for line in text.lines() {
            if through_prompt && line.contains("http_respond") {
                lines.push(line.to_owned());
                break;
            }
            through_prompt |= line.contains(prompt) && line.contains("expect_http");
            lines.push(line.to_owned());
        }
        lines.push(r#"{"ignore_sigterm": {}}"#.into());
        lines.push(r#"{"spawn_grandchild": {"setsid": true}}"#.into());
        for n in 0..SIGNAL_CHANNEL_CAPACITY + 100 {
            lines.push(format!(
                r#"{{"sse_emit": {{"type": "session.text.delta", "data": {{"sessionID": "ses_1", "assistantMessageID": "msg_1", "ordinal": 0, "delta": " {n}"}}}}}}"#
            ));
        }
        let path = self.path("v2-flood.jsonl");
        std::fs::write(&path, lines.join("\n")).expect("write flood scenario");
        self.fixture("flood", &path, model(), Start::Fresh)
    }
}

fn arm(fixture: &mut Fixture, point: &str) {
    fixture
        .request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), point.into());
}

#[derive(Clone)]
enum Action {
    Watch,
    Approve(PermissionDecision),
    Reply(UserQuestionReply),
    InterruptOnFirstText,
    InterruptOnApproval,
}

struct Driven {
    inner: Box<dyn Harness>,
    log: PathBuf,
    releases: Vec<(PathBuf, Release, PathBuf)>,
    action: Action,
    resend_unknown: bool,
    recorded: Recorder,
}

impl Driven {
    fn new(lab: &Lab, watched: &str, action: Action) -> Driven {
        let release = |point: &str| lab.path(&format!("pause/{point}.release"));
        Driven {
            inner: minicode_integrations::opencode::harness(),
            log: lab.path(&format!("{watched}.log")),
            releases: vec![
                (
                    lab.path("rewind.log"),
                    Release::AfterFailedRewind,
                    release(REWIND_PAUSE),
                ),
                (
                    lab.path("crash.log"),
                    Release::AfterAcceptedSubmit,
                    release(CRASH_PAUSE),
                ),
            ],
            action,
            resend_unknown: false,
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
        let log = req.env.0.get(OsStr::new(LOG_ENV)).cloned();
        let watched = log.as_deref() == Some(self.log.as_os_str());
        let release = self
            .releases
            .iter()
            .find(|(of, ..)| log.as_deref() == Some(of.as_os_str()));
        let retry = (watched && self.resend_unknown).then(|| req.clone());
        let mut opened = self.inner.open(req).await?;
        if let Some((_, on, file)) = release {
            opened.session = Arc::new(Releasing {
                inner: opened.session,
                on: *on,
                file: file.clone(),
                retry: None,
            });
        }
        if !watched {
            return Ok(opened);
        }
        if let Some(retry) = retry {
            opened.session = Arc::new(Releasing {
                inner: opened.session,
                on: Release::Never,
                file: PathBuf::new(),
                retry: Some(retry),
            });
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
        let runner = self.inner.text_runner().expect("OpenCode runs text");
        self.recorded.text_run(runner, req, signals).await
    }
}

#[derive(Clone, Copy)]
enum Release {
    Never,
    AfterFailedRewind,
    AfterAcceptedSubmit,
}

struct Releasing {
    inner: Arc<dyn HarnessSession>,
    on: Release,
    file: PathBuf,
    retry: Option<OpenRequest>,
}

impl Releasing {
    fn release(&self) {
        let dir = self.file.parent().expect("the pause folder");
        std::fs::create_dir_all(dir).expect("create the pause folder");
        std::fs::write(&self.file, b"").expect("release the fake");
    }
}

#[async_trait]
impl HarnessSession for Releasing {
    async fn submit(&self, input: TurnInput) -> Admission {
        let admission = self.inner.submit(input.clone()).await;
        if let Some(req) = &self.retry
            && matches!(admission, Admission::Unknown { .. })
        {
            let reopened = minicode_integrations::opencode::harness()
                .open(req.clone())
                .await
                .expect("resend server opens");
            let _seen = collect(reopened.signals);
            assert!(matches!(
                reopened.session.submit(input).await,
                Admission::Unknown { .. }
            ));
            reopened.session.close().await;
        }
        if matches!(self.on, Release::AfterAcceptedSubmit) && admission == Admission::Accepted {
            self.release();
        }
        admission
    }

    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        self.inner.steer(input).await
    }

    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.inner.interrupt().await
    }

    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        self.inner.respond(request, reply).await
    }

    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        let outcome = self.inner.control(op).await;
        if matches!(self.on, Release::AfterFailedRewind) && outcome.is_err() {
            self.release();
        }
        outcome
    }

    async fn close(&self) -> ExitReceipt {
        self.inner.close().await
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
    let mode = Relay {
        hold_settled: false,
        interrupt_in_line: true,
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
                Action::Reply(reply),
                HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. }),
            ) => Some(Call::Respond(
                request_id.clone(),
                InteractionReply::Answer(reply.clone()),
            )),
            (
                Action::InterruptOnFirstText,
                HarnessSignal::Event(HarnessEvent::MessageDelta { .. }),
            ) if !interrupted => {
                interrupted = true;
                Some(Call::Interrupt)
            }
            (
                Action::InterruptOnApproval,
                HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. }),
            ) if !interrupted => {
                interrupted = true;
                Some(Call::Interrupt)
            }
            _ => None,
        },
    )
    .await;
}

struct Setup {
    watch: &'static str,
    slot: Slot,
    start: Start,
    config: TurnConfig,
    action: Action,
    whole_suite: bool,
}

impl Setup {
    fn turn(watch: &'static str) -> Setup {
        Setup {
            watch,
            slot: Slot::Turn,
            start: Start::Fresh,
            config: model(),
            action: Action::Watch,
            whole_suite: false,
        }
    }

    fn slot(watch: &'static str, slot: Slot) -> Setup {
        Setup {
            slot,
            ..Setup::turn(watch)
        }
    }

    fn action(mut self, action: Action) -> Setup {
        self.action = action;
        self
    }

    fn config(mut self, config: TurnConfig) -> Setup {
        self.config = config;
        self
    }

    fn start(mut self, start: Start) -> Setup {
        self.start = start;
        self
    }

    fn whole_suite(mut self) -> Setup {
        self.whole_suite = true;
        self
    }
}

struct Run {
    recorded: Recorded,
    log: Vec<FakeLogRecord>,
    logs: Vec<Vec<FakeLogRecord>>,
    cwd: PathBuf,
}

async fn run(setup: Setup) -> Run {
    let lab = Lab::new();
    let harness = Driven::new(&lab, setup.slot.log(), setup.action.clone());
    let fixture = |slot: Slot| {
        let (name, config, start) = if slot == setup.slot {
            (setup.watch, setup.config.clone(), setup.start)
        } else {
            (slot.default(), model(), Start::Fresh)
        };
        let mut scenario = lab.scenario(name);
        if slot.prompt() != "contract turn" {
            scenario = lab.prompting(&scenario, slot.prompt());
        }
        lab.slot_fixture(slot, &scenario, config, start)
    };
    if !setup.whole_suite {
        let case = setup.slot.case(fixture(setup.slot));
        contract::run_cases(&harness, vec![case], TIMEOUT)
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", setup.watch));
        let recorded = harness.recorded.take();
        return Run {
            recorded,
            log: scenario::read_log(&lab.path(&format!("{}.log", setup.slot.log())))
                .expect("fake log"),
            logs: Vec::new(),
            cwd: lab.cwd(),
        };
    }
    let unacknowledged = lab.scenario("03-unacknowledged");
    let fixtures = ContractFixtures {
        turn: fixture(Slot::Turn),
        crash: lab.crash(),
        flood: lab.flood(),
        unacknowledged: Some(lab.fixture("unacknowledged", &unacknowledged, model(), Start::Fresh)),
        steer: Some(fixture(Slot::Steer)),
        compact: Some(fixture(Slot::Compact)),
        question: Some(fixture(Slot::Question)),
        rewind: Some(fixture(Slot::Rewind)),
        text_run: Some(lab.text_run()),
        park: Some(fixture(Slot::Park)),
        resume: None,
        lost_resume: None,
        config: None,
        environment: None,
        timeout: TIMEOUT,
    };
    let report = contract::run(&harness, fixtures)
        .await
        .unwrap_or_else(|error| panic!("{}: {error}", setup.watch));
    assert_full_report(&report);
    let recorded = harness.recorded.take();
    let read =
        |label: &str| scenario::read_log(&lab.path(&format!("{label}.log"))).expect("fake log");
    let logs = [
        "turn",
        "crash",
        "flood",
        "unacknowledged",
        "steer",
        "compact",
        "question",
        "rewind",
        "text",
        "park",
    ]
    .iter()
    .map(|label| read(label))
    .collect();
    Run {
        recorded,
        log: read(setup.slot.log()),
        logs,
        cwd: lab.cwd(),
    }
}

pub(super) fn requests(log: &[FakeLogRecord]) -> Vec<&HttpRecord> {
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Http { http, .. } => Some(http),
            _ => None,
        })
        .collect()
}

fn starts(log: &[FakeLogRecord]) -> Vec<(&[String], &BTreeMap<String, String>)> {
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { args, env, .. } => Some((args.as_slice(), env)),
            _ => None,
        })
        .collect()
}

fn assert_scoped(logs: &[Vec<FakeLogRecord>], cwd: &Path) {
    let cwd = cwd.to_string_lossy();
    let mut seen = 0;
    for request in logs.iter().flat_map(|log| requests(log)) {
        seen += 1;
        let header = request
            .headers
            .get("x-opencode-directory")
            .map(|h| decode(h));
        assert_eq!(header.as_deref(), Some(cwd.as_ref()), "{request:?}");
    }
    assert!(seen > 0, "no request was logged");
}

fn failure(signals: &[HarnessSignal]) -> String {
    match settled(signals).as_slice() {
        [TurnOutcome::Failed { message, .. }] => message.clone(),
        other => panic!("the turn settled {other:?}"),
    }
}

fn delta(text: &str) -> HarnessEvent {
    HarnessEvent::MessageDelta { text: text.into() }
}

pub(super) struct Direct {
    lab: Lab,
    log: PathBuf,
}

impl Direct {
    pub(super) fn new() -> Direct {
        let lab = Lab::new();
        let log = lab.path("direct.log");
        Direct { lab, log }
    }

    pub(super) fn request(&self, scenario: &str, config: TurnConfig, start: Start) -> OpenRequest {
        let scenario = self.lab.scenario(scenario);
        self.lab.request("direct", &scenario, config, start)
    }

    pub(super) fn log(&self) -> Vec<FakeLogRecord> {
        scenario::read_log(&self.log).expect("fake log")
    }
}

pub(super) async fn open(req: OpenRequest) -> Result<OpenedSession, HarnessError> {
    tokio::time::timeout(
        TIMEOUT,
        minicode_integrations::opencode::harness().open(req),
    )
    .await
    .expect("open in time")
}

fn collect(mut signals: mpsc::Receiver<HarnessSignal>) -> watch::Receiver<Vec<HarnessSignal>> {
    let (seen, seen_rx) = watch::channel(Vec::new());
    tokio::spawn(async move {
        while let Some(signal) = signals.recv().await {
            seen.send_modify(|seen| seen.push(signal));
        }
    });
    seen_rx
}

async fn wait_for(
    seen: &mut watch::Receiver<Vec<HarnessSignal>>,
    what: impl Fn(&HarnessSignal) -> bool,
) -> Vec<HarnessSignal> {
    seen.wait_for(|signals| signals.iter().any(&what))
        .await
        .expect("the stream")
        .clone()
}

pub(super) fn prompt(text: &str) -> TurnInput {
    super::prompt(text, model())
}

pub(super) fn is_settled(signal: &HarnessSignal) -> bool {
    matches!(signal, HarnessSignal::TurnSettled { .. })
}

pub(super) fn native_seen<'a>(
    signals: &'a [HarnessSignal],
    key: &str,
) -> Option<&'a minicode_harness::api::NativeAgentObservation> {
    signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::NativeAgent(observation) if observation.key == key => Some(observation),
        _ => None,
    })
}
