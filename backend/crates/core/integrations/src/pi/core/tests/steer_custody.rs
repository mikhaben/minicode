use super::*;

#[test]
fn known_idle_returns_when_every_tracked_steer_is_consumed_or_refused() {
    let (mut core, _) = running();
    core.steer_sent("consumed".into());
    core.steer_sent("refused".into());
    feed(
        &mut core,
        &[user_message(&crate::pi::steering::tracked_text(
            "consumed", "One",
        ))],
    );
    let fx = feed(&mut core, &[json!({"type":"agent_settled"})]);
    assert!(settled(&finish_idle(&mut core, &fx)).is_some());
    assert!(!core.idle_compaction_ready(), "one still unresolved");
    core.steer_refused("refused");
    assert!(core.idle_compaction_ready());
    assert!(
        core.take_outbox()
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::ExecutionState { known: true, .. })),
        "the host learns of it with no other signal going out"
    );
}

#[test]
fn one_unresolved_steer_keeps_known_idle_off() {
    let (mut core, _) = running();
    core.steer_sent("consumed".into());
    core.steer_sent("open".into());
    feed(
        &mut core,
        &[user_message(&crate::pi::steering::tracked_text(
            "consumed", "One",
        ))],
    );
    let fx = feed(&mut core, &[json!({"type":"agent_settled"})]);
    finish_idle(&mut core, &fx);
    assert!(
        !core.idle_compaction_ready(),
        "consuming one steer leaves the other unresolved"
    );
}

#[test]
fn an_untracked_steer_blocks_known_idle_until_disposal() {
    let (mut core, _) = running();
    core.retained_untracked = true;
    core.steer_sent("tracked".into());
    feed(
        &mut core,
        &[user_message(&crate::pi::steering::tracked_text(
            "tracked", "One",
        ))],
    );
    let fx = feed(&mut core, &[json!({"type":"agent_settled"})]);
    finish_idle(&mut core, &fx);
    assert!(
        !core.idle_compaction_ready(),
        "a tracked steer's consumption proves nothing about an untracked one"
    );
    core.forget_steers();
    assert!(
        !core.idle_compaction_ready(),
        "forgetting steers does not clear an untracked one"
    );
}

#[test]
fn forgetting_steers_resolves_nothing() {
    let (mut core, _) = running();
    core.steer_sent("open".into());
    core.forget_steers();
    feed(
        &mut core,
        &[user_message(&crate::pi::steering::tracked_text(
            "open", "One",
        ))],
    );
    let fx = feed(&mut core, &[json!({"type":"agent_settled"})]);
    finish_idle(&mut core, &fx);
    assert!(
        !core.idle_compaction_ready(),
        "a forgotten steer stays uncertain"
    );
}

#[test]
fn a_stop_and_an_idle_report_resolve_no_steer() {
    let (mut core, seq) = running();
    core.steer_sent("open".into());
    let mut fx = Effects::default();
    core.stop(&mut fx);
    core.op(
        Op::Finish {
            seq,
            outcome: TurnOutcome::Cancelled,
        },
        &mut fx,
    );
    feed(&mut core, &[json!({"type":"agent_settled"})]);
    assert!(
        !core.idle_compaction_ready(),
        "an abort and Pi's idle report prove nothing about a queued steer (D282)"
    );
}

#[test]
fn an_answered_abort_cancels_only_the_queued_steers_pi_never_started() {
    let (mut core, _) = running();
    let queued = json!({"disposition": "queued"});
    core.steer_sent("admitted".into());
    core.steer_sent("started".into());
    core.steer_sent("unanswered".into());
    core.steer_sent("handled".into());
    core.steer_admitted("admitted", &queued);
    core.steer_admitted("started", &queued);
    core.steer_admitted("handled", &json!({"disposition": "handled"}));
    feed(
        &mut core,
        &[user_message(&crate::pi::steering::tracked_text(
            "started", "Two",
        ))],
    );
    core.take_outbox();
    core.stop(&mut Effects::default());
    core.abort_answered();
    let lifecycle: Vec<(String, String)> = core
        .take_outbox()
        .into_iter()
        .filter_map(|signal| match signal {
            HarnessSignal::InputLifecycle { id, state } => Some((id, state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        lifecycle,
        [("admitted".to_owned(), "cancelled".to_owned())],
        "only a steer Pi answered as queued and never started goes back to the queue (D417)"
    );
    assert_eq!(
        core.unresolved_steers,
        HashSet::from(["unanswered".to_owned(), "handled".to_owned()]),
        "an unanswered or handled steer may have reached Pi, so it stays uncertain"
    );
}
