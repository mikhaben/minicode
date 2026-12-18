use super::*;

pub struct CaptureScenario {
    pub fixture: Fixture,
    pub path: PathBuf,
    pub actions: Vec<CaptureAction>,
    pub errors: Vec<HarnessEvent>,
    pub outcomes: Vec<TurnOutcome>,
    pub completion_point: PathBuf,
    pub timeout: Duration,
}

pub enum CaptureAction {
    Submit(TurnInput),
    Steer(SteerInput),
    Interrupt,
    Compact {
        config: TurnConfig,
        instructions: Option<String>,
    },
    Rewind,
    Reply(InteractionReply),
    Settled(usize),
    ToolStarted,
    Checkpoint {
        reached: PathBuf,
        release: PathBuf,
    },
}

pub async fn replay_capture(
    harness: &dyn Harness,
    scenario: CaptureScenario,
) -> Result<ContractReport, ContractError> {
    let case = Case::Capture;
    scenario::load(&scenario.path).map_err(|error| setup(case, error.to_string()))?;
    if scenario.outcomes.is_empty() {
        return Err(setup(case, "capture needs expected settlements".into()));
    }
    let mut suite = Suite {
        harness,
        timeout: scenario.timeout,
        report: ContractReport::default(),
    };
    let fixture = scenario.fixture;
    let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
    let (session, process, mut stream) = suite.open(case, fixture.request).await?.stream();
    let mut accepted = 0;
    let mut replied = HashSet::new();
    for action in scenario.actions {
        match action {
            CaptureAction::Submit(input) => {
                suite.submit_accepted(case, session.as_ref(), input).await?;
                accepted += 1;
            }
            CaptureAction::Steer(input) => {
                match tokio::time::timeout(suite.timeout, session.steer(input)).await {
                    Ok(Ok(Admission::Accepted)) => {}
                    other => {
                        return Err(setup(
                            case,
                            format!("capture steer was not accepted: {other:?}"),
                        ));
                    }
                }
                suite.checked(Invariant::SteerAddsNoTurn);
            }
            CaptureAction::Interrupt => {
                match tokio::time::timeout(suite.timeout, session.interrupt()).await {
                    Ok(Ok(())) => {}
                    other => {
                        return Err(setup(case, format!("capture interrupt failed: {other:?}")));
                    }
                }
            }
            CaptureAction::Compact {
                config,
                instructions,
            } => {
                match tokio::time::timeout(
                    suite.timeout,
                    session.control(SessionControl::Compact {
                        config,
                        instructions,
                        objectives: None,
                    }),
                )
                .await
                {
                    Ok(Ok(ControlOutcome::Compaction(Admission::Accepted))) => accepted += 1,
                    other => {
                        return Err(setup(
                            case,
                            format!("capture compact was not accepted: {other:?}"),
                        ));
                    }
                }
                suite.checked(Invariant::CompactIsOneTurn);
            }
            CaptureAction::Rewind => {
                match tokio::time::timeout(
                    suite.timeout,
                    session.control(SessionControl::Rewind {
                        provider_turn_id: None,
                    }),
                )
                .await
                {
                    Ok(Ok(ControlOutcome::Rewound { .. })) => {}
                    other => {
                        return Err(setup(
                            case,
                            format!("capture rewind was not confirmed: {other:?}"),
                        ));
                    }
                }
            }
            CaptureAction::Reply(reply) => {
                let is_approval = matches!(reply, InteractionReply::Approval(_));
                let mut request = None;
                let found = stream
                    .wait(suite.timeout, |seen| {
                        request = seen.signals.iter().find_map(|signal| match signal {
                            HarnessSignal::Event(HarnessEvent::ApprovalRequested {
                                request_id,
                                ..
                            }) if is_approval && !replied.contains(request_id) => {
                                Some(request_id.clone())
                            }
                            HarnessSignal::Event(HarnessEvent::QuestionAsked {
                                request_id,
                                ..
                            }) if !is_approval && !replied.contains(request_id) => {
                                Some(request_id.clone())
                            }
                            _ => None,
                        });
                        request.is_some() || seen.ended
                    })
                    .await;
                let Some(request) = request.filter(|_| found) else {
                    return Err(setup(case, "capture reply had no pending request".into()));
                };
                replied.insert(request.clone());
                match tokio::time::timeout(suite.timeout, session.respond(request, reply)).await {
                    Ok(Ok(())) => {}
                    other => return Err(setup(case, format!("capture reply failed: {other:?}"))),
                }
            }
            CaptureAction::Settled(count) => {
                let settled = stream
                    .wait(suite.timeout, |seen| {
                        seen.ended || seen.signals.iter().filter(|s| is_settled(s)).count() >= count
                    })
                    .await;
                if !settled || stream.signals().iter().filter(|s| is_settled(s)).count() < count {
                    return Err(violation(
                        case,
                        Invariant::TurnSettlesOnce,
                        format!(
                            "capture expected {count} settlements: {:?}",
                            stream.signals()
                        ),
                    ));
                }
            }
            CaptureAction::ToolStarted => {
                if !stream
                    .wait(suite.timeout, |seen| {
                        seen.signals.iter().any(|signal| {
                            matches!(
                                signal,
                                HarnessSignal::Event(HarnessEvent::ToolStarted { .. })
                            )
                        })
                    })
                    .await
                {
                    return Err(setup(
                        case,
                        "capture did not start its tool before interrupt".into(),
                    ));
                }
            }
            CaptureAction::Checkpoint { reached, release } => {
                wait_capture_point(case, &reached, suite.timeout).await?;
                std::fs::write(&release, b"")
                    .map_err(|error| setup(case, format!("capture release: {error}")))?;
            }
        }
    }
    if accepted != scenario.outcomes.len() {
        return Err(setup(
            case,
            format!(
                "{accepted} accepted turns, {} recorded outcomes",
                scenario.outcomes.len()
            ),
        ));
    }
    let reached = tokio::time::timeout(suite.timeout, async {
        while !scenario.completion_point.is_file() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    if reached.is_err() {
        return Err(setup(
            case,
            format!(
                "capture did not reach its last step: {}",
                scenario.path.display()
            ),
        ));
    }
    stream
        .wait(suite.timeout, |seen| {
            seen.ended || prompted_outcomes(&seen.signals).len() >= scenario.outcomes.len()
        })
        .await;
    let outcomes = prompted_outcomes(&stream.signals());
    if outcomes != scenario.outcomes {
        return Err(violation(
            case,
            Invariant::TurnSettlesOnce,
            format!(
                "captured outcomes {:?}, integration outcomes {outcomes:?}",
                scenario.outcomes
            ),
        ));
    }
    suite.close(case, session.as_ref()).await?;
    drop(session);
    let ended = stream.wait(suite.timeout, |seen| seen.ended).await;
    let signals = stream.signals();
    let errors: Vec<_> = signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event @ HarnessEvent::Error { .. }) => Some(event.clone()),
            _ => None,
        })
        .collect();
    if errors != scenario.errors {
        return Err(setup(
            case,
            format!(
                "unexpected capture errors: {errors:?}; expected {:?}",
                scenario.errors
            ),
        ));
    }
    suite.check_stream(case, &signals, ended, Some(scenario.outcomes.len()))?;
    suite
        .check_gone(
            case,
            Invariant::CloseLeavesNoDescendant,
            process.as_ref(),
            fixture.fake_log.as_deref(),
        )
        .await?;
    suite.report.signals = signals;
    Ok(suite.report)
}

fn prompted_outcomes(signals: &[HarnessSignal]) -> Vec<TurnOutcome> {
    let mut self_started = false;
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::TurnStarted { .. } => {
                self_started = true;
                None
            }
            HarnessSignal::TurnSettled { outcome } => {
                (!std::mem::take(&mut self_started)).then(|| outcome.clone())
            }
            _ => None,
        })
        .collect()
}

async fn wait_capture_point(
    case: Case,
    point: &Path,
    timeout: Duration,
) -> Result<(), ContractError> {
    tokio::time::timeout(timeout, async {
        while !point.is_file() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .map_err(|_| setup(case, format!("capture never reached {}", point.display())))
}
