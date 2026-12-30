use minicode_kernel::LogCause;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::core::configure::AppliedConfig;
use super::core::{CoreMsg, SessionLauncher};
use super::park::{ProcessLogin, Unwritten};
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{
    Admission, AgentGrant, ControlOutcome, EditGateSlot, GeneratedMediaSink, HarnessError,
    HarnessSession, HarnessSignal, InteractionReply, NativeAdmission, NativeAgentOperation,
    NativeRefusal, OpenedSession, RestoreState, ResumeAccount, ResumeRef, SessionControl,
    TurnConfig, TurnInput, TurnOutcome,
};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{FallbackReason, RequestId, Session};

pub(crate) type Outbox = mpsc::Sender<CoreMsg>;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConversationAccount {
    pub conversation: String,
    pub account: ResumeAccount,
}

pub(crate) fn google_conversation_recoverable(session: &Session, conversation: &str) -> bool {
    let current = session.harness.as_str() == "antigravity"
        && session.provider_session_id.as_deref() == Some(conversation);
    let handed_off = session.handoff.as_ref().is_some_and(|handoff| {
        handoff.from.as_str() == "antigravity"
            && handoff.conversation.as_deref() == Some(conversation)
    });
    current || handed_off
}

pub(crate) struct Opening {
    pub expected_stamp: Option<String>,
    pub resume_required: bool,
    pub session: Session,
    pub resume: Option<ResumeRef>,
    pub fork_from: Option<ResumeRef>,
    pub rotation_target: Option<ResumeAccount>,
    pub config: TurnConfig,
    pub instructions: Option<String>,
    pub objectives_delivered: Option<String>,
    pub grant: Option<AgentGrant>,
    pub restore: Option<RestoreState>,
    pub media: Arc<dyn GeneratedMediaSink>,
    pub edits: EditGateSlot,
    pub process: u64,
    pub after: Option<CancellationToken>,
    pub after_park: Option<CancellationToken>,
    pub unwritten: Unwritten,
    pub ended: CancellationToken,
    pub stop: CancellationToken,
    pub leaf: bool,
    pub owner: OccupantOwner,
}

pub(crate) fn open(launcher: Arc<dyn SessionLauncher>, opening: Opening, outbox: Outbox) {
    let span = harness_span(&opening.session.id, Some(opening.session.harness.as_str()));
    let fut = async move {
        let Opening {
            expected_stamp,
            resume_required,
            session,
            resume,
            fork_from,
            rotation_target,
            config,
            instructions,
            objectives_delivered,
            grant,
            restore,
            media,
            edits,
            process,
            after,
            after_park,
            unwritten,
            ended,
            stop,
            owner,
            leaf,
        } = opening;
        for previous in [after, after_park].into_iter().flatten() {
            previous.cancelled().await;
        }
        let session_id = session.id.clone();
        let unwritten = unwritten.take(&session_id, session.harness);
        let launch = Launch {
            expected_stamp,
            resume_required,
            resume_empty: resume.is_some() && unwritten,
            resume,
            fork_from,
            rotation_target,
            config,
            instructions,
            objectives_delivered,
            grant,
            restore,
            media,
            edits,
            owner,
            leaf,
            stop,
        };
        let started = tokio::time::Instant::now();
        let started_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = {
            let session = session;
            #[cfg(test)]
            let _audit = crate::core::memory_tests::OpeningBlocks::record(&session);
            start(&*launcher, &session, launch).await
        };
        match outcome {
            Ok((opened, applied, login, resume_account)) => {
                if minicode_kernel::testing::pause_armed("sessions.open.before_report") {
                    let _ = tokio::task::spawn_blocking(|| {
                        minicode_kernel::testing::pause("sessions.open.before_report");
                    })
                    .await;
                }
                tracing::info!(
                    event = "harness.opened",
                    outcome = "ok",
                    process,
                    duration_ms = started_ms(),
                );
                let reported = outbox
                    .send(CoreMsg::Opened {
                        session_id: session_id.clone(),
                        process,
                        opened: Ok((
                            Arc::clone(&opened.session),
                            applied,
                            opened.continuity,
                            login,
                            resume_account,
                        )),
                    })
                    .await;
                if reported.is_err() {
                    opened.session.close().await;
                } else {
                    forward(opened.signals, session_id, process, &outbox).await;
                }
            }
            Err(failure) => {
                tracing::warn!(
                    event = "harness.opened",
                    outcome = "failed",
                    process,
                    auth_required = failure.auth_required(),
                    error_kind = failure.error_kind().as_deref(),
                    duration_ms = started_ms(),
                );
                let _ = outbox
                    .send(CoreMsg::Opened {
                        session_id,
                        process,
                        opened: Err(failure),
                    })
                    .await;
            }
        }
        ended.cancel();
    };
    tokio::spawn(fut.instrument(span));
}

pub(crate) fn harness_span(session_id: &str, harness: Option<&str>) -> tracing::Span {
    tracing::info_span!("harness", session_id, harness)
}

struct Launch {
    expected_stamp: Option<String>,
    resume_required: bool,
    resume: Option<ResumeRef>,
    fork_from: Option<ResumeRef>,
    rotation_target: Option<ResumeAccount>,
    resume_empty: bool,
    config: TurnConfig,
    instructions: Option<String>,
    objectives_delivered: Option<String>,
    grant: Option<AgentGrant>,
    restore: Option<RestoreState>,
    media: Arc<dyn GeneratedMediaSink>,
    edits: EditGateSlot,
    owner: OccupantOwner,
    leaf: bool,
    stop: CancellationToken,
}

async fn start(
    launcher: &dyn SessionLauncher,
    session: &Session,
    launch: Launch,
) -> Result<
    (
        OpenedSession,
        AppliedConfig,
        ProcessLogin,
        Option<ResumeAccount>,
    ),
    TurnOutcome,
> {
    let failed = |message: String, auth_required: bool| TurnOutcome::Failed {
        message,
        auth_required,
        unavailable: None,
    };
    let harness = launcher.harness(session.harness).ok_or_else(|| {
        let message = format!(
            "{} is not available on this machine",
            session.harness.as_str()
        );
        failed(message, false)
    })?;
    if launch.resume_required
        && (launch.expected_stamp.is_none()
            || launcher.idle_compaction_stamp(session) != launch.expected_stamp)
    {
        return Err(failed(
            "idle compaction provenance changed before open".into(),
            false,
        ));
    }
    let mut request = launcher
        .open_request(session, launch.resume, launch.owner)
        .await
        .map_err(|error| {
            let missing = error.reason.as_deref() == Some("harness_not_installed");
            failed(error.message, false)
                .with_unavailable(missing.then_some(FallbackReason::NotInstalled))
        })?;
    if launch.resume_required && launcher.idle_compaction_stamp(session) != launch.expected_stamp {
        return Err(failed(
            "idle compaction provenance changed during account binding".into(),
            false,
        ));
    }
    let resume_account = request
        .account
        .as_ref()
        .and_then(|binding| binding.resume.clone());
    if session.harness.as_str() == "antigravity"
        && let Some(target) = launch.rotation_target.as_ref()
    {
        if resume_account.as_ref() != Some(target) {
            return Err(failed(
                "The selected Google rotation account changed before continuation. A new turn was not started."
                    .into(),
                false,
            ));
        }
        request.resume = None;
        request.resume_required = false;
    }
    request.resume_required |= launch.resume_required;
    request.fork_from = if request.resume.is_none() {
        launch.fork_from
    } else {
        None
    };
    request.config = launch.config;
    request.instructions = launch.instructions;
    request.objectives_delivered = launch.objectives_delivered;
    request.grant = launch.grant;
    request.resume_empty =
        launch.resume_empty && request.resume.is_some() && !request.resume_required;
    request.restore = launch.restore;
    request.media = Some(launch.media);
    request.edits = launch.edits;
    request.disable_builtin_subagents |= launch.leaf;
    if launch.stop.is_cancelled() {
        return Err(TurnOutcome::Cancelled);
    }
    request.terminate = launch.stop.clone();
    let applied = AppliedConfig::of(&request);
    let login = request
        .account
        .as_ref()
        .map(|account| ProcessLogin {
            credential: account
                .usage
                .as_ref()
                .map(|usage| usage.identity.identity.clone()),
            account_id: account.account_id.clone(),
        })
        .unwrap_or_default();
    let opened = harness.open(request).await.map_err(|error| {
        if launch.stop.is_cancelled() {
            TurnOutcome::Cancelled
        } else {
            failed_by(&error.to_string(), Some(&error))
        }
    })?;
    Ok((opened, applied, login, resume_account))
}

#[cfg(test)]
#[test]
fn a_google_stamp_is_kept_while_a_switch_can_still_return_its_conversation() {
    use super::core::configure::switch_conversation;
    use minicode_protocol::sessions::{Block, TurnModel, UserBlock};
    let antigravity = HarnessId::new("antigravity");
    let codex = HarnessId::new("codex");
    let first = Block::User(UserBlock {
        id: "first".into(),
        turn_model: Some(TurnModel {
            harness: antigravity,
            id: "antigravity:gemini-3.5-flash".into(),
            name: "Gemini 3.5 Flash".into(),
        }),
        ..UserBlock::default()
    });
    let mut session = crate::core::fixtures::value("s", vec![first]).session;
    session.harness = antigravity;
    session.provider_session_id = Some("agy_1".into());
    assert!(google_conversation_recoverable(&session, "agy_1"));
    assert!(!google_conversation_recoverable(&session, "agy_0"));
    let mut switched = session.clone();
    switched.harness = codex;
    switch_conversation(&session, &mut switched, codex);
    assert_eq!(switched.provider_session_id, None);
    assert!(google_conversation_recoverable(&switched, "agy_1"));
    assert!(!google_conversation_recoverable(&switched, "agy_0"));
    let mut returned = switched.clone();
    returned.harness = antigravity;
    switch_conversation(&switched, &mut returned, antigravity);
    assert_eq!(returned.provider_session_id.as_deref(), Some("agy_1"));
    assert!(google_conversation_recoverable(&returned, "agy_1"));
    let mut accepted = switched;
    accepted.handoff = None;
    assert!(!google_conversation_recoverable(&accepted, "agy_1"));
    accepted.provider_session_id = Some("agy_1".into());
    assert!(!google_conversation_recoverable(&accepted, "agy_1"));
}

#[cfg(test)]
#[test]
fn a_saved_conversation_account_round_trips_and_rejects_malformed_shapes() {
    let saved = serde_json::json!({
        "conversation": "agy_1",
        "account": { "id": "A", "generation": "g" },
    });
    let read: ConversationAccount = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(
        read.account,
        ResumeAccount {
            id: "A".into(),
            generation: "g".into(),
        }
    );
    assert_eq!(serde_json::to_value(&read).unwrap(), saved);
    for unreadable in [
        serde_json::json!({ "conversation": "agy_2", "account": "machine" }),
        serde_json::json!({ "conversation": "agy_3", "account": { "id": "A" } }),
        serde_json::json!({ "conversation": "agy_3" }),
    ] {
        assert!(serde_json::from_value::<ConversationAccount>(unreadable).is_err());
    }
}

pub(crate) fn failed_by(message: &str, cause: Option<&HarnessError>) -> TurnOutcome {
    match cause {
        Some(cause) => TurnOutcome::FailedBy {
            message: message.to_owned(),
            cause: cause.clone(),
        },
        None => TurnOutcome::Failed {
            message: message.to_owned(),
            auth_required: false,
            unavailable: None,
        },
    }
}

async fn forward(
    mut signals: mpsc::Receiver<HarnessSignal>,
    session_id: String,
    process: u64,
    outbox: &Outbox,
) {
    while let Some(signal) = signals.recv().await {
        let exited = matches!(signal, HarnessSignal::Exited { .. });
        let forwarded = outbox
            .send(CoreMsg::Signal {
                session_id: session_id.clone(),
                process,
                signal,
            })
            .await;
        if forwarded.is_err() {
            return;
        }
        if exited {
            break;
        }
    }
    let _ = outbox
        .send(CoreMsg::Gone {
            session_id,
            process,
        })
        .await;
}

pub(crate) fn submit(
    harness: Arc<dyn HarnessSession>,
    input: TurnInput,
    stop: CancellationToken,
    session_id: String,
    process: u64,
    outbox: Outbox,
) {
    let run_id = input.run_id.clone();
    let work = async move {
        minicode_kernel::testing::pause_each("sessions.before_submit_poll");
        harness.submit_with_stop(input, stop).await
    };
    answer(
        work,
        outbox,
        |lost| Admission::Unknown { reason: lost },
        move |admission| CoreMsg::Submitted {
            session_id,
            process,
            run_id,
            admission,
        },
    );
}

pub(crate) fn steer(
    harness: Arc<dyn HarnessSession>,
    input: minicode_harness::api::SteerInput,
    session_id: String,
    run_id: String,
    outbox: Outbox,
) {
    answer(
        async move { harness.steer(input).await },
        outbox,
        |reason| Ok(Admission::Unknown { reason }),
        move |outcome| CoreMsg::Steered {
            session_id,
            run_id,
            outcome,
        },
    );
}

pub(crate) fn safe_input(
    harness: Arc<dyn HarnessSession>,
    id: String,
    input: minicode_harness::api::SteerInput,
    session_id: String,
    outbox: Outbox,
) {
    let native_id = id.clone();
    answer(
        async move { harness.safe_input(native_id, input).await },
        outbox,
        |reason| minicode_harness::api::InputWrite::Unknown { reason },
        move |outcome| CoreMsg::SafeInputWritten {
            session_id,
            id,
            outcome,
        },
    );
}

pub(crate) fn control(
    harness: Arc<dyn HarnessSession>,
    op: SessionControl,
    outbox: Outbox,
    lost: impl FnOnce(String) -> Result<ControlOutcome, HarnessError> + Send + 'static,
    report: impl FnOnce(Result<ControlOutcome, HarnessError>) -> CoreMsg + Send + 'static,
) {
    let work = async move { harness.control(op).await };
    answer(work, outbox, lost, report);
}

fn answer<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
    outbox: Outbox,
    lost: impl FnOnce(String) -> T + Send + 'static,
    report: impl FnOnce(T) -> CoreMsg + Send + 'static,
) {
    let report = Arc::new(Mutex::new(Some(report)));
    let (taken, sender) = (Arc::clone(&report), outbox.clone());
    let task = tokio::spawn(
        async move {
            let answer = work.await;
            if let Some(report) = take(&taken) {
                let _ = sender.send(report(answer)).await;
            }
        }
        .in_current_span(),
    );
    tokio::spawn(async move {
        let Err(error) = task.await else {
            return;
        };
        let Some(report) = take(&report) else {
            return;
        };
        let why = if error.is_panic() {
            "the harness call panicked"
        } else {
            "the harness call was cancelled"
        };
        tracing::error!(
            event = "sessions.handover",
            subsystem = "sessions",
            outcome = "error",
            error_kind = minicode_kernel::cause::joined(error.is_panic()).0,
            "{why}; its outcome is unknown"
        );
        let answer = lost(format!(
            "{why}; whether the harness got the input is unknown"
        ));
        let _ = outbox.send(report(answer)).await;
    });
}

fn take<F>(slot: &Mutex<Option<F>>) -> Option<F> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

pub(crate) fn close(harness: Arc<dyn HarnessSession>) {
    tokio::spawn(async move {
        harness.close().await;
    });
}

pub(crate) fn respond(
    harness: Arc<dyn HarnessSession>,
    request: RequestId,
    reply: InteractionReply,
    session_id: String,
    process: u64,
    record: Option<crate::effects::AnchoredQuestionAnswer>,
    outbox: Outbox,
) {
    tokio::spawn(async move {
        let accepted = match harness.respond(request, reply).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.respond",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "the harness did not take the answer: {error}"
                );
                false
            }
        };
        let _ = outbox
            .send(CoreMsg::Responded {
                session_id,
                process,
                record: accepted.then_some(record).flatten(),
            })
            .await;
    });
}

pub(crate) fn native_respond(
    harness: Arc<dyn HarnessSession>,
    session_id: String,
    operation_id: String,
    request: RequestId,
    reply: InteractionReply,
    record: Option<crate::effects::AnchoredQuestionAnswer>,
    outbox: Outbox,
) {
    tokio::spawn(async move {
        let admission = match harness.respond(request, reply).await {
            Ok(()) => NativeAdmission::Accepted,
            Err(HarnessError::Closed) => NativeAdmission::Refused {
                reason: NativeRefusal::Unavailable,
                message: "the session's process closed".to_owned(),
            },
            Err(error) => NativeAdmission::Uncertain {
                message: error.to_string(),
            },
        };
        let _ = outbox
            .send(CoreMsg::NativeAdmitted {
                session_id,
                operation_id,
                admission,
                record: record.map(crate::native::AdmissionRecord::Answer),
            })
            .await;
    });
}

pub(crate) fn native(
    harness: Arc<dyn HarnessSession>,
    session_id: String,
    operation: NativeAgentOperation,
    submitted: crate::native::Submitted,
    outbox: Outbox,
) {
    tokio::spawn(async move {
        let operation_id = operation.operation_id.clone();
        let admission = match harness.native_agents() {
            Some(control) => control.execute(operation).await,
            None => NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "the harness offers no control over its subagents".to_owned(),
            },
        };
        let _ = outbox
            .send(CoreMsg::NativeAdmitted {
                session_id,
                operation_id,
                admission,
                record: Some(crate::native::AdmissionRecord::Operation(submitted)),
            })
            .await;
    });
}

pub(crate) fn interrupt(
    harness: Arc<dyn HarnessSession>,
    session_id: String,
    process: u64,
    run_id: Option<String>,
    outbox: Outbox,
) {
    tokio::spawn(async move {
        minicode_kernel::testing::pause("sessions.before_interrupt");
        let result = harness.interrupt_work(run_id.as_deref()).await;
        minicode_kernel::testing::pause("sessions.after_interrupt");
        if let Err(error) = result {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.interrupt",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                turn_id = run_id.as_deref(),
                "the harness refused the interrupt: {error}"
            );
            let _ = outbox
                .send(CoreMsg::InterruptRefused {
                    session_id,
                    process,
                    run_id,
                })
                .await;
        }
    });
}

pub(crate) struct Parking {
    pub session_id: String,
    pub process: u64,
    pub harness: HarnessId,
    pub unwritten: Unwritten,
    pub parked: CancellationToken,
}

pub(crate) fn park(harness: Arc<dyn HarnessSession>, parking: Parking, outbox: Outbox) {
    let Parking {
        session_id,
        process,
        harness: harness_id,
        unwritten,
        parked,
    } = parking;
    tokio::spawn(async move {
        let receipt = harness.park().await;
        unwritten.parked(&session_id, harness_id, receipt.empty);
        parked.cancel();
        let _ = outbox
            .send(CoreMsg::Parked {
                session_id,
                process,
                resume: receipt.resume,
            })
            .await;
    });
}
