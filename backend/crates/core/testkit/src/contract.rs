use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use super::scenario::{self, FakeLogRecord, LOGGED_ENV_ENV};
use minicode_harness::api::{
    Admission, AgentGrant, CLI_ENDPOINT_ENV, CLI_TOKEN_ENV, Continuity, ControlOutcome,
    GeneratedImage, Harness, HarnessEvent, HarnessSession, HarnessSignal, InPlaceFields,
    InteractionReply, OpenRequest, SIGNAL_CHANNEL_CAPACITY, SessionControl, SteerInput,
    TextRunRequest, TurnConfig, TurnInput, TurnOutcome, UserQuestionReply,
};
use minicode_kernel::env::{is_scrubbed, scrubbed_names};
use minicode_kernel::{EnvMap, ProcessIdentity};
use minicode_protocol::sessions::RuntimeMode;

mod capture;
mod checks;
mod session_cases;
mod turn_cases;

pub use self::capture::{CaptureAction, CaptureScenario, replay_capture};
use self::checks::{
    Seen, Stream, check_bound_first, check_exited_last, check_lifecycles,
    check_nothing_after_settled, is_settled,
};

const POLL: Duration = Duration::from_millis(20);

pub struct Fixture {
    pub request: OpenRequest,
    pub fake_log: Option<PathBuf>,
}

pub struct ConfigFixture {
    pub fixture: Fixture,
    pub turns: Vec<(TurnConfig, Option<String>)>,
}

pub struct TextRunFixture {
    pub request: TextRunRequest,
    pub fake_log: Option<PathBuf>,
}

pub struct ContractFixtures {
    pub turn: Fixture,
    pub crash: Fixture,
    pub flood: Fixture,
    pub unacknowledged: Option<Fixture>,
    pub steer: Option<Fixture>,
    pub compact: Option<Fixture>,
    pub question: Option<Fixture>,
    pub rewind: Option<Fixture>,
    pub text_run: Option<TextRunFixture>,
    pub park: Option<Fixture>,
    pub resume: Option<Fixture>,
    pub lost_resume: Option<Fixture>,
    pub config: Option<ConfigFixture>,
    pub environment: Option<Fixture>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Invariant {
    BoundFirst,
    NoSettleOnOpen,
    TurnSettlesOnce,
    ExitedLast,
    DeathFailsTurn,
    WriteIsNotAcceptance,
    UnknownNotResent,
    TerminateWhileFull,
    CloseLeavesNoDescendant,
    SteerAddsNoTurn,
    RequestsSettle,
    SubagentParentKnown,
    CompactIsOneTurn,
    TurnStartedOncePerTurn,
    DeadlineOnlyForOpenQuestion,
    RewindOnlyWhileIdle,
    TextRunEnds,
    ParkLeavesNoDescendant,
    AccessEnforced,
    NoSettleOnResume,
    LostResumeNotice,
    ContinuityReported,
    InPlaceKeepsProcess,
    ReopenNotInPlace,
    ImageSaved,
    EnvScrubbed,
    GrantReachesChild,
    AccountApplied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Turn,
    Crash,
    Flood,
    Unacknowledged,
    Steer,
    Compact,
    Question,
    Rewind,
    TextRun,
    Park,
    Resume,
    LostResume,
    Config,
    Environment,
    Capture,
    Descriptor,
}

#[derive(Debug, thiserror::Error)]
pub enum ContractError {
    #[error("{case:?} case breaks {invariant:?}: {detail}")]
    Violation {
        case: Case,
        invariant: Invariant,
        detail: String,
    },
    #[error("{case:?} case could not run: {detail}")]
    Setup { case: Case, detail: String },
}

#[derive(Debug, Clone, Default)]
pub struct ContractReport {
    pub checked: BTreeSet<Invariant>,
    pub skipped: Vec<Skipped>,
    pub signals: Vec<HarnessSignal>,
}

#[derive(Debug, Clone)]
pub struct Skipped {
    pub case: Case,
    pub invariant: Invariant,
    pub reason: String,
}

pub enum CaseFixture {
    Turn(Fixture),
    Steer(Fixture),
    Compact(Fixture),
    Question(Fixture),
    Rewind(Fixture),
    Park(Fixture),
    TextRun(TextRunFixture),
}

pub async fn run_cases(
    harness: &dyn Harness,
    cases: Vec<CaseFixture>,
    timeout: Duration,
) -> Result<ContractReport, ContractError> {
    let mut suite = Suite {
        harness,
        timeout,
        report: ContractReport::default(),
    };
    let enforced = &harness.descriptor().capabilities.access_modes;
    let opens = |case: Case, fixture: &Fixture| {
        let mode = fixture.request.config.runtime_mode;
        if enforced.contains(&mode) {
            Ok(())
        } else {
            Err(violation(
                case,
                Invariant::AccessEnforced,
                format!(
                    "the fixture opens with {mode:?}, which the harness doesn't enforce ({enforced:?})"
                ),
            ))
        }
    };
    for case in cases {
        match case {
            CaseFixture::Turn(fixture) => {
                opens(Case::Turn, &fixture)?;
                suite.turn(fixture).await?;
            }
            CaseFixture::Steer(fixture) => {
                opens(Case::Steer, &fixture)?;
                suite.steer(fixture).await?;
            }
            CaseFixture::Compact(fixture) => {
                opens(Case::Compact, &fixture)?;
                suite.compact(fixture).await?;
            }
            CaseFixture::Question(fixture) => {
                opens(Case::Question, &fixture)?;
                suite.question(fixture).await?;
            }
            CaseFixture::Rewind(fixture) => {
                opens(Case::Rewind, &fixture)?;
                suite.rewind(fixture).await?;
            }
            CaseFixture::Park(fixture) => {
                opens(Case::Park, &fixture)?;
                suite.park(fixture).await?;
            }
            CaseFixture::TextRun(fixture) => suite.text_run(fixture).await?,
        }
    }
    Ok(suite.report)
}

pub async fn run(
    harness: &dyn Harness,
    fixtures: ContractFixtures,
) -> Result<ContractReport, ContractError> {
    let mut suite = Suite {
        harness,
        timeout: fixtures.timeout,
        report: ContractReport::default(),
    };
    suite.access(&fixtures)?;
    suite.turn(fixtures.turn).await?;
    suite.crash(fixtures.crash).await?;
    suite.flood(fixtures.flood).await?;
    match fixtures.unacknowledged {
        Some(fixture) => suite.unacknowledged(fixture).await?,
        None => {
            for invariant in [Invariant::WriteIsNotAcceptance, Invariant::UnknownNotResent] {
                suite.skip(
                    Case::Unacknowledged,
                    invariant,
                    "no unacknowledged fixture: the protocol defines a successful write as acceptance",
                );
            }
        }
    }
    match fixtures.steer {
        Some(fixture) => suite.steer(fixture).await?,
        None => suite.skip(
            Case::Steer,
            Invariant::SteerAddsNoTurn,
            "no steer fixture: the harness can't steer",
        ),
    }
    match fixtures.compact {
        Some(fixture) => suite.compact(fixture).await?,
        None => suite.skip(
            Case::Compact,
            Invariant::CompactIsOneTurn,
            "no compact fixture: the harness can't compact",
        ),
    }
    if let Some(fixture) = fixtures.question {
        suite.question(fixture).await?;
    }
    match fixtures.rewind {
        Some(fixture) => suite.rewind(fixture).await?,
        None => suite.skip(
            Case::Rewind,
            Invariant::RewindOnlyWhileIdle,
            "no rewind fixture: the harness can't rewind",
        ),
    }
    match fixtures.text_run {
        Some(fixture) => suite.text_run(fixture).await?,
        None => suite.skip(
            Case::TextRun,
            Invariant::TextRunEnds,
            "no text run fixture: the harness has no text runner",
        ),
    }
    match fixtures.park {
        Some(fixture) => suite.park(fixture).await?,
        None => suite.skip(
            Case::Park,
            Invariant::ParkLeavesNoDescendant,
            "no park fixture",
        ),
    }
    match fixtures.resume {
        Some(fixture) => suite.resume(fixture).await?,
        None => suite.skip(
            Case::Resume,
            Invariant::NoSettleOnResume,
            "no resume fixture",
        ),
    }
    match fixtures.lost_resume {
        Some(fixture) => suite.lost_resume(fixture).await?,
        None => {
            for invariant in [Invariant::LostResumeNotice, Invariant::ContinuityReported] {
                suite.skip(Case::LostResume, invariant, "no lost-resume fixture");
            }
        }
    }
    match fixtures.config {
        Some(fixture) => suite.config(fixture).await?,
        None => {
            for invariant in [Invariant::InPlaceKeepsProcess, Invariant::ReopenNotInPlace] {
                suite.skip(Case::Config, invariant, "no config fixture");
            }
        }
    }
    match fixtures.environment {
        Some(fixture) => suite.environment(fixture).await?,
        None => {
            for invariant in [
                Invariant::EnvScrubbed,
                Invariant::GrantReachesChild,
                Invariant::AccountApplied,
            ] {
                suite.skip(Case::Environment, invariant, "no environment fixture");
            }
        }
    }
    Ok(suite.report)
}

const RUNTIME_MODES: [RuntimeMode; 4] = [
    RuntimeMode::Supervised,
    RuntimeMode::AutoAcceptEdits,
    RuntimeMode::Auto,
    RuntimeMode::FullAccess,
];

pub async fn process_alive(pid: u32) -> std::io::Result<bool> {
    Ok(minicode_platform::process::try_started_at(pid)?.is_some())
}

struct Opened {
    session: Arc<dyn HarnessSession>,
    process: Option<ProcessIdentity>,
    continuity: Continuity,
    opening: Vec<HarnessSignal>,
    signals: mpsc::Receiver<HarnessSignal>,
}

impl Opened {
    fn stream(self) -> (Arc<dyn HarnessSession>, Option<ProcessIdentity>, Stream) {
        let stream = Stream::collect(self.opening, self.signals);
        (self.session, self.process, stream)
    }
}

struct Suite<'a> {
    harness: &'a dyn Harness,
    timeout: Duration,
    report: ContractReport,
}

impl Suite<'_> {
    async fn one_turn(
        &mut self,
        case: Case,
        fixture: &Fixture,
        text: &str,
    ) -> Result<OneTurn, ContractError> {
        let input = prompt(fixture, text);
        let opened = self.open(case, fixture.request.clone()).await?;
        let continuity = opened.continuity;
        let (session, process, mut stream) = opened.stream();
        self.submit_accepted(case, session.as_ref(), input).await?;
        self.settled(
            case,
            &mut stream,
            Invariant::TurnSettlesOnce,
            "an accepted submit",
        )
        .await?;
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        Ok(OneTurn {
            signals: stream.signals(),
            ended,
            process,
            continuity,
        })
    }

    async fn settled_count(
        &self,
        case: Case,
        stream: &mut Stream,
        count: usize,
    ) -> Result<(), ContractError> {
        let settled = |seen: &Seen| seen.signals.iter().filter(|s| is_settled(s)).count();
        let reached = stream
            .wait(self.timeout, |seen| seen.ended || settled(seen) >= count)
            .await;
        if !reached || stream.signals().iter().filter(|s| is_settled(s)).count() < count {
            return Err(violation(
                case,
                Invariant::TurnSettlesOnce,
                format!("turn {count} didn't settle within {:?}", self.timeout),
            ));
        }
        Ok(())
    }

    async fn wait_running(
        &self,
        case: Case,
        stream: &mut Stream,
        what: &str,
    ) -> Result<(), ContractError> {
        let opening = stream.opening;
        stream
            .wait(self.timeout, |seen| {
                seen.ended
                    || seen.signals[opening..]
                        .iter()
                        .any(|s| is_settled(s) || matches!(s, HarnessSignal::Event(_)))
            })
            .await;
        let signals = stream.signals();
        let after_open = &signals[opening..];
        let running = after_open
            .iter()
            .any(|s| matches!(s, HarnessSignal::Event(_)));
        if !running || after_open.iter().any(is_settled) {
            return Err(setup(
                case,
                format!(
                    "the turn has to be running to {what} it, and within {:?} it showed {signals:?}",
                    self.timeout
                ),
            ));
        }
        Ok(())
    }

    async fn settled(
        &self,
        case: Case,
        stream: &mut Stream,
        invariant: Invariant,
        what: &str,
    ) -> Result<(), ContractError> {
        let settled = stream
            .wait(self.timeout, |seen| {
                seen.ended || seen.signals.iter().any(is_settled)
            })
            .await;
        if !settled || !stream.signals().iter().any(is_settled) {
            return Err(violation(
                case,
                invariant,
                format!("no TurnSettled within {:?} of {what}", self.timeout),
            ));
        }
        Ok(())
    }

    async fn open(&mut self, case: Case, request: OpenRequest) -> Result<Opened, ContractError> {
        let resumes = request.resume.is_some();
        let opened = match tokio::time::timeout(self.timeout, self.harness.open(request)).await {
            Ok(Ok(opened)) => opened,
            Ok(Err(error)) => return Err(setup(case, format!("open failed: {error}"))),
            Err(_) => {
                return Err(setup(
                    case,
                    format!("open didn't return within {:?}", self.timeout),
                ));
            }
        };
        let mut signals = opened.signals;
        let mut opening = Vec::new();
        while let Ok(signal) = signals.try_recv() {
            opening.push(signal);
        }
        if let Some(settled) = opening.iter().find(|s| is_settled(s)) {
            return Err(violation(
                case,
                Invariant::NoSettleOnOpen,
                format!("opening the session sent {settled:?}, of {opening:?}"),
            ));
        }
        self.checked(Invariant::NoSettleOnOpen);
        if !resumes && opened.continuity != Continuity::FirstStart {
            return Err(violation(
                case,
                Invariant::ContinuityReported,
                format!(
                    "a session opened without a resume reported {:?}",
                    opened.continuity
                ),
            ));
        }
        Ok(Opened {
            session: opened.session,
            process: opened.process,
            continuity: opened.continuity,
            opening,
            signals,
        })
    }

    async fn submit_accepted(
        &self,
        case: Case,
        session: &dyn HarnessSession,
        input: TurnInput,
    ) -> Result<(), ContractError> {
        match tokio::time::timeout(self.timeout, session.submit(input)).await {
            Ok(Admission::Accepted) => Ok(()),
            Ok(other) => Err(setup(
                case,
                format!("the fixture's submit returned {other:?}; the case needs Accepted"),
            )),
            Err(_) => Err(setup(
                case,
                format!("submit didn't return within {:?}", self.timeout),
            )),
        }
    }

    async fn close(&self, case: Case, session: &dyn HarnessSession) -> Result<(), ContractError> {
        match tokio::time::timeout(self.timeout, session.close()).await {
            Ok(_) => Ok(()),
            Err(_) => Err(violation(
                case,
                Invariant::CloseLeavesNoDescendant,
                format!("close didn't return within {:?}", self.timeout),
            )),
        }
    }

    async fn wait_full(&self, signals: &mpsc::Receiver<HarnessSignal>) -> bool {
        let deadline = tokio::time::Instant::now() + self.timeout;
        while signals.capacity() > 0 {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(POLL).await;
        }
        true
    }

    fn check_stream(
        &mut self,
        case: Case,
        signals: &[HarnessSignal],
        ended: bool,
        accepted: Option<usize>,
    ) -> Result<(), ContractError> {
        check_bound_first(case, signals)?;
        self.checked(Invariant::BoundFirst);
        if let Some(accepted) = accepted {
            let settled = signals.iter().filter(|s| is_settled(s)).count();
            let started = signals
                .iter()
                .filter(|s| matches!(s, HarnessSignal::TurnStarted { .. }))
                .count();
            if settled != accepted + started {
                return Err(violation(
                    case,
                    Invariant::TurnSettlesOnce,
                    format!(
                        "{accepted} accepted and {started} self-started turn(s) got {settled} TurnSettled"
                    ),
                ));
            }
            check_nothing_after_settled(case, signals)?;
            self.checked(Invariant::TurnSettlesOnce);
        }
        check_lifecycles(case, signals)?;
        for invariant in [
            Invariant::RequestsSettle,
            Invariant::SubagentParentKnown,
            Invariant::TurnStartedOncePerTurn,
            Invariant::DeadlineOnlyForOpenQuestion,
            Invariant::ImageSaved,
        ] {
            self.checked(invariant);
        }
        check_exited_last(case, signals, ended, self.timeout)?;
        self.checked(Invariant::ExitedLast);
        Ok(())
    }

    async fn check_gone(
        &mut self,
        case: Case,
        invariant: Invariant,
        process: Option<&ProcessIdentity>,
        fake_log: Option<&Path>,
    ) -> Result<(), ContractError> {
        let mut pids: Vec<u32> = process.map(|p| p.pid).into_iter().collect();
        if let Some(log) = fake_log {
            pids.extend(scenario::logged_pids(&read_log(case, log)?));
        }
        pids.sort_unstable();
        pids.dedup();
        if pids.is_empty() {
            self.skip(
                case,
                invariant,
                "no pid to watch: the harness reports no process and the fixture has no fake log",
            );
            return Ok(());
        }
        self.wait_gone(case, invariant, &pids).await
    }

    async fn wait_gone(
        &mut self,
        case: Case,
        invariant: Invariant,
        pids: &[u32],
    ) -> Result<(), ContractError> {
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            let mut alive = Vec::new();
            for &pid in pids {
                let running = process_alive(pid)
                    .await
                    .map_err(|e| setup(case, format!("checking pid {pid}: {e}")))?;
                if running {
                    alive.push(pid);
                }
            }
            if alive.is_empty() {
                self.checked(invariant);
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(violation(
                    case,
                    invariant,
                    format!("pids {alive:?} still alive {:?} later", self.timeout),
                ));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    fn checked(&mut self, invariant: Invariant) {
        self.report.checked.insert(invariant);
    }

    fn skip(&mut self, case: Case, invariant: Invariant, reason: &str) {
        self.report.skipped.push(Skipped {
            case,
            invariant,
            reason: reason.to_owned(),
        });
    }
}

fn prompt(fixture: &Fixture, text: &str) -> TurnInput {
    TurnInput {
        run_id: format!("contract-{text}"),
        text: text.into(),
        attachments: Vec::new(),
        config: fixture.request.config.clone(),
        instructions: fixture.request.instructions.clone(),
        objectives: None,
    }
}

struct OneTurn {
    signals: Vec<HarnessSignal>,
    ended: bool,
    process: Option<ProcessIdentity>,
    continuity: Continuity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigField {
    Model,
    ModelSettings,
    RuntimeMode,
    Instructions,
}

impl ConfigField {
    fn in_place(self, fields: &InPlaceFields) -> bool {
        match self {
            Self::Model => fields.model,
            Self::ModelSettings => fields.model_settings,
            Self::RuntimeMode => fields.runtime_mode,
            Self::Instructions => fields.instructions,
        }
    }
}

fn changed_field(
    previous: &(TurnConfig, Option<String>),
    next: &(TurnConfig, Option<String>),
) -> Result<ConfigField, String> {
    let ((a, a_instructions), (b, b_instructions)) = (previous, next);
    let changed: Vec<ConfigField> = [
        (ConfigField::Model, a.model != b.model),
        (
            ConfigField::ModelSettings,
            a.model_settings != b.model_settings,
        ),
        (ConfigField::RuntimeMode, a.runtime_mode != b.runtime_mode),
        (ConfigField::Instructions, a_instructions != b_instructions),
    ]
    .into_iter()
    .filter_map(|(field, differs)| differs.then_some(field))
    .collect();
    match changed.as_slice() {
        [field] => Ok(*field),
        other => Err(format!(
            "changes {other:?}; a config turn changes exactly one field"
        )),
    }
}

fn session_starts(records: &[FakeLogRecord]) -> Vec<&BTreeMap<String, String>> {
    records
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started {
                env,
                text_run: false,
                ..
            } => Some(env),
            _ => None,
        })
        .collect()
}

fn env_diff(before: &EnvMap, after: &EnvMap) -> (Vec<String>, BTreeMap<String, String>) {
    let text = |value: &OsString| value.to_string_lossy().into_owned();
    let removed = before
        .0
        .keys()
        .filter(|key| !after.0.contains_key(*key))
        .map(text)
        .collect();
    let set = after
        .0
        .iter()
        .filter(|(key, value)| before.0.get(*key) != Some(*value))
        .map(|(key, value)| (text(key), text(value)))
        .collect();
    (removed, set)
}

fn check_grant(
    case: Case,
    env: &BTreeMap<String, String>,
    grant: &AgentGrant,
) -> Result<(), ContractError> {
    let broken = |detail: String| violation(case, Invariant::GrantReachesChild, detail);
    if env.get(CLI_ENDPOINT_ENV) != Some(&grant.endpoint) {
        return Err(broken(format!(
            "{CLI_ENDPOINT_ENV} is {:?}",
            env.get(CLI_ENDPOINT_ENV)
        )));
    }
    if env.get(CLI_TOKEN_ENV) != Some(&grant.token) {
        return Err(broken(format!("{CLI_TOKEN_ENV} isn't the grant's token")));
    }
    let bin = grant.bin_dir.to_string_lossy();
    let path = env.get("PATH").map(String::as_str).unwrap_or_default();
    let first = path.split(':').next().unwrap_or_default();
    if first != bin {
        return Err(broken(format!("PATH {path:?} doesn't start with {bin}")));
    }
    Ok(())
}

fn read_log(case: Case, log: &Path) -> Result<Vec<FakeLogRecord>, ContractError> {
    scenario::read_log(log).map_err(|e| setup(case, format!("reading the fake log: {e}")))
}

fn violation(case: Case, invariant: Invariant, detail: String) -> ContractError {
    ContractError::Violation {
        case,
        invariant,
        detail,
    }
}

fn setup(case: Case, detail: String) -> ContractError {
    ContractError::Setup { case, detail }
}
