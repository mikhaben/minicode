mod antigravity;
mod antigravity_edges;
mod antigravity_fallback;
mod antigravity_features;
mod antigravity_flow;
mod antigravity_poisoned;
mod antigravity_turns;
mod binaries;
mod captures;
mod claude;
mod codex;
mod contract;
mod golden;
mod http_sse;
mod jsonrpc;
mod opencode;
mod opencode_stop;
mod pi;
mod recorder;
mod rotation;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_harness::api::{
    AgentGrant, HarnessError, HarnessEvent, HarnessSignal, SIGNAL_CHANNEL_CAPACITY, TextRunSignal,
    TurnConfig, TurnInput, TurnOutcome,
};
use minicode_harness::binaries::child_environment;
use minicode_testkit::contract::{Case, ContractReport, Fixture, Invariant, process_alive};
use minicode_testkit::scenario::{self, FakeLogRecord};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(super) struct Seen {
    pub(super) signals: Vec<HarnessSignal>,
    pub(super) ended: bool,
}

pub(super) fn watched(mut signals: mpsc::Receiver<HarnessSignal>) -> watch::Receiver<Seen> {
    let (seen, watched) = watch::channel(Seen::default());
    tokio::spawn(async move {
        while let Some(signal) = signals.recv().await {
            seen.send_modify(|seen| seen.signals.push(signal));
        }
        seen.send_modify(|seen| seen.ended = true);
    });
    watched
}

pub(super) fn agent_grant(path: impl Fn(&str) -> PathBuf) -> AgentGrant {
    AgentGrant {
        endpoint: path("data/server/host.sock").display().to_string(),
        token: "grant-token".into(),
        bin_dir: path("runtime/bin"),
    }
}

pub(super) fn foreign_environment(
    fixture: &mut Fixture,
    foreign: &[(&str, &str)],
    grant: AgentGrant,
) {
    let mut inherited = fixture.request.env.clone();
    let shared = [
        ("CLAUDECODE", "1"),
        ("HERDR_ENV", "1"),
        ("HERDR_PANE_ID", "pane-1"),
    ];
    for (key, value) in shared.iter().chain(foreign) {
        inherited.0.insert(key.into(), value.into());
    }
    fixture.request.env = child_environment(
        &inherited,
        &crate::support::native_place(),
        &fixture.request.binary,
    );
    fixture.request.grant = Some(grant);
}

pub(super) async fn all_gone(log: &Path, timeout: Duration) {
    let records = scenario::read_log(log).expect("fake log");
    let pids = scenario::logged_pids(&records);
    assert!(!pids.is_empty(), "no fake process in {}", log.display());
    let deadline = tokio::time::Instant::now() + timeout;
    for pid in pids {
        while process_alive(pid).await.expect("ps") {
            assert!(
                tokio::time::Instant::now() < deadline,
                "pid {pid} outlived the text run"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

pub(super) async fn cli_and_grandchild_gone(log: &Path, timeout: Duration) {
    let records = scenario::read_log(log).expect("fake log");
    assert_eq!(
        scenario::logged_pids(&records).len(),
        2,
        "the CLI and its grandchild: {records:?}"
    );
    all_gone(log, timeout).await;
}

pub(super) enum HeldEnd {
    Cancelled(CancellationToken),
    PastDeadline(Duration),
}

pub(super) async fn end_at_partial<F>(
    end: HeldEnd,
    run: impl FnOnce(mpsc::Sender<TextRunSignal>) -> F,
) -> (Result<String, HarnessError>, Vec<TextRunSignal>)
where
    F: Future<Output = Result<String, HarnessError>>,
{
    text_outcome(|signals| {
        let (relay, mut seen) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
        let watch = async move {
            let mut end = Some(end);
            while let Some(signal) = seen.recv().await {
                let partial = signal
                    == TextRunSignal::Event(HarnessEvent::MessageDelta {
                        text: "partial".into(),
                    });
                match end.take_if(|_| partial) {
                    Some(HeldEnd::Cancelled(cancel)) => cancel.cancel(),
                    Some(HeldEnd::PastDeadline(after)) => {
                        tokio::time::pause();
                        tokio::time::advance(after).await;
                        tokio::time::resume();
                    }
                    None => {}
                }
                let _ = signals.send(signal).await;
            }
        };
        async move {
            let (outcome, ()) = tokio::join!(run(relay), watch);
            outcome
        }
    })
    .await
}

pub(super) async fn text_outcome<F>(
    run: impl FnOnce(mpsc::Sender<TextRunSignal>) -> F,
) -> (Result<String, HarnessError>, Vec<TextRunSignal>)
where
    F: Future<Output = Result<String, HarnessError>>,
{
    let (signals, mut received) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let collect = async move {
        let mut seen = Vec::new();
        while let Some(signal) = received.recv().await {
            seen.push(signal);
        }
        seen
    };
    tokio::join!(run(signals), collect)
}

pub(super) fn started(log: &[FakeLogRecord]) -> Vec<(u32, &[String])> {
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { pid, args, .. } => Some((*pid, args.as_slice())),
            _ => None,
        })
        .collect()
}

pub(super) fn position(signals: &[HarnessSignal], wanted: &HarnessSignal) -> usize {
    signals
        .iter()
        .position(|signal| signal == wanted)
        .unwrap_or_else(|| panic!("no {wanted:?} in {signals:#?}"))
}

pub(super) fn position_of(
    signals: &[HarnessSignal],
    wanted: impl Fn(&HarnessSignal) -> bool,
) -> usize {
    signals
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("no match in {signals:#?}"))
}

pub(super) fn settled(signals: &[HarnessSignal]) -> Vec<&TurnOutcome> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome),
            _ => None,
        })
        .collect()
}

pub(super) fn assert_checked(report: &ContractReport, invariants: &[Invariant]) {
    for invariant in invariants {
        assert!(
            report.checked.contains(invariant),
            "{invariant:?} wasn't checked: {report:?}"
        );
    }
}

pub(super) fn assert_skips_only(report: &ContractReport, cases: &[Case]) {
    for skip in &report.skipped {
        assert!(
            cases.contains(&skip.case),
            "{:?}: {:?}",
            skip.case,
            report.skipped
        );
    }
}

pub(super) fn skips(report: &ContractReport) -> Vec<(Case, Invariant)> {
    report
        .skipped
        .iter()
        .map(|skip| (skip.case, skip.invariant))
        .collect()
}

pub(super) fn assert_full_report(report: &ContractReport) {
    assert_checked(
        report,
        &[
            Invariant::BoundFirst,
            Invariant::NoSettleOnOpen,
            Invariant::TurnSettlesOnce,
            Invariant::ExitedLast,
            Invariant::DeathFailsTurn,
            Invariant::WriteIsNotAcceptance,
            Invariant::UnknownNotResent,
            Invariant::TerminateWhileFull,
            Invariant::CloseLeavesNoDescendant,
            Invariant::SteerAddsNoTurn,
            Invariant::RequestsSettle,
            Invariant::SubagentParentKnown,
            Invariant::CompactIsOneTurn,
            Invariant::TurnStartedOncePerTurn,
            Invariant::DeadlineOnlyForOpenQuestion,
            Invariant::RewindOnlyWhileIdle,
            Invariant::TextRunEnds,
            Invariant::ParkLeavesNoDescendant,
            Invariant::AccessEnforced,
            Invariant::ImageSaved,
        ],
    );
    assert_skips_only(
        report,
        &[
            Case::Resume,
            Case::LostResume,
            Case::Config,
            Case::Environment,
        ],
    );
}

pub(super) fn events(signals: &[HarnessSignal]) -> Vec<&HarnessEvent> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

pub(super) fn model_config(model: &str) -> TurnConfig {
    TurnConfig {
        model: Some(model.into()),
        ..TurnConfig::default()
    }
}

pub(super) fn prompt(text: &str, config: TurnConfig) -> TurnInput {
    TurnInput {
        run_id: format!("run-{text}"),
        text: text.into(),
        attachments: Vec::new(),
        config,
        instructions: None,
        objectives: None,
    }
}
