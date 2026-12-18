use super::*;

#[test]
fn ended_parts_ignore_late_deltas_and_partial_snapshots() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    for kind in ["text", "reasoning"] {
        feed(
            &mut stream,
            vec![
                (
                    "message.updated",
                    json!({"info":{"id":"m","sessionID":"s","role":"assistant"}}),
                ),
                (
                    "message.part.updated",
                    json!({"part":{"id":kind,"messageID":"m","sessionID":"s","type":kind,"text":"Hello","time":{"end":1}}}),
                ),
                (
                    "message.part.updated",
                    json!({"part":{"id":kind,"messageID":"m","sessionID":"s","type":kind,"text":"Hellolo"}}),
                ),
                (
                    "message.part.updated",
                    json!({"part":{"id":kind,"messageID":"m","sessionID":"s","type":kind,"text":"Hel"}}),
                ),
            ],
            &mut out,
        );
    }
    assert_eq!(
        events(&out),
        [
            HarnessEvent::MessageDelta {
                text: "Hello".into()
            },
            HarnessEvent::ReasoningDelta {
                text: "Hello".into()
            },
        ]
    );
}

#[test]
fn v2_steers_hold_completion_until_delivery_or_refusal_not_http_ack() {
    for delivery in ["delivered", "cancelled", "refused"] {
        let mut stream = Stream::new("s");
        let mut out = accepted(&mut stream, settings());
        let (seq, _) = stream
            .begin_steer("msg_steer".into())
            .expect("register before posting");
        stream.end(Ending::Done, &mut out);
        assert!(
            settled(&out).is_empty(),
            "HTTP success alone is not delivery evidence"
        );
        if delivery == "refused" {
            stream.refuse_steer(seq, "msg_steer", &mut out);
        } else {
            stream.frame(
                &frame(
                    &format!("session.inbox.{delivery}"),
                    json!({"sessionID":"s","inboxID":"msg_steer"}),
                ),
                &mut out,
            );
        }
        if delivery == "delivered" {
            assert!(
                settled(&out).is_empty(),
                "consumed steer continues under the owning turn"
            );
            feed(
                &mut stream,
                vec![
                    (
                        "message.updated",
                        json!({"info":{"id":"next","sessionID":"s","role":"assistant"}}),
                    ),
                    (
                        "message.part.updated",
                        json!({"part":{"id":"p","messageID":"next","sessionID":"s","type":"text","text":"steered output"}}),
                    ),
                ],
                &mut out,
            );
            assert!(events(&out).contains(&HarnessEvent::MessageDelta {
                text: "steered output".into()
            }));
            stream.end(Ending::Done, &mut out);
        }
        assert_eq!(settled(&out), [TurnOutcome::Completed]);
    }
}

fn frame(kind: &str, properties: Value) -> Value {
    json!({"type": kind, "properties": properties})
}

fn settings() -> Settings {
    Settings {
        model: ModelSlug {
            provider: "openai".into(),
            model: "gpt-5".into(),
        },
        agent: "build".into(),
        variant: None,
        mode: RuntimeMode::Supervised,
    }
}

fn accepted(stream: &mut Stream, settings: Settings) -> Out {
    let mut out = Out::default();
    let seq = stream.begin(TurnKind::Prompt, settings);
    stream.accept(seq, Instant::now(), &mut out);
    out
}

fn events(out: &Out) -> Vec<HarnessEvent> {
    out.signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn safe_input_identity_requires_exact_root_delivery_not_admission_or_idle() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    let (seq, _) = stream
        .begin_input("msg_owned".into(), "host-owned".into())
        .unwrap();
    stream.input_admitted("msg_owned", &mut out);
    assert!(
        matches!(&out.signals[..], [HarnessSignal::InputLifecycle{id,state}] if id == "host-owned" && state == "queued")
    );
    out.signals.clear();
    for props in [
        json!({"inboxID":"msg_owned"}),
        json!({"sessionID":"foreign","inboxID":"msg_owned"}),
        json!({"sessionID":"session_1","inboxID":"msg_other"}),
    ] {
        stream.frame(&frame("session.inbox.delivered", props), &mut out);
    }
    stream.end(Ending::Idle, &mut out);
    assert!(out.signals.is_empty());
    stream.reconcile(
        seq + 1,
        &["msg_owned".into()],
        json!({"type":"idle"}),
        &mut out,
    );
    assert!(out.signals.is_empty());
    stream.reconcile(seq, &["msg_owned".into()], json!({"type":"idle"}), &mut out);
    assert!(
        matches!(&out.signals[0], HarnessSignal::InputLifecycle{id,state} if id == "host-owned" && state == "started")
    );
    assert_eq!(settled(&out), [TurnOutcome::Completed]);
    out.signals.clear();
    stream.frame(
        &frame(
            "session.inbox.delivered",
            json!({"sessionID":"session_1","inboxID":"msg_owned"}),
        ),
        &mut out,
    );
    stream.input_admitted("msg_owned", &mut out);
    assert!(
        out.signals.is_empty(),
        "duplicate delivery and late HTTP receipt cannot replay consumption"
    );
}

#[test]
fn idle_compaction_waits_for_native_input_even_after_its_turn_ends() {
    for receipt in ["session.inbox.cancelled", "session.inbox.delivered"] {
        let mut stream = Stream::new("session_1");
        let mut out = accepted(&mut stream, settings());
        stream
            .begin_input("msg_owned".into(), "host-owned".into())
            .unwrap();
        stream.end(Ending::Cancelled, &mut out);
        assert!(!stream.busy());
        assert!(!stream.idle_compaction_ready());
        stream.frame(
            &frame(receipt, json!({"sessionID":"other", "inboxID":"msg_owned"})),
            &mut out,
        );
        assert!(!stream.idle_compaction_ready());
        stream.frame(
            &frame(
                receipt,
                json!({"sessionID":"session_1", "inboxID":"msg_owned"}),
            ),
            &mut out,
        );
        assert!(stream.idle_compaction_ready());
    }
}

#[test]
fn safe_input_stop_retains_identity_for_late_exact_cancellation() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    stream
        .begin_input("msg_stop".into(), "host-stop".into())
        .unwrap();
    stream.end(Ending::Cancelled, &mut out);
    assert_eq!(out.withdrawn, ["msg_stop"]);
    assert!(
        !out.signals
            .iter()
            .any(|s| matches!(s, HarnessSignal::InputLifecycle { .. }))
    );
    out.signals.clear();
    stream.frame(
        &frame(
            "session.inbox.cancelled",
            json!({"sessionID":"session_1","inboxID":"msg_stop"}),
        ),
        &mut out,
    );
    assert!(
        matches!(&out.signals[..], [HarnessSignal::InputLifecycle{id,state}] if id == "host-stop" && state == "cancelled")
    );
    out.signals.clear();
    stream.frame(
        &frame(
            "session.inbox.delivered",
            json!({"sessionID":"session_1","inboxID":"msg_stop"}),
        ),
        &mut out,
    );
    assert!(out.signals.is_empty());
}

fn settled(out: &Out) -> Vec<TurnOutcome> {
    out.signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn feed(stream: &mut Stream, frames: Vec<(&str, Value)>, out: &mut Out) {
    for (kind, props) in frames {
        stream.frame(&frame(kind, props), out);
    }
}

#[test]
fn only_the_sessions_own_idle_ends_the_turn() {
    let mut stream = Stream::new("session_1");
    let mut out = accepted(&mut stream, settings());
    feed(
        &mut stream,
        vec![
            (
                "session.created",
                json!({"info": {"id": "session_child", "parentID": "session_1"}}),
            ),
            ("session.created", json!({"info": {"id": "session_other"}})),
            (
                "session.created",
                json!({"info": {"id": "session_other_child", "parentID": "session_other"}}),
            ),
            (
                "permission.asked",
                json!({"id": "p", "sessionID": "session_other_child", "permission": "bash"}),
            ),
        ],
        &mut out,
    );
    for session in ["session_child", "session_other"] {
        feed(
            &mut stream,
            vec![
                (
                    "message.updated",
                    json!({"info": {"id": "message_child", "sessionID": session, "role": "assistant", "tokens": {"input": 123}}}),
                ),
                (
                    "message.part.updated",
                    json!({"part": {"id": "part_child", "sessionID": session, "type": "text", "text": "Child-only text"}}),
                ),
                (
                    "message.part.updated",
                    json!({"part": {"id": "tool_child", "sessionID": session, "type": "tool", "tool": "read", "state": {"status": "completed"}}}),
                ),
                (
                    "session.status",
                    json!({"sessionID": session, "status": {"type": "idle"}}),
                ),
                (
                    "session.error",
                    json!({"sessionID": session, "error": {"message": "Child failed"}}),
                ),
            ],
            &mut out,
        );
    }
    assert!(out.signals.is_empty(), "{:?}", out.signals);
    assert!(out.replies.is_empty() && out.lookups.is_empty());
    feed(
        &mut stream,
        vec![(
            "session.status",
            json!({"sessionID": "session_1", "status": {"type": "idle"}}),
        )],
        &mut out,
    );
    assert_eq!(
        events(&out),
        [
            HarnessEvent::MessageCompleted,
            HarnessEvent::ReasoningCompleted
        ]
    );
    assert_eq!(settled(&out), [TurnOutcome::Completed]);
}

#[test]
fn signals_wait_for_acceptance() {
    let mut stream = Stream::new("s");
    let mut out = Out::default();
    let seq = stream.begin(TurnKind::Prompt, settings());
    feed(
        &mut stream,
        vec![
            (
                "message.part.updated",
                json!({"part": {"id": "t", "sessionID": "s", "type": "text", "text": "Hi"}}),
            ),
            (
                "session.status",
                json!({"sessionID": "s", "status": {"type": "idle"}}),
            ),
        ],
        &mut out,
    );
    assert!(out.signals.is_empty());
    stream.accept(seq, Instant::now(), &mut out);
    assert_eq!(
        events(&out)[0],
        HarnessEvent::MessageDelta { text: "Hi".into() }
    );
    assert_eq!(settled(&out), [TurnOutcome::Completed]);
    let refused = stream.begin(TurnKind::Prompt, settings());
    stream.frame(
        &frame(
            "message.part.updated",
            json!({"part": {"id": "u", "sessionID": "s", "type": "text", "text": "Lost"}}),
        ),
        &mut out,
    );
    stream.refuse(refused);
    assert!(!stream.busy());
    assert_eq!(settled(&out).len(), 1);
    let late = stream.begin(TurnKind::Prompt, settings());
    stream.exit(Ending::Failed("OpenCode server exited".into()), &mut out);
    assert!(!stream.accept(late, Instant::now(), &mut out));
    assert_eq!(settled(&out).len(), 1);
}

#[test]
fn a_retry_is_one_line_until_the_turn_goes_on() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    for attempt in 2..=11 {
        stream.frame(
                &frame(
                    "session.status",
                    json!({"sessionID": "s", "status": {"type": "retry", "attempt": attempt, "message": "Rate limited"}}),
                ),
                &mut out,
            );
    }
    assert!(!out.abort && settled(&out).is_empty() && stream.busy());
    let shown = events(&out);
    assert_eq!(shown.len(), 10);
    assert_eq!(
        shown.last(),
        Some(&HarnessEvent::RetryUpdated {
            text: Some("Rate limited (attempt 11)".into())
        })
    );
    feed(
        &mut stream,
        vec![(
            "message.part.updated",
            json!({"part": {"id": "t", "sessionID": "s", "type": "text", "text": "Back"}}),
        )],
        &mut out,
    );
    assert_eq!(
        events(&out)[10..],
        [
            HarnessEvent::RetryUpdated { text: None },
            HarnessEvent::MessageDelta {
                text: "Back".into()
            }
        ]
    );
}

#[test]
fn a_silent_prompt_fails_at_the_stall_bound() {
    let start = Instant::now();
    let mut stream = Stream::new("s");
    let mut out = Out::default();
    let seq = stream.begin(TurnKind::Prompt, settings());
    stream.accept(seq, start, &mut out);
    assert_eq!(stream.deadline(), Some(start + STALL));
    stream.tick(start + STALL - Duration::from_millis(1), &mut out);
    assert!(settled(&out).is_empty());
    stream.tick(start + STALL, &mut out);
    assert!(out.abort);
    let outcomes = settled(&out);
    let [TurnOutcome::Failed { message, .. }] = outcomes.as_slice() else {
        panic!("{:?}", out.signals);
    };
    assert!(
        message.ends_with("opencode_stall_ms=60000, asked for 60000"),
        "{message}"
    );
    let mut heard = Stream::new("s");
    let mut out = Out::default();
    let seq = heard.begin(TurnKind::Prompt, settings());
    heard.accept(seq, start, &mut out);
    heard.frame(
        &frame(
            "session.status",
            json!({"sessionID": "s", "status": {"type": "busy"}}),
        ),
        &mut out,
    );
    assert_eq!(heard.deadline(), None);
    let mut early = Stream::new("s");
    let seq = early.begin(TurnKind::Prompt, settings());
    early.frame(
        &frame(
            "session.status",
            json!({"sessionID": "s", "status": {"type": "busy"}}),
        ),
        &mut out,
    );
    early.accept(seq, start, &mut out);
    assert_eq!(early.deadline(), None);
}

#[test]
fn a_busy_resync_preserves_the_silent_prompt_stall_bound() {
    for status in ["busy", "running"] {
        let start = Instant::now();
        let mut stream = Stream::new("s");
        let mut out = Out::default();
        let seq = stream.begin(TurnKind::Prompt, settings());
        stream.accept(seq, start, &mut out);
        stream.resync(seq, json!({"type": status}), &mut out);
        stream.tick(start + STALL, &mut out);
        let outcomes = settled(&out);
        let [TurnOutcome::Failed { message, .. }] = outcomes.as_slice() else {
            panic!("{status} snapshot hid the silent stream: {:?}", out.signals);
        };
        assert!(out.abort, "{status} snapshot prevented the stall abort");
        assert!(
            message.ends_with("opencode_stall_ms=60000, asked for 60000"),
            "{message}"
        );
    }
}

#[test]
fn a_retry_resync_shows_the_retry_and_preserves_the_stall_deadline() {
    let start = Instant::now();
    let mut stream = Stream::new("s");
    let mut out = Out::default();
    let seq = stream.begin(TurnKind::Prompt, settings());
    stream.accept(seq, start, &mut out);
    stream.resync(
        seq,
        json!({"type": "retry", "attempt": 7, "message": "Rate limited"}),
        &mut out,
    );
    assert_eq!(stream.deadline(), Some(start + STALL));
    assert!(!out.abort && settled(&out).is_empty());
    assert_eq!(
        events(&out),
        [HarnessEvent::RetryUpdated {
            text: Some("Rate limited (attempt 7)".into())
        }]
    );
}

#[test]
fn a_status_read_after_a_reopen_ends_only_its_accepted_turn() {
    let idle = || json!({"type": "idle"});
    let mut stream = Stream::new("s");
    let mut out = Out::default();
    let seq = stream.begin(TurnKind::Prompt, settings());
    stream.resync(seq, idle(), &mut out);
    assert!(
        stream.busy() && settled(&out).is_empty(),
        "prompt not acknowledged"
    );
    stream.accept(seq, Instant::now(), &mut out);
    stream.resync(seq, json!({"type": "busy"}), &mut out);
    assert!(settled(&out).is_empty() && stream.busy());
    stream.resync(seq, idle(), &mut out);
    assert_eq!(
        events(&out),
        [
            HarnessEvent::MessageCompleted,
            HarnessEvent::ReasoningCompleted
        ]
    );
    assert_eq!(settled(&out), [TurnOutcome::Completed]);
    let next = stream.begin(TurnKind::Prompt, settings());
    stream.accept(next, Instant::now(), &mut out);
    stream.resync(seq, idle(), &mut out);
    assert!(stream.busy() && settled(&out).len() == 1);
    let mut compaction = Stream::new("s");
    let seq = compaction.begin(TurnKind::Compact, settings());
    compaction.accept(seq, Instant::now(), &mut out);
    compaction.resync(seq, idle(), &mut out);
    assert!(!compaction.busy(), "a 2.x compaction runs once accepted");
}

#[test]
fn v2_error_types_mark_an_unavailable_model() {
    let reason = |kind: &str| {
        let mut stream = Stream::new("s");
        let mut out = accepted(&mut stream, settings());
        stream.frame(
            &frame(
                "session.error",
                json!({"sessionID": "s", "error": {"type": kind, "message": "failed"}}),
            ),
            &mut out,
        );
        let outcomes = settled(&out);
        assert_eq!(outcomes.len(), 1, "{kind}");
        outcomes[0].unavailable()
    };
    assert_eq!(
        reason("provider.internal"),
        Some(FallbackReason::Overloaded)
    );
    assert_eq!(
        reason("provider.transport"),
        Some(FallbackReason::Unreachable)
    );
    assert_eq!(
        reason("provider.timeout"),
        Some(FallbackReason::Unreachable)
    );
    assert_eq!(
        reason("provider.rate-limit"),
        Some(FallbackReason::RateLimited)
    );
    assert_eq!(
        reason("provider.no-route"),
        Some(FallbackReason::ModelUnavailable)
    );
    assert_eq!(reason("provider.invalid-request"), None);
    assert_eq!(reason("provider.content-filter"), None);
    assert_eq!(reason("tool.execution"), None);
}

const LIMITED: HarnessEvent = HarnessEvent::UsageLimited {
    resets_at: None,
    window: None,
};

#[test]
fn v2_error_types_ask_for_sign_in_and_mark_a_spent_quota() {
    let fail = |kind: &str, message: &str| {
        let mut stream = Stream::new("s");
        let mut out = accepted(&mut stream, settings());
        stream.frame(
            &frame(
                "session.error",
                json!({"sessionID": "s", "error": {"type": kind, "message": message}}),
            ),
            &mut out,
        );
        (events(&out), settled(&out))
    };
    let message = "Missing auth credential: Google Application Default Credentials";
    assert_eq!(
        fail("provider.auth", message),
        (
            Vec::new(),
            vec![TurnOutcome::Failed {
                message: message.into(),
                auth_required: true,
                unavailable: None,
            }]
        )
    );
    assert_eq!(
        fail("provider.quota", "Quota exceeded"),
        (
            vec![LIMITED],
            vec![TurnOutcome::Failed {
                message: "Quota exceeded".into(),
                auth_required: false,
                unavailable: None,
            }]
        )
    );
    assert_eq!(
        fail("provider.rate-limit", "Too many requests"),
        (
            Vec::new(),
            vec![TurnOutcome::Failed {
                message: "Too many requests".into(),
                auth_required: false,
                unavailable: Some(FallbackReason::RateLimited),
            }]
        )
    );
}

fn session_error(error: Value) -> (Vec<HarnessEvent>, Vec<TurnOutcome>) {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    stream.frame(
        &frame("session.error", json!({"sessionID": "s", "error": error})),
        &mut out,
    );
    (events(&out), settled(&out))
}

#[test]
fn opencode_budget_and_zen_billing_refusals_block_the_account_instead_of_asking_for_sign_in() {
    use minicode_protocol::accounts::UsageFailureReason::{AccountRestricted, CreditsExhausted};
    let blocked_by = |error: Value, reason| {
        let (events, outcomes) = session_error(error.clone());
        assert_eq!(events, [HarnessEvent::AccountBlocked { reason }], "{error}");
        assert!(
            matches!(
                outcomes.as_slice(),
                [TurnOutcome::Failed {
                    auth_required: false,
                    unavailable: Some(FallbackReason::Billing),
                    ..
                }]
            ),
            "{error}"
        );
    };
    blocked_by(
        json!({"type": "provider.budget-limit",
        "message": "Workspace usage limit reached. Model use is paused until the limit resets."}),
        CreditsExhausted,
    );
    blocked_by(
        json!({"type": "provider.model-budget-limit",
        "message": "You've reached the spend limit for this model."}),
        CreditsExhausted,
    );
    blocked_by(
        json!({"type": "provider.quota", "status": 402,
        "message": "Acme is out of credits. Paid models are paused until an admin adds credits"}),
        CreditsExhausted,
    );
    blocked_by(
        json!({"type": "provider.auth", "status": 401, "message": "Unauthorized",
        "response": {"body": "{\"type\":\"error\",\"error\":{\"type\":\"CreditsError\",\"message\":\"Insufficient balance.\"}}"}}),
        CreditsExhausted,
    );
    blocked_by(
        json!({"type": "provider.auth",
        "message": "Your workspace has reached its monthly spending limit of $20."}),
        CreditsExhausted,
    );
    blocked_by(
        json!({"type": "provider.auth",
        "message": "Request blocked by upstream provider."}),
        AccountRestricted,
    );
    let (events, outcomes) = session_error(json!({"type": "provider.auth",
        "message": "Invalid API key."}));
    assert!(events.is_empty());
    assert!(matches!(
        outcomes.as_slice(),
        [TurnOutcome::Failed {
            auth_required: true,
            ..
        }]
    ));
}

#[test]
fn a_turn_that_ends_without_its_steers_withdraws_them() {
    for ending in [Ending::Cancelled, Ending::Failed("Provider failed".into())] {
        let mut stream = Stream::new("s");
        let mut out = accepted(&mut stream, settings());
        stream.begin_steer("msg_b".into()).expect("running");
        stream.begin_steer("msg_a".into()).expect("running");
        stream.end(ending.clone(), &mut out);
        assert_eq!(settled(&out).len(), 1, "{ending:?}");
        assert_eq!(out.withdrawn, ["msg_a", "msg_b"], "{ending:?}");
    }
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    let (seq, _) = stream.begin_steer("msg_delivered".into()).expect("running");
    stream.begin_steer("msg_refused".into()).expect("running");
    stream.frame(
        &frame(
            "session.inbox.delivered",
            json!({"sessionID": "s", "inboxID": "msg_delivered"}),
        ),
        &mut out,
    );
    stream.refuse_steer(seq, "msg_refused", &mut out);
    stream.end(Ending::Cancelled, &mut out);
    assert!(out.withdrawn.is_empty(), "{:?}", out.withdrawn);
}

#[test]
fn a_compaction_leaves_the_context_level_unknown() {
    let mut stream = Stream::new("s");
    let mut out = Out::default();
    let seq = stream.begin(TurnKind::Compact, settings());
    stream.accept(seq, Instant::now(), &mut out);
    feed(
        &mut stream,
        vec![
            ("session.compacted", json!({"sessionID": "s"})),
            (
                "session.status",
                json!({"sessionID": "s", "status": {"type": "idle"}}),
            ),
        ],
        &mut out,
    );
    assert_eq!(events(&out), [HarnessEvent::ContextUnknown]);
    assert_eq!(settled(&out), [TurnOutcome::Completed]);
}

#[test]
fn a_stop_refuses_what_waits_and_settles_cancelled() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    feed(
        &mut stream,
        vec![
            (
                "permission.asked",
                json!({"id": "per", "sessionID": "s", "permission": "bash"}),
            ),
            (
                "question.asked",
                json!({"id": "que", "sessionID": "s", "questions": [{"question": "Go?"}]}),
            ),
        ],
        &mut out,
    );
    let mut stop = Out::default();
    let waiting = stream.refuse_waiting(&mut stop);
    assert_eq!(waiting.len(), 2);
    stream.end(Ending::Cancelled, &mut stop);
    assert_eq!(
        events(&stop),
        [
            HarnessEvent::ApprovalResolved {
                request_id: RequestId("per".into()),
                decision: ApprovalDecision::Cancelled
            },
            HarnessEvent::QuestionResolved {
                request_id: RequestId("que".into()),
                decision: QuestionDecision::Skipped
            },
            HarnessEvent::MessageCompleted,
            HarnessEvent::ReasoningCompleted,
        ]
    );
    assert_eq!(settled(&stop), [TurnOutcome::Cancelled]);
}

#[test]
fn usage_sums_the_turns_visible_messages() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    let tokens =
        json!({"input": 10, "output": 4, "reasoning": 2, "cache": {"read": 6, "write": 3}});
    feed(
        &mut stream,
        vec![
            (
                "message.updated",
                json!({"info": {"id": "m1", "sessionID": "s", "role": "assistant", "tokens": tokens}}),
            ),
            (
                "message.updated",
                json!({"info": {"id": "m2", "sessionID": "s", "role": "assistant", "agent": "compaction", "tokens": {"input": 999}}}),
            ),
        ],
        &mut out,
    );
    assert_eq!(
        events(&out),
        [
            HarnessEvent::TurnMetrics(TurnMetrics {
                input_tokens: Some(10),
                output_tokens: Some(6),
                cache_read_tokens: Some(6),
                cache_write_tokens: Some(3),
                cache_hit_percent: Some(6.0 / 19.0 * 100.0),
            }),
            HarnessEvent::Context {
                used: Some(25),
                window: None
            },
        ]
    );
}

#[test]
fn the_window_is_the_answering_models_limit() {
    let windows = Windows::default();
    let model = |id: &str, window: Option<u64>| minicode_harness::api::ModelInfo {
        id: id.into(),
        name: id.into(),
        description: None,
        provider: None,
        hidden: false,
        default: false,
        context_window: window,
        settings: Vec::new(),
    };
    windows.record(&vec![
        model("anthropic/claude-sonnet-5", Some(200_000)),
        model("openai/gpt-5", Some(400_000)),
    ]);
    let mut stream = Stream::new("s").with_windows(windows);
    let mut out = accepted(&mut stream, settings());
    let step = |id: &str, provider: &str, model: &str, input: u64| {
        (
            "message.updated",
            json!({"info": {"id": id, "sessionID": "s", "role": "assistant",
                "providerID": provider, "modelID": model, "tokens": {"input": input}}}),
        )
    };
    feed(
        &mut stream,
        vec![
            step("m1", "anthropic", "claude-sonnet-5", 1000),
            step("m2", "openai", "gpt-5", 2000),
            step("m3", "local", "unlisted", 3000),
        ],
        &mut out,
    );
    let contexts: Vec<_> = events(&out)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::Context { used, window } => Some((used, window)),
            _ => None,
        })
        .collect();
    assert_eq!(
        contexts,
        [
            (Some(1000), Some(200_000)),
            (Some(2000), Some(400_000)),
            (Some(3000), Some(0)),
        ]
    );
}

#[test]
fn a_settled_turn_keeps_no_part_state() {
    let mut stream = Stream::new("s");
    for turn in 0..3 {
        let mut out = accepted(&mut stream, settings());
        let message = format!("m{turn}");
        feed(
            &mut stream,
            vec![
                (
                    "message.updated",
                    json!({"info": {"id": message, "sessionID": "s", "role": "assistant"}}),
                ),
                (
                    "message.part.updated",
                    json!({"part": {"id": format!("t{turn}"), "messageID": message, "sessionID": "s", "type": "text", "text": "Hello"}}),
                ),
                (
                    "message.part.updated",
                    json!({"part": {"id": format!("c{turn}"), "messageID": message, "sessionID": "s", "type": "tool", "tool": "bash", "callID": format!("c{turn}"), "state": {"status": "completed", "output": "x"}}}),
                ),
            ],
            &mut out,
        );
        assert_eq!(stream.parts.len(), 2);
        stream.end(Ending::Idle, &mut out);
        assert!(stream.parts.is_empty());
        assert!(stream.emitted.is_empty());
        assert!(stream.roles.is_empty());
    }
}

#[test]
fn text_streams_once() {
    let mut stream = Stream::new("s");
    let mut out = accepted(&mut stream, settings());
    let part = |text: &str| {
        (
            "message.part.updated",
            json!({"part": {"id": "t1", "messageID": "m1", "sessionID": "s", "type": "text", "text": text}}),
        )
    };
    feed(
        &mut stream,
        vec![
            (
                "message.updated",
                json!({"info": {"id": "u1", "sessionID": "s", "role": "user"}}),
            ),
            (
                "message.part.updated",
                json!({"part": {"id": "u", "messageID": "u1", "sessionID": "s", "type": "text", "text": "prompt"}}),
            ),
            (
                "message.updated",
                json!({"info": {"id": "m1", "sessionID": "s", "role": "assistant"}}),
            ),
            part("Hel"),
            part("Hello"),
            part("Hello"),
        ],
        &mut out,
    );
    assert_eq!(
        events(&out),
        [
            HarnessEvent::MessageDelta { text: "Hel".into() },
            HarnessEvent::MessageDelta { text: "lo".into() },
        ]
    );
}

mod limits;
mod subagents;

mod requests;

#[test]
fn a_failed_turn_infers_sign_in_from_its_text() {
    for (message, auth) in crate::test_helpers::FAILURE_TEXTS {
        let expected = crate::test_helpers::failure_text_outcome(message, auth);
        assert_eq!(TurnOutcome::failed(message.into()), expected, "{message}");
    }
}
