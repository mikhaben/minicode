use std::cell::RefCell;

use gpui::{App, Task};
use minicode_connection::minicode_protocol::sessions::QueueStatus;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::settled::click;

use super::*;
use crate::pins::{CallError, PinCall, PinsLink, SessionNote};
use crate::session_view::sticky_questions::SESSION_QUESTIONS;

#[derive(Clone, Default)]
struct PinRecorder {
    calls: Rc<RefCell<Vec<PinCall>>>,
}

impl PinsLink for PinRecorder {
    fn call(&self, call: PinCall, _: Vec<DraftFile>, _: &App) -> Task<Result<(), CallError>> {
        self.calls.borrow_mut().push(call);
        Task::ready(Ok(()))
    }
}

fn note(id: &str, kind: &str, state: &str, extra: serde_json::Value) -> SessionNote {
    let mut value = json!({
        "id": id,
        "sessionId": "s-1",
        "kind": kind,
        "text": format!("Prompt of {id}"),
        "state": state,
        "createdAt": 100
    });
    if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    serde_json::from_value(value).expect("synthetic note")
}

fn sticky_notice_envelope(note_id: &str, body: &str) -> serde_json::Value {
    json!({
        "version": 1,
        "kind": "notice",
        "from": "s-1",
        "to": "s-1",
        "deliveryId": format!("sticky:{note_id}"),
        "body": body,
        "origin": { "kind": "user" },
        "policy": "wake"
    })
}

fn history_snapshot(
    blocks: Vec<serde_json::Value>,
    pending_agent_messages: Vec<serde_json::Value>,
    queued_messages: Vec<serde_json::Value>,
    has_older: bool,
) -> Result<Step<SessionTopic>, CommandError> {
    let window = if has_older {
        json!({ "firstBlockId": "u0", "hasOlder": true })
    } else {
        serde_json::Value::Null
    };
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({
            "kind": "snapshot",
            "value": {
                "projectId": "p",
                "app": "minicode",
                "revision": 1,
                "status": "idle",
                "createdAt": 0,
                "updatedAt": 0,
                "session": {
                    "id": "s-1",
                    "harness": "claude",
                    "model": "",
                    "modelSettings": {},
                    "runtimeMode": "supervised",
                    "title": "QA history session",
                    "cwd": "/work/atlas",
                    "busy": false,
                    "blocks": blocks,
                    "pendingAgentMessages": pending_agent_messages,
                    "queuedMessages": queued_messages
                }
            },
            "window": window
        }))
        .expect("synthetic session snapshot"),
        cursor: "c1".into(),
    })
}

#[gpui::test]
fn async_answered_question_renders_compact_in_place_at_answer_moment_without_duplicates_or_tail_group(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(1200.)));
    opened.cx.simulate_a11y_activation();

    let sticky_q1 = sticky_notice_envelope(
        "q1",
        "Machine formatted sticky response text that must not duplicate",
    );
    let sticky_d1 = sticky_notice_envelope("d1", "Machine formatted question answer text");
    let blocks = vec![
        json!({
            "id": "u0",
            "role": "user",
            "text": "Audit CSV export and disconnect queue.",
            "startedAt": 1_000,
            "acceptedAt": 1_000
        }),
        json!({
            "id": "a0",
            "role": "assistant",
            "text": "I posted two questions while auditing."
        }),
        json!({
            "id": "u-sticky-q1",
            "role": "user",
            "text": "raw sticky envelope",
            "startedAt": 2_000,
            "acceptedAt": 2_000,
            "agentMessages": [sticky_q1.clone()]
        }),
        json!({
            "id": "a1",
            "role": "assistant",
            "text": "Keeping CSV export for enterprise runs."
        }),
        json!({
            "id": "u1",
            "role": "user",
            "text": "Now check the disconnect gate.",
            "startedAt": 3_000,
            "acceptedAt": 3_000
        }),
        json!({
            "id": "a2",
            "role": "assistant",
            "text": "Ready to drop queued calls on disconnect."
        }),
        json!({
            "id": "u-sticky-d1",
            "role": "user",
            "text": "raw question envelope",
            "startedAt": 4_000,
            "acceptedAt": 4_000,
            "agentMessages": [sticky_d1]
        }),
        json!({
            "id": "u-later",
            "role": "user",
            "text": "raw postponed envelope",
            "startedAt": 4_700,
            "acceptedAt": 4_700,
            "agentMessages": [sticky_notice_envelope("q-open:postponed", "Postponed notice")]
        }),
        json!({
            "id": "u2",
            "role": "user",
            "text": "Run the final checks.",
            "startedAt": 5_000,
            "acceptedAt": 5_000
        }),
        json!({
            "id": "a3",
            "role": "assistant",
            "text": "All checks green."
        }),
    ];
    let pending_dup = vec![sticky_q1.clone()];
    let queued_dup = vec![json!({
        "id": "queued-q1",
        "text": "raw sticky envelope",
        "agentMessages": [sticky_q1]
    })];
    let notes = vec![
        note(
            "q1",
            "question",
            "answered",
            json!({
                "text": "Keep CSV export in v2?\nLine 2 context for enterprise teams",
                "response": "Keep it for enterprise exports",
                "resolvedBy": "user",
                "resolvedAt": 2_000
            }),
        ),
        note(
            "d1",
            "question",
            "answered",
            json!({
                "text": "Drop queued calls immediately on disconnect", "response":"Drop","choices":["Drop","Keep"],
                "resolvedBy": "user",
                "resolvedAt": 4_000
            }),
        ),
        note(
            "d2",
            "question",
            "answered",
            json!({
                "text": "Use 30s admission timeout",
                "response": "Use 15s instead",
                "resolvedBy": "user",
                "resolvedAt": 4_500
            }),
        ),
        note(
            "q-dismissed",
            "question",
            "dismissed",
            json!({
                "text": "Dismissed question must never appear",
                "resolvedBy": "user",
                "resolvedAt": 4_600
            }),
        ),
        note(
            "q-open",
            "question",
            "postponed",
            json!({
                "text": "Still pending question stays sticky",
                "choices": ["Option A", "Option B"]
            }),
        ),
    ];

    opened.view.update(opened.cx, |view, cx| {
        view.step(history_snapshot(blocks, pending_dup, queued_dup, false), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(PinRecorder::default()));
            pins.apply(notes, cx);
        });
    });
    settle(opened.cx);

    let q1_toggle = opened
        .cx
        .debug_bounds("qa-toggle-qa:sticky:q1")
        .expect("answered question q1 must render inline as compact toggle");
    let d1_toggle = opened
        .cx
        .debug_bounds("qa-toggle-qa:sticky:d1")
        .expect("answered question d1 must render inline as compact toggle");
    let d2_toggle = opened
        .cx
        .debug_bounds("qa-toggle-qa:sticky:d2")
        .expect("unanchored answered question d2 must render chronologically before u2");
    let u0_bubble = opened.cx.debug_bounds("bubble-user:u0").expect("u0");
    let u1_bubble = opened.cx.debug_bounds("bubble-user:u1").expect("u1");
    let u2_bubble = opened.cx.debug_bounds("bubble-user:u2").expect("u2");

    assert!(
        u0_bubble.bottom() <= q1_bubble_top(q1_toggle) && q1_toggle.bottom() <= u1_bubble.top(),
        "q1 must sit chronologically between u0 and u1: u0={u0_bubble:?} q1={q1_toggle:?} u1={u1_bubble:?}"
    );
    assert!(
        u1_bubble.bottom() <= d1_toggle.top()
            && d1_toggle.bottom() <= d2_toggle.top()
            && d2_toggle.bottom() <= u2_bubble.top(),
        "d1 and d2 must sit chronologically between u1 and u2: u1={u1_bubble:?} d1={d1_toggle:?} d2={d2_toggle:?} u2={u2_bubble:?}"
    );

    assert!(
        opened.cx.debug_bounds("qa-body-qa:sticky:q1").is_none()
            && opened.cx.debug_bounds("qa-body-qa:sticky:d1").is_none()
            && opened.cx.debug_bounds("qa-body-qa:sticky:d2").is_none(),
        "answered Q&A rows must start compact by default"
    );
    assert!(
        opened.cx.debug_bounds("feed-resolved-questions").is_none()
            && opened.cx.debug_bounds("feed-resolved-q1").is_none(),
        "obsolete resolved-tail group must not render"
    );
    assert!(
        opened
            .cx
            .debug_bounds("bubble-agent-message:sticky:q1")
            .is_none()
            && opened
                .cx
                .debug_bounds("agent-message:sticky:q1-sender")
                .is_none()
            && opened.cx.debug_bounds("pending-agent-messages").is_none(),
        "accepted sticky answer must not duplicate as plain notice or queued agent envelope"
    );
    assert!(
        opened
            .cx
            .debug_bounds("qa-card-qa:sticky:q-dismissed")
            .is_none(),
        "dismissed questions must stay out of answered history"
    );
    assert!(
        opened
            .cx
            .debug_bounds("bubble-agent-message:sticky:q-open:postponed")
            .is_none()
            && opened.cx.debug_bounds("qa-card-qa:sticky:q-open").is_none(),
        "the postponed notice is for the agent and is not an answer"
    );
    assert!(
        opened.cx.debug_bounds(SESSION_QUESTIONS).is_some()
            && opened
                .cx
                .debug_bounds("question-card-sticky-note:q-open")
                .is_some(),
        "open sticky questions remain sticky above the composer"
    );

    let scroll_before = opened.view.read_with(opened.cx, |view, _| {
        let top = view.transcript.feed().state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    });
    click(opened.cx, "qa-toggle-qa:sticky:q1");
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("qa-body-qa:sticky:q1").is_some()
            && opened.cx.debug_bounds("qa-question-qa:sticky:q1").is_some()
            && opened.cx.debug_bounds("qa-answer-qa:sticky:q1").is_some(),
        "clicking compact Q&A row expands original question and read-only answer"
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-continue-qa:sticky:q1")
            .is_none()
            && opened
                .cx
                .debug_bounds("question-other-field-qa:sticky:q1")
                .is_none(),
        "expanded Q&A history must be strictly read-only with no edit/submit controls"
    );
    let scroll_after = opened.view.read_with(opened.cx, |view, _| {
        let top = view.transcript.feed().state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    });
    assert_eq!(
        scroll_before, scroll_after,
        "expanding an answered Q&A row must not jump the feed scroll position"
    );

    let controls = opened
        .cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls();
    assert!(
        controls.iter().any(|control| {
            control.name.contains("Keep CSV export in v2?")
                && control.name.contains("Keep it for enterprise exports")
        }),
        "accessible toggle name must summarize original question and user answer: {controls:?}"
    );

    click(opened.cx, "qa-toggle-qa:sticky:q1");
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("qa-body-qa:sticky:q1").is_none(),
        "clicking toggle again collapses the Q&A row back to compact"
    );
}

fn q1_bubble_top(bounds: gpui::Bounds<gpui::Pixels>) -> gpui::Pixels {
    bounds.top()
}

#[gpui::test]
fn queued_and_pending_sticky_answer_transitions_once_into_transcript_without_scroll_jump(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(720.)));

    let mut long_blocks = Vec::new();
    for index in 0..24 {
        let ts = 1_000 + (index as i64) * 100;
        long_blocks.push(json!({
            "id": format!("u{index}"),
            "role": "user",
            "text": format!("Historical user prompt {index}"),
            "startedAt": ts,
            "acceptedAt": ts
        }));
        long_blocks.push(json!({
            "id": format!("a{index}"),
            "role": "assistant",
            "text": format!("Historical assistant reply {index}\nLine 2\nLine 3")
        }));
    }
    let open_note = note(
        "q-live",
        "question",
        "open",
        json!({
            "text": "Use compressed snapshots?",
            "choices": ["Yes", "No"]
        }),
    );

    opened.view.update(opened.cx, |view, cx| {
        view.step(
            history_snapshot(long_blocks.clone(), Vec::new(), Vec::new(), false),
            cx,
        );
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(PinRecorder::default()));
            pins.apply(vec![open_note], cx);
        });
    });
    settle(opened.cx);

    opened.view.update_in(opened.cx, |view, window, cx| {
        window.focus(&view.pane_focus, cx);
    });
    opened.cx.simulate_keystrokes("home");
    settle(opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        let state = view.transcript.feed().state();
        assert!(!state.is_following_tail());
        assert_eq!(state.logical_scroll_top().item_ix, 0);
    });

    let answered_note = note(
        "q-live",
        "question",
        "answered",
        json!({
            "text": "Use compressed snapshots?",
            "response": "Yes",
            "resolvedBy": "user",
            "resolvedAt": 50_000
        }),
    );
    let envelope = sticky_notice_envelope("q-live", "raw notice body");

    opened.view.update(opened.cx, |view, cx| {
        view.pins
            .update(cx, |pins, cx| pins.apply(vec![answered_note.clone()], cx));
        view.step(
            history_snapshot(
                long_blocks.clone(),
                vec![envelope.clone()],
                Vec::new(),
                false,
            ),
            cx,
        );
    });
    settle(opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        let state = view.transcript.feed().state();
        assert!(
            !state.is_following_tail() && state.logical_scroll_top().item_ix == 0,
            "answering a sticky question while scrolled up must not autoscroll away"
        );
    });

    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_latest(window, cx);
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("qa-toggle-qa:sticky:q-live")
            .is_some(),
        "pending sticky answer renders with the shared Q&A row"
    );
    assert!(
        opened
            .cx
            .debug_bounds("agent-message:sticky:q-live-sender")
            .is_none(),
        "pending sticky answer must never show a bogus sender pill"
    );
    click(opened.cx, "qa-toggle-qa:sticky:q-live");
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("qa-body-qa:sticky:q-live").is_some());

    let steer_queue = vec![json!({
        "id": "queued-steer-live",
        "text": "raw notice body",
        "followUp": "steer",
        "agentMessages": [envelope.clone()]
    })];
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            history_snapshot(
                long_blocks.clone(),
                vec![envelope.clone()],
                steer_queue.clone(),
                false,
            ),
            cx,
        );
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("qa-toggle-qa:sticky:q-live")
            .is_some()
            && opened.cx.debug_bounds("qa-body-qa:sticky:q-live").is_some()
            && opened
                .cx
                .debug_bounds("agent-message:sticky:q-live-sender")
                .is_none(),
        "queued steer sticky answer preserves expand state with no raw notice or sender pill"
    );

    let mut accepted_blocks = long_blocks;
    accepted_blocks.push(json!({
        "id": "u-sticky-live",
        "role": "user",
        "text": "raw notice body",
        "startedAt": 50_000,
        "acceptedAt": 50_000,
        "agentMessages": [envelope.clone()]
    }));
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            history_snapshot(accepted_blocks, vec![envelope], steer_queue, false),
            cx,
        );
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("qa-toggle-qa:sticky:q-live")
            .is_some()
            && opened.cx.debug_bounds("qa-body-qa:sticky:q-live").is_some()
            && opened.cx.debug_bounds("pending-agent-messages").is_none(),
        "accepted sticky answer drops queued steer and keeps its exact expand state"
    );
    assert!(
        opened
            .cx
            .debug_bounds("bubble-agent-message:sticky:q-live")
            .is_none(),
        "accepted sticky answer never leaks raw notice bubble"
    );
}

#[gpui::test]
fn async_answer_stays_before_blocking_answer_and_later_reply_after_delivery_and_reopen(
    cx: &mut gpui::TestAppContext,
) {
    let envelope = sticky_notice_envelope("async-first", "raw delayed notice");
    let queued = vec![json!({
        "id": "delayed-answer",
        "text": "raw delayed notice",
        "agentMessages": [envelope.clone()]
    })];
    let answered = note(
        "async-first",
        "question",
        "answered",
        json!({
            "text": "Use compressed snapshots?",
            "response": "Yes",
            "resolvedBy": "user",
            "resolvedAt": 2_000
        }),
    );
    let blocks = vec![
        json!({
            "id": "u0",
            "role": "user",
            "text": "Prepare the rollout.",
            "startedAt": 1_000,
            "acceptedAt": 1_000
        }),
        json!({
            "id": "pre-answer-prose",
            "role": "assistant",
            "text": "Preparing the canary."
        }),
        json!({
            "id": "blocking-second",
            "role": "system",
            "text": "",
            "questionAnswer": {
                "answeredAt": 3_000,
                "items": [{ "prompt": "Which cluster?", "selected": ["Staging"] }]
            }
        }),
        json!({
            "id": "post-answer-prose",
            "role": "assistant",
            "text": "The canary has started."
        }),
    ];
    let mut delivered = blocks.clone();
    delivered.push(json!({
        "id": "sticky-delivery",
        "role": "user",
        "text": "raw delayed notice",
        "startedAt": 4_000,
        "acceptedAt": 4_000,
        "agentMessages": [envelope.clone()]
    }));

    let setup = |window: &mut Opened<'_>| {
        window.cx.update(|_, cx| cx.set_reduce_motion(true));
        window.cx.simulate_resize(gpui::size(px(1280.), px(1200.)));
        window.cx.simulate_a11y_activation();
        window.view.update(window.cx, |view, cx| {
            view.pins.update(cx, |pins, cx| {
                pins.replace_link(Rc::new(PinRecorder::default()));
                pins.apply(vec![answered.clone()], cx);
            });
        });
    };
    let assert_order = |window: &mut Opened<'_>| {
        settle(window.cx);
        let mut bounds = |id: &'static str| window.cx.debug_bounds(id).expect(id);
        let first = bounds("reply-pre-answer-prose");
        let a = bounds("qa-toggle-qa:sticky:async-first");
        let b = bounds("qa-toggle-qa:system:blocking-second");
        let last = bounds("reply-post-answer-prose");
        assert!(first.bottom() <= a.top() && a.bottom() <= b.top() && b.bottom() <= last.top());
        let count = window
            .cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("a11y tree")
            .controls()
            .iter()
            .filter(|control| control.name.contains("Use compressed snapshots?"))
            .count();
        assert_eq!(count, 1, "there must be only one async answer toggle");
    };

    {
        let mut live = opened(cx);
        setup(&mut live);
        live.view.update(live.cx, |view, cx| {
            view.step(
                history_snapshot(blocks, vec![envelope.clone()], queued.clone(), false),
                cx,
            );
            view.stage_agent_delivery(
                |host| host.session.queue_status = Some(QueueStatus::Paused),
                cx,
            );
        });
        assert_order(&mut live);
        assert!(live.cx.debug_bounds("discard-paused-agents").is_some());

        live.view.update(live.cx, |view, cx| {
            view.step(
                history_snapshot(delivered.clone(), vec![envelope], queued, false),
                cx,
            );
        });
        assert_order(&mut live);
        assert!(live.cx.debug_bounds("pending-agent-messages").is_none());
    }

    let mut reopened = opened(cx);
    setup(&mut reopened);
    reopened.view.update(reopened.cx, |view, cx| {
        view.step(
            history_snapshot(delivered, Vec::new(), Vec::new(), false),
            cx,
        );
    });
    assert_order(&mut reopened);
}

#[gpui::test]
fn windowed_long_history_keeps_older_answered_notes_out_of_tail_and_tall_text_expands_cleanly(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(520.), px(440.)));

    let tall_question = (1..=22)
        .map(|i| format!("Question line {i:02}: rollout detail"))
        .collect::<Vec<_>>()
        .join("\n");
    let tall_answer = (1..=14)
        .map(|i| format!("Answer line {i:02}: confirmed decision"))
        .collect::<Vec<_>>()
        .join("\n");
    let envelope = sticky_notice_envelope("q-tall", "raw tall notice");
    let blocks = vec![
        json!({
            "id": "u0",
            "role": "user",
            "text": "Recent turn after older window",
            "startedAt": 50_000,
            "acceptedAt": 50_000
        }),
        json!({
            "id": "u-sticky-tall",
            "role": "user",
            "text": "raw tall notice",
            "startedAt": 51_000,
            "acceptedAt": 51_000,
            "agentMessages": [envelope]
        }),
        json!({
            "id": "a0",
            "role": "assistant",
            "text": "Applied the detailed answer."
        }),
    ];
    let notes = vec![
        note(
            "q-old",
            "question",
            "answered",
            json!({
                "text": "Older unloaded question from earlier page",
                "response": "Old answer",
                "resolvedBy": "user",
                "resolvedAt": 1_000
            }),
        ),
        note(
            "q-tall",
            "question",
            "answered",
            json!({
                "text": tall_question,
                "response": tall_answer,
                "resolvedBy": "user",
                "resolvedAt": 51_000
            }),
        ),
    ];

    opened.view.update(opened.cx, |view, cx| {
        view.step(history_snapshot(blocks, Vec::new(), Vec::new(), true), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(PinRecorder::default()));
            pins.apply(notes, cx);
        });
    });
    settle(opened.cx);

    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.history_has_older()),
        "windowed snapshot must register has_older"
    );
    assert!(
        opened.cx.debug_bounds("qa-card-qa:sticky:q-old").is_none(),
        "answered note from unloaded older history window must not be dumped at the loaded tail"
    );
    let compact = opened
        .cx
        .debug_bounds("qa-card-qa:sticky:q-tall")
        .expect("tall answered question renders compact in short window");
    assert!(
        compact.size.height < px(60.),
        "compact answered row must stay single-line even for 22-line question: {compact:?}"
    );
    click(opened.cx, "qa-toggle-qa:sticky:q-tall");
    settle(opened.cx);
    let expanded = opened
        .cx
        .debug_bounds("qa-card-qa:sticky:q-tall")
        .expect("expanded tall answered question");
    assert!(
        expanded.size.height > compact.size.height + px(120.),
        "expanding tall multiline question + answer must reveal full height without truncating: compact={compact:?} expanded={expanded:?}"
    );
}

#[gpui::test]
fn blocking_system_question_answer_renders_inline_in_simple_and_normal_feed_without_status_hijack(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(1200.)));
    opened.cx.simulate_a11y_activation();

    let blocks = vec![
        json!({
            "id": "u0",
            "role": "user",
            "text": "Prepare the rollout config.",
            "startedAt": 1_000,
            "acceptedAt": 1_000
        }),
        json!({
            "id": "t0",
            "role": "tool",
            "title": "Read",
            "kind": "read",
            "status": "completed"
        }),
        json!({
            "id": "sys-qa-1",
            "role": "system",
            "text": "",
            "questionAnswer": {
                "title": "Deployment target",
                "agentId": "sub-1",
                "agentName": "Worker Alpha",
                "answeredAt": 2_000,
                "items": [
                    {
                        "header": "Target",
                        "prompt": "Which cluster should receive the canary first?",
                        "selected": ["Staging", "Chips"],
                        "custom": "Watch latency for 10m",
                        "files": ["canary.yaml"]
                    },
                    {
                        "prompt": "Keep legacy fallback?",
                        "selected": ["No"]
                    }
                ]
            }
        }),
        json!({
            "id": "a0",
            "role": "assistant",
            "text": "Configured Staging and Chips canary with 10m latency soak."
        }),
    ];

    opened.view.update(opened.cx, |view, cx| {
        view.step(
            history_snapshot(blocks.clone(), Vec::new(), Vec::new(), false),
            cx,
        );
    });
    settle(opened.cx);

    let u0 = opened.cx.debug_bounds("bubble-user:u0").expect("u0");
    let qa_toggle = opened
        .cx
        .debug_bounds("qa-toggle-qa:system:sys-qa-1")
        .expect("blocking SystemBlock.question_answer must render inline in simple/normal feed");
    let reply = opened.cx.debug_bounds("reply-a0").expect("reply a0");
    assert!(
        u0.bottom() <= qa_toggle.top() && qa_toggle.bottom() <= reply.top(),
        "blocking answered Q&A must sit between prompt and assistant reply: u0={u0:?} qa={qa_toggle:?} reply={reply:?}"
    );
    assert!(
        opened
            .cx
            .debug_bounds("qa-body-qa:system:sys-qa-1")
            .is_none(),
        "blocking answered Q&A starts compact by default"
    );
    assert!(
        opened.cx.debug_bounds("notice-turn-0-0").is_none(),
        "blocking answered Q&A must not render as a plain system notice"
    );

    let scroll_before = opened.view.read_with(opened.cx, |view, _| {
        let top = view.transcript.feed().state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    });
    click(opened.cx, "qa-toggle-qa:system:sys-qa-1");
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("qa-body-qa:system:sys-qa-1")
            .is_some()
            && opened
                .cx
                .debug_bounds("qa-question-qa:system:sys-qa-1")
                .is_some()
            && opened
                .cx
                .debug_bounds("qa-answer-qa:system:sys-qa-1")
                .is_some()
            && opened
                .cx
                .debug_bounds("qa-question-qa:system:sys-qa-1-1")
                .is_some()
            && opened
                .cx
                .debug_bounds("qa-answer-qa:system:sys-qa-1-1")
                .is_some(),
        "expanding multi-question blocking Q&A reveals every prompt and read-only answer"
    );
    let scroll_after = opened.view.read_with(opened.cx, |view, _| {
        let top = view.transcript.feed().state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    });
    assert_eq!(scroll_before, scroll_after);

    let controls = opened
        .cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls();
    assert!(
        controls.iter().any(|control| {
            control.name.contains("Worker Alpha")
                && control
                    .name
                    .contains("Which cluster should receive the canary first?")
                && control.name.contains("2 answers")
        }),
        "accessible label must include sender attribution, prompt summary, and answer count: {controls:?}"
    );

    click(opened.cx, "qa-toggle-qa:system:sys-qa-1");
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("qa-body-qa:system:sys-qa-1")
            .is_none()
    );
}

#[path = "qa_history_capture.rs"]
mod capture;
