use std::cell::RefCell;

use gpui::{App, Task};
use minicode_ui::draft_files::DraftFile;
use minicode_ui::settled::click;

use super::*;
use crate::pins::{CallError, PinAction, PinCall, PinsLink, SessionNote};
use crate::question_form::{QUESTION_ATTACH, QUESTION_LIMIT};
use crate::session_view::sticky_questions::{
    SESSION_QUESTIONS, STICKY_QUESTIONS_ERROR, STICKY_QUESTIONS_RETRY,
};

#[derive(Clone, Default)]
struct PinRecorder {
    calls: Rc<RefCell<Vec<PinCall>>>,
    answer: Rc<RefCell<Option<CallError>>>,
    files: Rc<RefCell<Vec<String>>>,
}

impl PinsLink for PinRecorder {
    fn call(&self, call: PinCall, files: Vec<DraftFile>, _: &App) -> Task<Result<(), CallError>> {
        *self.files.borrow_mut() = files.into_iter().map(|file| file.name).collect();
        self.calls.borrow_mut().push(call);
        Task::ready(self.answer.borrow_mut().take().map_or(Ok(()), Err))
    }
}

fn feed_snapshot(
    with_native_question: bool,
    with_tasks: bool,
) -> Result<Step<SessionTopic>, CommandError> {
    let mut blocks = Vec::new();
    for index in 0..8 {
        blocks.push(json!({
            "id": format!("u{index}"),
            "role": "user",
            "text": format!("Prompt {index}: verify feed layout and scrolling with sticky questions")
        }));
        blocks.push(json!({
            "id": format!("a{index}"),
            "role": "assistant",
            "text": format!("Reply {index}: checked scroll position, composer dock, and live question state.")
        }));
    }
    if with_tasks {
        blocks.push(json!({
            "role": "tasks",
            "id": "k1",
            "text": "Tasks",
            "items": [
                { "text": "Audit sticky notes", "status": "completed" },
                { "text": "Move questions into sticky feed", "status": "in_progress" },
                { "text": "Verify short viewport", "status": "pending" }
            ]
        }));
    }
    let pending_question = with_native_question.then(|| {
        json!({
            "requestId": "native-q1",
            "title": "Deployment target",
            "questions": [{
                "id": "target",
                "header": "Deployment target",
                "prompt": "Which environment should receive the canary build first?",
                "multiSelect": false,
                "allowCustom": true,
                "options": [
                    { "id": "staging", "label": "Staging" },
                    { "id": "canary", "label": "Canary EU" }
                ]
            }]
        })
    });
    let mut value = json!({
        "projectId": "p",
        "app": "minicode",
        "revision": 1,
        "status": if with_native_question { "needs_input" } else { "running" },
        "createdAt": 0,
        "updatedAt": 0,
        "session": {
            "id": "s-1",
            "harness": "claude",
            "model": "",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Sticky feed questions",
            "cwd": "/work/atlas",
            "busy": true,
            "blocks": blocks
        }
    });
    if let Some(question) = pending_question {
        value["session"]["pendingQuestion"] = question;
        value["runId"] = json!("run-1");
    }
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": value }))
            .expect("synthetic session snapshot"),
        cursor: "c1".into(),
    })
}

fn note(id: &str, kind: &str, state: &str, extra: serde_json::Value) -> SessionNote {
    let mut value = json!({
        "id": id,
        "sessionId": "s-1",
        "kind": kind,
        "text": format!("Prompt for {id}"),
        "state": state,
        "createdAt": 1
    });
    if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    serde_json::from_value(value).expect("synthetic note")
}

fn place(placement: &str, cx: &mut gpui::VisualTestContext) {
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
fn async_question_actions_limits_errors_and_resolved_history_in_feed(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(900.)));
    place(crate::settings::appearance::TASKS_FLOATING, opened.cx);

    let recorder = PinRecorder::default();
    let calls = recorder.calls.clone();
    let next_error = recorder.answer.clone();

    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(recorder.clone()));
            pins.apply(
                vec![
                    note(
                        "q-choice",
                        "question",
                        "open",
                        json!({
                            "text": "Keep CSV export in v2?",
                            "choices": ["Keep it", "Drop it"]
                        }),
                    ),
                    note(
                        "d-split",
                        "question",
                        "open",
                        json!({ "text": "Split migration into two commits", "choices": ["Split", "Keep together"] }),
                    ),
                    note(
                        "q-done",
                        "question",
                        "answered",
                        json!({
                            "text": "Use port 9410 for telemetry?",
                            "response": "Yes, keep 9410"
                        }),
                    ),
                ],
                cx,
            );
        });
    });
    settle(opened.cx);

    assert!(
        opened.cx.debug_bounds("pins-pill").is_none(),
        "only async questions must keep the floating pill hidden"
    );
    assert!(
        opened.cx.debug_bounds(QUESTION_ATTACH).is_none(),
        "files wait for Other to open"
    );
    assert!(
        opened
            .cx
            .debug_bounds("qa-toggle-qa:sticky:q-done")
            .is_some(),
        "answered question renders compact in the feed"
    );
    assert!(
        opened.cx.debug_bounds("qa-body-qa:sticky:q-done").is_none(),
        "answered question starts collapsed"
    );
    click(opened.cx, "qa-toggle-qa:sticky:q-done");
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("qa-body-qa:sticky:q-done").is_some(),
        "expanding answered question reveals full question and answer read-only"
    );
    click(opened.cx, "qa-toggle-qa:sticky:q-done");
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("qa-body-qa:sticky:q-done").is_none());

    assert!(opened.cx.debug_bounds("question-quick-choices").is_some());
    assert!(
        opened
            .cx
            .debug_bounds("question-continue-sticky-note:q-choice")
            .is_none()
    );
    click(opened.cx, "question-option-sticky-note:q-choice-choice-1");
    assert_eq!(calls.borrow().len(), 1);
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-choice".into(),
            action: PinAction::Answer,
            text: None,
            choices: vec!["Drop it".into()],
        })
    );

    click(opened.cx, "question-option-sticky-note:q-choice-__custom__");
    settle(opened.cx);
    let q_form = opened
        .view
        .read_with(opened.cx, |view, _| view.question_forms()[0].clone());
    assert!(q_form.read_with(opened.cx, |form, _| form.takes_file_drop()));
    assert!(opened.cx.debug_bounds(QUESTION_ATTACH).is_some());
    let field = q_form.read_with(opened.cx, |form, _| form.other_answer().clone());
    field.update(opened.cx, |field, cx| field.set_text("a".repeat(1_000), cx));
    opened.cx.simulate_input("a");
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds(QUESTION_LIMIT).is_some(),
        "exceeding the 1,000-char sticky limit shows the limit alert"
    );
    let before = calls.borrow().len();
    click(opened.cx, "question-continue-sticky-note:q-choice");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().len(),
        before,
        "over-limit answer cannot submit"
    );

    *next_error.borrow_mut() = Some(CallError::Failed("Network timeout".into()));
    field.update(opened.cx, |field, cx| field.set_text("", cx));
    opened
        .cx
        .update(|window, cx| window.focus(&field.focus_handle(cx), cx));
    opened.cx.simulate_input("Keep CSV for enterprise");
    settle(opened.cx);
    click(opened.cx, "question-continue-sticky-note:q-choice");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-choice".into(),
            action: PinAction::Answer,
            text: Some("Keep CSV for enterprise".into()),
            choices: Vec::new(),
        })
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-error-sticky-note:q-choice")
            .is_some(),
        "a failed PinCall renders its error inline on the question card"
    );

    *next_error.borrow_mut() = Some(CallError::Resolved);
    click(opened.cx, "question-skip-sticky-note:q-choice");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Dismiss {
            note_id: "q-choice".into()
        })
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-error-sticky-note:q-choice")
            .is_none(),
        "already-resolved errors settle quietly"
    );

    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    click(opened.cx, "question-option-sticky-note:d-split-choice-0");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "d-split".into(),
            action: PinAction::Answer,
            text: None,
            choices: vec!["Split".into()],
        })
    );

    click(opened.cx, "question-option-sticky-note:d-split-__custom__");
    settle(opened.cx);
    let before = calls.borrow().len();
    click(opened.cx, "question-continue-sticky-note:d-split");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().len(),
        before,
        "Other without text sends nothing"
    );
    let d_form = opened
        .view
        .read_with(opened.cx, |view, _| view.question_forms()[1].clone());
    let d_field = d_form.read_with(opened.cx, |form, _| form.other_answer().clone());
    opened
        .cx
        .update(|window, cx| window.focus(&d_field.focus_handle(cx), cx));
    opened.cx.simulate_input("Keep it in one atomic migration");
    settle(opened.cx);
    click(opened.cx, "question-continue-sticky-note:d-split");
    settle(opened.cx);
    assert_eq!(
        calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "d-split".into(),
            action: PinAction::Answer,
            text: Some("Keep it in one atomic migration".into()),
            choices: Vec::new(),
        })
    );

    opened.view.update(opened.cx, |view, cx| {
        view.pins
            .update(cx, |pins, cx| pins.fail("Disconnected".into(), cx));
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds(STICKY_QUESTIONS_ERROR).is_some()
            && opened.cx.debug_bounds(STICKY_QUESTIONS_RETRY).is_some(),
        "a failed sticky subscription replaces stale async question actions with Retry"
    );
    assert!(
        opened
            .cx
            .debug_bounds("question-card-sticky-note:d-split")
            .is_none(),
        "stale async question actions hide while subscription is failed"
    );

    opened.view.update(opened.cx, |view, cx| {
        view.pins.update(cx, |pins, cx| {
            pins.apply(
                vec![note(
                    "d-split",
                    "question",
                    "open",
                    json!({ "text": "Split migration into two commits", "choices": ["Split", "Keep together"] }),
                )],
                cx,
            );
        });
    });
    settle(opened.cx);
    assert!(opened.cx.debug_bounds(STICKY_QUESTIONS_ERROR).is_none());
    assert!(
        opened
            .cx
            .debug_bounds("question-card-sticky-note:d-split")
            .is_some(),
        "fresh snapshot restores the open question card"
    );
    assert_eq!(
        d_field.read_with(opened.cx, |field, _| field.text().to_owned()),
        "Keep it in one atomic migration",
        "draft survives transient sticky feed disconnect and reconnect"
    );
}

#[gpui::test]
fn mixed_sync_and_async_questions_collapse_independently_and_keep_composer_visible_in_short_window(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(900.)));
    place(crate::settings::appearance::TASKS_FLOATING, opened.cx);

    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(true, true), cx);
        view.pins.update(cx, |pins, cx| {
            pins.apply(
                vec![
                    note(
                        "q1",
                        "question",
                        "open",
                        json!({
                            "text": "Soak on Chips for 15 minutes first?",
                            "choices": ["Soak first", "Ship both"]
                        }),
                    ),
                    note(
                        "d1",
                        "question",
                        "open",
                        json!({ "choices": ["Drop","Keep"], "text": "Drop queued calls on disconnect" }),
                    ),
                ],
                cx,
            );
        });
    });
    settle(opened.cx);

    assert_eq!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.question_forms().len()),
        3,
        "1 native blocking + 2 async sticky cards share the sticky feed area"
    );

    let native_expanded = opened
        .cx
        .debug_bounds("question-card-native-q1")
        .expect("native blocking card shows first");
    assert!(
        opened
            .cx
            .debug_bounds("question-card-sticky-note:q1")
            .is_none(),
        "waiting requests stay behind the shown one"
    );
    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    let q1_expanded = opened
        .cx
        .debug_bounds("question-card-sticky-note:q1")
        .expect("async q1 card expanded");

    click(opened.cx, "question-collapse-sticky-note:q1");
    settle(opened.cx);

    let q1_compact = opened
        .cx
        .debug_bounds("question-card-sticky-note:q1")
        .expect("async q1 compact row");
    assert!(
        q1_compact.size.height < q1_expanded.size.height * 0.5 && q1_compact.size.height <= px(40.),
        "collapsed async question shrinks to 1 compact row: {q1_compact:?} vs {q1_expanded:?}"
    );
    click(opened.cx, crate::question_form::QUESTION_QUEUE_PREVIOUS);
    let native_after = opened
        .cx
        .debug_bounds("question-card-native-q1")
        .expect("native question stays expanded independently");
    assert_eq!(native_after.size.height, native_expanded.size.height);
    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    assert!(
        opened
            .cx
            .debug_bounds("question-option-sticky-note:d1-choice-0")
            .is_some(),
        "sibling question stays expanded independently"
    );
    assert!(
        opened
            .cx
            .debug_bounds(crate::question_form::QUESTION_QUEUE_NEXT)
            .is_none(),
        "the next arrow hides on the last request"
    );

    click(opened.cx, crate::question_form::QUESTION_QUEUE_PREVIOUS);
    click(opened.cx, "question-collapse-sticky-note:q1");
    settle(opened.cx);

    opened.cx.simulate_resize(gpui::size(px(520.), px(440.)));
    opened.cx.update(|window, cx| window.bounds_changed(cx));
    settle(opened.cx);

    let dock = opened
        .cx
        .debug_bounds("session-dock")
        .expect("session dock in short window");
    let feed = opened
        .cx
        .debug_bounds("session-feed")
        .expect("session feed in short window");
    let questions = opened
        .cx
        .debug_bounds(SESSION_QUESTIONS)
        .expect("sticky questions stack in short window");
    assert!(
        dock.bottom() <= px(441.),
        "composer dock must stay inside short 440px viewport: {dock:?}"
    );
    assert!(
        feed.size.height >= px(64.),
        "feed must retain visible scroll room above sticky questions: {feed:?}"
    );
    assert!(
        questions.bottom() < dock.bottom() - px(40.),
        "composer must stay visible below sticky questions stack: questions={questions:?} dock={dock:?}"
    );

    opened.view.update(opened.cx, |view, _| {
        view.transcript.feed().state().scroll_to_reveal_item(0);
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds(SESSION_QUESTIONS).is_some(),
        "sticky questions stay visible while scrolling up in the feed"
    );
}

#[gpui::test]
fn waiting_requests_show_one_card_with_a_counter_and_the_next_takes_over_when_one_resolves(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_a11y_activation();
    let open = |ids: &[&str]| -> Vec<SessionNote> {
        ids.iter()
            .map(|id| note(id, "question", "open", json!({ "choices": ["Yes", "No"] })))
            .collect()
    };
    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.pins
            .update(cx, |pins, cx| pins.apply(open(&["qa", "qb", "qc"]), cx));
    });
    settle(opened.cx);
    let shown = |opened: &mut Opened| -> Vec<&'static str> {
        ["qa", "qb", "qc"]
            .into_iter()
            .filter(|id| {
                opened
                    .cx
                    .debug_bounds(format!("question-card-sticky-note:{id}").leak())
                    .is_some()
            })
            .collect()
    };
    let place = |opened: &mut Opened| -> Option<String> {
        opened.cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("accessibility tree")
                .controls()
                .into_iter()
                .map(|control| control.name)
                .find(|name| name.starts_with("Request "))
        })
    };
    assert_eq!(shown(&mut opened), ["qa"]);
    assert_eq!(place(&mut opened).as_deref(), Some("Request 1 of 3"));
    assert!(
        opened
            .cx
            .debug_bounds(crate::question_form::QUESTION_QUEUE_PREVIOUS)
            .is_none(),
        "the previous arrow hides on the first request"
    );
    click(opened.cx, crate::question_form::QUESTION_QUEUE_NEXT);
    assert_eq!(shown(&mut opened), ["qb"]);
    assert_eq!(place(&mut opened).as_deref(), Some("Request 2 of 3"));

    opened.view.update(opened.cx, |view, cx| {
        view.pins
            .update(cx, |pins, cx| pins.apply(open(&["qa", "qc"]), cx));
    });
    settle(opened.cx);
    assert_eq!(
        shown(&mut opened),
        ["qc"],
        "the request after a resolved one takes its place"
    );
    assert_eq!(place(&mut opened).as_deref(), Some("Request 2 of 2"));

    opened.view.update(opened.cx, |view, cx| {
        view.pins
            .update(cx, |pins, cx| pins.apply(open(&["qa"]), cx));
    });
    settle(opened.cx);
    assert_eq!(shown(&mut opened), ["qa"]);
    assert_eq!(place(&mut opened), None, "a lone request shows no counter");
}

#[path = "agent_asks.rs"]
mod agent_asks;
#[path = "feed_questions_edge.rs"]
mod edge;

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Metal capture of feed questions (mixed sync+async, compact+expanded, short window); set FEED_QUESTIONS_CAPTURE_OUT"]
fn capture_feed_questions_and_compact_cards() {
    use minicode_launch::headless::Capture;
    use minicode_ui::{OrbFamily, OrbPalette, OrbPaletteMode, OrbStatusColors};

    let out = std::env::var_os("FEED_QUESTIONS_CAPTURE_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("minicode-feed-questions-captures"));
    std::fs::create_dir_all(&out).expect("capture folder");

    struct CaptureHost {
        size: Option<(f32, f32)>,
        view: Entity<SessionView>,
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
                .child(div().flex().flex_1().min_w_0().child(self.view.clone()));
            minicode_ui::orb::layer_root(div().size_full().bg(theme.bg).child(inner))
        }
    }

    let sample_notes = || -> Vec<SessionNote> {
        vec![
            note(
                "q-rollout",
                "question",
                "open",
                json!({
                    "text": "Soak SparkDash on Chips for 15 minutes first, or roll out to Chips and Daisy together?",
                    "choices": ["Soak on Chips first", "Deploy both together"]
                }),
            ),
            note(
                "d-queue",
                "question",
                "open",
                json!({
                    "choices": ["Drop","Keep"], "text": "Drop queued calls immediately when a client disconnects before hitting the admission gate."
                }),
            ),
            note(
                "q-port",
                "question",
                "answered",
                json!({
                    "text": "Keep dynamic-seat telemetry on port 9410?",
                    "response": "Yes, keep 9410"
                }),
            ),
        ]
    };

    let render_case = |name: &str,
                       lightness: u8,
                       box_size: Option<(f32, f32)>,
                       collapse_indices: &[usize],
                       open_tasks: bool,
                       expand_resolved: bool,
                       with_native: bool| {
        let runtime = minicode_connection::runtime().expect("capture runtime");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        let appearance_cfg = minicode_theme::Appearance {
            lightness,
            ..minicode_theme::DEFAULT_APPEARANCE
        };
        let theme = minicode_theme::derive_theme(&appearance_cfg);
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
        let view_slot: Rc<RefCell<Option<Entity<SessionView>>>> = Rc::new(RefCell::new(None));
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
            CaptureHost {
                size: box_size,
                view,
            }
        });
        let view = view_slot.borrow_mut().take().expect("capture session view");
        capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                view.step(feed_snapshot(with_native, true), cx);
                view.pins
                    .update(cx, |pins, cx| pins.apply(sample_notes(), cx));
            });
        });
        capture.settle("initial feed");
        capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                let forms = view.question_forms();
                for &idx in collapse_indices {
                    if let Some(form) = forms.get(idx) {
                        form.update(cx, |form, cx| form.set_collapsed(true, cx));
                    }
                }
                if expand_resolved {
                    view.transcript.toggle_row("qa:sticky:q-port", true);
                    cx.notify();
                }
                if open_tasks {
                    view.pins.update(cx, |pins, cx| {
                        pins.set_pill_open(true, cx);
                    });
                }
            });
        });
        capture.settle(name);
        capture.save_png(&out.join(name));
    };

    render_case(
        "feed-normal-mixed-expanded.png",
        minicode_theme::DEFAULT_APPEARANCE.lightness,
        None,
        &[],
        true,
        false,
        true,
    );
    render_case(
        "feed-normal-mixed-compact.png",
        minicode_theme::DEFAULT_APPEARANCE.lightness,
        None,
        &[0, 1],
        false,
        true,
        true,
    );
    render_case(
        "feed-short-window-mixed.png",
        minicode_theme::DEFAULT_APPEARANCE.lightness,
        Some((520., 440.)),
        &[1],
        false,
        false,
        true,
    );
    render_case(
        "feed-lighter-compact-and-expanded.png",
        24,
        None,
        &[0],
        false,
        false,
        true,
    );
    render_case(
        "feed-async-buttons.png",
        minicode_theme::DEFAULT_APPEARANCE.lightness,
        Some((520., 440.)),
        &[],
        false,
        false,
        false,
    );
}

fn asked_async(opened: &mut Opened, notes: Vec<SessionNote>) -> PinRecorder {
    let recorder = PinRecorder::default();
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(1280.), px(900.)));
    opened.view.update(opened.cx, |view, cx| {
        view.step(feed_snapshot(false, false), cx);
        view.pins.update(cx, |pins, cx| {
            pins.replace_link(Rc::new(recorder.clone()));
            pins.apply(notes, cx);
        });
    });
    settle(opened.cx);
    recorder
}

#[gpui::test]
fn a_multi_select_async_question_keeps_every_pick_and_the_written_answer(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    let recorder = asked_async(
        &mut opened,
        vec![note(
            "q-many",
            "question",
            "open",
            json!({ "choices": ["CSV", "PDF", "JSON"], "multiSelect": true }),
        )],
    );
    for option in [
        "question-option-choice-0",
        "question-option-choice-1",
        "question-option-choice-2",
        "question-option-choice-1",
        "question-option-__custom__",
    ] {
        click(opened.cx, option);
    }
    click(opened.cx, "question-continue-sticky-note:q-many");
    assert!(
        recorder.calls.borrow().is_empty(),
        "an open written answer holds the reply until it has words or files"
    );
    let field = opened.view.read_with(opened.cx, |view, cx| {
        view.question_forms()[0].read(cx).other_answer().clone()
    });
    opened
        .cx
        .update(|window, cx| window.focus(&field.focus_handle(cx), cx));
    opened.cx.simulate_input("Drop PDF later");
    click(opened.cx, "question-continue-sticky-note:q-many");
    settle(opened.cx);
    assert_eq!(
        recorder.calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-many".into(),
            action: PinAction::Answer,
            text: Some("Drop PDF later".into()),
            choices: vec!["CSV".into(), "JSON".into()],
        })
    );
}

#[gpui::test]
fn files_pasted_into_an_async_answer_send_with_it_and_need_no_words(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    let recorder = asked_async(
        &mut opened,
        vec![
            note(
                "q-look",
                "question",
                "open",
                json!({ "choices": ["Black", "Spinner"] }),
            ),
            note(
                "d-ship",
                "question",
                "open",
                json!({"choices":["Ship","Wait"]}),
            ),
        ],
    );
    let dir = tempfile::tempdir().expect("a temporary folder");
    let shot = dir.path().join("player.png");
    std::fs::write(&shot, b"synthetic").expect("a synthetic file");
    let paste = |cx: &mut gpui::VisualTestContext| {
        cx.write_to_clipboard(gpui::ClipboardItem {
            entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                vec![shot.clone()].into(),
            ))],
        });
        cx.simulate_keystrokes("cmd-v");
        settle(cx);
    };
    click(opened.cx, "question-option-__custom__");
    paste(opened.cx);
    assert!(opened.view.read_with(opened.cx, |view, cx| {
        view.composer().read(cx).files().is_empty()
    }));
    *recorder.answer.borrow_mut() = Some(CallError::Failed("Network timeout".into()));
    for _ in 0..2 {
        click(opened.cx, "question-continue-sticky-note:q-look");
        settle(opened.cx);
        assert_eq!(
            recorder.calls.borrow().last(),
            Some(&PinCall::Respond {
                note_id: "q-look".into(),
                action: PinAction::Answer,
                text: None,
                choices: Vec::new(),
            })
        );
        assert_eq!(*recorder.files.borrow(), ["player.png"]);
    }
    assert_eq!(
        recorder.calls.borrow().len(),
        2,
        "a failed send keeps the file for the retry"
    );

    click(opened.cx, "question-option-choice-0");
    settle(opened.cx);
    assert!(
        recorder.files.borrow().is_empty(),
        "a file kept under Other stays behind when another choice is sent"
    );

    opened.view.update(opened.cx, |view, cx| {
        view.pins.update(cx, |pins, cx| {
            pins.apply(
                vec![note(
                    "d-ship",
                    "question",
                    "open",
                    json!({"choices":["Ship","Wait"]}),
                )],
                cx,
            )
        });
    });
    settle(opened.cx);
    click(opened.cx, "question-option-__custom__");
    paste(opened.cx);
    click(opened.cx, "question-continue-sticky-note:d-ship");
    settle(opened.cx);
    assert_eq!(
        recorder.calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "d-ship".into(),
            action: PinAction::Answer,
            text: None,
            choices: Vec::new(),
        })
    );
    assert_eq!(*recorder.files.borrow(), ["player.png"]);
}

#[gpui::test]
fn a_dropped_file_reaches_only_the_async_question_on_screen(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    let choices = json!({ "choices": ["Yes", "No"] });
    asked_async(
        &mut opened,
        vec![
            note("q-first", "question", "open", choices.clone()),
            note("q-second", "question", "open", choices),
        ],
    );
    click(opened.cx, "question-option-__custom__");
    let shown = |opened: &mut Opened| {
        opened.view.read_with(opened.cx, |view, cx| {
            use crate::composer::file_drop::DropHost;
            view.drop_answer(cx)
                .map(|form| form.read(cx).prompt().request_id.0.clone())
        })
    };
    assert_eq!(shown(&mut opened).as_deref(), Some("sticky-note:q-first"));
    opened
        .view
        .update(opened.cx, |view, cx| view.step_request(1, cx));
    settle(opened.cx);
    assert_eq!(
        shown(&mut opened),
        None,
        "the hidden question's open Other takes nothing"
    );
}
