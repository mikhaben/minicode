use super::*;

#[test]
fn streamed_output_waits_for_a_flush_and_a_request_saves_everything_at_once() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    let first = on_signal(&mut core, "s1", &run, &delta("chunk 0 "), 2);
    assert_eq!(first.effects, vec![Effect::ScheduleFlush]);
    let assistant = core.sessions["s1"]
        .value
        .session
        .blocks
        .last()
        .unwrap()
        .id()
        .to_owned();
    let second = on_signal(&mut core, "s1", &run, &delta("chunk 1"), 3);
    assert_eq!(second.effects, vec![Effect::ScheduleFlush]);
    assert_eq!(core.sessions["s1"].pending.ids, vec![assistant.clone()]);

    let asked = on_signal(&mut core, "s1", &run, &approval("1"), 4);
    let request = core.sessions["s1"]
        .value
        .session
        .blocks
        .last()
        .unwrap()
        .id()
        .to_owned();
    assert_eq!(
        asked.effects,
        vec![
            Effect::Persist {
                event: SaveEvent::Changed,
            },
            Effect::Publish,
        ]
    );
    assert_eq!(
        core.sessions["s1"].pending,
        ChangedBlocks {
            ids: vec![assistant, request],
            fields: false
        }
    );

    let unknown = event(HarnessEvent::QuestionResolved {
        request_id: RequestId("none".to_owned()),
        decision: QuestionDecision::Answered,
    });
    assert!(unchanged(&on_signal(&mut core, "s1", &run, &unknown, 5)));
}

#[test]
fn a_stale_runs_signals_change_nothing_and_a_new_conversation_is_saved() {
    let (current, run) = running("s1");
    let mut current = state(vec![current]);
    for signal in [delta("late"), settled(TurnOutcome::Completed)] {
        let stale = on_signal(&mut current, "s1", "old-run", &signal, 2);
        assert!(unchanged(&stale), "{signal:?}");
    }
    let done = on_signal(
        &mut current,
        "s1",
        &run,
        &settled(TurnOutcome::Completed),
        3,
    );
    let mut idle = state(vec![done.next.unwrap()]);
    let again = settled(TurnOutcome::Failed {
        message: "again".to_owned(),
        auth_required: false,
        unavailable: None,
    });
    for signal in [delta("late"), again] {
        assert!(
            unchanged(&on_signal(&mut idle, "s1", &run, &signal, 4)),
            "{signal:?}"
        );
    }

    let bound = HarnessSignal::Bound {
        resume: ResumeRef("conversation".to_owned()),
        model: None,
        transcript: None,
    };
    let stored = on_signal(&mut idle, "s1", &run, &bound, 5);
    assert_eq!(
        idle.sessions["s1"]
            .value
            .session
            .provider_session_id
            .as_deref(),
        Some("conversation")
    );
    assert_eq!(stored.effects[1], Effect::Publish);
    assert!(unchanged(&on_signal(&mut idle, "s1", &run, &bound, 6)));
    let forked = HarnessSignal::Bound {
        resume: ResumeRef("forked".to_owned()),
        model: None,
        transcript: None,
    };
    on_signal(&mut idle, "s1", &run, &forked, 7);
    assert_eq!(
        idle.sessions["s1"]
            .value
            .session
            .provider_session_id
            .as_deref(),
        Some("forked")
    );
}

#[test]
fn context_measured_after_the_turn_settled_still_lands_and_saves() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    let done = on_signal(&mut core, "s1", &run, &settled(TurnOutcome::Completed), 3);
    let mut idle = state(vec![done.next.unwrap()]);
    let measured = HarnessSignal::Event(HarnessEvent::Context {
        used: Some(45_900),
        window: Some(500_000),
    });
    let decision = on_signal(&mut idle, "s1", &run, &measured, 4);
    assert_eq!(
        idle.sessions["s1"].value.session.context,
        Some(ContextUsage {
            used: 45_900,
            window: Some(500_000)
        })
    );
    assert!(
        decision.effects.contains(&Effect::PersistQuietly)
            && decision.effects.contains(&Effect::Publish),
        "{:?}",
        decision.effects
    );
}
