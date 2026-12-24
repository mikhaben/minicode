use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::core::configure::apply_model;
use crate::core::queue::{drain_command_id, put_first};
use crate::decide::{CoreState, SessionState, check_model, turn_model};
use crate::errors::SessionError;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    Actor, Block, FallbackReason, QueueStatus, QueuedMessage, Session, TurnFallback, TurnModel,
    UserBlock, Wake, WakeReason,
};
use minicode_protocol::settings::FallbackModel;
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::continuation::CONTINUE_PROMPT;
use minicode_transcript::turns::recorded_turn_block;

pub(crate) fn continue_id(session_id: &str, run_id: &str) -> String {
    hex::encode(Sha256::digest(format!("fallback:{session_id}:{run_id}")))
}

fn tried(blocks: &[Arc<Block>], failed: usize) -> Vec<(HarnessId, String)> {
    let mut tried = Vec::new();
    let mut index = failed;
    while let Block::User(user) = &*blocks[index] {
        if let Some(model) = &user.turn_model {
            tried.push((model.harness, model.id.clone()));
        }
        let continued_into = |block: &Arc<Block>| match &**block {
            Block::User(earlier) => earlier
                .turn
                .as_ref()
                .and_then(|turn| turn.fallback.as_ref())
                .is_some_and(|fallback| fallback.continued_as == user.id),
            _ => false,
        };
        match blocks[..index].iter().rposition(continued_into) {
            Some(earlier) => index = earlier,
            None => break,
        }
    }
    tried
}

pub(crate) fn next_model<'a>(
    chain: &'a [FallbackModel],
    blocks: &[Arc<Block>],
    failed: usize,
    usable: impl Fn(&FallbackModel) -> bool,
) -> Option<&'a FallbackModel> {
    let tried = tried(blocks, failed);
    chain.iter().find(|entry| {
        usable(entry)
            && !tried
                .iter()
                .any(|(harness, model)| *harness == entry.harness && *model == entry.model)
    })
}

pub(crate) fn recorded<'a>(session: &'a Session, run_id: &str) -> Option<&'a TurnFallback> {
    let index = recorded_turn_block(&session.blocks, run_id)?;
    match &*session.blocks[index] {
        Block::User(user) => user.turn.as_ref()?.fallback.as_ref(),
        _ => None,
    }
}

pub(crate) fn summary(reason: FallbackReason, from: &TurnModel, to: &TurnModel) -> String {
    let why = match reason {
        FallbackReason::Overloaded => "is overloaded",
        FallbackReason::Unreachable => "is unreachable",
        FallbackReason::RateLimited => "hit its rate limit",
        FallbackReason::UsageLimit => "is out of usage",
        FallbackReason::ModelUnavailable => "isn't available",
        FallbackReason::SignIn => "needs you to sign in again",
        FallbackReason::Billing => "was refused by billing",
        FallbackReason::NotInstalled => "can't run: its CLI isn't installed",
        FallbackReason::Unknown => "couldn't answer",
    };
    if from == to {
        return format!("{} {why}. Trying once more.", from.name);
    }
    format!("{} {why}. Continued on {}.", from.name, to.name)
}

pub(crate) fn fall_back(
    state: &CoreState,
    current: &SessionState,
    next: &mut SessionState,
    run_id: &str,
    reason: FallbackReason,
) -> Option<ChangedBlocks> {
    let chain = &state.fallbacks;
    let session = &next.value.session;
    if session.fallback_disabled || session.queue_status == Some(QueueStatus::Paused) {
        return None;
    }
    let failed = recorded_turn_block(&session.blocks, run_id)?;
    let Block::User(user) = &*session.blocks[failed] else {
        return None;
    };
    let from = user.turn_model.clone()?;
    let background = current.background_work() > 0;
    let entry = next_model(chain, &session.blocks, failed, |entry| {
        state.harnesses.contains_key(&entry.harness)
            && check_model(state, entry.harness, &entry.model).is_ok()
            && (entry.harness == session.harness || !background)
    })?
    .clone();
    let before = next.value.session.clone();
    let session = &mut next.value.session;
    apply_model(
        state,
        &before,
        session,
        entry.harness,
        &entry.model,
        &entry.model_settings,
    );
    session.usage_limit = None;
    let to = turn_model(&state.models, session);
    Some(continue_turn(
        current, next, run_id, failed, reason, from, to,
    ))
}

fn continues_earlier(user: &UserBlock) -> bool {
    let earlier_exchange = user
        .turn
        .as_ref()
        .and_then(|turn| turn.provenance.as_deref())
        .is_some_and(|provenance| provenance.exchange_id != user.id);
    (earlier_exchange && user.agent_messages.is_empty()) || user.text == CONTINUE_PROMPT
}

pub(crate) fn continue_unanswered(
    state: &CoreState,
    current: &SessionState,
    next: &mut SessionState,
    run_id: &str,
    reason: FallbackReason,
) -> Option<ChangedBlocks> {
    let failed = recorded_turn_block(&next.value.session.blocks, run_id)?;
    let only_notices = next.value.session.blocks[failed + 1..]
        .iter()
        .all(|block| matches!(&**block, Block::System(_)));
    if !only_notices {
        return None;
    }
    if let Some(fell_back) = fall_back(state, current, next, run_id, reason) {
        return Some(fell_back);
    }
    let session = &next.value.session;
    let Block::User(user) = &*session.blocks[failed] else {
        return None;
    };
    let model = user.turn_model.clone()?;
    if session.queue_status == Some(QueueStatus::Paused)
        || session.usage_limit.is_some()
        || current.background_work() > 0
        || continues_earlier(user)
        || model.harness != session.harness
        || model.id != session.model
    {
        return None;
    }
    let to = model.clone();
    Some(continue_turn(
        current, next, run_id, failed, reason, model, to,
    ))
}

fn continue_turn(
    current: &SessionState,
    next: &mut SessionState,
    run_id: &str,
    failed: usize,
    reason: FallbackReason,
    from: TurnModel,
    to: TurnModel,
) -> ChangedBlocks {
    let session = &mut next.value.session;
    let session_id = session.id.clone();
    let queue_id = continue_id(&session_id, run_id);
    let continued_as = drain_command_id(&session_id, &queue_id).0;
    let mut changed = ChangedBlocks::default();
    if let Block::User(user) = Arc::make_mut(&mut session.blocks[failed])
        && let Some(turn) = user.turn.as_mut()
    {
        turn.fallback = Some(TurnFallback {
            reason,
            from: from.clone(),
            to: to.clone(),
            continued_as: continued_as.clone(),
        });
        changed.ids.push(user.id.clone());
    }
    let message = QueuedMessage {
        id: queue_id,
        text: CONTINUE_PROMPT.to_owned(),
        actor: Some(Box::new(Actor::daemon())),
        wake: Some(Wake {
            reason: WakeReason::Fallback,
            summary: Some(summary(reason, &from, &to)),
        }),
        ..QueuedMessage::default()
    };
    next.resume_carried_to =
        crate::core::usage_resume::resumes(&current.value).then_some(continued_as);
    let (queued, _) = put_first(&mut next.value, message);
    changed.merge(queued);
    changed.fields = true;
    changed
}

const FALLBACK_MODELS: u64 = 5;

pub(crate) fn check_models(models: &[FallbackModel]) -> Result<(), SessionError> {
    let actual = models.len() as u64;
    if actual <= FALLBACK_MODELS {
        return Ok(());
    }
    let exceeded = LimitExceeded {
        name: "fallback_models",
        limit: FALLBACK_MODELS,
        actual,
    };
    let mut error = BackendError::new(ErrorCode::LimitExceeded, exceeded.to_string());
    error.limit = Some(Box::new(exceeded.into()));
    Err(SessionError::Wire(error))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use minicode_harness::api::{HarnessError, HarnessEvent, HarnessSignal, TurnOutcome};
    use minicode_integrations::{claude, codex, pi};
    use minicode_protocol::sessions::{LatestTurn, TurnProvenance, UsageLimit};

    use super::*;
    use crate::core::fixtures::{descriptor, every_capability, running};
    use crate::decide::{on_signal, settle};
    use crate::effects::Effect;

    fn entry(harness: HarnessId, model: &str) -> FallbackModel {
        FallbackModel {
            harness,
            model: model.to_owned(),
            model_settings: BTreeMap::new(),
        }
    }

    fn overloaded() -> HarnessEvent {
        HarnessEvent::Error {
            message: "Overloaded".into(),
            continues: false,
            auth_required: false,
            unavailable: Some(FallbackReason::Overloaded),
        }
    }

    fn failed(unavailable: Option<FallbackReason>) -> TurnOutcome {
        TurnOutcome::Failed {
            message: "Overloaded".into(),
            auth_required: false,
            unavailable,
        }
    }

    fn settle_after(
        chain: Vec<FallbackModel>,
        events: Vec<HarnessEvent>,
        outcome: TurnOutcome,
        edit: impl FnOnce(&mut SessionState),
    ) -> (SessionState, Vec<Effect>, String) {
        let (mut current, run) = running("s1");
        edit(&mut current);
        let mut core = crate::core::fixtures::state(vec![current]);
        for id in [codex::ID, pi::ID] {
            core.harnesses
                .insert(id, descriptor(id, every_capability()));
        }
        core.fallbacks = chain;
        for (at, event) in events.into_iter().enumerate() {
            let signal = HarnessSignal::Event(event);
            let decision = on_signal(&mut core, "s1", &run, &signal, 2_000 + at as i64);
            if let Some(next) = decision.next {
                core.sessions.insert("s1".into(), next);
            }
        }
        let decision = settle(&core, "s1", &outcome, 9_000);
        (decision.next.expect("settled"), decision.effects, run)
    }

    fn turn_of(state: &SessionState, run: &str) -> LatestTurn {
        let session = &state.value.session;
        let index = recorded_turn_block(&session.blocks, run).expect("the turn's block");
        match &*session.blocks[index] {
            Block::User(UserBlock {
                turn: Some(turn), ..
            }) => turn.clone(),
            other => panic!("no turn record: {other:?}"),
        }
    }

    #[test]
    fn fallback_continues_an_overloaded_turn_on_the_next_model() {
        let (next, effects, run) = settle_after(
            vec![entry(codex::ID, "codex:gpt")],
            vec![overloaded()],
            failed(None),
            |_| {},
        );
        let session = &next.value.session;
        assert_eq!(
            (session.harness, session.model.as_str()),
            (codex::ID, "codex:gpt")
        );
        let head = &session.queued_messages[0];
        assert_eq!(head.id, continue_id("s1", &run));
        assert_eq!(head.text, CONTINUE_PROMPT);
        let wake = head.wake.as_ref().expect("a fallback wake");
        assert_eq!(wake.reason, WakeReason::Fallback);
        assert_eq!(
            wake.summary.as_deref(),
            Some("Claude Sonnet 5 is overloaded. Continued on GPT.")
        );
        let fallback = turn_of(&next, &run)
            .fallback
            .expect("the turn records its fallback");
        assert_eq!(fallback.reason, FallbackReason::Overloaded);
        assert_eq!(fallback.from.id, "claude:sonnet-5");
        assert_eq!(fallback.to.id, "codex:gpt");
        assert_eq!(fallback.continued_as, drain_command_id("s1", &head.id).0);
        assert!(
            session.handoff.is_some(),
            "the conversation is handed to Codex"
        );
        assert_eq!(effects.last(), Some(&Effect::Drain));
    }

    #[test]
    fn fallback_walks_the_list_without_repeats() {
        let sent = |id: &str, harness: HarnessId, model: &str, continued_as: Option<&str>| {
            Arc::new(Block::User(UserBlock {
                id: id.into(),
                turn_model: Some(TurnModel {
                    harness,
                    id: model.into(),
                    name: model.into(),
                }),
                turn: Some(LatestTurn {
                    fallback: continued_as.map(|to| TurnFallback {
                        reason: FallbackReason::Overloaded,
                        from: TurnModel {
                            harness,
                            id: model.into(),
                            name: model.into(),
                        },
                        to: TurnModel {
                            harness: codex::ID,
                            id: "codex:gpt".into(),
                            name: "gpt".into(),
                        },
                        continued_as: to.into(),
                    }),
                    ..LatestTurn::default()
                }),
                ..UserBlock::default()
            }))
        };
        let blocks = vec![
            sent("u1", claude::ID, "claude:sonnet-5", Some("u2")),
            sent("u2", codex::ID, "codex:gpt", None),
        ];
        let chain = [
            entry(claude::ID, "claude:sonnet-5"),
            entry(codex::ID, "codex:gpt"),
            entry(pi::ID, "pi:x"),
        ];
        let next = next_model(&chain, &blocks, 1, |_| true);
        assert_eq!(next.map(|entry| entry.model.as_str()), Some("pi:x"));
        assert_eq!(next_model(&chain[..2], &blocks, 1, |_| true), None);
        let unrelated = vec![
            sent("u1", claude::ID, "claude:sonnet-5", None),
            sent("u2", codex::ID, "codex:gpt", None),
        ];
        let next = next_model(&chain, &unrelated, 1, |_| true);
        assert_eq!(
            next.map(|entry| entry.model.as_str()),
            Some("claude:sonnet-5"),
            "a turn no fallback led to starts a sequence of its own"
        );
    }

    #[test]
    fn fallback_leaves_other_endings_as_they_were() {
        let chain = || vec![entry(codex::ID, "codex:gpt")];
        let unchanged = |(next, _, run): (SessionState, Vec<Effect>, String)| {
            let session = &next.value.session;
            assert_eq!(session.model, "claude:sonnet-5");
            assert!(
                session
                    .queued_messages
                    .iter()
                    .all(|message| message.wake.is_none())
            );
            assert_eq!(turn_of(&next, &run).fallback, None);
        };
        unchanged(settle_after(
            chain(),
            vec![overloaded()],
            TurnOutcome::Cancelled,
            |_| {},
        ));
        unchanged(settle_after(chain(), Vec::new(), failed(None), |_| {}));
        unchanged(settle_after(
            vec![],
            vec![overloaded()],
            failed(None),
            |_| {},
        ));
        unchanged(settle_after(
            vec![entry(claude::ID, "claude:sonnet-5")],
            vec![overloaded()],
            failed(None),
            |_| {},
        ));
        unchanged(settle_after(
            chain(),
            vec![overloaded()],
            failed(None),
            |state| {
                state.value.session.fallback_disabled = true;
            },
        ));
        unchanged(settle_after(
            chain(),
            vec![overloaded()],
            failed(None),
            |state| {
                let session = &mut state.value.session;
                session.queued_messages.push(QueuedMessage {
                    id: "q1".into(),
                    text: "later".into(),
                    attachments: Vec::new(),
                    note_card: None,
                    ci_context: None,
                    follow_up: None,
                    ..QueuedMessage::default()
                });
                session.queue_status = Some(QueueStatus::Paused);
            },
        ));
    }

    #[test]
    fn fallback_takes_a_spent_usage_window_and_clears_it() {
        let rate_limited = HarnessEvent::Error {
            message: "rate limited".into(),
            continues: false,
            auth_required: false,
            unavailable: Some(FallbackReason::RateLimited),
        };
        let (next, effects, run) = settle_after(
            vec![entry(codex::ID, "codex:gpt")],
            vec![
                HarnessEvent::UsageLimited {
                    resets_at: Some(99_000),
                    window: None,
                },
                rate_limited,
            ],
            failed(Some(FallbackReason::RateLimited)),
            |_| {},
        );
        let fallback = turn_of(&next, &run).fallback.expect("a fallback");
        assert_eq!(fallback.reason, FallbackReason::UsageLimit);
        assert_eq!(next.value.session.usage_limit, None::<UsageLimit>);
        assert_eq!(effects.last(), Some(&Effect::Drain));
    }

    #[test]
    fn fallback_reads_the_outcomes_mark() {
        let (next, _, run) = settle_after(
            vec![entry(codex::ID, "codex:gpt")],
            Vec::new(),
            failed(Some(FallbackReason::ModelUnavailable)),
            |_| {},
        );
        let fallback = turn_of(&next, &run).fallback.expect("a fallback");
        assert_eq!(fallback.reason, FallbackReason::ModelUnavailable);
    }

    #[test]
    fn fallback_reads_a_refused_admissions_typed_reason() {
        let refused = crate::run::failed_by(
            "Antigravity doesn't offer \"gemini-2.5-pro\" here",
            Some(&HarnessError::Unavailable {
                message: "Antigravity doesn't offer \"gemini-2.5-pro\" here".into(),
                reason: FallbackReason::ModelUnavailable,
            }),
        );
        let (next, effects, run) = settle_after(
            vec![entry(codex::ID, "codex:gpt")],
            Vec::new(),
            refused,
            |_| {},
        );
        assert_eq!(next.value.session.model, "codex:gpt");
        let fallback = turn_of(&next, &run).fallback.expect("a fallback");
        assert_eq!(fallback.reason, FallbackReason::ModelUnavailable);
        assert_eq!(effects.last(), Some(&Effect::Drain));
    }

    fn unanswered() -> TurnOutcome {
        TurnOutcome::failed_by(HarnessError::Unanswered {
            message: "workspace routing discovery timed out".into(),
        })
    }

    #[test]
    fn an_unanswered_turn_without_fallbacks_continues_once_on_its_own_model() {
        let (next, effects, run) = settle_after(Vec::new(), Vec::new(), unanswered(), |state| {
            state.value.session.fallback_disabled = true;
        });
        let session = &next.value.session;
        assert_eq!(session.model, "claude:sonnet-5");
        assert!(session.fallback_disabled && session.handoff.is_none());
        let [message] = session.queued_messages.as_slice() else {
            panic!("one continue: {:?}", session.queued_messages);
        };
        assert_eq!(message.text, CONTINUE_PROMPT);
        let wake = message.wake.as_ref().expect("a fallback wake");
        assert_eq!(
            wake.summary.as_deref(),
            Some("Claude Sonnet 5 is unreachable. Trying once more.")
        );
        let retry = turn_of(&next, &run).fallback.expect("the retry's record");
        assert_eq!(
            (retry.from.id.as_str(), &retry.to),
            ("claude:sonnet-5", &retry.from)
        );
        assert_eq!(retry.continued_as, drain_command_id("s1", &message.id).0);
        assert!(
            effects.contains(&Effect::Park),
            "the failed process is replaced"
        );
        assert_eq!(effects.last(), Some(&Effect::Drain));
    }

    #[test]
    fn an_unanswered_turn_takes_a_chosen_fallback_before_its_own_model() {
        let (next, _, run) = settle_after(
            vec![entry(codex::ID, "codex:gpt")],
            Vec::new(),
            unanswered(),
            |_| {},
        );
        assert_eq!(next.value.session.model, "codex:gpt");
        assert_eq!(next.value.session.queued_messages.len(), 1);
        let fallback = turn_of(&next, &run).fallback.expect("a fallback");
        assert_eq!(fallback.to.id, "codex:gpt");
    }

    #[test]
    fn an_unanswered_turn_is_left_failed_when_a_retry_could_repeat_or_interfere() {
        type Edit = fn(&mut SessionState);
        let cases: [(&str, TurnOutcome, Edit); 11] = [
            (
                "a plain unreachable failure",
                failed(Some(FallbackReason::Unreachable)),
                |_| {},
            ),
            ("a stopped turn", unanswered(), |state| {
                state.run.as_mut().expect("a run").cancelled = true;
            }),
            ("a turn storage lost", unanswered(), |state| {
                state.run.as_mut().expect("a run").storage_failed = true;
            }),
            ("a continue, whoever queued it", unanswered(), |state| {
                for block in &mut state.value.session.blocks {
                    if let Block::User(user) = Arc::make_mut(block) {
                        user.text = CONTINUE_PROMPT.into();
                    }
                }
            }),
            ("a steered turn", unanswered(), |state| {
                let steer = crate::core::fixtures::user_block("steer", "Also this");
                state.value.session.blocks.push(Arc::new(steer));
            }),
            (
                "a turn that continues an earlier exchange",
                unanswered(),
                |state| {
                    for block in &mut state.value.session.blocks {
                        if let Block::User(user) = Arc::make_mut(block) {
                            let turn = user.turn.as_mut().expect("a turn");
                            turn.provenance = Some(Box::new(TurnProvenance {
                                initiated_by: Actor::daemon(),
                                exchange_id: "earlier".into(),
                                task: None,
                            }));
                        }
                    }
                },
            ),
            ("a model changed meanwhile", unanswered(), |state| {
                state.value.session.model = "claude:haiku-5-5".into();
            }),
            ("a paused queue", unanswered(), |state| {
                let session = &mut state.value.session;
                session.queued_messages.push(QueuedMessage {
                    id: "q1".into(),
                    text: "later".into(),
                    ..QueuedMessage::default()
                });
                session.queue_status = Some(QueueStatus::Paused);
            }),
            ("a usage limit a rotation waits on", unanswered(), |state| {
                state.value.session.usage_limit = Some(UsageLimit::default());
            }),
            ("a native subagent", unanswered(), |state| {
                state.native_jobs = 1
            }),
            ("a background task", unanswered(), |state| {
                state.value.session.background_tasks = vec!["npm test".into()];
            }),
        ];
        for (what, outcome, edit) in cases {
            let (next, _, run) = settle_after(Vec::new(), Vec::new(), outcome, edit);
            assert_eq!(turn_of(&next, &run).fallback, None, "{what}");
            assert!(
                next.value
                    .session
                    .queued_messages
                    .iter()
                    .all(|message| message.wake.is_none()),
                "{what}"
            );
        }
    }

    #[test]
    fn an_unanswered_turn_that_was_steered_or_stopped_takes_no_chosen_fallback() {
        let edits: [fn(&mut SessionState); 2] = [
            |state| {
                let steer = crate::core::fixtures::user_block("steer", "Also this");
                state.value.session.blocks.push(Arc::new(steer));
            },
            |state| state.run.as_mut().expect("a run").cancelled = true,
        ];
        for edit in edits {
            let chain = vec![entry(codex::ID, "codex:gpt")];
            let (next, _, run) = settle_after(chain, Vec::new(), unanswered(), edit);
            assert_eq!(turn_of(&next, &run).fallback, None);
            assert_eq!(next.value.session.model, "claude:sonnet-5");
        }
    }

    #[test]
    fn a_daemon_stopping_on_an_unanswered_turn_queues_no_retry() {
        let (current, run) = running("s1");
        let mut core = crate::core::fixtures::state(vec![current]);
        core.closing = true;
        let next = settle(&core, "s1", &unanswered(), 9_000)
            .next
            .expect("settled");
        assert_eq!(turn_of(&next, &run).fallback, None);
        assert!(next.value.session.queued_messages.is_empty());
    }
}
