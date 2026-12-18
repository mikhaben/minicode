mod steer_custody;

use super::*;
use serde_json::json;

fn running() -> (Core, u64) {
    let mut core = Core::new();
    core.bound = true;
    let seq = core.begin(false);
    core.take_outbox();
    (core, seq)
}

#[test]
fn question_dialogs_preserve_long_native_request_ids() {
    let id = "界🙂\"quoted\":?!".repeat(60);
    let request = UiRequest::Text {
        id: id.clone(),
        title: "Input".into(),
    };
    let (mut core, _) = running();
    core.ui_request(request.clone(), None, &mut Effects::default());
    let signals = core.take_outbox();
    assert!(signals.iter().any(|signal| matches!(signal,
            HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, questions, .. })
                if request_id.0 == id && questions[0].id == id)));
    let value = answer_value(
        &request,
        &BTreeMap::new(),
        &[(id.clone(), "Answer".into())].into(),
    )
    .unwrap();
    assert_eq!(
        request.response(true, Some(&value)),
        json!({"type": "extension_ui_response", "id": id, "value": "Answer"})
    );
}

#[test]
fn select_dialog_other_is_a_literal_choice_and_text_dialogs_accept_free_text() {
    let select = UiRequest::Select {
        id: "select".into(),
        title: "Language?".into(),
        options: vec!["Other".into()],
    };
    let input = UiRequest::Text {
        id: "input".into(),
        title: "Language?".into(),
    };
    let (mut core, _) = running();
    for request in [&select, &input] {
        core.ui_request(request.clone(), None, &mut Effects::default());
    }
    let questions: Vec<_> = core
        .take_outbox()
        .into_iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::QuestionAsked { questions, .. }) => Some(questions),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!questions[0].allow_custom);
    assert!(questions[1].allow_custom);
    let answers = [("select".into(), vec!["0".into()])].into();
    let written = [
        ("select".into(), "Rust".into()),
        ("input".into(), "Rust".into()),
    ]
    .into();
    let selected = answer_value(&select, &answers, &written).unwrap();
    assert_eq!(
        select.response(true, Some(&selected)),
        json!({"type": "extension_ui_response", "id": "select", "value": "Other"})
    );
    let text = answer_value(&input, &BTreeMap::new(), &written).unwrap();
    assert_eq!(
        input.response(true, Some(&text)),
        json!({"type": "extension_ui_response", "id": "input", "value": "Rust"})
    );
}

#[test]
fn retained_input_blocks_idle_even_when_pi_reports_no_work() {
    let mut core = Core::new();
    assert!(core.idle_compaction_ready());
    core.steer_sent("owned".into());
    core.op(
        Op::InputAdmitted { id: "owned".into() },
        &mut Effects::default(),
    );
    assert!(!core.idle_compaction_ready());
    let mut fx = Effects::default();
    core.frame(&json!({"type":"agent_end"}), &mut fx);
    assert!(
        !core.idle_compaction_ready(),
        "agent_end is not input consumption proof"
    );
}

#[test]
fn a_user_message_with_a_steers_receipt_starts_only_that_steer() {
    let started = |core: &mut Core| -> Vec<String> {
        core.take_outbox()
            .into_iter()
            .filter_map(|signal| match signal {
                HarnessSignal::InputLifecycle { id, state } if state == "started" => Some(id),
                _ => None,
            })
            .collect()
    };
    let user = |content: Value| json!({"type": "message_start", "message": {"role": "user", "content": content}});
    let mut core = Core::new();
    core.bind(Vec::new());
    core.steer_sent("first".into());
    core.steer_sent("second".into());
    core.steer_sent("other".into());
    let first = super::super::steering::tracked_text("first", "Look\n\nfile.txt");
    let second = super::super::steering::tracked_text("second", "Look\n\nfile.txt");
    feed(
        &mut core,
        &[
            json!({"type": "message_start", "message": {"role": "assistant", "content": [{"type": "text", "text": "Other"}]}}),
            user(json!([{"type": "text", "text": "Something else"}])),
            user(
                json!([{"type": "text", "text": format!("{second}\n\n[Image: original 3024x1744, displayed at 2000x1153. Multiply coordinates by 1.51 to map to original image.]")}, {"type": "image", "data": "x"}]),
            ),
        ],
    );
    assert_eq!(started(&mut core), ["second"]);
    feed(&mut core, &[user(json!(first.clone())), user(json!(first))]);
    assert_eq!(started(&mut core), ["first"]);
    core.steer_refused("other");
    feed(
        &mut core,
        &[user(json!(super::super::steering::tracked_text(
            "other", "Other"
        )))],
    );
    assert!(started(&mut core).is_empty());
    core.steer_sent("late".into());
    core.forget_steers();
    feed(
        &mut core,
        &[user(json!(super::super::steering::tracked_text(
            "late", "Next"
        )))],
    );
    assert!(started(&mut core).is_empty(), "a prompt's own message");
}

fn feed(core: &mut Core, frames: &[Value]) -> Effects {
    let mut fx = Effects::default();
    for frame in frames {
        core.frame(frame, &mut fx);
    }
    fx
}

fn probe(fx: &Effects) -> (u64, u64) {
    match fx.tasks.last().expect("ordered idle probe") {
        Task::ConfirmIdle { seq, generation } => (*seq, *generation),
        _ => panic!("must confirm idle before stats"),
    }
}

fn finish_idle(core: &mut Core, fx: &Effects) -> Vec<HarnessSignal> {
    let (seq, generation) = probe(fx);
    let mut idle = Effects::default();
    core.op(
        Op::Idle {
            seq,
            generation,
            busy: Some(false),
        },
        &mut idle,
    );
    assert!(matches!(idle.tasks.as_slice(), [Task::Stats { .. }]));
    core.op(
        Op::Stats {
            seq,
            generation,
            context: None,
        },
        &mut Effects::default(),
    );
    core.take_outbox()
}

fn events(signals: Vec<HarnessSignal>) -> Vec<HarnessEvent> {
    signals
        .into_iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

#[test]
fn extension_state_updates_are_not_transcript_lines() {
    let (mut core, _) = running();
    let ui = |method: &str, extra: Value| {
        let mut frame = json!({"type": "extension_ui_request", "id": method, "method": method});
        if let (Value::Object(frame), Value::Object(extra)) = (&mut frame, extra) {
            frame.extend(extra);
        }
        frame
    };
    let fx = feed(
        &mut core,
        &[
            ui(
                "setStatus",
                json!({"statusKey": "pi-effort-thinking", "statusText": "think:low"}),
            ),
            ui("setWidget", json!({"widgetKey": "w", "widgetLines": ["a"]})),
            ui("setTitle", json!({"title": "pi"})),
            ui("set_editor_text", json!({"text": "draft"})),
            ui(
                "notify",
                json!({"message": "Fast mode ON", "notifyType": "warning"}),
            ),
        ],
    );
    assert!(fx.writes.is_empty());
    assert_eq!(
        events(core.take_outbox()),
        [HarnessEvent::Status {
            text: "Fast mode ON".into()
        }]
    );
}

#[test]
fn the_thinking_level_follows_what_pi_reports() {
    let mut core = Core::new();
    core.thinking = Some("low".into());
    feed(
        &mut core,
        &[json!({"type": "thinking_level_changed", "level": "medium"})],
    );
    assert_eq!(core.thinking.as_deref(), Some("medium"));
    feed(
        &mut core,
        &[json!({"type": "thinking_level_changed", "level": "turbo"})],
    );
    assert_eq!(core.thinking.as_deref(), Some("medium"));
}

#[test]
fn an_automatic_compaction_reports_its_estimate() {
    let mut core = Core::new();
    core.bound = true;
    core.context_window = Some(272_000);
    feed(
        &mut core,
        &[
            json!({"type": "compaction_start"}),
            json!({"type": "compaction_end", "result": {"estimatedTokensAfter": 41_000}}),
        ],
    );
    assert_eq!(
        events(core.take_outbox()),
        [HarnessEvent::Context {
            used: Some(41_000),
            window: Some(272_000),
        }]
    );
    let (mut core, _) = running();
    core.manual_compacting = Some(1);
    feed(
        &mut core,
        &[json!({"type": "compaction_end", "result": {"estimatedTokensAfter": 41_000}})],
    );
    assert!(
        !events(core.take_outbox())
            .iter()
            .any(|event| matches!(event, HarnessEvent::Context { .. })),
        "the compact answer reports it"
    );
}

#[test]
fn a_confirm_keeps_its_own_text_while_a_tool_runs() {
    let (mut core, _) = running();
    let confirm = |id: &str| {
        json!({"type": "extension_ui_request", "id": id, "method": "confirm",
                "title": "Allow exec?", "message": "{\"code\": \"ls\"}"})
    };
    let asked = |events: &[HarnessEvent]| {
        events
            .iter()
            .filter_map(|event| match event {
                HarnessEvent::ApprovalRequested { title, call_id, .. } => {
                    Some((title.clone(), call_id.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let own = || ("Allow exec? — {\"code\": \"ls\"}".to_owned(), None);
    feed(
        &mut core,
        &[
            json!({"type": "tool_execution_start", "toolCallId": "call|1", "toolName": "exec",
                    "args": {"code": "ls"}}),
            confirm("c1"),
        ],
    );
    let first = events(core.take_outbox());
    assert_eq!(asked(&first), [own()]);
    assert!(
        first.iter().all(|event| !matches!(event,
                HarnessEvent::ToolUpdated { title: Some(title), .. } if title.contains("Allow"))),
        "{first:?}"
    );
    feed(
        &mut core,
        &[
            json!({"type": "tool_execution_end", "toolCallId": "call|1", "toolName": "exec",
                    "result": {"content": []}, "isError": false}),
            confirm("c2"),
        ],
    );
    assert_eq!(asked(&events(core.take_outbox())), [own()]);
}

#[test]
fn a_dialog_with_a_timeout_counts_down_and_expires() {
    let (mut core, _) = running();
    let before = now_ms();
    let fx = feed(
        &mut core,
        &[
            json!({"type": "extension_ui_request", "id": "s1", "method": "select",
                "title": "Pick", "options": ["a"], "timeout": 5000}),
        ],
    );
    assert!(matches!(
        fx.tasks.as_slice(),
        [Task::DialogTimeout { id, after }] if id == "s1" && *after == Duration::from_secs(5)
    ));
    let at = events(core.take_outbox())
        .into_iter()
        .find_map(|event| match event {
            HarnessEvent::QuestionAsked {
                auto_resolve_at, ..
            } => auto_resolve_at,
            _ => None,
        })
        .expect("a deadline");
    assert!(at >= before + 5000 && at <= now_ms() + 5000, "{at}");
    core.op(
        Op::DialogExpired { id: "s1".into() },
        &mut Effects::default(),
    );
    assert_eq!(
        events(core.take_outbox()),
        [HarnessEvent::QuestionResolved {
            request_id: RequestId("s1".into()),
            decision: QuestionDecision::Skipped,
        }]
    );
    assert!(core.take_waiting("s1", false).is_err(), "still waiting");
    core.op(
        Op::DialogExpired { id: "s1".into() },
        &mut Effects::default(),
    );
    assert!(core.take_outbox().is_empty());
}

#[test]
fn restated_usage_sends_nothing_new() {
    let (mut core, _) = running();
    core.context_window = Some(272_000);
    let update = |delta: &str, output: u64| {
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta",
                "delta": delta, "partial": {"role": "assistant", "usage": {"input": 0,
                "output": output, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0}}}})
    };
    feed(&mut core, &[update("a", 0), update("b", 0), update("c", 0)]);
    let usage = |events: &[HarnessEvent]| {
        events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    HarnessEvent::Context { .. } | HarnessEvent::TurnMetrics(_)
                )
            })
            .count()
    };
    let first = events(core.take_outbox());
    assert!(usage(&first) <= 2, "{first:?}");
    feed(&mut core, &[update("d", 0)]);
    assert_eq!(usage(&events(core.take_outbox())), 0);
    feed(&mut core, &[update("e", 7)]);
    assert!(usage(&events(core.take_outbox())) >= 1);
}

#[test]
fn a_zero_usage_frame_is_no_reading() {
    let (mut core, _) = running();
    core.context_window = None;
    let update = |output: u64| {
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta",
                "delta": "a", "partial": {"role": "assistant", "usage": {"input": 0,
                "output": output, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0}}}})
    };
    feed(&mut core, &[update(0)]);
    assert!(
        !events(core.take_outbox())
            .iter()
            .any(|event| matches!(event, HarnessEvent::Context { .. })),
        "a zero level must not reach the meter"
    );
    feed(&mut core, &[update(9)]);
    assert!(
        events(core.take_outbox())
            .iter()
            .any(|event| matches!(event, HarnessEvent::Context { used: Some(_), .. })),
        "a real level still does"
    );
}

#[test]
fn retry_outcomes_and_nonretrying_compaction_preserve_the_final_result() {
    for recovered in [true, false] {
        let (mut core, _) = running();
        let fx = feed(
            &mut core,
            &[
                json!({"type":"message_end", "message":{"role":"assistant", "content":[], "stopReason":"error", "errorMessage":"overloaded"}}),
                json!({"type":"auto_retry_start"}),
                json!({"type":"auto_retry_end", "success":recovered, "finalError":"retry exhausted"}),
                json!({"type":"compaction_start"}),
                json!({"type":"compaction_end", "willRetry":false}),
                json!({"type":"agent_settled"}),
            ],
        );
        let signals = finish_idle(&mut core, &fx);
        let outcomes: Vec<_> = signals
            .into_iter()
            .filter_map(|s| match s {
                HarnessSignal::TurnSettled { outcome } => Some(outcome),
                _ => None,
            })
            .collect();
        assert_eq!(
            outcomes,
            [if recovered {
                TurnOutcome::Completed
            } else {
                failed("retry exhausted".into()).with_unavailable(Some(FallbackReason::Overloaded))
            }]
        );
    }
}

#[test]
fn a_native_abort_settles_cancelled_over_the_retry_it_cancelled() {
    let (mut core, _) = running();
    let fx = feed(
        &mut core,
        &[
            json!({"type":"message_end", "message":{"role":"assistant", "content":[], "stopReason":"error", "errorMessage":"overloaded"}}),
            json!({"type":"auto_retry_start"}),
            json!({"type":"auto_retry_end", "success":false, "finalError":"Retry cancelled"}),
            json!({"type":"agent_settled", "aborted":true}),
        ],
    );
    let outcomes: Vec<_> = finish_idle(&mut core, &fx)
        .into_iter()
        .filter_map(|s| match s {
            HarnessSignal::TurnSettled { outcome } => Some(outcome),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes, [TurnOutcome::Cancelled]);
}

fn settled(signals: &[HarnessSignal]) -> Option<&TurnOutcome> {
    signals.iter().find_map(|signal| match signal {
        HarnessSignal::TurnSettled { outcome } => Some(outcome),
        _ => None,
    })
}

fn answer_idle(core: &mut Core, fx: &Effects, busy: Option<bool>) -> Effects {
    let (seq, generation) = probe(fx);
    let mut next = Effects::default();
    core.op(
        Op::Idle {
            seq,
            generation,
            busy,
        },
        &mut next,
    );
    next
}

fn user_message(text: &str) -> Value {
    json!({"type": "message_start", "message": {"role": "user", "content": text}})
}

#[test]
fn a_refused_idle_confirmation_is_asked_again_and_the_turn_settles() {
    let (mut core, _) = running();
    let fx = feed(&mut core, &[json!({"type":"agent_settled"})]);
    let retry = answer_idle(&mut core, &fx, None);
    assert!(retry.lost.is_none());
    assert!(settled(&core.take_outbox()).is_none());
    let signals = finish_idle(&mut core, &retry);
    assert!(matches!(settled(&signals), Some(TurnOutcome::Completed)));
}

#[test]
fn three_failed_idle_confirmations_lose_the_process_and_inputs_stay_uncertain() {
    let (mut core, _) = running();
    core.steer_sent("owned".into());
    let first = feed(&mut core, &[json!({"type":"agent_settled"})]);
    let second = answer_idle(&mut core, &first, None);
    assert!(second.lost.is_none());
    let third = answer_idle(&mut core, &second, None);
    assert!(third.lost.is_none());
    let end = answer_idle(&mut core, &third, None);
    assert!(end.tasks.is_empty(), "a third failure asks no more");
    let error = end.lost.expect("the third failure loses the process");
    assert!(core.live(), "process loss, not this step, ends the turn");
    let mut fx = Effects::default();
    core.exited(true, "unused", Some(error), &mut fx);
    let signals = core.take_outbox();
    assert!(matches!(
        settled(&signals),
        Some(TurnOutcome::FailedBy { .. })
    ));
    assert!(
        !signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::InputLifecycle { .. })),
        "losing the process proves nothing about the steer"
    );
    assert!(!core.idle_compaction_ready());
}

#[test]
fn a_busy_answer_spends_no_attempts_and_keeps_the_turn_open() {
    let (mut core, _) = running();
    let fx = feed(&mut core, &[json!({"type":"agent_settled"})]);
    let one_failure = answer_idle(&mut core, &fx, None);
    let busy = answer_idle(&mut core, &one_failure, Some(true));
    assert!(busy.tasks.is_empty(), "busy schedules no retry");
    assert!(busy.lost.is_none());
    assert!(settled(&core.take_outbox()).is_none());

    let fx = feed(
        &mut core,
        &[
            json!({"type":"agent_start"}),
            json!({"type":"agent_settled"}),
        ],
    );
    let retry = answer_idle(&mut core, &fx, None);
    let retry = answer_idle(&mut core, &retry, None);
    assert!(retry.lost.is_none(), "the busy answer restarted the count");
    let signals = finish_idle(&mut core, &retry);
    assert!(matches!(settled(&signals), Some(TurnOutcome::Completed)));
}

#[test]
fn failed_idle_and_stale_stats_do_not_settle_new_activity() {
    for activity in ["agent_start", "compaction_start", "steer"] {
        let (mut core, seq) = running();
        let fx = feed(&mut core, &[json!({"type":"agent_end"})]);
        let (_, generation) = probe(&fx);
        let mut next = Effects::default();
        core.op(
            Op::Idle {
                seq,
                generation,
                busy: None,
            },
            &mut next,
        );
        assert!(
            core.take_outbox()
                .iter()
                .all(|s| !matches!(s, HarnessSignal::TurnSettled { .. }))
        );
        let (_, generation) = probe(&next);
        core.op(
            Op::Idle {
                seq,
                generation,
                busy: Some(false),
            },
            &mut Effects::default(),
        );
        if activity == "steer" {
            core.invalidate_idle();
        } else {
            feed(&mut core, &[json!({"type":activity})]);
        }
        let mut next = Effects::default();
        core.op(
            Op::Stats {
                seq,
                generation,
                context: None,
            },
            &mut next,
        );
        assert!(
            matches!(next.tasks.as_slice(), [Task::ConfirmIdle { generation: g, .. }] if *g != generation)
        );
        assert!(
            core.take_outbox()
                .iter()
                .all(|s| !matches!(s, HarnessSignal::TurnSettled { .. }))
        );
    }
}

#[test]
fn a_turns_metrics_sum_its_responses() {
    let (mut core, _) = running();
    let usage = |input, output| json!({"input": input, "output": output, "cacheRead": 0});
    feed(
        &mut core,
        &[
            json!({"type":"message_update", "assistantMessageEvent":{"type":"text_delta", "contentIndex":0, "delta":"a", "partial":{"usage": usage(10, 3)}}}),
            json!({"type":"message_end", "message":{"role":"assistant", "content":[], "usage": usage(10, 5)}}),
            json!({"type":"turn_end", "message":{"role":"assistant", "content":[], "usage": usage(10, 5)}}),
            json!({"type":"message_update", "assistantMessageEvent":{"type":"text_delta", "contentIndex":0, "delta":"b", "partial":{"usage": usage(20, 2)}}}),
            json!({"type":"message_end", "message":{"role":"assistant", "content":[], "usage": usage(20, 7)}}),
            json!({"type":"turn_end", "message":{"role":"assistant", "content":[], "usage": usage(20, 7)}}),
        ],
    );
    let reported: Vec<_> = core
        .take_outbox()
        .into_iter()
        .filter_map(|s| match s {
            HarnessSignal::Event(HarnessEvent::TurnMetrics(m)) => {
                Some((m.input_tokens, m.output_tokens))
            }
            _ => None,
        })
        .collect();
    assert_eq!(reported.last(), Some(&(Some(30), Some(12))));
    assert_eq!(reported[1], (Some(10), Some(5)));
}

#[test]
fn final_content_is_reconciled_once_per_message_and_content_index() {
    let (mut core, _) = running();
    feed(
        &mut core,
        &[
            json!({"type":"message_update", "assistantMessageEvent":{"type":"text_delta", "contentIndex":0, "delta":"Hel"}}),
            json!({"type":"message_update", "assistantMessageEvent":{"type":"text_end", "contentIndex":0, "content":"Hello"}}),
            json!({"type":"message_end", "message":{"role":"assistant", "content":[{"type":"text","text":"Hello"},{"type":"thinking","thinking":"Think"}]}}),
            json!({"type":"message_end", "message":{"role":"assistant", "content":[{"type":"text","text":"Hello"}]}}),
        ],
    );
    let events: Vec<_> = core
        .take_outbox()
        .into_iter()
        .filter_map(|s| match s {
            HarnessSignal::Event(
                e @ (HarnessEvent::MessageDelta { .. }
                | HarnessEvent::ReasoningDelta { .. }
                | HarnessEvent::MessageCompleted
                | HarnessEvent::ReasoningCompleted),
            ) => Some(e),
            _ => None,
        })
        .collect();
    assert_eq!(
        events,
        [
            HarnessEvent::MessageDelta { text: "Hel".into() },
            HarnessEvent::MessageDelta { text: "lo".into() },
            HarnessEvent::ReasoningDelta {
                text: "Think".into()
            },
            HarnessEvent::MessageCompleted,
            HarnessEvent::ReasoningCompleted,
            HarnessEvent::MessageDelta {
                text: "Hello".into()
            },
            HarnessEvent::MessageCompleted,
            HarnessEvent::ReasoningCompleted,
        ]
    );
}

#[test]
fn command_ack_and_compaction_only_commands_require_current_idle_proof() {
    for compact in [false, true] {
        let (mut core, seq) = running();
        if compact {
            feed(&mut core, &[json!({"type":"compaction_start"})]);
        }
        let mut fx = Effects::default();
        core.op(
            Op::PromptAck {
                seq,
                command_only: true,
            },
            &mut fx,
        );
        let (_, generation) = probe(&fx);
        assert!(
            core.take_outbox()
                .iter()
                .all(|s| !matches!(s, HarnessSignal::TurnSettled { .. }))
        );
        if compact {
            let mut busy = Effects::default();
            core.op(
                Op::Idle {
                    seq,
                    generation,
                    busy: Some(false),
                },
                &mut busy,
            );
            assert!(busy.tasks.is_empty(), "compaction still runs");
            fx = feed(
                &mut core,
                &[json!({"type":"compaction_end", "willRetry":false})],
            );
        }
        let signals = finish_idle(&mut core, &fx);
        assert_eq!(
            signals
                .iter()
                .filter(|s| matches!(
                    s,
                    HarnessSignal::TurnSettled {
                        outcome: TurnOutcome::Completed
                    }
                ))
                .count(),
            1
        );
    }
    let (mut core, seq) = running();
    feed(&mut core, &[json!({"type":"agent_start"})]);
    let mut fx = Effects::default();
    core.op(
        Op::PromptAck {
            seq,
            command_only: true,
        },
        &mut fx,
    );
    assert!(
        fx.tasks.is_empty(),
        "extension-started agent work is not a command-only completion"
    );
}

mod subagents;

#[test]
fn a_chatgpt_usage_limit_reports_the_limit_before_the_failed_turn() {
    for error in [
        "You have hit your ChatGPT usage limit (plus plan). Try again in ~42 min.",
        "{\"error\":{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}",
    ] {
        let (mut core, _) = running();
        let fx = feed(
            &mut core,
            &[
                json!({"type":"message_end", "message":{"role":"assistant", "content":[], "stopReason":"error", "errorMessage":error}}),
                json!({"type":"agent_settled"}),
            ],
        );
        let signals = finish_idle(&mut core, &fx);
        let limited = signals.iter().position(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::UsageLimited {
                    resets_at: None,
                    window: None
                })
            )
        });
        assert!(limited.is_some(), "{error}: {signals:?}");
        assert!(
            limited
                < signals
                    .iter()
                    .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        );
        assert_eq!(
            settled(&signals),
            Some(&failed(error.into()).with_unavailable(Some(FallbackReason::UsageLimit)))
        );
    }
}

#[test]
fn other_failures_and_an_aborted_limit_do_not_report_a_usage_limit() {
    for (error, aborted) in [
        (
            "Server requested 300s retry delay (max: 60s). rate limit",
            false,
        ),
        ("You have hit your ChatGPT usage limit (plus plan).", true),
    ] {
        let (mut core, _) = running();
        let fx = feed(
            &mut core,
            &[
                json!({"type":"message_end", "message":{"role":"assistant", "content":[], "stopReason":"error", "errorMessage":error}}),
                json!({"type":"agent_settled", "aborted":aborted}),
            ],
        );
        let signals = finish_idle(&mut core, &fx);
        assert!(
            !signals.iter().any(|signal| matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::UsageLimited { .. })
            )),
            "{error}: {signals:?}"
        );
    }
}
