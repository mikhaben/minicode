use super::*;

async fn turns_of(name: &str, prompts: &[&str], turns: usize) -> Vec<HarnessSignal> {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path(name), &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    for (n, text) in prompts.iter().enumerate() {
        direct.until(|signals| settled(signals).len() == n).await;
        assert_eq!(
            direct.session.submit(prompt(text)).await,
            Admission::Accepted
        );
    }
    let signals = direct
        .until(|signals| settled(signals).len() == turns)
        .await;
    direct.close().await;
    signals
}

fn settles(signals: &[HarnessSignal]) -> Vec<usize> {
    signals
        .iter()
        .enumerate()
        .filter(|(_, signal)| matches!(signal, HarnessSignal::TurnSettled { .. }))
        .map(|(at, _)| at)
        .collect()
}

#[tokio::test]
async fn a_finished_background_command_wakes_claude_into_a_turn_of_its_own() {
    let signals = turns_of("40-idle-then-wake", &["Run sleep in the background"], 2).await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Completed],
        "{signals:#?}"
    );
    let [first, second] = settles(&signals)[..] else {
        panic!("two settles in {signals:#?}");
    };
    let summary =
        "Background command \"Sleep 20 seconds then echo done-bg\" completed (exit code 0)";
    let started = position(
        &signals,
        &HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Background,
                summary: Some(summary.into()),
            },
        },
    );
    assert!(first < started && started < second, "{signals:#?}");
    assert!(streamed(&signals[..first]).contains("I started `sleep 20 && echo done-bg`"));
    assert!(
        streamed(&signals[started..second]).contains("finished with exit code 0"),
        "{signals:#?}"
    );
    let lists = background(&signals);
    let before: Vec<_> = lists.iter().filter(|(at, _)| *at < first).collect();
    assert_eq!(
        before.last().map(|(_, tasks)| tasks.as_slice()),
        Some(&["Sleep 20 seconds then echo done-bg".to_owned()][..]),
        "{signals:#?}"
    );
    let launched = position_of(&signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, detail: Some(detail), .. })
                if call_id == "toolu_01Xc4LtG3yb5zjMGWW6jU3tY"
                    && detail.starts_with("Command running in background with ID: b9svo02wm")
        )
    });
    let row = position_of(&signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, background: true, status: Some(status), .. })
                if call_id == "background:b9svo02wm" && status == "in_progress"
        )
    });
    assert!(launched < row && row < first, "{signals:#?}");
    let finished = position_of(&signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status: Some(status), .. })
                if call_id == "background:b9svo02wm" && status == "completed"
        )
    });
    assert!(first < finished && finished < started, "{signals:#?}");
    assert_eq!(
        last_update(&signals, "background:b9svo02wm"),
        ("completed", Some(summary), None)
    );
    let after: Vec<_> = lists.iter().filter(|(at, _)| *at > first).collect();
    assert!(
        after
            .first()
            .is_some_and(|(at, tasks)| tasks.is_empty() && *at > finished),
        "{signals:#?}"
    );
}

#[tokio::test]
async fn each_monitor_tick_after_the_turn_wakes_claude_once() {
    let signals = turns_of("41-monitor-ticks", &["Watch the loop"], 4).await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed; 4],
        "{signals:#?}"
    );
    let summaries: Vec<_> = wakes(&signals)
        .iter()
        .map(|wake| (wake.reason, wake.summary.as_deref()))
        .collect();
    assert_eq!(
        summaries,
        [
            (WakeReason::Background, None),
            (WakeReason::Background, None),
            (
                WakeReason::Background,
                Some("Monitor \"Ticks from a 3-iteration loop (tick-1 to tick-3)\" stream ended")
            ),
        ]
    );
    let ends = settles(&signals);
    let user_turn = streamed(&signals[..ends[0]]);
    assert!(user_turn.contains("I started the Monitor"), "{user_turn}");
    assert!(user_turn.contains("reported `tick-1`"), "{user_turn}");
    assert!(streamed(&signals[ends[0]..ends[1]]).contains("reported `tick-2`"));
    assert!(streamed(&signals[ends[1]..ends[2]]).contains("reported `tick-3`"));
    assert!(streamed(&signals[ends[2]..ends[3]]).contains("loop has ended"));
}

#[tokio::test]
async fn a_prompt_sent_during_a_wake_joins_its_turn() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("42-send-during-wake"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(prompt("Run sleep in the background"))
            .await,
        Admission::Accepted
    );
    direct.until(|signals| !wakes(signals).is_empty()).await;
    assert_eq!(
        direct.session.submit(prompt("And now?")).await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    assert_eq!(wakes(&signals).len(), 1);
    let started = position_of(&signals, |signal| {
        matches!(signal, HarnessSignal::TurnStarted { .. })
    });
    let ends = settles(&signals);
    assert!(ends[0] < started && started < ends[1], "{signals:#?}");
    let joined = streamed(&signals[started..ends[1]]);
    assert!(joined.contains("finished with exit code 0"), "{joined}");
    assert!(
        joined.ends_with("Nothing else runs in the background now."),
        "{joined}"
    );
    direct.close().await;
}

#[tokio::test]
async fn a_stop_ends_earlier_tasks_and_holds_back_the_wake() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("43-stop-holds-wake"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(prompt("Run sleep in the background"))
            .await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(
        direct.session.submit(prompt("Count")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Counting")))
        .await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    direct.until_exited().await;
    let signals = direct.until(|_| true).await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Cancelled],
        "{signals:#?}"
    );
    assert!(wakes(&signals).is_empty(), "{signals:#?}");
    direct.close().await;
}

#[tokio::test]
async fn a_stop_between_turns_ends_the_background_work_and_holds_back_the_wake() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("44-stop-between-turns"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(prompt("Run sleep in the background"))
            .await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    direct.until_exited().await;
    let signals = direct.until(|_| true).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{signals:#?}");
    assert!(wakes(&signals).is_empty(), "{signals:#?}");
    let listed = background(&signals);
    assert_eq!(
        listed.last().map(|(_, tasks)| tasks.as_slice()),
        Some(&[][..]),
        "{signals:#?}"
    );
    direct.close().await;
}

fn native_seen<'a>(
    signals: &'a [HarnessSignal],
    key: &str,
) -> Option<&'a minicode_harness::api::NativeAgentObservation> {
    signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::NativeAgent(obs) if obs.key == key => Some(obs),
        _ => None,
    })
}

fn native_state(signals: &[HarnessSignal], key: &str) -> Option<NativeExecutionState> {
    native_seen(signals, key).and_then(|obs| obs.execution.as_ref().map(|run| run.state))
}

#[tokio::test]
async fn a_native_stop_ends_one_backgrounded_subagent() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("46-native-stop"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("Launch two agents")).await,
        Admission::Accepted
    );
    let (a, b) = ("a1a715b7d0bdfefea", "af44d5c14aa3ce867");
    let signals = direct
        .until(|signals| native_seen(signals, a).is_some() && native_seen(signals, b).is_some())
        .await;
    let seen = native_seen(&signals, b).unwrap();
    assert_eq!(seen.profile, NativeControlProfile::StopOnly);
    assert_eq!(
        seen.call_id.as_deref(),
        Some("toolu_01S6ww4YPkENakG6NCFnChBU")
    );
    assert_eq!(seen.name.as_deref(), Some("Agent B"));
    let run = seen.execution.clone().unwrap();
    assert_eq!(run.state, NativeExecutionState::Running);
    let control = direct
        .session
        .native_agents()
        .expect("Claude controls subagents");
    let op = |execution: &str, action| NativeAgentOperation {
        operation_id: "op-1".into(),
        agent_key: b.into(),
        execution_key: execution.into(),
        action,
    };
    assert!(matches!(
        control
            .execute(op(&run.key, NativeAction::Steer { text: "hi".into() }))
            .await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Unsupported,
            ..
        }
    ));
    assert!(matches!(
        control.execute(op("toolu_other", NativeAction::Stop)).await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Stale,
            ..
        }
    ));
    assert_eq!(
        control.execute(op(&run.key, NativeAction::Stop)).await,
        NativeAdmission::Accepted
    );
    let signals = direct
        .until(|signals| {
            native_state(signals, b) == Some(NativeExecutionState::Stopped)
                && native_state(signals, a) == Some(NativeExecutionState::Settled)
        })
        .await;
    assert!(
        !signals.iter().any(
            |signal| matches!(signal, HarnessSignal::TurnSettled { outcome }
                if *outcome == TurnOutcome::Cancelled)
        ),
        "{signals:#?}"
    );
    direct.until_exited().await;
    direct.close().await;
}
