use super::checks::{is_exited, provider_turn, question_asked};
use super::*;

impl Suite<'_> {
    pub(super) async fn turn(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Turn;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract turn");
        let (session, process, mut stream) = self.open(case, fixture.request).await?.stream();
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
        self.check_stream(case, &stream.signals(), ended, Some(1))?;
        self.check_gone(
            case,
            Invariant::CloseLeavesNoDescendant,
            process.as_ref(),
            fixture.fake_log.as_deref(),
        )
        .await
    }

    pub(super) async fn crash(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Crash;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract crash");
        let (session, _, mut stream) = self.open(case, fixture.request).await?.stream();
        self.submit_accepted(case, session.as_ref(), input).await?;
        let exited = stream
            .wait(self.timeout, |seen| {
                seen.ended || seen.signals.iter().any(is_exited)
            })
            .await;
        if !exited {
            return Err(violation(
                case,
                Invariant::DeathFailsTurn,
                format!(
                    "no Exited within {:?} though the process dies mid-turn",
                    self.timeout
                ),
            ));
        }
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        let signals = stream.signals();
        let outcome = signals.iter().rev().find_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome),
            _ => None,
        });
        match outcome {
            Some(TurnOutcome::Failed { .. }) => {}
            Some(other) => {
                return Err(violation(
                    case,
                    Invariant::DeathFailsTurn,
                    format!("the turn the process died in settled {other:?}, not Failed"),
                ));
            }
            None => {
                return Err(violation(
                    case,
                    Invariant::DeathFailsTurn,
                    "the process died mid-turn and no TurnSettled came".into(),
                ));
            }
        }
        self.check_stream(case, &signals, ended, Some(1))?;
        self.checked(Invariant::DeathFailsTurn);
        Ok(())
    }

    pub(super) async fn flood(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Flood;
        let terminate = fixture.request.terminate.clone();
        let _terminate_on_return = terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract flood");
        let opened = self.open(case, fixture.request).await?;
        self.submit_accepted(case, opened.session.as_ref(), input)
            .await?;
        if !self.wait_full(&opened.signals).await {
            return Err(setup(
                case,
                format!(
                    "the signal channel never filled: {} of {} queued after {:?}",
                    opened.signals.len(),
                    opened.signals.max_capacity(),
                    self.timeout
                ),
            ));
        }
        terminate.cancel();
        self.check_gone(
            case,
            Invariant::TerminateWhileFull,
            opened.process.as_ref(),
            fixture.fake_log.as_deref(),
        )
        .await?;
        let (session, _, mut stream) = opened.stream();
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        self.check_stream(case, &stream.signals(), ended, Some(1))
    }

    pub(super) async fn unacknowledged(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        const INPUT: &str = "contract unacknowledged";
        let case = Case::Unacknowledged;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, INPUT);
        let (session, _, mut stream) = self.open(case, fixture.request).await?.stream();
        let admission = tokio::time::timeout(self.timeout, session.submit(input))
            .await
            .ok();
        if admission == Some(Admission::Accepted) {
            return Err(violation(
                case,
                Invariant::WriteIsNotAcceptance,
                "submit returned Accepted though the process never acknowledged the input".into(),
            ));
        }
        self.checked(Invariant::WriteIsNotAcceptance);
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        self.check_stream(case, &stream.signals(), ended, None)?;
        match (admission, fixture.fake_log) {
            (Some(Admission::Unknown { .. }), Some(log)) => {
                let deliveries = read_log(case, &log)?
                    .iter()
                    .filter(|record| match record {
                        FakeLogRecord::Stdin { stdin, .. } => stdin.contains(INPUT),
                        FakeLogRecord::Http { http, .. } => http.body.to_string().contains(INPUT),
                        FakeLogRecord::Started { .. }
                        | FakeLogRecord::Grandchild { .. }
                        | FakeLogRecord::Ignored { .. } => false,
                    })
                    .count();
                if deliveries > 1 {
                    return Err(violation(
                        case,
                        Invariant::UnknownNotResent,
                        format!("the input was delivered {deliveries} times"),
                    ));
                }
                self.checked(Invariant::UnknownNotResent);
            }
            (Some(Admission::Unknown { .. }), None) => self.skip(
                case,
                Invariant::UnknownNotResent,
                "no fake log to count deliveries",
            ),
            _ => self.skip(
                case,
                Invariant::UnknownNotResent,
                "the fixture's submit didn't return Unknown",
            ),
        }
        Ok(())
    }

    pub(super) async fn steer(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Steer;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract steer");
        let (session, _, mut stream) = self.open(case, fixture.request).await?.stream();
        self.submit_accepted(case, session.as_ref(), input).await?;
        self.wait_running(case, &mut stream, "steer").await?;
        let steer = SteerInput {
            text: "contract steer more".into(),
            attachments: Vec::new(),
        };
        match tokio::time::timeout(self.timeout, session.steer(steer)).await {
            Ok(Ok(Admission::Accepted)) => {}
            Ok(other) => {
                return Err(setup(
                    case,
                    format!("the fixture's steer returned {other:?}; the case needs Accepted"),
                ));
            }
            Err(_) => {
                return Err(setup(
                    case,
                    format!("steer didn't return within {:?}", self.timeout),
                ));
            }
        }
        self.settled(
            case,
            &mut stream,
            Invariant::TurnSettlesOnce,
            "an accepted submit and steer",
        )
        .await?;
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        let signals = stream.signals();
        let settled = signals.iter().filter(|s| is_settled(s)).count();
        if settled > 1 {
            return Err(violation(
                case,
                Invariant::SteerAddsNoTurn,
                format!("an accepted submit and an accepted steer got {settled} TurnSettled"),
            ));
        }
        self.checked(Invariant::SteerAddsNoTurn);
        self.check_stream(case, &signals, ended, Some(1))
    }

    pub(super) async fn compact(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Compact;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let compact = SessionControl::Compact {
            config: fixture.request.config.clone(),
            instructions: None,
            objectives: None,
        };
        let (session, _, mut stream) = self.open(case, fixture.request).await?.stream();
        match tokio::time::timeout(self.timeout, session.control(compact)).await {
            Ok(Ok(ControlOutcome::Compaction(Admission::Accepted))) => {}
            Ok(other) => {
                return Err(setup(
                    case,
                    format!(
                        "the fixture's compaction returned {other:?}; the case needs Compaction(Accepted)"
                    ),
                ));
            }
            Err(_) => {
                return Err(setup(
                    case,
                    format!("control didn't return within {:?}", self.timeout),
                ));
            }
        }
        self.settled(
            case,
            &mut stream,
            Invariant::CompactIsOneTurn,
            "an accepted compaction",
        )
        .await?;
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        let signals = stream.signals();
        let settled = signals.iter().filter(|s| is_settled(s)).count();
        if settled != 1 {
            return Err(violation(
                case,
                Invariant::CompactIsOneTurn,
                format!("an accepted compaction got {settled} TurnSettled"),
            ));
        }
        self.checked(Invariant::CompactIsOneTurn);
        self.check_stream(case, &signals, ended, Some(1))
    }

    pub(super) async fn question(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Question;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract question");
        let (session, _, mut stream) = self.open(case, fixture.request).await?.stream();
        self.submit_accepted(case, session.as_ref(), input).await?;
        stream
            .wait(self.timeout, |seen| {
                seen.ended
                    || seen
                        .signals
                        .iter()
                        .any(|s| is_settled(s) || question_asked(s).is_some())
            })
            .await;
        let signals = stream.signals();
        let Some(request) = signals.iter().find_map(question_asked) else {
            return Err(setup(
                case,
                format!(
                    "the case needs a QuestionAsked, and within {:?} the turn showed {signals:?}",
                    self.timeout
                ),
            ));
        };
        let skip = InteractionReply::Answer(UserQuestionReply::Skipped);
        match tokio::time::timeout(self.timeout, session.respond(request, skip)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(setup(
                    case,
                    format!("the fixture's question couldn't be answered: {error}"),
                ));
            }
            Err(_) => {
                return Err(setup(
                    case,
                    format!("respond didn't return within {:?}", self.timeout),
                ));
            }
        }
        self.settled(
            case,
            &mut stream,
            Invariant::TurnSettlesOnce,
            "an answered question",
        )
        .await?;
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        self.check_stream(case, &stream.signals(), ended, Some(1))
    }

    pub(super) fn access(&mut self, fixtures: &ContractFixtures) -> Result<(), ContractError> {
        let descriptor = self.harness.descriptor();
        let enforced = &descriptor.capabilities.access_modes;
        let broken =
            |detail: String| violation(Case::Descriptor, Invariant::AccessEnforced, detail);
        for mode in RUNTIME_MODES {
            let applied: Vec<RuntimeMode> = descriptor
                .access_fallbacks
                .iter()
                .filter(|(picked, _)| *picked == mode)
                .map(|(_, applied)| *applied)
                .collect();
            match (enforced.contains(&mode), applied.as_slice()) {
                (true, []) => {}
                (false, [applied]) if enforced.contains(applied) => {}
                (true, _) => {
                    return Err(broken(format!(
                        "{mode:?} is enforced and also has access_fallbacks {applied:?}"
                    )));
                }
                (false, []) => {
                    return Err(broken(format!(
                        "{mode:?} is neither enforced ({enforced:?}) nor in access_fallbacks"
                    )));
                }
                (false, [applied]) => {
                    return Err(broken(format!(
                        "{mode:?} falls back to {applied:?}, which isn't enforced either ({enforced:?})"
                    )));
                }
                (false, _) => {
                    return Err(broken(format!(
                        "{mode:?} has {} access_fallbacks entries: {applied:?}",
                        applied.len()
                    )));
                }
            }
        }
        let opened = [
            (Case::Turn, Some(&fixtures.turn)),
            (Case::Crash, Some(&fixtures.crash)),
            (Case::Flood, Some(&fixtures.flood)),
            (Case::Unacknowledged, fixtures.unacknowledged.as_ref()),
            (Case::Steer, fixtures.steer.as_ref()),
            (Case::Compact, fixtures.compact.as_ref()),
            (Case::Question, fixtures.question.as_ref()),
            (Case::Rewind, fixtures.rewind.as_ref()),
            (Case::Park, fixtures.park.as_ref()),
            (Case::Resume, fixtures.resume.as_ref()),
            (Case::LostResume, fixtures.lost_resume.as_ref()),
            (
                Case::Config,
                fixtures.config.as_ref().map(|config| &config.fixture),
            ),
            (Case::Environment, fixtures.environment.as_ref()),
        ];
        let config_turns = fixtures
            .config
            .iter()
            .flat_map(|config| &config.turns)
            .map(|(config, _)| (Case::Config, config.runtime_mode));
        let modes = opened
            .into_iter()
            .filter_map(|(case, fixture)| Some((case, fixture?.request.config.runtime_mode)))
            .chain(config_turns);
        for (case, mode) in modes {
            if !enforced.contains(&mode) {
                return Err(violation(
                    case,
                    Invariant::AccessEnforced,
                    format!(
                        "the fixture opens with {mode:?}, which the harness doesn't enforce ({enforced:?})"
                    ),
                ));
            }
        }
        self.checked(Invariant::AccessEnforced);
        Ok(())
    }

    pub(super) async fn rewind(&mut self, fixture: Fixture) -> Result<(), ContractError> {
        let case = Case::Rewind;
        let _terminate_on_return = fixture.request.terminate.clone().drop_guard();
        let input = prompt(&fixture, "contract rewind");
        let (session, _, mut stream) = self.open(case, fixture.request).await?.stream();
        self.submit_accepted(case, session.as_ref(), input).await?;
        self.wait_running(case, &mut stream, "rewind").await?;
        let running = SessionControl::Rewind {
            provider_turn_id: provider_turn(&stream.signals()),
        };
        match tokio::time::timeout(self.timeout, session.control(running)).await {
            Ok(Err(_)) => {}
            Ok(Ok(outcome)) => {
                return Err(violation(
                    case,
                    Invariant::RewindOnlyWhileIdle,
                    format!("control(Rewind) while the turn ran returned {outcome:?}"),
                ));
            }
            Err(_) => {
                return Err(violation(
                    case,
                    Invariant::RewindOnlyWhileIdle,
                    format!(
                        "control(Rewind) while the turn ran didn't fail within {:?}",
                        self.timeout
                    ),
                ));
            }
        }
        self.settled(
            case,
            &mut stream,
            Invariant::TurnSettlesOnce,
            "an accepted submit",
        )
        .await?;
        let idle = SessionControl::Rewind {
            provider_turn_id: provider_turn(&stream.signals()),
        };
        match tokio::time::timeout(self.timeout, session.control(idle)).await {
            Ok(Ok(ControlOutcome::Rewound { .. })) => {}
            Ok(other) => {
                return Err(violation(
                    case,
                    Invariant::RewindOnlyWhileIdle,
                    format!("control(Rewind) after TurnSettled returned {other:?}, not Rewound"),
                ));
            }
            Err(_) => {
                return Err(violation(
                    case,
                    Invariant::RewindOnlyWhileIdle,
                    format!(
                        "control(Rewind) after TurnSettled didn't return within {:?}",
                        self.timeout
                    ),
                ));
            }
        }
        self.checked(Invariant::RewindOnlyWhileIdle);
        self.close(case, session.as_ref()).await?;
        drop(session);
        let ended = stream.wait(self.timeout, |seen| seen.ended).await;
        self.check_stream(case, &stream.signals(), ended, Some(1))
    }
}
