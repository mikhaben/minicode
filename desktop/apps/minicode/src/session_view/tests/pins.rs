use super::*;

fn idle_with_tasks_and_changes(busy: bool) -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1,
            "status": if busy { "running" } else { "idle" },
            "createdAt": 0, "updatedAt": 0,
            "checkpoint": { "files": [
                { "path": "/work/atlas/src/app.rs", "relative": "src/app.rs", "status": "modified",
                  "additions": 3, "deletions": 1, "exact": true, "undoable": true }
            ] },
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas", "busy": busy,
                "blocks": [
                    { "id": "u0", "role": "user", "text": "Fix it" },
                    { "role": "tasks", "id": "k-old", "text": "Tasks",
                      "items": [{ "text": "Read the code", "status": "in_progress" }] },
                    { "role": "tasks", "id": "k1", "text": "Tasks", "items": [
                        { "text": "Read the code", "status": "completed" },
                        { "text": "Fix the bug", "status": "in_progress" }
                    ] },
                    { "id": "a0", "role": "assistant", "text": "Working on it" }
                ]
            }
        }}))
        .expect("a session snapshot"),
        cursor: "c1".into(),
    })
}

fn placed(placement: &str, cx: &mut gpui::VisualTestContext) {
    cx.update(|_, cx| {
        cx.set_global(Preferences {
            tasks_placement: placement.to_owned(),
            ..Preferences::default()
        });
        cx.refresh_windows();
    });
    settle(cx);
}

#[gpui::test]
fn the_latest_task_list_docks_above_the_changes_card(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    opened.view.update(opened.cx, |view, cx| {
        view.step(idle_with_tasks_and_changes(false), cx)
    });
    settle(opened.cx);
    let tasks = opened
        .cx
        .debug_bounds("docked-tasks-k1")
        .expect("the newest list docks");
    assert!(opened.cx.debug_bounds("docked-tasks-k-old").is_none());
    let changes = opened
        .cx
        .debug_bounds("session-review")
        .expect("the changes card shows after the turn");
    assert!(
        tasks.bottom() <= changes.top(),
        "tasks sit above the changes: {tasks:?} {changes:?}"
    );
    assert!(opened.cx.debug_bounds("pins-toggle").is_none());

    placed(crate::settings::appearance::TASKS_FLOATING, opened.cx);
    assert!(opened.cx.debug_bounds("docked-tasks-k1").is_none());
    let pill = opened
        .cx
        .debug_bounds("pins-toggle")
        .expect("the floating pill");
    let controls = opened
        .cx
        .debug_bounds("transcript-top-controls")
        .expect("the top controls");
    assert!(
        controls.contains(&pill.center()),
        "the pill sits with the top-right pills"
    );
}

#[gpui::test]
fn a_running_turn_keeps_its_tasks_while_the_changes_card_waits(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    opened.view.update(opened.cx, |view, cx| {
        view.step(idle_with_tasks_and_changes(true), cx)
    });
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("docked-tasks-k1").is_some());
    assert!(
        opened.cx.debug_bounds("tasks-k1-1").is_some(),
        "an active task list starts expanded in the docked conversation slot"
    );
    assert!(
        opened.cx.debug_bounds("session-review").is_none(),
        "the changes card keeps its own rule and hides while the turn runs"
    );
}

fn multi_prompt_snapshot(
    with_tasks: bool,
    task_count: usize,
) -> Result<Step<SessionTopic>, CommandError> {
    let mut blocks = vec![
        json!({ "id": "u0", "role": "user", "text": "Investigate the two-box crash blame race and SparkDash seat stalls." }),
        json!({ "id": "a0", "role": "assistant", "text": "Traced the crash blame race across Chips and Daisy." }),
        json!({ "id": "u1", "role": "user", "text": "Save the dated findings to Obsidian first, then brief Neon High." }),
        json!({ "id": "a1", "role": "assistant", "text": "Saved the dated report and briefed Neon High on the rollout." }),
        json!({ "id": "u2", "role": "user", "text": "Make sure queued calls drop right away on disconnect." }),
    ];
    if with_tasks {
        let items: Vec<_> = (0..task_count)
            .map(|index| {
                let status = if index == 0 {
                    "completed"
                } else if index == 1 {
                    "in_progress"
                } else {
                    "pending"
                };
                json!({ "text": format!("Step {index} for rollout"), "status": status })
            })
            .collect();
        blocks.push(json!({ "role": "tasks", "id": "k1", "text": "Tasks", "items": items }));
    }
    blocks.push(json!({ "id": "a2", "role": "assistant", "text": "Patching the admission queue in gate.rs." }));
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1,
            "status": "running", "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Dynamic-seat & SparkDash rollout",
                "cwd": "/work/atlas", "busy": true,
                "blocks": blocks
            }
        }}))
        .expect("a multi-prompt session snapshot"),
        cursor: "c1".into(),
    })
}

#[gpui::test]
fn top_right_controls_order_prompts_then_pins_then_overview_with_and_without_absent_controls(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(820.)));
    placed(crate::settings::appearance::TASKS_FLOATING, opened.cx);

    opened.view.update(opened.cx, |view, cx| {
        view.step(multi_prompt_snapshot(true, 5), cx)
    });
    settle(opened.cx);
    let prompt = opened
        .cx
        .debug_bounds("prompt-history")
        .expect("prompt history pill");
    let pins = opened
        .cx
        .debug_bounds("pins-pill")
        .expect("tasks and notes pill");
    let overview = opened
        .cx
        .debug_bounds("overview-toggle")
        .expect("overview toggle");
    assert!(
        prompt.right() <= pins.left() && pins.right() <= overview.left(),
        "top-right order must be prompt history, tasks+notes, overview: {prompt:?} {pins:?} {overview:?}"
    );

    opened.view.update(opened.cx, |view, cx| {
        view.step(idle_with_tasks_and_changes(true), cx)
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("prompt-history").is_none(),
        "single prompt hides prompt history pill"
    );
    let pins = opened.cx.debug_bounds("pins-pill").expect("pins pill");
    let overview = opened
        .cx
        .debug_bounds("overview-toggle")
        .expect("overview toggle");
    assert!(
        pins.right() <= overview.left(),
        "without prompt history, pins sits left of overview: {pins:?} {overview:?}"
    );

    opened.view.update(opened.cx, |view, cx| {
        view.step(multi_prompt_snapshot(false, 0), cx)
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("pins-pill").is_none(),
        "absent tasks and notes hide pins pill"
    );
    let prompt = opened
        .cx
        .debug_bounds("prompt-history")
        .expect("prompt history pill");
    let overview = opened
        .cx
        .debug_bounds("overview-toggle")
        .expect("overview toggle");
    assert!(
        prompt.right() <= overview.left(),
        "without pins, prompt history sits left of overview: {prompt:?} {overview:?}"
    );
}

#[gpui::test]
fn floating_popover_stays_above_the_composer_dock_in_a_small_session_pane(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(520.), px(420.)));
    placed(crate::settings::appearance::TASKS_FLOATING, opened.cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(multi_prompt_snapshot(true, 18), cx)
    });
    settle(opened.cx);

    click(opened.cx, "pins-toggle");
    settle(opened.cx);
    let feed = opened
        .cx
        .debug_bounds("session-feed")
        .expect("session feed bounds");
    let dock = opened
        .cx
        .debug_bounds("session-dock")
        .expect("composer dock bounds");
    let sheet = opened
        .cx
        .debug_bounds("pins-list")
        .expect("floating sheet bounds");
    assert!(
        sheet.size.width <= feed.size.width && sheet.size.width <= px(408. + 1.),
        "floating sheet fits inside narrow session pane: {sheet:?} {feed:?}"
    );
    assert!(
        sheet.bottom() <= dock.top() + px(1.),
        "floating sheet caps above composer dock: {sheet:?} {dock:?}"
    );
}

#[gpui::test]
fn async_questions_and_decisions_render_in_sticky_feed_area_and_not_in_pill(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(820.)));
    placed(crate::settings::appearance::TASKS_FLOATING, opened.cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(multi_prompt_snapshot(false, 0), cx);
        let notes: Vec<crate::pins::SessionNote> = serde_json::from_value(json!([
            {
                "id": "q-async",
                "sessionId": "s-1",
                "kind": "question",
                "text": "Keep CSV export in v2?",
                "choices": ["Keep it", "Drop it"],
                "state": "open",
                "createdAt": 1
            },
            {
                "id": "d-async",
                "sessionId": "s-1",
                "kind": "decision",
                "text": "Split migration into two commits",
                "state": "open",
                "createdAt": 2
            }
        ]))
        .expect("async notes");
        view.pins.update(cx, |pins, cx| pins.apply(notes, cx));
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("pins-pill").is_none(),
        "async questions and decisions alone must not show the floating pill"
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-card-sticky-note:q-async")
            .is_some()
            && opened
                .cx
                .debug_bounds("question-card-sticky-note:d-async")
                .is_none(),
        "the sticky feed question area shows one request at a time"
    );
    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    assert!(
        opened
            .cx
            .debug_bounds("question-card-sticky-note:d-async")
            .is_some(),
        "the next arrow shows the waiting decision"
    );
    assert_eq!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.question_forms().len()),
        2,
        "both open async notes must be mounted as QuestionForm instances in the feed"
    );
}

#[gpui::test]
fn large_plan_bubble_stays_on_one_row_without_overflowing_top_controls(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(820.)));
    placed(crate::settings::appearance::TASKS_FLOATING, opened.cx);

    let mut items = Vec::with_capacity(34);
    for index in 0..19 {
        items.push(json!({ "text": format!("Done step {index}"), "status": "completed" }));
    }
    for index in 0..2 {
        items.push(json!({ "text": format!("Active step {index}"), "status": "in_progress" }));
    }
    for index in 0..2 {
        items.push(json!({ "text": format!("Cancelled step {index}"), "status": "cancelled" }));
    }
    for index in 0..11 {
        items.push(json!({ "text": format!("Pending step {index}"), "status": "pending" }));
    }
    let snap: Result<Step<SessionTopic>, CommandError> = Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1,
            "status": "running", "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Large plan",
                "cwd": "/work/atlas", "busy": true,
                "blocks": [
                    { "id": "u0", "role": "user", "text": "Run large rollout plan" },
                    { "role": "tasks", "id": "k1", "text": "Tasks", "items": items },
                    { "id": "a0", "role": "assistant", "text": "Working through plan." }
                ]
            }
        }}))
        .expect("large plan snapshot"),
        cursor: "c1".into(),
    });
    opened.view.update(opened.cx, |view, cx| {
        view.step(snap, cx);
        let notes: Vec<crate::pins::SessionNote> = serde_json::from_value(json!([
            { "id": "n1", "sessionId": "s-1", "kind": "note", "text": "First sticky note", "state": "open", "createdAt": 1 },
            { "id": "n2", "sessionId": "s-1", "kind": "note", "text": "Second sticky note", "state": "open", "createdAt": 2 }
        ]))
        .expect("plain notes");
        view.pins.update(cx, |pins, cx| pins.apply(notes, cx));
    });
    settle(opened.cx);

    for (w, h) in [(1280., 820.), (520., 420.)] {
        opened.cx.simulate_resize(gpui::size(px(w), px(h)));
        settle(opened.cx);
        let controls = opened
            .cx
            .debug_bounds("transcript-top-controls")
            .expect("top controls");
        let pill = opened.cx.debug_bounds("pins-pill").expect("pins pill");
        let overview = opened
            .cx
            .debug_bounds("overview-toggle")
            .expect("overview toggle");
        assert!(
            pill.size.height <= px(34.),
            "large plan bubble must stay single-row at {w}x{h}: {pill:?}"
        );
        assert!(
            pill.left() >= controls.left() - px(1.) && pill.right() <= overview.left() + px(1.),
            "large plan bubble must fit inside top controls without colliding with overview at {w}x{h}: pill={pill:?} controls={controls:?} overview={overview:?}"
        );
        for sel in [
            "pins-count-in-progress",
            "pins-count-done",
            "pins-count-cancelled",
            "pins-count-total",
            "pins-count-separator",
            "pins-count-sticky-notes",
        ] {
            let part = opened
                .cx
                .debug_bounds(sel)
                .unwrap_or_else(|| panic!("{sel} drawn at {w}x{h}"));
            assert!(
                part.left() >= pill.left() && part.right() <= pill.right(),
                "{sel} must stay inside pill bounds at {w}x{h}: part={part:?} pill={pill:?}"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Metal capture of 04 Path and switch floating popover; CLEAN_CAPTURE_OUT saves PNGs"]
fn capture_floating_path_and_switch_sheets() {
    use minicode_launch::headless::Capture;
    use minicode_ui::{OrbFamily, OrbPalette, OrbPaletteMode, OrbStatusColors};

    let out = std::env::var_os("CLEAN_CAPTURE_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("minicode-pins-captures"));
    std::fs::create_dir_all(&out).expect("capture folder");

    let synthetic_notes = || -> Vec<crate::pins::SessionNote> {
        serde_json::from_value(json!([
            {
                "id": "q-rollout",
                "sessionId": "s-1",
                "kind": "question",
                "text": "Soak SparkDash on Chips for 15 minutes first, or roll out to Chips and Daisy together?",
                "choices": ["Soak on Chips first", "Deploy both together"],
                "state": "open",
                "createdAt": 1
            },
            {
                "id": "d-queue",
                "sessionId": "s-1",
                "kind": "decision",
                "text": "Drop queued calls immediately when a client disconnects before hitting the admission gate.",
                "state": "open",
                "createdAt": 2
            },
            {
                "id": "n-acpi",
                "sessionId": "s-1",
                "kind": "note",
                "text": "ACPI sensor outlier filter is active on both boxes; transient thermal spikes stay ignored.",
                "state": "open",
                "createdAt": 3
            },
            {
                "id": "q-port",
                "sessionId": "s-1",
                "kind": "question",
                "text": "Keep dynamic-seat telemetry on port 9410?",
                "state": "answered",
                "response": "Yes, keep 9410",
                "createdAt": 0
            }
        ]))
        .expect("synthetic capture notes")
    };

    let long_snapshot = || -> Result<Step<SessionTopic>, CommandError> {
        let items = json!([
            { "text": "Trace two-box crash blame race and bogus ACPI sensor outliers", "status": "completed" },
            { "text": "Isolate queued RPC disconnect leak before admission timeout", "status": "completed" },
            { "text": "Save dated research report to Obsidian", "status": "completed" },
            { "text": "Brief Neon High on full dynamic-seat and SparkDash upgrade", "status": "completed" },
            { "text": "Keep legacy polling fallback on Chips", "status": "cancelled" },
            { "text": "Implement, edge-case test, and deploy across Chips and Daisy", "status": "in_progress" },
            { "text": "Benchmark SparkDash frame pacing under dynamic-seat handoff", "status": "pending" },
            { "text": "Run fresh independent critique review", "status": "pending" },
            { "text": "Verify live cluster telemetry across Chips and Daisy", "status": "pending" },
            { "text": "Capture rollout receipt and clean temporary worktrees", "status": "pending" },
            { "text": "Fast-forward main and close out session", "status": "pending" }
        ]);
        Ok(Step::Snapshot {
            data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                "projectId": "p", "app": "minicode", "revision": 1,
                "status": "running", "createdAt": 0, "updatedAt": 0,
                "session": {
                    "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                    "runtimeMode": "supervised", "title": "Dynamic-seat & SparkDash rollout",
                    "cwd": "/work/atlas", "busy": true,
                    "blocks": [
                        { "id": "u0", "role": "user", "text": "Investigate the two-box crash blame race and SparkDash seat stalls across Chips and Daisy." },
                        { "id": "a0", "role": "assistant", "text": "Traced the crash blame race between Chips and Daisy: a bogus ACPI thermal spike tripped the watchdog while dynamic-seat handoff was mid-flight." },
                        { "id": "u1", "role": "user", "text": "Save the dated findings to Obsidian first, then brief Neon High on the upgrade." },
                        { "id": "a1", "role": "assistant", "text": "Saved the dated root-cause report to Obsidian and briefed Neon High on the dynamic-seat + SparkDash rollout plan." },
                        { "id": "u2", "role": "user", "text": "Make sure queued calls drop right away if a client disconnects before the gate." },
                        { "role": "tasks", "id": "k1", "text": "Tasks", "items": items },
                        { "id": "a2", "role": "assistant", "text": "Patching the admission queue in gate.rs so the daemon drops queued calls immediately on disconnect." }
                    ]
                }
            }}))
            .expect("long capture snapshot"),
            cursor: "c1".into(),
        })
    };

    let mixed_snapshot = || -> Result<Step<SessionTopic>, CommandError> {
        let items = json!([
            { "text": "Save dated research report to Obsidian", "status": "completed" },
            { "text": "Brief Neon High on full dynamic-seat and SparkDash upgrade", "status": "completed" },
            { "text": "Implement, edge-case test, and deploy across Chips and Daisy", "status": "in_progress" },
            { "text": "Run fresh independent critique review", "status": "pending" },
            { "text": "Verify live cluster, SparkDash, and close out", "status": "pending" }
        ]);
        Ok(Step::Snapshot {
            data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                "projectId": "p", "app": "minicode", "revision": 1,
                "status": "running", "createdAt": 0, "updatedAt": 0,
                "session": {
                    "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                    "runtimeMode": "supervised", "title": "Dynamic-seat & SparkDash rollout",
                    "cwd": "/work/atlas", "busy": true,
                    "blocks": [
                        { "id": "u0", "role": "user", "text": "Investigate the two-box crash blame race and SparkDash seat stalls across Chips and Daisy." },
                        { "id": "a0", "role": "assistant", "text": "Traced the crash blame race between Chips and Daisy: a bogus ACPI thermal spike tripped the watchdog while dynamic-seat handoff was mid-flight." },
                        { "id": "u1", "role": "user", "text": "Save the dated findings to Obsidian first, then brief Neon High on the upgrade." },
                        { "id": "a1", "role": "assistant", "text": "Saved the dated root-cause report to Obsidian and briefed Neon High on the dynamic-seat + SparkDash rollout plan." },
                        { "id": "u2", "role": "user", "text": "Make sure queued calls drop right away if a client disconnects before the gate." },
                        { "role": "tasks", "id": "k1", "text": "Tasks", "items": items },
                        { "id": "a2", "role": "assistant", "text": "Patching the admission queue in gate.rs so the daemon drops queued calls immediately on disconnect." }
                    ]
                }
            }}))
            .expect("mixed capture snapshot"),
            cursor: "c1".into(),
        })
    };

    struct CaptureHost {
        size: Option<(f32, f32)>,
        view: Entity<SessionView>,
        overview: Entity<SessionOverview>,
        history: Entity<TurnHistory>,
    }

    impl Render for CaptureHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = *minicode_ui::theme(cx);
            let inner = div()
                .flex()
                .bg(theme.bg)
                .when_some(self.size, |box_div, (width, height)| {
                    box_div
                        .w(px(width))
                        .h(px(height))
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme.stroke_separator)
                })
                .when(self.size.is_none(), |box_div| box_div.size_full())
                .child(div().flex().flex_1().min_w_0().child(self.view.clone()))
                .child(self.overview.clone())
                .child(self.history.clone());
            minicode_ui::orb::layer_root(div().size_full().bg(theme.bg).child(inner))
        }
    }

    let large_plan_snapshot = || -> Result<Step<SessionTopic>, CommandError> {
        let mut items = Vec::with_capacity(34);
        for index in 0..19 {
            items.push(json!({ "text": format!("Completed rollout step {}", index + 1), "status": "completed" }));
        }
        items.push(
            json!({ "text": "Keep legacy polling fallback on Chips", "status": "cancelled" }),
        );
        items.push(
            json!({ "text": "Keep duplicate heartbeat bridge on Daisy", "status": "cancelled" }),
        );
        items.push(json!({ "text": "Patch admission queue disconnect cleanup on Chips", "status": "in_progress" }));
        items.push(json!({ "text": "Verify dynamic-seat handoff pacing on Daisy", "status": "in_progress" }));
        for index in 0..11 {
            items.push(json!({ "text": format!("Upcoming validation step {}", index + 1), "status": "pending" }));
        }
        Ok(Step::Snapshot {
            data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                "projectId": "p", "app": "minicode", "revision": 1,
                "status": "running", "createdAt": 0, "updatedAt": 0,
                "session": {
                    "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                    "runtimeMode": "supervised", "title": "Dynamic-seat & SparkDash rollout",
                    "cwd": "/work/atlas", "busy": true,
                    "blocks": [
                        { "id": "u0", "role": "user", "text": "Investigate the two-box crash blame race and SparkDash seat stalls across Chips and Daisy." },
                        { "id": "a0", "role": "assistant", "text": "Traced the crash blame race between Chips and Daisy: a bogus ACPI thermal spike tripped the watchdog while dynamic-seat handoff was mid-flight." },
                        { "id": "u1", "role": "user", "text": "Save the dated findings to Obsidian first, then brief Neon High on the upgrade." },
                        { "id": "a1", "role": "assistant", "text": "Saved the dated root-cause report to Obsidian and briefed Neon High on the dynamic-seat + SparkDash rollout plan." },
                        { "id": "u2", "role": "user", "text": "Make sure queued calls drop right away if a client disconnects before the gate." },
                        { "role": "tasks", "id": "k1", "text": "Tasks", "items": items },
                        { "id": "a2", "role": "assistant", "text": "Patching the admission queue in gate.rs so the daemon drops queued calls immediately on disconnect." }
                    ]
                }
            }}))
            .expect("large plan capture snapshot"),
            cursor: "c1".into(),
        })
    };

    let two_plain_notes = || -> Vec<crate::pins::SessionNote> {
        serde_json::from_value(json!([
            {
                "id": "n-acpi",
                "sessionId": "s-1",
                "kind": "note",
                "text": "ACPI sensor outlier filter is active on both boxes; transient thermal spikes stay ignored.",
                "state": "open",
                "createdAt": 1
            },
            {
                "id": "n-seat",
                "sessionId": "s-1",
                "kind": "note",
                "text": "Keep dynamic-seat telemetry pinned to port 9410 across both nodes.",
                "state": "open",
                "createdAt": 2
            }
        ]))
        .expect("two plain notes")
    };

    let render_case = |name: &str,
                       box_size: Option<(f32, f32)>,
                       snap: Result<Step<SessionTopic>, CommandError>,
                       notes: Vec<crate::pins::SessionNote>,
                       open_pill: bool,
                       tab: Option<crate::pins::PopoverTab>| {
        let runtime = minicode_connection::runtime().expect("capture runtime");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let palette = OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            minicode_ui::OrbColors::DEFAULT,
        );
        capture.app().update(|cx| {
            minicode_ui::field::bind_keys(cx);
            cx.set_reduce_motion(true);
            minicode_ui::screenshot::enter_capture_mode(cx);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
            cx.set_global(minicode_ui::OrbStyle(OrbFamily::Matrix));
            cx.set_global(minicode_ui::OrbPaletteStyle(palette));
            cx.set_global(Preferences {
                tasks_placement: crate::settings::appearance::TASKS_FLOATING.to_owned(),
                orb_style: OrbFamily::Matrix.name().to_owned(),
                orb_palette: OrbPaletteMode::Full.name().to_owned(),
                orb_status_colors: OrbStatusColors::Special.name().to_owned(),
                ..Preferences::default()
            });
        });
        let machines = capture.app().new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let view_slot: Rc<std::cell::RefCell<Option<Entity<SessionView>>>> =
            Rc::new(std::cell::RefCell::new(None));
        let keep = view_slot.clone();
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("atlas".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            let key = DraftKey {
                environment_id: "atlas".into(),
                session_id: "s-1".into(),
            };
            let clock = Rc::new(Clock::system());
            let view =
                cx.new(|cx| SessionView::new(key, "row-1".into(), composer, machine, clock, cx));
            *keep.borrow_mut() = Some(view.clone());
            let overview = cx.new(SessionOverview::new);
            overview.update(cx, |overview, cx| {
                overview.show(Some(view.clone()), None, Some(("tab", false)), cx)
            });
            let history = cx.new(TurnHistory::new);
            history.update(cx, |history, cx| history.show(&view, cx));
            CaptureHost {
                size: box_size,
                view,
                overview,
                history,
            }
        });
        let view = view_slot.borrow_mut().take().expect("capture session view");
        capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                view.step(snap, cx);
                view.pins.update(cx, |pins, cx| {
                    pins.apply(notes, cx);
                });
            });
        });
        capture.settle("initial feed layout");
        if open_pill {
            capture.app().update(|cx| {
                view.update(cx, |view, cx| {
                    view.pins.update(cx, |pins, cx| {
                        pins.set_pill_open(true, cx);
                        if let Some(tab) = tab {
                            pins.set_popover_tab(tab, cx);
                        }
                    });
                });
            });
        }
        capture.settle(name);
        capture.save_png(&out.join(name));
    };

    render_case(
        "clean-mixed-notes.png",
        None,
        mixed_snapshot(),
        synthetic_notes(),
        true,
        Some(crate::pins::PopoverTab::Notes),
    );
    render_case(
        "clean-mixed-tasks.png",
        None,
        mixed_snapshot(),
        synthetic_notes(),
        true,
        Some(crate::pins::PopoverTab::Tasks),
    );
    render_case(
        "clean-long-tasks.png",
        None,
        long_snapshot(),
        Vec::new(),
        true,
        None,
    );
    render_case(
        "clean-small-viewport.png",
        Some((520., 440.)),
        long_snapshot(),
        synthetic_notes(),
        true,
        Some(crate::pins::PopoverTab::Tasks),
    );
    render_case(
        "bubble07-large-plan-closed.png",
        None,
        large_plan_snapshot(),
        two_plain_notes(),
        false,
        None,
    );
    render_case(
        "bubble07-large-plan-open.png",
        None,
        large_plan_snapshot(),
        two_plain_notes(),
        true,
        Some(crate::pins::PopoverTab::Tasks),
    );
}
