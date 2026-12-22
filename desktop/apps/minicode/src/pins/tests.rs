use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, Context, Entity, IntoElement, ParentElement, Render, Styled, Task, TestAppContext,
    VisualTestContext, Window, div,
};
use minicode_connection::minicode_protocol::sessions::{Block, TasksBlock};
use minicode_ui::settled::click;
use serde_json::json;

use super::pill::{
    BubbleTasks, LIST_MAX_HEIGHT, LIST_MAX_WIDTH, PINS_LIST, PINS_SCROLL, PINS_SWITCH,
    PINS_TAB_NOTES, PINS_TAB_TASKS, PINS_TOGGLE, bubble_tasks, pill_label,
};
use super::*;
use crate::settings::appearance::{Preferences, TASKS_DOCKED, TASKS_FLOATING};
use crate::task_card::FOLD_COMPLETED;

#[derive(Clone, Default)]
struct Recorder {
    calls: Rc<RefCell<Vec<PinCall>>>,
    answer: Rc<RefCell<Option<CallError>>>,
}

impl PinsLink for Recorder {
    fn call(&self, call: PinCall, _: Vec<DraftFile>, _: &App) -> Task<Result<(), CallError>> {
        self.calls.borrow_mut().push(call);
        Task::ready(self.answer.borrow_mut().take().map_or(Ok(()), Err))
    }
}

struct Host {
    pins: Entity<SessionPins>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(pins_pill(&self.pins, None, window, cx))
            .child(self.pins.clone())
    }
}

fn note(id: &str, kind: &str, state: &str, extra: serde_json::Value) -> SessionNote {
    let mut value = json!({ "id": id, "sessionId": "s-1", "kind": kind,
        "text": format!("Text of {id}"), "state": state, "createdAt": 1 });
    if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    serde_json::from_value(value).expect("a synthetic session note")
}

fn tasks(statuses: &[&str]) -> TasksBlock {
    let items: Vec<_> = statuses
        .iter()
        .enumerate()
        .map(|(index, status)| json!({ "text": format!("Step {index}"), "status": status }))
        .collect();
    match serde_json::from_value(
        json!({ "role": "tasks", "id": "k1", "text": "Tasks", "items": items }),
    )
    .expect("a synthetic tasks block")
    {
        Block::Tasks(tasks) => tasks,
        _ => unreachable!("the role is tasks"),
    }
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    placement: &str,
    link: Recorder,
) -> (Entity<SessionPins>, &'a mut VisualTestContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    let placement = placement.to_owned();
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        cx.set_global(Preferences {
            tasks_placement: placement,
            ..Preferences::default()
        });
    });
    let pins = Rc::new(RefCell::new(None));
    let kept = pins.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| {
        let pins = cx.new(|_| SessionPins::new(Rc::new(link)));
        cx.observe(&pins, |_, _, cx| cx.notify()).detach();
        *kept.borrow_mut() = Some(pins.clone());
        Host { pins }
    });
    cx.update(|window, _| window.activate_window());
    let pins = pins.borrow_mut().take().expect("the mounted pins");
    (pins, cx)
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn mixed() -> Vec<SessionNote> {
    vec![
        note("n1", "note", "open", json!({})),
        note(
            "q1",
            "question",
            "open",
            json!({ "choices": ["Yes", "No"] }),
        ),
        note("q2", "question", "open", json!({})),
        note("d1", "decision", "open", json!({})),
        note(
            "r1",
            "decision",
            "approved",
            json!({ "resolvedBy": "user" }),
        ),
        note(
            "rn1",
            "note",
            "resolved",
            json!({ "resolvedBy": "agent", "response": "Done" }),
        ),
    ]
}

fn place(placement: &str, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        cx.set_global(Preferences {
            tasks_placement: placement.to_owned(),
            ..Preferences::default()
        });
        cx.refresh_windows();
    });
}

#[gpui::test]
fn nothing_is_drawn_without_tasks_or_open_sticky_notes(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_DOCKED, Recorder::default());
    for placement in [TASKS_DOCKED, TASKS_FLOATING] {
        place(placement, cx);
        pins.update(cx, |pins, cx| pins.apply(Vec::new(), cx));
        assert!(!shown(cx, "session-pins"), "{placement}: an empty dock");
        assert!(!shown(cx, PINS_TOGGLE), "{placement}: no pill");
        pins.update(cx, |pins, cx| {
            pins.apply(vec![note("r1", "note", "dismissed", json!({}))], cx)
        });
        assert!(
            !shown(cx, "session-pins") && !shown(cx, PINS_TOGGLE),
            "{placement}: resolved sticky notes alone stay out of the way"
        );
    }
}

#[gpui::test]
fn docked_sticky_notes_sit_above_tasks_that_start_open_while_in_progress(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_DOCKED, Recorder::default());
    pins.update(cx, |pins, cx| {
        pins.apply(mixed(), cx);
        pins.set_tasks(Some(&tasks(&["in_progress", "pending", "pending"])), cx);
    });
    assert!(shown(cx, "session-pins"));
    assert!(
        !shown(cx, PINS_TOGGLE),
        "the docked placement draws no pill"
    );
    assert!(shown(cx, "pin-n1"), "plain sticky notes render in the dock");
    assert!(
        !shown(cx, "pin-q1") && !shown(cx, "pin-q2") && !shown(cx, "pin-d1"),
        "questions and decisions stay out of the dock"
    );
    let notes = cx
        .debug_bounds("sticky-notes")
        .expect("the sticky notes section");
    let tasks_card = cx
        .debug_bounds("docked-tasks-k1")
        .expect("the docked task card");
    assert!(notes.bottom() <= tasks_card.top());
    assert!(
        shown(cx, "tasks-k1-0"),
        "an active task list starts expanded when work begins"
    );
    let card_radius = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                (quad.bounds.origin.x.0 / scale - f32::from(tasks_card.left())).abs() < 1.
                    && (quad.bounds.origin.y.0 / scale - f32::from(tasks_card.top())).abs() < 1.
                    && (quad.bounds.size.width.0 / scale - f32::from(tasks_card.size.width)).abs()
                        < 1.
            })
            .map(|quad| quad.corner_radii.top_left.0 / scale)
            .fold(0., f32::max)
    });
    assert_eq!(
        card_radius,
        f32::from(minicode_theme::RADIUS_DESKTOP.xl),
        "the docked task card shares the docked card radius"
    );

    click(cx, "docked-tasks-k1-toggle");
    assert!(
        !shown(cx, "tasks-k1-0"),
        "clicking the header folds the task list to its one-line summary"
    );
    pins.update(cx, |pins, cx| {
        pins.set_tasks(Some(&tasks(&["completed", "in_progress", "pending"])), cx);
    });
    assert!(
        !shown(cx, "tasks-k1-1"),
        "a manual fold stays closed across progress updates in the same run"
    );

    click(cx, "docked-tasks-k1-toggle");
    assert!(shown(cx, "tasks-k1-1"), "clicking again unfolds the list");

    pins.update(cx, |pins, cx| {
        pins.set_tasks(Some(&tasks(&["completed", "completed", "completed"])), cx);
    });
    assert!(
        !shown(cx, "tasks-k1-1"),
        "a completed task list folds to its summary"
    );

    pins.update(cx, |pins, cx| {
        pins.set_tasks(Some(&tasks(&["in_progress", "pending"])), cx);
    });
    assert!(
        shown(cx, "tasks-k1-0"),
        "a new unfinished task list opens automatically"
    );
}

#[gpui::test]
fn the_floating_pill_counts_and_opens_path_and_switch(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    pins.update(cx, |pins, cx| {
        pins.apply(mixed(), cx);
        pins.set_tasks(
            Some(&tasks(&[
                "completed",
                "completed",
                "in_progress",
                "cancelled",
                "pending",
            ])),
            cx,
        );
    });
    assert!(
        !shown(cx, "session-pins"),
        "the floating placement leaves no dock"
    );
    for count in [
        "pins-count-in-progress",
        "pins-count-done",
        "pins-count-cancelled",
        "pins-count-sticky-notes",
    ] {
        assert!(shown(cx, count), "{count} shows on the pill");
    }
    assert!(!shown(cx, "pins-count-pending"));
    assert!(!shown(cx, PINS_LIST));
    click(cx, PINS_TOGGLE);
    assert!(shown(cx, PINS_LIST));
    assert!(
        shown(cx, PINS_SWITCH),
        "mixed tasks and plain sticky notes show the segmented switch"
    );
    assert!(
        shown(cx, "tasks-k1-2") && !shown(cx, "docked-tasks-k1"),
        "without waiting notes in the pill, mixed popover opens on Tasks first"
    );
    assert!(!shown(cx, "sticky-notes"));
    click(cx, PINS_TAB_NOTES);
    assert!(shown(cx, "sticky-notes") && shown(cx, "pin-n1"));
    assert!(
        !shown(cx, "pin-q1") && !shown(cx, "pin-q2") && !shown(cx, "pin-d1"),
        "Notes tab shows plain sticky notes only"
    );
    click(cx, "pins-resolved");
    assert!(shown(cx, "pin-rn1"), "resolved plain notes stay accessible");
    assert!(
        !shown(cx, "pin-r1"),
        "resolved decisions and questions stay out of the dock resolved list"
    );
    click(cx, PINS_TAB_TASKS);
    assert!(
        shown(cx, "tasks-k1-2"),
        "switching back to Tasks shows the connected path rows directly"
    );
    assert!(!shown(cx, "sticky-notes"));

    pins.update(cx, |pins, cx| pins.apply(Vec::new(), cx));
    pins.update(cx, |pins, cx| pins.set_tasks(None, cx));
    assert!(!shown(cx, PINS_TOGGLE));
    assert!(
        !pins.read_with(cx, |pins, _| pins.pill_open),
        "an emptied pill closes its list"
    );
}

#[test]
fn counts_count_only_plain_sticky_notes_and_exclude_questions_and_decisions() {
    assert_eq!(
        pin_counts(&mixed()),
        PinCounts {
            open: 1,
            resolved: 1,
        }
    );
    let quiet = pin_counts(&[
        note("n1", "note", "open", json!({})),
        note("q1", "question", "open", json!({})),
        note("q2", "question", "answered", json!({ "response": "Yes" })),
        note("x", "mystery", "mystery", json!({})),
    ]);
    assert_eq!(
        quiet,
        PinCounts {
            open: 1,
            resolved: 1,
        },
        "only plain notes count toward dock/pill counts"
    );
    assert_eq!(
        bubble_tasks(&tasks(&[
            "in_progress",
            "completed",
            "completed",
            "cancelled",
            "pending",
            "unknown",
        ])),
        Some(BubbleTasks {
            in_progress: 1,
            done: 2,
            cancelled: 1,
            pending: 1,
            total: 5,
        })
    );
    assert_eq!(bubble_tasks(&tasks(&["unknown", "unknown"])), None);
    assert_eq!(
        pill_label(
            Some(BubbleTasks {
                in_progress: 1,
                done: 2,
                cancelled: 0,
                pending: 2,
                total: 5,
            }),
            PinCounts {
                open: 3,
                resolved: 0,
            },
            false,
        ),
        "Tasks and sticky notes: 5 tasks (1 working, 2 done, 2 pending), 3 open sticky notes"
    );
    assert_eq!(
        pill_label(
            None,
            PinCounts {
                open: 1,
                resolved: 0,
            },
            false,
        ),
        "Tasks and sticky notes: 1 open sticky note"
    );
    assert_eq!(
        pill_label(None, PinCounts::default(), true),
        "Tasks and sticky notes: sticky notes unavailable"
    );
    assert_eq!(resolved_label(2), "2 resolved");
}

#[gpui::test]
fn plain_note_dismiss_calls_dismiss_and_questions_stay_out_of_dock(cx: &mut TestAppContext) {
    let link = Recorder::default();
    let calls = link.calls.clone();
    let (pins, cx) = mount(cx, TASKS_DOCKED, link);
    pins.update(cx, |pins, cx| pins.apply(mixed(), cx));

    assert!(shown(cx, "pin-n1"));
    assert!(!shown(cx, "pin-q1") && !shown(cx, "pin-q2") && !shown(cx, "pin-d1"));

    click(cx, "pin-n1-dismiss");
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Dismiss {
            note_id: "n1".into()
        })
    );
}

#[gpui::test]
fn a_failed_feed_replaces_stale_actions_until_a_fresh_snapshot(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_DOCKED, Recorder::default());
    pins.update(cx, |pins, cx| {
        pins.apply(mixed(), cx);
        pins.fail("Disconnected".into(), cx);
    });
    assert!(shown(cx, "pins-error"));
    assert!(!shown(cx, "pin-n1-dismiss"));
    pins.update(cx, |pins, cx| pins.apply(vec![], cx));
    assert!(!shown(cx, "session-pins"));
}

#[gpui::test]
fn a_note_the_agent_already_resolved_settles_quietly(cx: &mut TestAppContext) {
    let link = Recorder::default();
    let answer = link.answer.clone();
    let (pins, cx) = mount(cx, TASKS_DOCKED, link);
    pins.update(cx, |pins, cx| pins.apply(mixed(), cx));
    *answer.borrow_mut() = Some(CallError::Resolved);
    click(cx, "pin-n1-dismiss");
    assert_eq!(
        pins.read_with(cx, |pins, _| pins.dock_error().map(str::to_owned)),
        None
    );
    assert!(!shown(cx, "pins-error"));
    *answer.borrow_mut() = Some(CallError::Failed("Couldn’t send your response.".into()));
    click(cx, "pin-n1-dismiss");
    assert!(shown(cx, "pins-error"), "any other failure is said");
}

#[gpui::test]
fn the_changed_event_redraws_and_folds_resolved_plain_notes(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_DOCKED, Recorder::default());
    pins.update(cx, |pins, cx| {
        pins.apply(vec![note("n1", "note", "open", json!({}))], cx)
    });
    assert!(shown(cx, "pin-n1"));
    pins.update(cx, |pins, cx| {
        pins.apply(
            vec![
                note(
                    "n1",
                    "note",
                    "resolved",
                    json!({ "resolvedBy": "agent",
                    "response": "Shipped as proposed" }),
                ),
                note("n2", "note", "open", json!({})),
                note("q1", "question", "answered", json!({ "response": "Yes" })),
            ],
            cx,
        )
    });
    assert!(shown(cx, "pin-n2"), "a new plain note appears live");
    assert!(!shown(cx, "pin-n1"), "resolved plain notes start folded");
    assert!(shown(cx, "pins-resolved"));
    click(cx, "pins-resolved");
    assert!(shown(cx, "pin-n1"));
    assert!(
        !shown(cx, "pin-q1"),
        "resolved questions do not appear in the dock resolved list"
    );
    let resolved = pins.read_with(cx, |pins, _| pins.notes()[0].clone());
    assert_eq!(
        rows::outcome(&resolved),
        "Resolved by the agent: Shipped as proposed"
    );
}

#[gpui::test]
fn pending_only_note_only_and_feed_error_pills_hide_the_switch(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    pins.update(cx, |pins, cx| {
        pins.set_tasks(Some(&tasks(&["pending", "pending", "pending"])), cx);
    });
    assert!(shown(cx, "pins-count-pending"));
    assert!(!shown(cx, "pins-count-in-progress"));
    assert!(!shown(cx, "pins-count-done"));
    assert!(!shown(cx, "pins-count-cancelled"));
    click(cx, PINS_TOGGLE);
    assert!(shown(cx, PINS_LIST));
    assert!(
        !shown(cx, PINS_SWITCH),
        "tasks-only popover hides the segmented switch"
    );
    assert!(shown(cx, "tasks-k1-0"));
    assert!(!shown(cx, "docked-tasks-k1"));
    click(cx, PINS_TOGGLE);

    pins.update(cx, |pins, cx| {
        pins.set_tasks(None, cx);
        pins.apply(mixed(), cx);
    });
    assert!(shown(cx, "pins-count-sticky-notes"));
    click(cx, PINS_TOGGLE);
    assert!(shown(cx, PINS_LIST));
    assert!(
        !shown(cx, PINS_SWITCH),
        "notes-only popover hides the segmented switch"
    );
    assert!(shown(cx, "sticky-notes") && shown(cx, "pin-n1"));
    assert!(!shown(cx, "pin-q1"));
    click(cx, PINS_TOGGLE);

    pins.update(cx, |pins, cx| {
        pins.fail("Daemon connection reset.".into(), cx);
    });
    assert!(shown(cx, "pins-count-notes-error"));
    click(cx, PINS_TOGGLE);
    assert!(shown(cx, "pins-error") && shown(cx, "pins-retry"));
    assert!(!shown(cx, PINS_SWITCH));
    click(cx, PINS_TOGGLE);

    pins.update(cx, |pins, cx| {
        pins.apply(vec![note("rn1", "note", "resolved", json!({}))], cx);
        pins.set_tasks(Some(&tasks(&["in_progress", "pending"])), cx);
    });
    click(cx, PINS_TOGGLE);
    assert!(
        shown(cx, PINS_SWITCH),
        "tasks with resolved plain notes show the switch so resolved history stays reachable"
    );
    assert!(shown(cx, "tasks-k1-0"), "mixed popover opens on Tasks");
    click(cx, PINS_TAB_NOTES);
    assert!(shown(cx, "pins-resolved"));
    click(cx, "pins-resolved");
    assert!(shown(cx, "pin-rn1"));
}

#[gpui::test]
fn long_floating_plan_folds_leading_completed_and_auto_collapses_on_finish(
    cx: &mut TestAppContext,
) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    let long = tasks(&[
        "completed",
        "completed",
        "completed",
        "completed",
        "cancelled",
        "in_progress",
        "pending",
        "pending",
        "pending",
        "pending",
        "pending",
    ]);
    pins.update(cx, |pins, cx| pins.set_tasks(Some(&long), cx));
    click(cx, PINS_TOGGLE);
    assert!(shown(cx, FOLD_COMPLETED));
    assert!(
        !shown(cx, "tasks-k1-0"),
        "long list defaults leading completed rows folded"
    );
    assert!(shown(cx, "tasks-k1-4") && shown(cx, "tasks-k1-5"));

    click(cx, FOLD_COMPLETED);
    assert!(
        shown(cx, "tasks-k1-0"),
        "clicking the fold reveals completed rows"
    );
    click(cx, FOLD_COMPLETED);
    assert!(
        !shown(cx, "tasks-k1-0"),
        "clicking again folds leading completed rows"
    );

    let finished = tasks(&[
        "completed",
        "completed",
        "completed",
        "completed",
        "cancelled",
        "completed",
        "completed",
        "completed",
        "completed",
        "completed",
        "completed",
    ]);
    pins.update(cx, |pins, cx| pins.set_tasks(Some(&finished), cx));
    assert!(
        !shown(cx, PINS_LIST),
        "finishing all tasks without open notes auto-collapses the floating popover"
    );

    click(cx, PINS_TOGGLE);
    assert!(
        shown(cx, PINS_LIST),
        "manual reopen still works after auto-collapse"
    );
    assert!(
        !shown(cx, FOLD_COMPLETED),
        "a completed plan shows every row without a fold button"
    );
    assert!(shown(cx, "tasks-k1-0"));
}

#[gpui::test]
fn escape_dismisses_the_floating_popover(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    pins.update(cx, |pins, cx| pins.apply(mixed(), cx));
    click(cx, PINS_TOGGLE);
    assert!(shown(cx, PINS_LIST));

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        !shown(cx, PINS_LIST),
        "Escape dismisses the floating popover"
    );
}

#[gpui::test]
fn floating_popover_caps_width_height_and_respects_reduced_motion(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    let many: Vec<&str> = std::iter::repeat_n("pending", 25)
        .chain(std::iter::once("in_progress"))
        .collect();
    pins.update(cx, |pins, cx| pins.set_tasks(Some(&tasks(&many)), cx));

    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    click(cx, PINS_TOGGLE);
    let tall = minicode_ui::settled::bounds(cx, PINS_LIST);
    assert!(
        f32::from(tall.size.width) <= LIST_MAX_WIDTH + 1.,
        "wide popover caps at {LIST_MAX_WIDTH}: {tall:?}"
    );
    assert!(
        f32::from(tall.size.height) <= LIST_MAX_HEIGHT + 1.,
        "tall popover caps at {LIST_MAX_HEIGHT}: {tall:?}"
    );
    assert!(shown(cx, PINS_SCROLL));
    assert!(
        !cx.update(|_, cx| minicode_ui::motion::running(cx)),
        "reduced motion keeps busy floating pill orbit and task marks still"
    );

    cx.simulate_resize(gpui::size(gpui::px(360.), gpui::px(420.)));
    cx.run_until_parked();
    let narrow = minicode_ui::settled::bounds(cx, PINS_LIST);
    assert!(
        f32::from(narrow.size.width) <= 344. + 1.,
        "narrow viewport clamps popover width inside margins: {narrow:?}"
    );
    assert!(
        f32::from(narrow.bottom()) <= 420.,
        "short viewport keeps popover inside window height: {narrow:?}"
    );
}

#[gpui::test]
fn dock_and_pill_exclude_questions_and_decisions_from_counts_and_rows(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    pins.update(cx, |pins, cx| {
        pins.apply(
            vec![
                note(
                    "q1",
                    "question",
                    "open",
                    json!({ "choices": ["Keep it", "Drop it"] }),
                ),
                note("d1", "decision", "open", json!({})),
                note(
                    "q2",
                    "question",
                    "answered",
                    json!({ "response": "Keep it" }),
                ),
            ],
            cx,
        );
    });
    assert_eq!(pins.read_with(cx, |pins, _| pins.counts().open), 0);
    assert_eq!(pins.read_with(cx, |pins, _| pins.counts().resolved), 0);
    assert!(
        !shown(cx, PINS_TOGGLE),
        "questions and decisions alone must never show the floating pill"
    );
    place(TASKS_DOCKED, cx);
    assert!(
        !shown(cx, "session-pins"),
        "questions and decisions alone must never render in the dock"
    );
}

#[gpui::test]
fn bubble_07_counts_over_total_working_separator_and_popover_denominator(cx: &mut TestAppContext) {
    let (pins, cx) = mount(cx, TASKS_FLOATING, Recorder::default());
    cx.simulate_a11y_activation();
    let mixed_with_unknown = tasks(&[
        "completed",
        "completed",
        "completed",
        "completed",
        "completed",
        "completed",
        "completed",
        "in_progress",
        "cancelled",
        "pending",
        "pending",
        "pending",
        "unknown",
        "unknown",
    ]);
    pins.update(cx, |pins, cx| {
        pins.apply(mixed(), cx);
        pins.set_tasks(Some(&mixed_with_unknown), cx);
    });
    cx.run_until_parked();

    let working = cx
        .debug_bounds("pins-count-in-progress")
        .expect("working count must show even when 1");
    let done = cx.debug_bounds("pins-count-done").expect("done count");
    let cancelled = cx
        .debug_bounds("pins-count-cancelled")
        .expect("cancelled count");
    let total = cx
        .debug_bounds("pins-count-total")
        .expect("slash and total must render on task bubble");
    let sep = cx
        .debug_bounds("pins-count-separator")
        .expect("vertical separator must divide task total from sticky notes");
    let notes = cx
        .debug_bounds("pins-count-sticky-notes")
        .expect("sticky notes count");
    assert!(!shown(cx, "pins-count-pending"));
    assert!(
        working.right() <= done.left()
            && done.right() <= cancelled.left()
            && cancelled.right() <= total.left()
            && total.right() <= sep.left()
            && sep.right() <= notes.left(),
        "bubble order must be working, done, cancelled, / total, separator, notes: {working:?} {done:?} {cancelled:?} {total:?} {sep:?} {notes:?}"
    );

    click(cx, PINS_TOGGLE);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls();
    assert!(
        controls.iter().any(|control| control.name == "Tasks 7/12"),
        "popover Tasks tab denominator must include pending and cancelled while excluding unknown (7/12): {controls:?}"
    );
    click(cx, PINS_TOGGLE);

    let mut large_statuses = Vec::with_capacity(34);
    large_statuses.extend(std::iter::repeat_n("completed", 19));
    large_statuses.extend(std::iter::repeat_n("in_progress", 2));
    large_statuses.extend(std::iter::repeat_n("cancelled", 2));
    large_statuses.extend(std::iter::repeat_n("pending", 11));
    pins.update(cx, |pins, cx| {
        pins.apply(
            vec![
                note("n1", "note", "open", json!({})),
                note("n2", "note", "open", json!({})),
            ],
            cx,
        );
        pins.set_tasks(Some(&tasks(&large_statuses)), cx);
    });
    cx.run_until_parked();
    let pill_box = cx.debug_bounds(PINS_TOGGLE).expect("large plan pill");
    assert!(
        pill_box.size.height <= gpui::px(32.),
        "large plan pill must stay on one row without vertical overflow: {pill_box:?}"
    );
    for sel in [
        "pins-count-in-progress",
        "pins-count-done",
        "pins-count-cancelled",
        "pins-count-total",
        "pins-count-separator",
        "pins-count-sticky-notes",
    ] {
        let part = cx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("{sel} drawn"));
        assert!(
            (part.center().y - pill_box.center().y).abs() <= gpui::px(2.),
            "{sel} must stay aligned on one row: {part:?} inside {pill_box:?}"
        );
    }
    click(cx, PINS_TOGGLE);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls();
    assert!(
        controls.iter().any(|control| control.name == "Tasks 19/34"),
        "large plan popover Tasks tab must show 19/34: {controls:?}"
    );
    click(cx, PINS_TOGGLE);

    pins.update(cx, |pins, cx| {
        pins.apply(Vec::new(), cx);
        pins.set_tasks(
            Some(&tasks(&[
                "pending", "pending", "pending", "pending", "pending",
            ])),
            cx,
        );
    });
    assert!(shown(cx, "pins-count-pending"));
    assert!(shown(cx, "pins-count-orb-pending"));
    assert!(shown(cx, "pins-count-total"));
    assert!(!shown(cx, "pins-count-in-progress"));
    assert!(!shown(cx, "pins-count-done"));
    assert!(!shown(cx, "pins-count-cancelled"));
    assert!(!shown(cx, "pins-count-separator"));
    assert!(!shown(cx, "pins-count-sticky-notes"));

    pins.update(cx, |pins, cx| {
        pins.set_tasks(
            Some(&tasks(&[
                "in_progress",
                "pending",
                "pending",
                "pending",
                "pending",
            ])),
            cx,
        );
    });
    assert!(shown(cx, "pins-count-in-progress"));
    assert!(shown(cx, "pins-count-pending"));
    assert!(shown(cx, "pins-count-total"));
    assert!(!shown(cx, "pins-count-orb-pending"));
    assert!(!shown(cx, "pins-count-separator"));

    pins.update(cx, |pins, cx| {
        pins.set_tasks(Some(&tasks(&["completed", "completed", "completed"])), cx);
    });
    assert!(shown(cx, "pins-count-done"));
    assert!(shown(cx, "pins-count-total"));
    assert!(!shown(cx, "pins-count-in-progress"));
    assert!(!shown(cx, "pins-count-pending"));
    assert!(!shown(cx, "pins-count-cancelled"));
    assert!(!shown(cx, "pins-count-separator"));

    pins.update(cx, |pins, cx| {
        pins.set_tasks(None, cx);
        pins.apply(vec![note("n1", "note", "open", json!({}))], cx);
    });
    assert!(shown(cx, "pins-count-sticky-notes"));
    assert!(!shown(cx, "pins-count-total"));
    assert!(!shown(cx, "pins-count-separator"));

    pins.update(cx, |pins, cx| {
        pins.fail("Feed lost".into(), cx);
    });
    assert!(shown(cx, "pins-count-notes-error"));
    assert!(!shown(cx, "pins-count-total"));
    assert!(!shown(cx, "pins-count-separator"));

    pins.update(cx, |pins, cx| {
        pins.set_tasks(Some(&tasks(&["in_progress", "completed"])), cx);
    });
    assert!(shown(cx, "pins-count-total"));
    assert!(shown(cx, "pins-count-separator"));
    assert!(shown(cx, "pins-count-notes-error"));
}
