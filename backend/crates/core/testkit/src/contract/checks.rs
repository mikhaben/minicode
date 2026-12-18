use super::*;

#[derive(Default)]
pub(super) struct Seen {
    pub(super) signals: Vec<HarnessSignal>,
    pub(super) ended: bool,
}

pub(super) struct Stream {
    seen: watch::Receiver<Seen>,
    pub(super) opening: usize,
}

impl Stream {
    pub(super) fn collect(
        opening: Vec<HarnessSignal>,
        mut signals: mpsc::Receiver<HarnessSignal>,
    ) -> Self {
        let count = opening.len();
        let (seen, seen_rx) = watch::channel(Seen {
            signals: opening,
            ended: false,
        });
        tokio::spawn(async move {
            while let Some(signal) = signals.recv().await {
                seen.send_modify(|seen| seen.signals.push(signal));
            }
            seen.send_modify(|seen| seen.ended = true);
        });
        Self {
            seen: seen_rx,
            opening: count,
        }
    }

    pub(super) async fn wait(
        &mut self,
        timeout: Duration,
        mut done: impl FnMut(&Seen) -> bool,
    ) -> bool {
        matches!(
            tokio::time::timeout(timeout, self.seen.wait_for(|seen| done(seen))).await,
            Ok(Ok(_))
        )
    }

    pub(super) fn signals(&self) -> Vec<HarnessSignal> {
        self.seen.borrow().signals.clone()
    }
}

pub(super) fn check_bound_first(
    case: Case,
    signals: &[HarnessSignal],
) -> Result<(), ContractError> {
    let Some(bound) = signals
        .iter()
        .position(|s| matches!(s, HarnessSignal::Bound { .. }))
    else {
        return Err(violation(
            case,
            Invariant::BoundFirst,
            "no Bound signal".into(),
        ));
    };
    match signals[..bound].iter().find(|s| is_turn_signal(s)) {
        Some(early) => Err(violation(
            case,
            Invariant::BoundFirst,
            format!("{early:?} came before Bound"),
        )),
        None => Ok(()),
    }
}

pub(super) fn check_nothing_after_settled(
    case: Case,
    signals: &[HarnessSignal],
) -> Result<(), ContractError> {
    let Some(at) = signals.iter().rposition(is_settled) else {
        return Ok(());
    };
    match signals[at + 1..]
        .iter()
        .find(|s| matches!(s, HarnessSignal::Event(_)))
    {
        Some(late) => Err(violation(
            case,
            Invariant::TurnSettlesOnce,
            format!("{late:?} came after TurnSettled, so the turn hadn't settled"),
        )),
        None => Ok(()),
    }
}

pub(super) fn check_lifecycles(case: Case, signals: &[HarnessSignal]) -> Result<(), ContractError> {
    let mut approvals = HashSet::new();
    let mut questions = HashSet::new();
    let mut calls = HashSet::new();
    let mut started: Option<&String> = None;
    for signal in signals {
        let event = match signal {
            HarnessSignal::TurnSettled { .. } => {
                approvals.clear();
                questions.clear();
                calls.clear();
                started = None;
                continue;
            }
            HarnessSignal::Event(event) => event,
            _ => continue,
        };
        match event {
            HarnessEvent::ApprovalRequested { request_id, .. } => {
                approvals.insert(request_id);
            }
            HarnessEvent::ApprovalResolved { request_id, .. } if !approvals.remove(request_id) => {
                return Err(violation(
                    case,
                    Invariant::RequestsSettle,
                    format!("ApprovalResolved for {request_id:?}, which isn't open in this turn"),
                ));
            }
            HarnessEvent::QuestionAsked { request_id, .. } => {
                questions.insert(request_id);
            }
            HarnessEvent::QuestionResolved { request_id, .. } if !questions.remove(request_id) => {
                return Err(violation(
                    case,
                    Invariant::RequestsSettle,
                    format!("QuestionResolved for {request_id:?}, which isn't open in this turn"),
                ));
            }
            HarnessEvent::QuestionUpdated { request_id, .. } if !questions.contains(request_id) => {
                return Err(violation(
                    case,
                    Invariant::DeadlineOnlyForOpenQuestion,
                    format!("a QuestionUpdated names {request_id:?}, which isn't an open question"),
                ));
            }
            HarnessEvent::TurnStarted { provider_turn_id } => {
                if let Some(earlier) = started {
                    return Err(violation(
                        case,
                        Invariant::TurnStartedOncePerTurn,
                        format!(
                            "TurnStarted {provider_turn_id:?} came after TurnStarted {earlier:?} in one turn"
                        ),
                    ));
                }
                started = Some(provider_turn_id);
            }
            HarnessEvent::ToolStarted { call_id, .. }
            | HarnessEvent::ToolUpdated { call_id, .. } => {
                calls.insert(call_id);
            }
            HarnessEvent::AgentStep { call_id, .. } if !calls.contains(call_id) => {
                return Err(violation(
                    case,
                    Invariant::SubagentParentKnown,
                    format!("an AgentStep names call {call_id:?}, which this turn never showed"),
                ));
            }
            HarnessEvent::ImageGenerated {
                item_id,
                image: GeneratedImage::Inline { .. },
                ..
            } => {
                return Err(violation(
                    case,
                    Invariant::ImageSaved,
                    format!("image {item_id:?} left the integration as inline data, not a blob"),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn check_exited_last(
    case: Case,
    signals: &[HarnessSignal],
    ended: bool,
    timeout: Duration,
) -> Result<(), ContractError> {
    let exits = signals.iter().filter(|s| is_exited(s)).count();
    let detail = match (exits, signals.last()) {
        (0, _) if ended => "the stream ended without Exited".to_owned(),
        (0, _) => format!("no Exited within {timeout:?}"),
        (1, Some(HarnessSignal::Exited { .. })) if ended => return Ok(()),
        (1, Some(HarnessSignal::Exited { .. })) => format!(
            "the stream stayed open {timeout:?} after Exited, with the session handle dropped"
        ),
        (1, Some(last)) => format!("{last:?} came after Exited"),
        (n, _) => format!("Exited was sent {n} times"),
    };
    Err(violation(case, Invariant::ExitedLast, detail))
}

fn is_turn_signal(signal: &HarnessSignal) -> bool {
    matches!(
        signal,
        HarnessSignal::Event(_) | HarnessSignal::TurnSettled { .. }
    )
}

pub(super) fn provider_turn(signals: &[HarnessSignal]) -> Option<String> {
    signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::Event(HarnessEvent::TurnStarted { provider_turn_id }) => {
            Some(provider_turn_id.clone())
        }
        _ => None,
    })
}

pub(super) fn question_asked(
    signal: &HarnessSignal,
) -> Option<minicode_protocol::sessions::RequestId> {
    match signal {
        HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. }) => {
            Some(request_id.clone())
        }
        _ => None,
    }
}

pub(super) fn is_settled(signal: &HarnessSignal) -> bool {
    matches!(signal, HarnessSignal::TurnSettled { .. })
}

pub(super) fn is_exited(signal: &HarnessSignal) -> bool {
    matches!(signal, HarnessSignal::Exited { .. })
}
