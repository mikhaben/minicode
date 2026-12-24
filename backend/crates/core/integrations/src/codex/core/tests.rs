use super::*;

#[test]
fn stop_readiness_and_interrupt_ack_are_bounded_but_cleanup_is_not_aggregate() {
    for named in [false, true] {
        let mut core = if named {
            running()
        } else {
            let mut c = Core::new(PathBuf::from("/w"), false, BOUND);
            c.bind(THREAD.into(), None, None, None);
            c.begin_turn(false, &TurnConfig::default());
            c
        };
        let now = Instant::now();
        core.cancel(now).expect("stop");
        assert!(core.failure.is_none());
        core.tick(now + STOP_TIMEOUT, &mut Effects::default());
        assert!(matches!(
            core.failure,
            Some(HarnessError::TimedOut {
                what: DELIVERY_UNCERTAIN,
                ..
            })
        ));
    }
    let mut core = running();
    let now = Instant::now();
    core.cancel(now).expect("stop");
    core.stop_acknowledged(1);
    core.tick(now + STOP_TIMEOUT + STOP_TIMEOUT, &mut Effects::default());
    assert!(
        core.failure.is_none(),
        "acknowledged Stop has no aggregate cleanup deadline"
    );
    assert!(
        core.busy(),
        "native completion and containment are still required"
    );
}

fn terminal(thread: &str, native: &str, process: &str) -> Value {
    json!({"threadId":thread, "turnId":native, "item":{"id":process, "type":"commandExecution", "processId":process, "command":"dev server"}})
}

#[test]
fn stopped_root_terminals_survive_native_completion_and_cleanup_boundary() {
    let mut core = running();
    core.cancel(Instant::now()).expect("stop");
    let mut fx = Effects::default();
    core.notification("turn/completed", turn_completed("turn_1"), &mut fx);
    assert!(signals(fx).is_empty());
    core.notification(
        "item/started",
        terminal(THREAD, "turn_1", "p1"),
        &mut Effects::default(),
    );
    let terminals = core.take_terminals(1);
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0].process, "p1");
    core.notification(
        "item/started",
        terminal(THREAD, "turn_1", "p2"),
        &mut Effects::default(),
    );
    assert!(!core.stopped(1, vec![]));
    assert_eq!(core.take_terminals(1)[0].process, "p2");
    assert!(core.stopped(1, vec![]));
    core.notification(
        "item/started",
        terminal(THREAD, "turn_1", "p3"),
        &mut Effects::default(),
    );
    assert!(matches!(core.failure, Some(HarnessError::Protocol { .. })));
    let mut fx = Effects::default();
    core.wake(&mut fx);
    assert!(
        signals(fx).is_empty(),
        "late containment failure must not publish queued success"
    );
}

#[test]
fn stopped_descendant_terminal_identity_survives_settlement_and_later_turns() {
    for phase in ["idle", "running", "stopping"] {
        let mut core = running();
        notify(
            &mut core,
            "thread/started",
            json!({"thread":{"id":"child", "parentThreadId":THREAD}}),
        );
        notify(
            &mut core,
            "turn/started",
            json!({"threadId":"child", "turn":{"id":"child-turn"}}),
        );
        assert_eq!(
            core.cancel(Instant::now()).expect("stop").children,
            [("child".into(), "child-turn".into())]
        );
        notify(
            &mut core,
            "item/started",
            terminal("child", "child-turn", "during"),
        );
        assert_eq!(core.take_terminals(1)[0].process, "during");
        notify(&mut core, "turn/completed", turn_completed("turn_1"));
        assert!(core.stopped(1, vec![]));
        core.wake(&mut Effects::default());
        if phase != "idle" {
            start(&mut core, "turn_2");
            notify(
                &mut core,
                "turn/started",
                json!({"threadId":"child", "turn":{"id":"child-next"}}),
            );
            if phase == "stopping" {
                core.cancel(Instant::now()).expect("stop B");
            }
        }
        let out = notify(
            &mut core,
            "item/started",
            terminal("child", "child-turn", "late"),
        );
        assert!(out.is_empty());
        assert!(
            matches!(core.failure, Some(HarnessError::Protocol { .. })),
            "{phase}"
        );
        if phase == "stopping" {
            assert!(core.take_terminals(2).is_empty());
        }
    }
}

#[test]
fn mismatched_turn_events_are_dropped_and_requests_are_refused() {
    let mut core = running();
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    start(&mut core, "turn_2");
    for (method, params) in [
        (
            "item/agentMessage/delta",
            json!({"threadId":THREAD,"turnId":"turn_1","itemId":"old","delta":"wrong"}),
        ),
        ("item/completed", message_completed("old", "wrong")),
        ("error", json!({"error":{"message":"wrong"}})),
        (
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{"last":{"inputTokens":99}}}),
        ),
        (
            "item/completed",
            json!({"item":{"type":"imageGeneration", "id":"old-image", "result":"data:image/png;base64,aA=="}}),
        ),
    ] {
        let mut params = params;
        params["threadId"] = json!(THREAD);
        params["turnId"] = json!("turn_1");
        let mut fx = Effects::default();
        core.notification(method, params, &mut fx);
        assert!(fx.out.is_empty(), "{method}");
    }
    let mut fx = Effects::default();
    core.request(
        RpcId::Num(42),
        "item/tool/requestUserInput",
        json!({"threadId":THREAD,"turnId":"turn_1","questions":[{"id":"q","question":"Old?"}]}),
        &mut fx,
    );
    assert!(matches!(
        fx.writes.as_slice(),
        [Write::Error(RpcId::Num(42), METHOD_NOT_FOUND, _)]
    ));
    assert!(fx.out.is_empty());
    assert!(core.questions.is_empty());
    assert_eq!(
        deltas(&notify(
            &mut core,
            "item/agentMessage/delta",
            json!({"threadId":THREAD,"turnId":"turn_2","itemId":"new","delta":"right"})
        )),
        ["right"]
    );
    assert_eq!(
        deltas(&notify(
            &mut core,
            "item/agentMessage/delta",
            message_delta("new", " compatible")
        )),
        [" compatible"]
    );
}

fn repro_descendant_started(
    core: &mut Core,
    parent: &str,
    thread: &str,
    turn: &str,
    presented: bool,
) {
    if presented {
        notify(
            core,
            "item/started",
            json!({"threadId":parent,"turnId":if parent == THREAD { "turn_1" } else { "child-turn" },
                    "item":{"id":format!("spawn-{thread}"),"type":"collabAgentToolCall",
                        "tool":"spawnAgent","status":"inProgress","receiverThreadIds":[thread]}}),
        );
    }
    notify(
        core,
        "thread/started",
        json!({"thread":{"id":thread,"parentThreadId":parent}}),
    );
    notify(
        core,
        "turn/started",
        json!({"threadId":thread,"turn":{"id":turn,"status":"inProgress"}}),
    );
}

fn repro_interactive_request(
    core: &mut Core,
    method: &str,
    thread: &str,
    turn: &str,
) -> (Vec<Value>, Vec<HarnessEvent>) {
    let mut fx = Effects::default();
    core.request(
            RpcId::Num(501),
            method,
            json!({"threadId":thread,"turnId":turn,"itemId":"child-item","command":"synthetic-command",
                "isBlocking":true,"questions":[{"id":"q","question":"Continue synthetic work?","isOther":true,"options":null}]}),
            &mut fx,
        );
    let replies = fx
        .writes
        .iter()
        .map(|write| match write {
            Write::Respond(_, result) => json!({"result":result}),
            Write::Error(_, code, message) => json!({"error":code,"message":message}),
        })
        .collect();
    (replies, events(signals(fx)))
}

#[test]
fn repro_f2_stopped_or_unrelated_child_requests_do_not_inherit_a_new_root() {
    let mut violations = Vec::new();
    for mode in [RuntimeMode::Supervised, RuntimeMode::FullAccess] {
        for source in ["stopped-child", "unrelated-thread"] {
            for method in [
                "item/commandExecution/requestApproval",
                "item/tool/requestUserInput",
            ] {
                let mut core = running();
                repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
                assert_eq!(
                    core.cancel(Instant::now()).expect("stop A").children,
                    [("child".into(), "child-turn".into())]
                );
                notify(&mut core, "turn/completed", turn_completed("turn_1"));
                assert!(core.stopped(1, vec![]));
                core.wake(&mut Effects::default());
                let seq = core.begin_turn(
                    false,
                    &TurnConfig {
                        runtime_mode: mode,
                        ..TurnConfig::default()
                    },
                );
                core.accepted(seq, Some("turn_2"));
                core.take_outbox();
                let thread = if source == "stopped-child" {
                    "child"
                } else {
                    "foreign"
                };
                let (replies, seen) =
                    repro_interactive_request(&mut core, method, thread, "child-turn");
                let refused = replies.len() == 1
                    && (replies[0].get("error").is_some()
                        || replies[0]
                            .pointer("/result/decision")
                            .and_then(Value::as_str)
                            == Some("decline")
                        || (method == "item/tool/requestUserInput"
                            && replies[0].get("result") == Some(&questions::skipped())));
                let visible = seen.iter().any(|event| {
                    matches!(
                        event,
                        HarnessEvent::ApprovalRequested { .. } | HarnessEvent::QuestionAsked { .. }
                    )
                });
                if !refused || visible || !core.approvals.is_empty() || !core.questions.is_empty() {
                    violations.push(format!(
                        "{mode:?}/{source}/{method}: replies={replies:?}, events={seen:?}"
                    ));
                }
            }
        }
    }
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn repro_f2_current_children_and_grandchildren_keep_interactions_before_presentation() {
    for presented in [true, false] {
        for grandchild in [false, true] {
            for method in [
                "item/commandExecution/requestApproval",
                "item/tool/requestUserInput",
            ] {
                let mut core = running();
                repro_descendant_started(&mut core, THREAD, "child", "child-turn", presented);
                let (thread, turn) = if grandchild {
                    repro_descendant_started(
                        &mut core,
                        "child",
                        "grandchild",
                        "grandchild-turn",
                        presented,
                    );
                    ("grandchild", "grandchild-turn")
                } else {
                    ("child", "child-turn")
                };
                let (replies, seen) = repro_interactive_request(&mut core, method, thread, turn);
                assert!(
                    replies.is_empty(),
                    "{presented}/{thread}/{method}: {replies:?}"
                );
                assert_eq!(seen.len(), 1, "{seen:?}");
                let request = RequestId("501".into());
                let (rpc, response) = if method == "item/commandExecution/requestApproval" {
                    assert!(
                        matches!(&seen[0], HarnessEvent::ApprovalRequested { request_id, .. } if *request_id == request)
                    );
                    core.answer_approval(&request, true)
                        .expect("valid child approval")
                } else {
                    assert!(
                        matches!(&seen[0], HarnessEvent::QuestionAsked { request_id, .. } if *request_id == request)
                    );
                    core.answer_question(&request, &UserQuestionReply::Skipped)
                        .expect("valid child question")
                };
                assert_eq!(rpc, RpcId::Num(501));
                assert_eq!(
                    response,
                    if method == "item/commandExecution/requestApproval" {
                        json!({"decision":"accept"})
                    } else {
                        questions::skipped()
                    }
                );
                assert!(core.approvals.is_empty());
                assert!(core.questions.is_empty());
            }
        }
    }
}

#[test]
fn an_item_request_without_its_thread_or_turn_is_refused() {
    for params in [
        json!({"threadId":THREAD,"itemId":"cmd","command":"rm -rf build"}),
        json!({"turnId":"turn_1","itemId":"cmd","command":"rm -rf build"}),
    ] {
        let mut core = Core::new(PathBuf::from("/w"), false, BOUND);
        core.bind(THREAD.into(), None, None, None);
        let seq = core.begin_turn(
            false,
            &TurnConfig {
                runtime_mode: RuntimeMode::FullAccess,
                ..TurnConfig::default()
            },
        );
        core.accepted(seq, Some("turn_1"));
        core.take_outbox();
        let mut fx = Effects::default();
        core.request(
            RpcId::Num(7),
            "item/commandExecution/requestApproval",
            params,
            &mut fx,
        );
        assert!(
            matches!(
                fx.writes.as_slice(),
                [Write::Error(RpcId::Num(7), METHOD_NOT_FOUND, _)]
            ),
            "{:?}",
            fx.writes.len()
        );
    }
}

#[test]
fn a_childs_waiting_request_ends_with_the_child_turn() {
    for method in [
        "item/commandExecution/requestApproval",
        "item/tool/requestUserInput",
    ] {
        let mut core = running();
        repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
        let (replies, seen) = repro_interactive_request(&mut core, method, "child", "child-turn");
        assert!(
            replies.is_empty() && seen.len() == 1,
            "{replies:?} {seen:?}"
        );
        let request = RequestId("501".into());
        let ended = notify(
            &mut core,
            "turn/completed",
            json!({"threadId":"child","turn":{"id":"child-turn","status":"completed"}}),
        );
        let resolved = if method == "item/commandExecution/requestApproval" {
            HarnessEvent::ApprovalResolved {
                request_id: request.clone(),
                decision: ApprovalDecision::Cancelled,
            }
        } else {
            HarnessEvent::QuestionResolved {
                request_id: request.clone(),
                decision: QuestionDecision::Cancelled,
            }
        };
        assert_eq!(ended, [resolved]);
        assert!(core.answer_approval(&request, true).is_err());
        assert!(
            core.answer_question(&request, &UserQuestionReply::Skipped)
                .is_err()
        );
    }
}

#[test]
fn a_background_childs_request_waits_on_its_native_record() {
    for (method, kind) in [
        (
            "item/commandExecution/requestApproval",
            NativeInteractionKind::Approval,
        ),
        (
            "item/tool/requestUserInput",
            NativeInteractionKind::Question,
        ),
    ] {
        let mut core = running();
        repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
        notify(&mut core, "turn/completed", turn_completed("turn_1"));
        assert_eq!(core.subagents.running_ids(), ["child"]);
        let mut fx = Effects::default();
        core.request(
            RpcId::Num(501),
            method,
            json!({"threadId":"child","turnId":"child-turn","itemId":"child-item",
                    "command":"find /work -name '*.md' -delete","isBlocking":true,
                    "questions":[{"id":"q","question":"Continue synthetic work?","isOther":true,
                        "options":null}]}),
            &mut fx,
        );
        assert!(fx.writes.is_empty(), "{method}: answered for the user");
        let seen = signals(fx);
        assert!(events(seen.clone()).is_empty(), "{seen:?}");
        let observed = seen
            .iter()
            .find_map(|signal| match signal {
                HarnessSignal::NativeAgent(obs) if obs.key == "child" => Some(obs.clone()),
                _ => None,
            })
            .expect("the child's record shows the request");
        assert_eq!(observed.interactions.len(), 1, "{observed:?}");
        let asked = &observed.interactions[0];
        assert_eq!(asked.kind, kind);
        assert_eq!(
            asked.command.as_deref(),
            (kind == NativeInteractionKind::Approval).then_some("find /work -name '*.md' -delete")
        );
        let (rpc, _) = match kind {
            NativeInteractionKind::Approval => {
                core.answer_approval(&asked.request_id, true).unwrap()
            }
            _ => core
                .answer_question(&asked.request_id, &UserQuestionReply::Skipped)
                .unwrap(),
        };
        assert_eq!(rpc, RpcId::Num(501));
        let after = core.take_outbox();
        assert!(after.iter().any(|signal| matches!(signal,
                HarnessSignal::NativeAgent(obs) if obs.key == "child" && obs.interactions.is_empty())));
    }
}

#[test]
fn a_child_thread_running_after_the_root_turn_is_a_background_agent() {
    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    let background = |seen: Vec<HarnessEvent>| {
        seen.into_iter().rev().find_map(|event| match event {
            HarnessEvent::BackgroundUpdated { tasks, agents } => Some((tasks, agents)),
            _ => None,
        })
    };
    let mut fx = Effects::default();
    core.notification("turn/completed", turn_completed("turn_1"), &mut fx);
    let (tasks, agents) = background(events(signals(fx))).expect("background work");
    assert_eq!((tasks.len(), agents), (1, 1), "{tasks:?}");
    let ended = notify(
        &mut core,
        "turn/completed",
        json!({"threadId":"child","turn":{"id":"child-turn","status":"completed"}}),
    );
    assert_eq!(background(ended), Some((Vec::new(), 0)));
}

fn reports_activity(fx: Effects, jobs: &[&str]) -> bool {
    let seen = signals(fx);
    assert!(
        !seen.iter().any(|signal| matches!(
            signal,
            HarnessSignal::TurnStarted { .. } | HarnessSignal::Event(_)
        )),
        "idle output fabricated a root turn: {seen:?}"
    );
    seen.iter().any(|signal| {
        matches!(signal,
            HarnessSignal::ExecutionState { running, known: true, .. } if running == jobs
        )
    })
}

#[tokio::test(start_paused = true)]
async fn current_descendant_output_reports_activity_at_most_once_a_minute() {
    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    let delta = |thread: &str, turn: &str| json!({"threadId":thread,"turnId":turn,"itemId":"build","delta":"x"});
    let output = "item/commandExecution/outputDelta";
    for (params, expected) in [
        (delta("child", "old-turn"), false),
        (delta("unrelated", "other-turn"), false),
        (delta("child", "child-turn"), true),
        (delta("child", "child-turn"), false),
    ] {
        let mut fx = Effects::default();
        core.notification(output, params.clone(), &mut fx);
        assert_eq!(reports_activity(fx, &["child"]), expected, "{params}");
    }
    tokio::time::advance(ACTIVITY_REPORT_EVERY).await;
    let mut fx = Effects::default();
    core.notification(output, delta("child", "child-turn"), &mut fx);
    assert!(reports_activity(fx, &["child"]), "a minute later");
    notify(
        &mut core,
        "turn/completed",
        json!({"threadId":"child",
            "turn":{"id":"child-turn","status":"completed"}}),
    );
    tokio::time::advance(ACTIVITY_REPORT_EVERY).await;
    let mut fx = Effects::default();
    core.notification(output, delta("child", "child-turn"), &mut fx);
    assert!(signals(fx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn background_terminal_output_reports_activity_until_it_completes() {
    let mut core = running();
    notify(&mut core, "item/started", terminal(THREAD, "turn_1", "p1"));
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    let delta =
        |item: &str| json!({"threadId":THREAD,"turnId":"turn_1","itemId":item,"delta":"compiling"});
    let output = "item/commandExecution/outputDelta";
    let job = format!("terminal:{THREAD}:p1");
    let mut fx = Effects::default();
    core.notification(output, delta("p0"), &mut fx);
    assert!(!reports_activity(fx, &[&job]), "unknown command");
    let mut fx = Effects::default();
    core.notification(output, delta("p1"), &mut fx);
    assert!(reports_activity(fx, &[&job]), "live command");
    notify(
        &mut core,
        "item/completed",
        json!({"threadId":THREAD,"turnId":"turn_1","item":{
            "id":"p1","type":"commandExecution","status":"completed","exitCode":0
        }}),
    );
    tokio::time::advance(ACTIVITY_REPORT_EVERY).await;
    let mut fx = Effects::default();
    core.notification(output, delta("p1"), &mut fx);
    assert!(!reports_activity(fx, &[]), "finished command");
}

#[test]
fn an_idle_descendant_stop_keeps_native_ids_and_late_terminal_containment() {
    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    let (interrupt, terminals) = core.stop_background();
    assert!(interrupt.root.is_none() && terminals.is_empty());
    assert_eq!(interrupt.children, [("child".into(), "child-turn".into())]);
    assert_eq!(core.subagents.running_ids(), ["child"]);
    assert!(
        core.stop_background().0.children.is_empty(),
        "Stop must be idempotent"
    );
    notify(
        &mut core,
        "item/started",
        terminal("child", "child-turn", "late"),
    );
    assert!(matches!(core.failure, Some(HarnessError::Protocol { .. })));
}

fn ask_as(core: &mut Core, id: i64, method: &str, thread: &str, turn: &str, blocking: bool) {
    core.request(
        RpcId::Num(id),
        method,
        json!({"threadId":thread,"turnId":turn,"itemId":format!("item-{id}"),
                "command":"synthetic-command","isBlocking":blocking,
                "questions":[{"id":"q","question":"Go on?","isOther":true,"options":null}]}),
        &mut Effects::default(),
    );
}

const APPROVAL: &str = "item/commandExecution/requestApproval";
const QUESTION: &str = "item/tool/requestUserInput";

fn cancelled_approval(id: &str) -> HarnessSignal {
    HarnessSignal::Event(HarnessEvent::ApprovalResolved {
        request_id: RequestId(id.into()),
        decision: ApprovalDecision::Cancelled,
    })
}

fn cancelled_question(id: &str) -> HarnessSignal {
    HarnessSignal::Event(HarnessEvent::QuestionResolved {
        request_id: RequestId(id.into()),
        decision: QuestionDecision::Cancelled,
    })
}

fn native_requests(seen: &[HarnessSignal], thread: &str) -> Option<Vec<String>> {
    seen.iter().rev().find_map(|signal| match signal {
        HarnessSignal::NativeAgent(obs) if obs.key == thread => Some(
            obs.interactions
                .iter()
                .map(|interaction| interaction.request_id.0.clone())
                .collect(),
        ),
        _ => None,
    })
}

#[test]
fn a_live_childs_requests_move_to_its_record_when_the_root_turn_ends() {
    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    ask_as(&mut core, 1, APPROVAL, "child", "child-turn", false);
    ask_as(&mut core, 2, QUESTION, "child", "child-turn", true);
    ask_as(&mut core, 3, QUESTION, "child", "child-turn", true);
    ask_as(&mut core, 4, APPROVAL, THREAD, "turn_1", false);
    let mut fx = Effects::default();
    core.notification("turn/completed", turn_completed("turn_1"), &mut fx);
    assert!(fx.writes.is_empty(), "answered for the user");
    let seen = signals(fx);
    for settled in [
        cancelled_approval("1"),
        cancelled_question("2"),
        cancelled_approval("4"),
    ] {
        assert!(seen.contains(&settled), "{settled:?} in {seen:?}");
    }
    assert!(
        !seen.contains(&cancelled_question("3")),
        "a question never shown has no card to settle"
    );
    assert_eq!(
        native_requests(&seen, "child").as_deref(),
        Some(&["1".to_owned(), "2".to_owned(), "3".to_owned()][..])
    );
    assert!(core.answer_approval(&RequestId("4".into()), true).is_err());
    let (rpc, response) = core.answer_approval(&RequestId("1".into()), true).unwrap();
    assert_eq!(
        (rpc, response),
        (RpcId::Num(1), json!({"decision":"accept"}))
    );
    for id in [2, 3] {
        let (rpc, _) = core
            .answer_question(&RequestId(id.to_string()), &UserQuestionReply::Skipped)
            .unwrap();
        assert_eq!(rpc, RpcId::Num(id));
    }
    assert_eq!(
        native_requests(&core.take_outbox(), "child").as_deref(),
        Some(&[][..])
    );
}

#[test]
fn a_stopped_or_ended_childs_request_still_withdraws() {
    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    ask_as(&mut core, 1, APPROVAL, "child", "child-turn", false);
    core.cancel(Instant::now()).expect("stop");
    let seen = core.take_outbox();
    assert!(seen.contains(&cancelled_approval("1")), "{seen:?}");
    assert!(core.approvals.is_empty(), "the stopped child's request");

    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    ask_as(&mut core, 1, APPROVAL, "child", "child-turn", false);
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    let mut fx = Effects::default();
    core.notification(
        "turn/completed",
        json!({"threadId":"child","turn":{"id":"child-turn","status":"completed"}}),
        &mut fx,
    );
    assert_eq!(
        native_requests(&signals(fx), "child").as_deref(),
        Some(&[][..])
    );
    assert!(core.answer_approval(&RequestId("1".into()), true).is_err());
}

#[test]
fn a_request_codex_resolved_leaves_the_background_childs_record_at_once() {
    for method in [APPROVAL, QUESTION] {
        let mut core = running();
        repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
        repro_descendant_started(&mut core, THREAD, "other", "other-turn", true);
        notify(&mut core, "turn/completed", turn_completed("turn_1"));
        ask_as(&mut core, 1, method, "child", "child-turn", true);
        ask_as(&mut core, 2, method, "other", "other-turn", true);
        let mut fx = Effects::default();
        core.notification(
            "serverRequest/resolved",
            json!({"threadId":"child","requestId":1}),
            &mut fx,
        );
        let seen = signals(fx);
        assert_eq!(
            native_requests(&seen, "child").as_deref(),
            Some(&[][..]),
            "{method}"
        );
        assert_eq!(native_requests(&seen, "other"), None, "{method}");
        assert!(events(seen).is_empty(), "{method}: a record has no card");
        let answered = if method == APPROVAL {
            core.answer_approval(&RequestId("2".into()), true)
        } else {
            core.answer_question(&RequestId("2".into()), &UserQuestionReply::Skipped)
        };
        assert_eq!(answered.expect("the other child's").0, RpcId::Num(2));
    }
}

#[tokio::test(start_paused = true)]
async fn a_moved_question_doesnt_hide_the_next_turns_deadline() {
    let mut core = running();
    repro_descendant_started(&mut core, THREAD, "child", "child-turn", true);
    ask_as(&mut core, 1, QUESTION, "child", "child-turn", true);
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    start(&mut core, "turn_2");
    ask_as(&mut core, 2, QUESTION, THREAD, "turn_2", false);
    let due = core.deadline().expect("the timed question's deadline");
    let mut fx = Effects::default();
    core.tick(due, &mut fx);
    assert!(matches!(
        fx.writes.as_slice(),
        [Write::Respond(RpcId::Num(2), _)]
    ));
    assert!(core.questions.iter().any(|q| q.rpc == RpcId::Num(1)));
}

fn timed_out_as(core: &Core) -> Option<&'static str> {
    match core.failure {
        Some(HarnessError::TimedOut { what, after }) => {
            assert_eq!(after, STOP_TIMEOUT);
            Some(what)
        }
        _ => None,
    }
}

#[test]
fn a_cleaned_stop_bounds_the_wait_for_native_completion() {
    let mut core = running();
    let now = Instant::now();
    core.cancel(now).expect("stop");
    core.stop_acknowledged(1);
    assert_eq!(core.deadline(), None);
    assert!(core.stop_cleaned(1, now));
    let later = now + Duration::from_secs(5);
    assert!(!core.stop_cleaned(1, later), "a frame extends nothing");
    assert_eq!(core.deadline(), Some(now + STOP_TIMEOUT));
    core.tick(
        now + STOP_TIMEOUT - Duration::from_millis(1),
        &mut Effects::default(),
    );
    assert_eq!(timed_out_as(&core), None);
    core.tick(now + STOP_TIMEOUT, &mut Effects::default());
    assert_eq!(timed_out_as(&core), Some(NO_NATIVE_COMPLETION));
    assert!(
        events(core.take_outbox())
            .iter()
            .any(|event| matches!(event,
                HarnessEvent::Error { message, continues: true, .. }
                    if message.contains(NO_NATIVE_COMPLETION))),
        "the user sees why the process went"
    );
}

#[test]
fn a_terminal_holds_the_completion_deadline_back_until_it_is_cleaned() {
    let mut core = running();
    notify(&mut core, "item/started", terminal(THREAD, "turn_1", "p1"));
    let now = Instant::now();
    core.cancel(now).expect("stop");
    core.stop_acknowledged(1);
    assert!(!core.stop_cleaned(1, now), "p1 still awaits cleanup");
    assert_eq!(core.take_terminals(1).len(), 1);
    assert_eq!(core.deadline(), None, "no deadline during cleanup");
    assert!(core.stop_cleaned(1, now));
    notify(&mut core, "item/started", terminal(THREAD, "turn_1", "p2"));
    assert_eq!(core.deadline(), None, "a late terminal clears it");
    core.tick(now + STOP_TIMEOUT, &mut Effects::default());
    assert_eq!(timed_out_as(&core), None);
    assert_eq!(core.take_terminals(1)[0].process, "p2");
    let fresh = now + STOP_TIMEOUT;
    assert!(core.stop_cleaned(1, fresh));
    assert_eq!(core.deadline(), Some(fresh + STOP_TIMEOUT));
}

const BOUND: Duration = Duration::from_secs(120);

fn turn_started(native: &str) -> Value {
    json!({"threadId": THREAD, "turn": {"id": native, "status": "inProgress"}})
}

#[test]
fn a_root_turn_codex_starts_itself_is_a_wake_unless_a_stop_holds_it_back() {
    let mut core = running();
    let mut fx = Effects::default();
    core.notification("turn/completed", turn_completed("turn_1"), &mut fx);
    let mut fx = Effects::default();
    core.notification("turn/started", turn_started("turn_1"), &mut fx);
    core.notification(
        "turn/started",
        json!({"threadId": "child", "turn": {"id": "child_1", "status": "inProgress"}}),
        &mut fx,
    );
    assert!(signals(fx).is_empty());
    let mut fx = Effects::default();
    core.notification("turn/started", turn_started("turn_2"), &mut fx);
    let woke = signals(fx);
    assert_eq!(
        woke.first(),
        Some(&HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Harness,
                summary: None,
            },
        })
    );
    assert!(
        woke.contains(&HarnessSignal::Event(HarnessEvent::TurnStarted {
            provider_turn_id: "turn_2".into(),
        }))
    );
    let mut fx = Effects::default();
    core.notification("turn/completed", turn_completed("turn_2"), &mut fx);
    assert!(matches!(
        signals(fx).last(),
        Some(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed
        })
    ));

    start(&mut core, "turn_3");
    core.cancel(Instant::now()).expect("stop");
    let mut fx = Effects::default();
    core.notification("turn/completed", turn_completed("turn_3"), &mut fx);
    assert!(core.stopped(3, vec![]));
    core.wake(&mut fx);
    let mut fx = Effects::default();
    core.notification("turn/started", turn_started("turn_4"), &mut fx);
    assert_eq!(fx.interrupts, [(THREAD.to_owned(), "turn_4".to_owned())]);
    assert!(signals(fx).is_empty());
    assert!(!core.busy());
}

const THREAD: &str = "thr_1";

#[test]
fn a_kept_question_no_longer_answers_itself() {
    let mut core = running();
    ask(&mut core, 91, false);
    let deadline = core.deadline().expect("a deadline");
    core.keep_open(&RequestId("91".into())).expect("kept");
    assert_eq!(
        events(core.take_outbox()),
        [HarnessEvent::QuestionUpdated {
            request_id: RequestId("91".into()),
            auto_resolve_at: None,
        }]
    );
    assert_eq!(core.deadline(), None);
    let mut fx = Effects::default();
    core.tick(deadline + BOUND, &mut fx);
    assert!(fx.writes.is_empty() && fx.out.is_empty());
    assert!(
        matches!(
            core.keep_open(&RequestId("92".into())),
            Err(HarnessError::Protocol { .. })
        ),
        "only an open question can be kept open"
    );
}

fn retry(core: &mut Core) -> Vec<HarnessEvent> {
    notify(
        core,
        "error",
        json!({"threadId": THREAD, "willRetry": true,
                "error": {"message": "Reconnecting... waiting for network", "additionalDetails": "Connection failed"}}),
    )
}

#[test]
fn the_turn_end_clears_the_retry_line() {
    let mut core = running();
    assert_eq!(
        retry(&mut core),
        [HarnessEvent::RetryUpdated {
            text: Some("Reconnecting... waiting for network · Connection failed".into())
        }]
    );
    let ended = notify(
        &mut core,
        "turn/completed",
        json!({"threadId": THREAD, "turn": {"id": "turn_1", "status": "interrupted"}}),
    );
    assert!(
        ended.contains(&HarnessEvent::RetryUpdated { text: None }),
        "{ended:?}"
    );
}

mod streams;
use streams::*;

mod asking;
use asking::*;

mod usage;

mod routing;

mod agents;
