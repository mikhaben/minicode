use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use minicode_client::CallError;
use minicode_harness::api::{
    AccountBinding, AccountEnv, Admission, AttachmentKind, CatalogContext, Continuity,
    ControlOutcome, ExitReceipt, FreshReason, GeneratedImage, GeneratedMediaSink, Harness,
    HarnessDescriptor, HarnessError, HarnessEvent, HarnessSession, HarnessSignal, InteractionReply,
    OpenRequest, OpenedSession, ParkReceipt, PermissionDecision, QuestionDecision, ResumeRef,
    SIGNAL_CHANNEL_CAPACITY, SavedImage, SessionControl, SteerInput, SteerOutcome, TEXT_RUN_ENV,
    TextRunRequest, TextRunSignal, TextRunner, TurnAttachment, TurnConfig, TurnInput, TurnOutcome,
    UserQuestionReply,
};
use minicode_integrations::codex::{self, CODEX_TIMINGS, CodexTimings};
use minicode_kernel::EnvMap;
use minicode_kernel::SessionId;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::blobs::{BlobReadParams, BlobsRead};
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, Block, FallbackReason, HostSession, ImageRef, PreviewKind,
    RequestId, RuntimeMode, SessionsCreate, SessionsDelete, SessionsSend, TaskItem, TaskStatus,
    UserQuestion,
};
use minicode_testkit::contract::{
    self, Case, CaseFixture, ConfigFixture, ContractFixtures, Fixture, Invariant, TextRunFixture,
    process_alive,
};
use minicode_testkit::scenario::{self, FakeLogRecord, LOG_ENV, LOGGED_ENV_ENV, SCENARIO_ENV};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::recorder::{Call, Recorded, Recorder, Relay, relay};
use super::{
    HeldEnd, Seen, agent_grant, all_gone, assert_checked, assert_full_report,
    cli_and_grandchild_gone, end_at_partial, foreign_environment, position, position_of, settled,
    skips, started, text_outcome, watched,
};
use crate::flow::{Flow, Follower, command, idle};
use crate::support::FAKE;
use crate::support::fake::Fake;
use crate::support::fake::stdin;
use crate::support::guard;
use crate::support::requests::{open_request, text_request};
use crate::support::sandbox::Sandbox;

mod background;
mod catalog;
mod children;
mod contract_cases;
mod media;
mod objectives;
mod requests;
mod rewind;
mod settings;
mod steering;
mod text_runs;
mod turns;

const THREAD: &str = "thr_1";
const OLD_THREAD: &str = "thr_old";
const MODEL: &str = "gpt-5.6";

const TIMEOUT: Duration = Duration::from_secs(10);

const REWIND_HELD: &str = "codex.rewind_held";

const PAUSE_ENV: &str = "MINICODE_TEST_PAUSE";

fn fake_harness() -> PathBuf {
    PathBuf::from(FAKE)
}

fn scenario_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios/codex")
}

fn scenario_path(name: &str) -> PathBuf {
    scenario_dir().join(format!("{name}.jsonl"))
}

fn model_config() -> TurnConfig {
    super::model_config(MODEL)
}

fn config(runtime_mode: RuntimeMode) -> TurnConfig {
    TurnConfig {
        runtime_mode,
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
    Rewind,
    Park,
}

impl Slot {
    fn case(self, fixture: Fixture) -> CaseFixture {
        match self {
            Self::Turn => CaseFixture::Turn(fixture),
            Self::Steer => CaseFixture::Steer(fixture),
            Self::Compact => CaseFixture::Compact(fixture),
            Self::Question => CaseFixture::Question(fixture),
            Self::Rewind => CaseFixture::Rewind(fixture),
            Self::Park => CaseFixture::Park(fixture),
        }
    }

    fn log(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Steer => "steer",
            Self::Compact => "compact",
            Self::Question => "question",
            Self::Rewind => "rewind",
            Self::Park => "park",
        }
    }

    fn default(self) -> &'static str {
        match self {
            Self::Turn | Self::Park => "01-plain-turn",
            Self::Steer => "12-steer",
            Self::Compact => "13-compact",
            Self::Question => "question",
            Self::Rewind => "19-rewind",
        }
    }
}

#[derive(Debug, Default)]
struct Media {
    saved: Mutex<Vec<(String, String, String)>>,
    discarded: Mutex<Vec<String>>,
}

#[async_trait]
impl GeneratedMediaSink for Media {
    async fn save_image(
        &self,
        session_id: &SessionId,
        data: &str,
        name: &str,
    ) -> Result<SavedImage, String> {
        let mut saved = self.saved.lock().expect("saved");
        saved.push((session_id.0.clone(), data.to_owned(), name.to_owned()));
        Ok(SavedImage {
            blob_id: format!("blob-{}", saved.len()),
            mime_type: "image/png",
            size: data.len() as u64,
        })
    }

    async fn discard(&self, _session_id: &SessionId, blob_ids: &[String]) {
        self.discarded
            .lock()
            .expect("discarded")
            .extend(blob_ids.iter().cloned());
    }
}

struct Lab {
    sandbox: Sandbox,
    media: Arc<Media>,
}

impl Lab {
    fn new() -> Self {
        let sandbox = Sandbox::new();
        std::fs::create_dir(sandbox.root().join("work")).expect("create the working folder");
        Self {
            sandbox,
            media: Arc::default(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.sandbox.root().join(name)
    }

    fn cwd(&self) -> PathBuf {
        self.path("work")
    }

    fn fixture(&self, name: &str, scenario: &Path, start: Start) -> Fixture {
        let log = self.path(&format!("{name}.log"));
        let resume = match start {
            Start::Fresh => None,
            Start::Resume => Some(ResumeRef(OLD_THREAD.into())),
        };
        Fixture {
            request: OpenRequest {
                resume,
                media: Some(self.media.clone()),
                ..open_request(
                    &format!("session-{name}"),
                    self.cwd(),
                    fake_harness(),
                    self.env(scenario, &log),
                    model_config(),
                    self.path("state"),
                )
            },
            fake_log: Some(log),
        }
    }

    fn slot_fixture(&self, slot: Slot, scenario: &Path, start: Start) -> Fixture {
        let mut fixture = self.fixture(slot.log(), scenario, start);
        if slot == Slot::Rewind {
            fixture
                .request
                .env
                .0
                .insert(PAUSE_ENV.into(), REWIND_HELD.into());
        }
        fixture
    }

    fn text_run(&self, scenario: &Path) -> TextRunFixture {
        let log = self.path("text.log");
        let mut env = self.env(scenario, &log);
        env.0.insert(TEXT_RUN_ENV.into(), "1".into());
        TextRunFixture {
            request: text_request(
                self.cwd(),
                fake_harness(),
                env,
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
        env.0.insert(LOGGED_ENV_ENV.into(), TEXT_RUN_ENV.into());
        env
    }

    fn scenario(&self, name: &str, lines: &[String]) -> PathBuf {
        let path = self.path(&format!("{name}.jsonl"));
        std::fs::write(&path, lines.join("\n")).expect("write scenario");
        path
    }

    fn pause_file(&self, point: &str, kind: &str) -> PathBuf {
        self.path("pause").join(format!("{point}.{kind}"))
    }

    fn flood(&self) -> Fixture {
        let mut lines = handshake();
        lines.extend([
            r#"{"expect_stdin": {"method": "turn/start"}}"#.to_owned(),
            r#"{"respond": {"id": "$id", "result": {"turn": {"id": "turn_1"}}}}"#.to_owned(),
            r#"{"ignore_sigterm": {}}"#.to_owned(),
            r#"{"spawn_grandchild": {"setsid": true}}"#.to_owned(),
            r#"{"emit": {"method": "turn/started", "params": {"threadId": "thr_1", "turn": {"id": "turn_1"}}}}"#.to_owned(),
        ]);
        for n in 0..SIGNAL_CHANNEL_CAPACITY + 100 {
            lines.push(format!(
                r#"{{"emit": {{"method": "item/agentMessage/delta", "params": {{"threadId": "thr_1", "itemId": "msg_1", "delta": "token {n} "}}}}}}"#
            ));
        }
        let path = self.scenario("flood", &lines);
        self.fixture("flood", &path, Start::Fresh)
    }
}

fn handshake() -> Vec<String> {
    vec![
        r#"{"expect_args_contain": ["app-server"]}"#.to_owned(),
        r#"{"expect_stdin": {"method": "initialize"}}"#.to_owned(),
        r#"{"respond": {"id": "$id", "result": {}}}"#.to_owned(),
        r#"{"expect_stdin": {"method": "initialized"}}"#.to_owned(),
        r#"{"expect_stdin": {"method": "thread/start"}}"#.to_owned(),
        r#"{"respond": {"id": "$id", "result": {"thread": {"id": "thr_1"}}}}"#.to_owned(),
    ]
}

struct Setup {
    watch: PathBuf,
    slot: Slot,
    start: Start,
    config: TurnConfig,
    action: Action,
    timings: CodexTimings,
    whole_suite: bool,
}

impl Setup {
    fn turn(watch: &str, action: Action) -> Self {
        Self {
            watch: scenario_path(watch),
            slot: Slot::Turn,
            start: Start::Fresh,
            config: model_config(),
            action,
            timings: CODEX_TIMINGS,
            whole_suite: false,
        }
    }

    fn slot(watch: &str, slot: Slot) -> Self {
        Self {
            slot,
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

    fn timings(mut self, timings: CodexTimings) -> Self {
        self.timings = timings;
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
    RespondWithdrawn,
    KeepOpenThenReply(UserQuestionReply),
}

struct Driven {
    inner: Box<dyn Harness>,
    log: PathBuf,
    action: Action,
    recorded: Recorder,
}

impl Driven {
    fn new(log: &Path, action: Action, timings: CodexTimings) -> Self {
        Self {
            inner: codex::harness_with(timings),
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
        let release = req.env.0.get(OsStr::new(PAUSE_ENV)).and_then(|point| {
            let root = req.env.0.get(OsStr::new("MINICODE_TEST_ROOT"))?;
            let point = point.to_string_lossy();
            Some(
                Path::new(root)
                    .join("pause")
                    .join(format!("{point}.release")),
            )
        });
        let mut opened = self.inner.open(req).await?;
        if let Some(release) = release {
            opened.session = Arc::new(Releasing {
                inner: opened.session,
                release,
            });
        }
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

    fn account_env(&self) -> Option<&dyn AccountEnv> {
        self.inner.account_env()
    }
}

#[async_trait]
impl TextRunner for Driven {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let runner = self.inner.text_runner().expect("Codex runs text");
        self.recorded.text_run(runner, req, signals).await
    }
}

struct Releasing {
    inner: Arc<dyn HarnessSession>,
    release: PathBuf,
}

#[async_trait]
impl HarnessSession for Releasing {
    async fn submit(&self, input: TurnInput) -> Admission {
        self.inner.submit(input).await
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
        let rewind = matches!(op, SessionControl::Rewind { .. });
        let outcome = self.inner.control(op).await;
        if rewind && outcome.is_err() {
            std::fs::create_dir_all(self.release.parent().expect("a pause folder"))
                .expect("create the pause folder");
            std::fs::write(&self.release, b"").expect("release the fake");
        }
        outcome
    }

    async fn park(&self) -> ParkReceipt {
        self.inner.park().await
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
                Action::KeepOpenThenReply(reply),
                HarnessSignal::Event(HarnessEvent::QuestionAsked {
                    request_id,
                    auto_resolve_at: Some(_),
                    ..
                }),
            ) => Some(Call::KeepOpenThenReply(request_id.clone(), reply.clone())),
            (
                Action::RespondWithdrawn,
                HarnessSignal::Event(HarnessEvent::ApprovalResolved {
                    request_id,
                    decision: ApprovalDecision::Cancelled,
                }),
            ) => Some(Call::RespondThenSteer(
                request_id.clone(),
                InteractionReply::Approval(PermissionDecision::Allow),
            )),
            (
                Action::RespondWithdrawn,
                HarnessSignal::Event(HarnessEvent::QuestionResolved {
                    request_id,
                    decision: QuestionDecision::Cancelled,
                }),
            ) => Some(Call::RespondThenSteer(
                request_id.clone(),
                InteractionReply::Answer(UserQuestionReply::Skipped),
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
    cwd: PathBuf,
    saved: Vec<(String, String, String)>,
}

async fn run(setup: Setup) -> Run {
    let lab = Lab::new();
    let harness = Driven::new(
        &lab.path(&format!("{}.log", setup.slot.log())),
        setup.action.clone(),
        setup.timings,
    );
    let slot_fixture = |slot: Slot| {
        if slot == setup.slot {
            let mut fixture = lab.slot_fixture(slot, &setup.watch, setup.start);
            fixture.request.config = setup.config.clone();
            return fixture;
        }
        lab.slot_fixture(slot, &scenario_path(slot.default()), Start::Fresh)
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
            cwd: lab.cwd(),
            saved: lab.media.saved.lock().expect("saved").clone(),
        };
    }
    let fixtures = ContractFixtures {
        turn: slot_fixture(Slot::Turn),
        crash: lab.fixture("crash", &scenario_path("09-crash"), Start::Fresh),
        flood: lab.flood(),
        unacknowledged: Some(lab.fixture(
            "unacknowledged",
            &scenario_path("unacknowledged"),
            Start::Fresh,
        )),
        steer: Some(slot_fixture(Slot::Steer)),
        compact: Some(slot_fixture(Slot::Compact)),
        question: Some(slot_fixture(Slot::Question)),
        rewind: Some(slot_fixture(Slot::Rewind)),
        text_run: Some(lab.text_run(&scenario_path("20-text-run"))),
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
        cwd: lab.cwd(),
        saved: lab.media.saved.lock().expect("saved").clone(),
    }
}

async fn run_turn(name: &str, action: Action) -> Run {
    run(Setup::turn(name, action)).await
}

fn sent(log: &[FakeLogRecord], method: &str) -> Vec<Value> {
    stdin(log)
        .into_iter()
        .filter(|line| line["method"] == method)
        .map(|line| line["params"].clone())
        .collect()
}

fn answer(log: &[FakeLogRecord], id: Value) -> Option<Value> {
    stdin(log)
        .into_iter()
        .find(|line| line["id"] == id && line.get("method").is_none())
}

fn event(event: HarnessEvent) -> HarnessSignal {
    HarnessSignal::Event(event)
}

fn count(signals: &[HarnessSignal], wanted: impl Fn(&HarnessSignal) -> bool) -> usize {
    signals.iter().filter(|signal| wanted(signal)).count()
}

fn delta(text: &str) -> HarnessSignal {
    event(HarnessEvent::MessageDelta { text: text.into() })
}

fn status(text: &str) -> HarnessSignal {
    event(HarnessEvent::Status { text: text.into() })
}

fn completed_turn() -> HarnessSignal {
    HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    }
}

fn message_text(signals: &[HarnessSignal]) -> String {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::MessageDelta { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn asked(signals: &[HarnessSignal]) -> Vec<&str> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. }) => {
                Some(request_id.0.as_str())
            }
            _ => None,
        })
        .collect()
}

fn answered(questions: &[(&str, &str)]) -> UserQuestionReply {
    UserQuestionReply::Answered {
        answers: questions
            .iter()
            .map(|(id, option)| ((*id).to_owned(), vec![(*option).to_owned()]))
            .collect(),
        custom: BTreeMap::new(),
    }
}

struct Direct {
    session: Arc<dyn HarnessSession>,
    seen: tokio::sync::watch::Receiver<Seen>,
}

impl Direct {
    async fn open(request: OpenRequest) -> Self {
        let opened = tokio::time::timeout(TIMEOUT, codex::harness().open(request))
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

    async fn turn(&mut self, input: TurnInput) -> Vec<HarnessSignal> {
        let before = settled(&self.seen.borrow().signals).len();
        assert_eq!(self.session.submit(input).await, Admission::Accepted);
        self.until(|signals| settled(signals).len() > before).await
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

async fn appears(path: &Path) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn has_error(signals: &[HarnessSignal]) -> bool {
    signals
        .iter()
        .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::Error { .. })))
}

fn work_place(lab: &Lab) -> AccountBinding {
    AccountBinding {
        account_id: None,
        resume: None,
        usage: None,
        place_id: "work".into(),
        folder: Some(lab.path(".codex-work")),
        oauth_token: None,
    }
}

#[test]
fn every_scenario_has_a_test() {
    let source = [
        include_str!("codex.rs"),
        include_str!("codex/background.rs"),
        include_str!("codex/catalog.rs"),
        include_str!("codex/children.rs"),
        include_str!("codex/contract_cases.rs"),
        include_str!("codex/media.rs"),
        include_str!("codex/objectives.rs"),
        include_str!("codex/requests.rs"),
        include_str!("codex/rewind.rs"),
        include_str!("codex/settings.rs"),
        include_str!("codex/steering.rs"),
        include_str!("codex/text_runs.rs"),
        include_str!("codex/turns.rs"),
    ]
    .concat();
    let flow = include_str!("../flow/agent_steer.rs");
    for entry in std::fs::read_dir(scenario_dir()).expect("scenarios") {
        let name = entry.expect("entry").file_name();
        let name = name.to_string_lossy();
        let stem = name.trim_end_matches(".jsonl");
        assert!(
            source.contains(&format!("\"{stem}\""))
                || flow.contains(&format!("\"codex/{stem}.jsonl\""))
                || include_str!("../flow/agent_wake.rs")
                    .contains(&format!("\"codex/{stem}.jsonl\""))
                || include_str!("../sessions/reports/wakes.rs")
                    .contains(&format!("\"codex/{stem}.jsonl\""))
                || super::captures::covers("codex", stem),
            "no test plays {stem}"
        );
    }
}
