use super::*;
use minicode_protocol::sessions::FallbackReason;

const TIMED_OUT: &str = "workspace routing discovery timed out";

fn item(method: &str, turn: &str, kind: &str) -> (String, Value) {
    let params = json!({"threadId": THREAD, "turnId": turn,
        "item": {"id": format!("{kind}-{turn}"), "type": kind, "text": "x"}});
    (method.to_owned(), params)
}

fn failed(turn: &str, message: &str, info: &str) -> Value {
    json!({"threadId": THREAD, "turn": {"id": turn, "status": "failed",
        "error": {"message": message, "codexErrorInfo": info}}})
}

fn outcome(core: &mut Core, seen: &[(String, Value)], end: Value) -> TurnOutcome {
    for (method, params) in seen {
        notify(core, method, params.clone());
    }
    let mut fx = Effects::default();
    core.notification("turn/completed", end, &mut fx);
    signals(fx)
        .into_iter()
        .find_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome),
            _ => None,
        })
        .expect("the turn settles")
}

#[test]
fn only_a_kept_prompt_nothing_answered_reads_as_unanswered() {
    let prompt = || {
        vec![
            item("item/started", "turn_1", "userMessage"),
            item("item/completed", "turn_1", "userMessage"),
        ]
    };
    let after = |more: (String, Value)| {
        let mut seen = prompt();
        seen.push(more);
        seen
    };
    let delta = (
        "item/reasoning/summaryTextDelta".to_owned(),
        json!({"threadId": THREAD, "turnId": "turn_1", "itemId": "rs", "delta": "Hm"}),
    );
    let plan = (
        "turn/plan/updated".to_owned(),
        json!({"threadId": THREAD, "turnId": "turn_1", "plan": [{"step": "a", "status": "pending"}]}),
    );
    let cases = [
        ("the prompt alone", prompt(), true),
        ("no kept prompt", Vec::new(), false),
        (
            "a prompt Codex only began to keep",
            vec![item("item/started", "turn_1", "userMessage")],
            false,
        ),
        (
            "a command",
            after(item("item/started", "turn_1", "commandExecution")),
            false,
        ),
        (
            "assistant text",
            after(item("item/completed", "turn_1", "agentMessage")),
            false,
        ),
        (
            "a subagent",
            after(item("item/started", "turn_1", "collabAgentToolCall")),
            false,
        ),
        (
            "an item kind this build doesn't know",
            after(item("item/started", "turn_1", "somethingNew")),
            false,
        ),
        ("reasoning", after(delta), false),
        ("a plan", after(plan), false),
        (
            "a steer",
            after(item("item/completed", "turn_1", "userMessage")),
            false,
        ),
    ];
    for (what, seen, unanswered) in cases {
        let outcome = outcome(&mut running(), &seen, failed("turn_1", TIMED_OUT, "other"));
        assert_eq!(outcome.unanswered(), unanswered, "{what}: {outcome:?}");
        assert_eq!(
            outcome.unavailable(),
            unanswered.then_some(FallbackReason::Unreachable),
            "{what} names a fallback reason only with the proof"
        );
    }
}

#[test]
fn other_failures_and_a_stopped_turn_are_not_unanswered() {
    let prompt = [item("item/completed", "turn_1", "userMessage")];
    for (message, info) in [
        ("workspace routing discovery failed", "other"),
        ("selected workspace missing from routing discovery", "other"),
        (
            "Error running remote compact task: workspace routing discovery timed out",
            "other",
        ),
        (TIMED_OUT, "badRequest"),
        (TIMED_OUT, "serverOverloaded"),
        ("stream disconnected before completion", "other"),
    ] {
        let outcome = outcome(&mut running(), &prompt, failed("turn_1", message, info));
        assert!(!outcome.unanswered(), "{message} ({info}): {outcome:?}");
    }
    let mut core = running();
    notify(&mut core, &prompt[0].0, prompt[0].1.clone());
    core.cancel(Instant::now()).expect("stop");
    let mut fx = Effects::default();
    core.notification(
        "turn/completed",
        failed("turn_1", TIMED_OUT, "other"),
        &mut fx,
    );
    assert!(core.stopped(1, vec![]));
    core.wake(&mut fx);
    assert!(signals(fx).iter().all(
        |signal| !matches!(signal, HarnessSignal::TurnSettled { outcome } if outcome.unanswered())
    ));
}

#[test]
fn an_error_notification_gives_no_reason_and_the_failed_end_decides() {
    let error = |message: &str| json!({"message": message, "codexErrorInfo": "other"});
    let ended = |error: Value| json!({"threadId": THREAD, "turn": {"id": "turn_1", "status": "failed", "error": error}});
    for (end, kept, unanswered) in [
        (error(TIMED_OUT), true, true),
        (error(TIMED_OUT), false, false),
        (error("something else"), true, false),
        (Value::Null, true, false),
    ] {
        let mut core = running();
        if kept {
            notify(
                &mut core,
                "item/completed",
                item("", "turn_1", "userMessage").1,
            );
        }
        let told = notify(
            &mut core,
            "error",
            json!({"threadId": THREAD, "turnId": "turn_1", "willRetry": false,
                "error": error(TIMED_OUT)}),
        );
        assert_eq!(
            told,
            [HarnessEvent::Error {
                message: TIMED_OUT.into(),
                continues: false,
                auth_required: false,
                unavailable: None,
            }]
        );
        let outcome = outcome(&mut core, &[], ended(end.clone()));
        assert_eq!(
            outcome.unanswered(),
            unanswered,
            "{end} {kept}: {outcome:?}"
        );
        assert_eq!(
            outcome.unavailable(),
            unanswered.then_some(FallbackReason::Unreachable)
        );
    }
}

#[test]
fn a_text_run_fails_without_asking_for_a_retry() {
    let mut core = Core::new(PathBuf::from("/w"), true, BOUND);
    core.bind(THREAD.into(), None, None, None);
    start(&mut core, "turn_1");
    let prompt = [item("item/completed", "turn_1", "userMessage")];
    let outcome = outcome(&mut core, &prompt, failed("turn_1", TIMED_OUT, "other"));
    assert!(!outcome.unanswered(), "{outcome:?}");
}

#[test]
fn a_later_turn_needs_its_own_kept_prompt() {
    let mut core = running();
    notify(
        &mut core,
        "item/completed",
        item("", "turn_1", "userMessage").1,
    );
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    start(&mut core, "turn_2");
    let outcome = outcome(&mut core, &[], failed("turn_2", TIMED_OUT, "other"));
    assert!(!outcome.unanswered(), "{outcome:?}");
}
