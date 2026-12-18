use super::*;
use minicode_protocol::sessions::{TurnQuota, TurnQuotaReason};

pub(crate) fn on_signal(
    state: &mut CoreState,
    session_id: &str,
    run_id: &str,
    signal: &HarnessSignal,
    now: i64,
) -> Decision {
    let auto_resume_at_reset = state.auto_resume_at_reset;
    let refused_account = state.refused_account.take();
    let Some(current) = state.sessions.get_mut(session_id) else {
        return Decision::default();
    };
    match signal {
        HarnessSignal::Bound {
            resume, transcript, ..
        } => {
            let session = &mut current.value.session;
            let transcript = transcript.as_ref().map(|path| path.display().to_string());
            let same = session.provider_session_id.as_ref() == Some(&resume.0);
            if !same {
                current.objectives_delivered =
                    objectives::derived(current.objectives_delivered.take());
            }
            if same && (transcript.is_none() || session.provider_transcript == transcript) {
                return Decision::default();
            }
            session.provider_session_id = Some(resume.0.clone());
            session.provider_transcript = transcript;
            current.pending.fields = true;
            saves_now()
        }
        HarnessSignal::Event(event) => {
            if let HarnessEvent::ObjectivesDelivered { hash } = event {
                if current.objectives_delivered == *hash {
                    return Decision::default();
                }
                current.objectives_delivered.clone_from(hash);
                current.pending.fields = true;
                return saves_quietly();
            }
            if !runs(current, run_id) && !outlives_turns(&current.value.session, event) {
                return Decision::default();
            }
            let stop_refusal = stop_refusal(current, run_id, event);
            let event = stop_refusal.as_ref().unwrap_or(event);
            let changed = apply_harness_event(&mut current.value.session, event);
            let stamped = if runs(current, run_id) {
                if !changed.is_empty() {
                    rearm_carried_resume(current, event, auto_resume_at_reset, now);
                }
                record_quota(current, run_id, event, refused_account)
            } else {
                false
            };
            if changed.is_empty() {
                return if stamped {
                    saves_now()
                } else {
                    Decision::default()
                };
            }
            if let Some(run) = current.run.as_mut() {
                match event {
                    HarnessEvent::Error {
                        message,
                        continues: false,
                        auth_required,
                        unavailable,
                    } => {
                        run.failure = Some(message.clone());
                        let signed_out = auth_required.then_some(FallbackReason::SignIn);
                        if *auth_required
                            && let Some(limit) = current.value.session.usage_limit.as_mut()
                        {
                            limit.resume_at_reset = false;
                            current.unknown_reset_auto_guard = false;
                        }
                        if !matches!(
                            run.unavailable,
                            Some(FallbackReason::UsageLimit | FallbackReason::Billing)
                        ) && let Some(reason) = unavailable.or(signed_out)
                        {
                            run.unavailable = Some(reason);
                        }
                    }
                    HarnessEvent::UsageLimited { .. } => {
                        run.unavailable = Some(FallbackReason::UsageLimit);
                    }
                    HarnessEvent::AccountBlocked { .. } => {
                        run.unavailable = Some(FallbackReason::Billing);
                        current.unknown_reset_auto_guard = false;
                    }
                    _ => {}
                }
            }
            current.pending.merge(changed);
            if !runs(current, run_id)
                && matches!(
                    event,
                    HarnessEvent::Context { .. } | HarnessEvent::ContextUnknown
                )
            {
                saves_quietly()
            } else if batched(event) {
                Decision {
                    next: None,
                    effects: vec![Effect::ScheduleFlush],
                }
            } else {
                saves_now()
            }
        }
        HarnessSignal::TurnSettled { outcome } if runs(current, run_id) => {
            let accepted = stamp_turn(state, session_id, run_id, |turn| {
                if turn.dispatched_at.is_some() {
                    turn.accepted_at.get_or_insert(now);
                }
            });
            if accepted {
                hand_over(state, session_id, run_id);
            }
            settle(state, session_id, outcome, now)
        }
        HarnessSignal::TurnStarted { wake } => adopt_wake(state, session_id, wake, now),
        HarnessSignal::InputLifecycle { .. }
        | HarnessSignal::InputCapability { .. }
        | HarnessSignal::ExecutionState { .. }
        | HarnessSignal::TurnSettled { .. }
        | HarnessSignal::Exited { .. }
        | HarnessSignal::NativeAgent(_)
        | HarnessSignal::BackgroundFinished { .. } => Decision::default(),
    }
}

pub(crate) fn check_model(
    state: &CoreState,
    harness: HarnessId,
    model: &str,
) -> Result<(), SessionError> {
    let Some((prefix, native)) = model.trim().split_once(':') else {
        return Ok(());
    };
    if prefix == harness.as_str() {
        return if native.trim().is_empty() {
            Err(SessionError::ModelMissing(model.to_owned()))
        } else {
            Ok(())
        };
    }
    if state.harnesses.keys().any(|known| known.as_str() == prefix) {
        return Err(SessionError::ModelOfOtherHarness {
            model: model.to_owned(),
            harness,
        });
    }
    Ok(())
}

fn record_quota(
    current: &mut SessionState,
    run_id: &str,
    event: &HarnessEvent,
    account_id: Option<String>,
) -> bool {
    let quota = match event {
        HarnessEvent::UsageLimited { resets_at, window } => TurnQuota {
            reason: TurnQuotaReason::UsageLimit,
            account_id,
            window: *window,
            resets_at: *resets_at,
            resume_at_reset: current
                .value
                .session
                .usage_limit
                .as_ref()
                .map(|limit| limit.resume_at_reset),
            account_block: None,
        },
        HarnessEvent::AccountBlocked { reason } => TurnQuota {
            reason: TurnQuotaReason::AccountBlocked,
            account_id,
            window: None,
            resets_at: None,
            resume_at_reset: Some(false),
            account_block: Some(*reason),
        },
        _ => return false,
    };
    stamp_current_turn(current, run_id, |turn| turn.quota = Some(quota))
}

fn rearm_carried_resume(
    current: &mut SessionState,
    event: &HarnessEvent,
    auto_resume_at_reset: bool,
    now: i64,
) {
    let HarnessEvent::UsageLimited { resets_at, .. } = event else {
        return;
    };
    let eligible_run = current
        .run
        .as_ref()
        .is_some_and(|run| !run.cancelled && !run.disarmed_by_owner);
    let armed_by_owner = current.run.as_ref().is_some_and(|run| run.armed_by_owner);
    let carried = eligible_run && current.run.as_ref().is_some_and(|run| run.resumes_at_reset);
    let auto_arm = auto_resume_at_reset
        && eligible_run
        && current.value.app == AppId::MINICODE
        && !current.value.archived
        && current.value.session.inbox_ask.is_none()
        && !crate::core::idle_compaction::maintenance(&current.value);
    current.unknown_reset_auto_guard = false;
    if let Some(limit) = current.value.session.usage_limit.as_mut()
        && (carried || auto_arm)
        && resets_at.is_none_or(|resets_at| resets_at > now)
    {
        limit.resume_at_reset = true;
        current.unknown_reset_auto_guard = resets_at.is_none() && !armed_by_owner;
    }
}

fn stop_refusal(
    current: &SessionState,
    run_id: &str,
    event: &HarnessEvent,
) -> Option<HarnessEvent> {
    let HarnessEvent::ApprovalResolved {
        request_id,
        decision: ApprovalDecision::Deny,
    } = event
    else {
        return None;
    };
    let stopping = runs(current, run_id) && current.run.as_ref().is_some_and(|run| run.cancelled);
    (stopping && awaits_approval(&current.value.session.blocks, &request_id.0)).then(|| {
        HarnessEvent::ApprovalResolved {
            request_id: request_id.clone(),
            decision: ApprovalDecision::Cancelled,
        }
    })
}

fn adopt_wake(state: &mut CoreState, session_id: &str, wake: &Wake, now: i64) -> Decision {
    let Some(current) = state.sessions.get_mut(session_id) else {
        return Decision::default();
    };
    if current.run.is_some() || current.value.status == SessionStatus::Running {
        return Decision::default();
    }
    let run_id = Uuid::new_v4().to_string();
    let next = &mut current.value;
    let block = Block::User(UserBlock {
        id: run_id.clone(),
        started_at: Some(now),
        turn: Some(LatestTurn {
            dispatched_at: Some(now),
            accepted_at: Some(now),
            started_at: Some(now),
            ..running_turn(&run_id)
        }),
        turn_model: Some(turn_model(&state.models, &next.session)),
        wake: Some(wake.clone()),
        actor: Some(Box::new(Actor::daemon())),
        ..UserBlock::default()
    });
    next.status = SessionStatus::Running;
    next.run_id = Some(run_id.clone());
    next.session.busy = true;
    let resumes_at_reset = crate::core::usage_resume::resumes(next);
    next.session.blocks.push(Arc::new(block));
    let continues = if state.awaiting_wake.contains(session_id) {
        Continues::Previous
    } else {
        Continues::No
    };
    let index = next.session.blocks.len() - 1;
    let provenance = provenance::turn_provenance(&next.session, index, Actor::daemon(), continues);
    if let Block::User(user) = Arc::make_mut(&mut next.session.blocks[index])
        && let Some(turn) = user.turn.as_mut()
    {
        turn.provenance = Some(Box::new(provenance));
    }
    current.pending.merge(ChangedBlocks {
        ids: vec![run_id.clone()],
        fields: true,
    });
    Decision {
        next: None,
        effects: vec![
            Effect::AdoptRun {
                run_id,
                resumes_at_reset,
            },
            Effect::Persist {
                event: SaveEvent::Changed,
            },
            Effect::Publish,
        ],
    }
}

pub(crate) fn turn_model(models: &ModelOverlay, session: &Session) -> TurnModel {
    let model = resolve_model(models, session.harness, Some(&session.model));
    let name = if model.id == session.model {
        model.name.clone()
    } else {
        session
            .model
            .split_once(':')
            .map_or(session.model.as_str(), |(_, rest)| rest)
            .to_owned()
    };
    TurnModel {
        harness: session.harness,
        id: session.model.clone(),
        name,
    }
}

pub(crate) const BACKGROUND_PARKED_MESSAGE: &str = "The agent was stopped because its background work showed no activity for too long; that work ended with it.";

pub(crate) fn background_parked(
    state: &mut CoreState,
    session_id: &str,
    silent: std::time::Duration,
) -> Decision {
    let Some(current) = state.sessions.get_mut(session_id) else {
        return Decision::default();
    };
    let cap = hours_minutes(super::super::park::BACKGROUND_PARK_CAP);
    let text = format!(
        "{BACKGROUND_PARKED_MESSAGE} background_park_cap={cap}, asked for {}",
        hours_minutes(silent)
    );
    let notice = notice_block(&text, NoticeKind::Error, NoticeMarks::default());
    current.pending.merge(ChangedBlocks {
        ids: vec![notice.id().to_owned()],
        fields: false,
    });
    current.value.session.blocks.push(Arc::new(notice));
    saves_now()
}

fn hours_minutes(duration: std::time::Duration) -> String {
    let minutes = duration.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h{minutes}m"),
    }
}

fn outlives_turns(session: &Session, event: &HarnessEvent) -> bool {
    match event {
        HarnessEvent::BackgroundUpdated { .. }
        | HarnessEvent::Context { .. }
        | HarnessEvent::ContextUnknown => true,
        HarnessEvent::ToolUpdated { call_id, .. } | HarnessEvent::AgentStep { call_id, .. } => {
            session.blocks.iter().any(|block| {
                matches!(&**block, Block::Tool(tool) if tool.call_id.as_deref() == Some(call_id))
            })
        }
        _ => false,
    }
}

pub(crate) fn steer_uncertain(
    state: &mut CoreState,
    session_id: &str,
    run_id: &str,
    reason: &str,
    now: i64,
) -> Decision {
    let error = |message: String| HarnessEvent::Error {
        message,
        continues: true,
        auth_required: false,
        unavailable: None,
    };
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    if runs(current, run_id) {
        let signal = HarnessSignal::Event(error(reason.to_owned()));
        return on_signal(state, session_id, run_id, &signal, now);
    }
    let Some(current) = state.sessions.get_mut(session_id) else {
        return Decision::default();
    };
    let changed = steer_lost_notice(&mut current.value.session, reason);
    current.pending.merge(changed);
    saves_now()
}

pub(crate) fn steer_lost_notice(session: &mut Session, reason: &str) -> ChangedBlocks {
    let text = if reason.trim().is_empty() {
        format!("{UNCERTAIN_STEER_MESSAGE}.")
    } else {
        format!("{UNCERTAIN_STEER_MESSAGE}: {reason}")
    };
    let error = HarnessEvent::Error {
        message: text,
        continues: true,
        auth_required: false,
        unavailable: None,
    };
    let changed = apply_harness_event(session, &error);
    if let [.., interrupt, notice] = session.blocks.as_mut_slice()
        && is_interrupt_notice(interrupt)
    {
        std::mem::swap(interrupt, notice);
    }
    changed
}
