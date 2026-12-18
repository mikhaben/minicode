use super::*;
use minicode_integrations::claude;
use minicode_protocol::accounts::UsageFailureReason;
use minicode_protocol::sessions::{UsageLimit, Wake, WakeReason};
use minicode_protocol::settings::FallbackModel;
use minicode_transcript::continuation::CONTINUE_PROMPT;

const RESETS: i64 = 9_000;

fn armed(resets_at: i64) -> UsageLimit {
    UsageLimit {
        resets_at: Some(resets_at),
        resume_at_reset: true,
        ..UsageLimit::default()
    }
}

fn idle_with(limit: Option<UsageLimit>) -> CoreState {
    let mut session = SessionState::saved(value("s1", Vec::new()));
    session.value.session.usage_limit = limit;
    state(vec![session])
}

fn carried(effects: &[Effect]) -> Option<bool> {
    effects.iter().find_map(|effect| match effect {
        Effect::StartRun {
            resumes_at_reset, ..
        }
        | Effect::AdoptRun {
            resumes_at_reset, ..
        } => Some(*resumes_at_reset),
        _ => None,
    })
}

fn carrying(resumes_at_reset: bool) -> (CoreState, String) {
    let (mut current, run) = running("s1");
    current.run.as_mut().unwrap().resumes_at_reset = resumes_at_reset;
    (state(vec![current]), run)
}

fn limited(resets_at: Option<i64>) -> HarnessSignal {
    event(HarnessEvent::UsageLimited {
        resets_at,
        window: None,
    })
}

fn limit(core: &CoreState) -> Option<UsageLimit> {
    core.sessions["s1"].value.session.usage_limit.clone()
}

fn settled(core: &CoreState, outcome: TurnOutcome) -> SessionState {
    settle(core, "s1", &outcome, RESETS - 1_000).next.unwrap()
}

#[test]
fn a_turn_started_on_an_armed_limit_carries_the_arm_and_clears_the_limit() {
    let blocked = UsageLimit {
        account_block: Some(UsageFailureReason::CreditsExhausted),
        ..armed(RESETS)
    };
    let unarmed = UsageLimit {
        resets_at: Some(RESETS),
        ..UsageLimit::default()
    };
    let unknown = UsageLimit {
        resets_at: None,
        ..armed(RESETS)
    };
    for (what, limit, expected) in [
        ("armed", Some(armed(RESETS)), true),
        ("armed, reset unknown", Some(unknown), true),
        ("not armed", Some(unarmed), false),
        ("account block", Some(blocked), false),
        ("no limit", None, false),
    ] {
        let admitted = send(&idle_with(limit), "s1", "c1", "More", 2_000);
        assert_eq!(carried(&admitted.effects), Some(expected), "{what}");
        assert_eq!(admitted.next.session.usage_limit, None, "{what}");
    }
}

#[test]
fn a_wake_on_an_armed_limit_keeps_the_limit_and_its_arm_and_carries_it() {
    for (before, expected) in [(Some(armed(RESETS)), true), (None, false)] {
        let mut core = idle_with(before.clone());
        let wake = HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Background,
                summary: None,
            },
        };
        let decision = on_signal(&mut core, "s1", "native", &wake, 2_000);
        assert_eq!(carried(&decision.effects), Some(expected));
        assert_eq!(limit(&core), before);
        let session = core.sessions.get_mut("s1").unwrap();
        let run_id = session.value.run_id.clone().unwrap();
        session.run = Some(Run {
            resumes_at_reset: expected,
            ..Run::new(run_id)
        });
        let completed = settled(&core, TurnOutcome::Completed);
        assert_eq!(completed.value.session.usage_limit, before);
        assert_eq!(user(&completed.value).turn.unwrap().quota, None);
    }
}

#[test]
fn a_carried_turn_that_hits_a_limit_again_is_armed_in_the_same_change() {
    let (mut core, run) = carrying(true);
    let decision = on_signal(&mut core, "s1", &run, &limited(Some(RESETS)), 3_000);
    assert_eq!(limit(&core), Some(armed(RESETS)));
    assert!(matches!(
        decision.effects.first(),
        Some(Effect::Persist { .. })
    ));
    let paused = settled(&core, TurnOutcome::Completed);
    assert_eq!(paused.value.status, SessionStatus::Idle);
    assert_eq!(paused.value.session.usage_limit, Some(armed(RESETS)));
    let quota = user(&paused.value).turn.unwrap().quota.unwrap();
    assert_eq!(quota.resets_at, Some(RESETS));
    assert_eq!(quota.resume_at_reset, Some(true));
}

#[test]
fn only_a_carried_live_turn_with_a_future_reset_is_armed_again() {
    for (what, resumes, stopping, resets_at) in [
        ("not armed when it started", false, false, Some(RESETS)),
        ("not armed, no known reset", false, false, None),
        ("reset not in the future", true, false, Some(3_000)),
        ("the owner is stopping it", true, true, Some(RESETS)),
    ] {
        let (mut core, run) = carrying(resumes);
        core.sessions
            .get_mut("s1")
            .unwrap()
            .run
            .as_mut()
            .unwrap()
            .cancelled = stopping;
        on_signal(&mut core, "s1", &run, &limited(resets_at), 3_000);
        let limit = limit(&core).expect(what);
        assert!(!limit.resume_at_reset, "{what}");
    }
}

#[test]
fn an_account_refusal_on_a_carried_turn_is_not_armed() {
    let (mut core, run) = carrying(true);
    on_signal(&mut core, "s1", &run, &limited(Some(RESETS)), 3_000);
    let blocked = event(HarnessEvent::AccountBlocked {
        reason: UsageFailureReason::CreditsExhausted,
    });
    on_signal(&mut core, "s1", &run, &blocked, 3_001);
    let limit = limit(&core).unwrap();
    assert!(!limit.resume_at_reset);
    assert!(limit.account_block.is_some());
}

#[test]
fn stopping_a_turn_after_its_limit_ends_the_arm() {
    let (mut core, run) = carrying(true);
    on_signal(&mut core, "s1", &run, &limited(Some(RESETS)), 3_000);
    core.sessions
        .get_mut("s1")
        .unwrap()
        .run
        .as_mut()
        .unwrap()
        .cancelled = true;
    let stopped = settled(&core, TurnOutcome::Cancelled);
    let limit = stopped.value.session.usage_limit.unwrap();
    assert!(!limit.resume_at_reset);
}

#[test]
fn a_carried_limit_without_a_reset_time_is_armed_in_the_same_change() {
    let (mut core, run) = carrying(true);
    on_signal(&mut core, "s1", &run, &limited(None), 3_000);
    assert_eq!(
        limit(&core),
        Some(UsageLimit {
            resets_at: None,
            ..armed(RESETS)
        })
    );
}

#[test]
fn a_fallback_continue_of_an_armed_limit_carries_the_arm() {
    let (mut core, run) = carrying(true);
    core.fallbacks = vec![FallbackModel {
        harness: claude::ID,
        model: "claude:haiku-5-5".to_owned(),
        model_settings: BTreeMap::new(),
    }];
    on_signal(&mut core, "s1", &run, &limited(Some(RESETS)), 3_000);
    let fell_back = settled(&core, TurnOutcome::Completed);
    assert_eq!(fell_back.value.session.usage_limit, None);
    let head = fell_back.value.session.queued_messages[0].clone();
    assert_eq!(head.text, CONTINUE_PROMPT);
    let continued_as = crate::core::queue::drain_command_id("s1", &head.id).0;
    let mut idle = state(vec![fell_back]);
    idle.fallbacks = Vec::new();
    let continued = send(&idle, "s1", &continued_as, CONTINUE_PROMPT, 4_000);
    assert_eq!(carried(&continued.effects), Some(true));
    let other = send(&idle, "s1", "c-other", "Something else", 4_000);
    assert_eq!(carried(&other.effects), Some(false));
}

#[test]
fn a_fallback_continue_of_an_unarmed_limit_does_not_arm() {
    let (mut core, run) = carrying(false);
    core.fallbacks = vec![FallbackModel {
        harness: claude::ID,
        model: "claude:haiku-5-5".to_owned(),
        model_settings: BTreeMap::new(),
    }];
    on_signal(&mut core, "s1", &run, &limited(Some(RESETS)), 3_000);
    let fell_back = settled(&core, TurnOutcome::Completed);
    let head = fell_back.value.session.queued_messages[0].clone();
    let continued_as = crate::core::queue::drain_command_id("s1", &head.id).0;
    let continued = send(
        &state(vec![fell_back]),
        "s1",
        &continued_as,
        CONTINUE_PROMPT,
        4_000,
    );
    assert_eq!(carried(&continued.effects), Some(false));
}

#[test]
fn a_stop_recovered_at_boot_ends_the_arm_and_an_interruption_keeps_it() {
    for (stopped, expected) in [(true, false), (false, true)] {
        let mut value = value("s1", Vec::new());
        value.session.usage_limit = Some(armed(RESETS));
        value.run_id = Some("r1".to_owned());
        value.status = SessionStatus::Running;
        let (recovered, _, _) = interrupt_recovered(&value, None, HashMap::new(), stopped);
        let limit = recovered.session.usage_limit.unwrap();
        assert_eq!(limit.resume_at_reset, expected, "stopped: {stopped}");
    }
}

fn sent_now(limit: Option<UsageLimit>) -> SessionState {
    let (mut current, _) = running("s1");
    current.value.session.usage_limit = limit;
    current.value.session.queued_messages = vec![QueuedMessage {
        id: "q1".to_owned(),
        text: "Now".to_owned(),
        ..QueuedMessage::default()
    }];
    let run = current.run.as_mut().unwrap();
    (run.resumes_at_reset, run.cancelled, run.forced) = (true, true, true);
    let core = state(vec![current]);
    settle(&core, "s1", &TurnOutcome::Cancelled, RESETS - 1_000)
        .next
        .unwrap()
}

#[test]
fn send_now_on_a_carried_turn_carries_the_arm_to_the_forced_message() {
    let forced_as = crate::core::queue::drain_command_id("s1", "q1").0;
    let idle = state(vec![sent_now(None)]);
    let forced = send(&idle, "s1", &forced_as, "Now", 4_000);
    assert_eq!(carried(&forced.effects), Some(true));
    let other = send(&idle, "s1", "c-other", "Something else", 4_000);
    assert_eq!(carried(&other.effects), Some(false));
}

#[test]
fn send_now_after_a_carried_turn_hit_an_armed_limit_keeps_it_armed() {
    let settled = sent_now(Some(armed(RESETS)));
    assert_eq!(settled.value.session.usage_limit, Some(armed(RESETS)));
}
