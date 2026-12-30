use serde_json::json;

use super::*;
use crate::session_view::AgentListing;

#[path = "top_controls_tests.rs"]
mod top_controls;

struct NeverConnects;

impl minicode_connection::link::ConnectInfoSource for NeverConnects {
    fn connect_info(&self) -> minicode_connection::link::InfoFuture {
        Box::pin(std::future::pending())
    }
}

struct Pair {
    view: Entity<SessionView>,
    overview: Entity<SessionOverview>,
    history: Entity<TurnHistory>,
}

impl Render for Pair {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .child(div().flex().flex_1().min_w_0().child(self.view.clone()))
            .child(self.overview.clone())
            .child(self.history.clone())
    }
}

struct Opened<'a> {
    view: Entity<SessionView>,
    overview: Entity<SessionOverview>,
    machines: Entity<minicode_connection::machines::Machines>,
    events: Rc<std::cell::RefCell<Vec<SessionEvent>>>,
    cx: &'a mut gpui::VisualTestContext,
    _runtime: tokio::runtime::Runtime,
}

fn opened(cx: &mut gpui::TestAppContext) -> Opened<'_> {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = events.clone();
    let shared = machines.clone();
    let (pair, cx) = cx.add_window_view(move |_, cx| {
        let machine = Machine {
            machines: shared,
            id: minicode_connection::machines::MachineId("atlas".into()),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        let key = DraftKey {
            environment_id: "atlas".into(),
            session_id: "s-1".into(),
        };
        let clock = Rc::new(Clock::system());
        let view = cx.new(|cx| SessionView::new(key, "row-1".into(), composer, machine, clock, cx));
        cx.subscribe(&view, move |_, _, event: &SessionEvent, _| {
            heard.borrow_mut().push(event.clone())
        })
        .detach();
        let overview = cx.new(SessionOverview::new);
        overview.update(cx, |overview, cx| {
            overview.show(Some(view.clone()), None, Some(("tab", false)), cx)
        });
        let history = cx.new(TurnHistory::new);
        history.update(cx, |history, cx| history.show(&view, cx));
        Pair {
            view,
            overview,
            history,
        }
    });
    cx.run_until_parked();
    let (view, overview) = pair.read_with(cx, |pair, _| (pair.view.clone(), pair.overview.clone()));
    Opened {
        view,
        overview,
        machines,
        events,
        cx,
        _runtime: runtime,
    }
}

fn reading(opened: &mut Opened) -> Reading {
    opened
        .view
        .read_with(opened.cx, |view, _| view.reading().clone())
}

fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn snapshot(blocks: serde_json::Value) -> Result<Step<SessionTopic>, CommandError> {
    snapshot_for("claude", blocks)
}

fn snapshot_for(
    harness: &str,
    blocks: serde_json::Value,
) -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s-1", "harness": harness, "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas", "blocks": blocks
            }
        }}))
        .expect("a session snapshot"),
        cursor: "c1".into(),
    })
}

#[gpui::test]
fn a_typed_codex_refusal_opens_the_sign_in_footer_without_hint_words(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    let footer = opened.cx.update(|_, cx| {
        cx.new(|cx| crate::usage_footer::UsageFooter::new(Rc::new(|_, _, _| {}), cx))
    });
    footer.update(opened.cx, |footer, cx| {
        footer.follow_session(Some(opened.view.clone()), cx)
    });
    assert!(!footer.read_with(opened.cx, |footer, _| footer.details_open()));
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot_for("codex", json!([
                { "id": "u0", "role": "user", "text": "Hi" },
                { "id": "auth", "role": "system", "text": "provider refusal", "notice": "error", "authRequired": true }
            ])),
            cx,
        );
    });
    opened.cx.run_until_parked();
    assert!(footer.read_with(opened.cx, |footer, _| footer.details_open()));
}

#[gpui::test]
fn a_conversation_that_cannot_be_read_offers_try_again_which_subscribes_again(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let mut opened = opened(cx);
    assert!(matches!(reading(&mut opened), Reading::Failed(_)));
    opened.machines.update(opened.cx, |machines, cx| {
        machines.connect(
            minicode_connection::machines::MachineId("atlas".into()),
            std::sync::Arc::new(NeverConnects),
            cx,
        )
    });
    click(opened.cx, "session-notice-try-again");
    assert_eq!(reading(&mut opened), Reading::Loading);
    assert!(opened.cx.debug_bounds("empty-session").is_none());
}

#[gpui::test]
fn the_composer_stays_locked_until_the_conversation_first_loads(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    let composer = opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone());
    assert!(composer.read_with(opened.cx, |composer, _| composer.locked()));
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(json!([])), cx));
    assert!(!composer.read_with(opened.cx, |composer, _| composer.locked()));
}

#[gpui::test]
fn a_message_sent_while_the_machine_is_not_open_waits_through_new_frames(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    let composer = opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone());
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(json!([])), cx);
        view.connection_changed(cx);
    });
    composer.update(opened.cx, |composer, cx| {
        assert!(!composer.locked());
        composer.type_and_send("While away", false, cx);
    });
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(json!([])), cx));
    opened.cx.run_until_parked();
    assert_eq!(
        composer.read_with(opened.cx, |composer, _| composer
            .waiting_text()
            .map(str::to_owned)),
        Some("While away".into())
    );
}

#[gpui::test]
fn a_conversation_deleted_on_the_host_says_so_and_close_asks_the_workspace(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            Ok(Step::End {
                reason: EndReason::NotFound,
                resume_cursor: None,
                error: None,
            }),
            cx,
        );
    });
    assert_eq!(reading(&mut opened), Reading::Gone);
    assert!(opened.cx.debug_bounds("session-notice-try-again").is_none());
    click(opened.cx, "session-notice-close");
    assert_eq!(
        opened.events.borrow().as_slice(),
        [SessionEvent::Close("row-1".into())]
    );
}

#[gpui::test]
fn an_empty_conversation_asks_what_to_work_on_and_a_dismissed_error_leaves(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(json!([])), cx);
        view.problem("Sending failed: offline".into(), cx);
    });
    assert_eq!(reading(&mut opened), Reading::Loaded);
    click(opened.cx, "session-notice-dismiss");
    assert!(opened.cx.debug_bounds("session-notice").is_none());
    assert!(opened.cx.debug_bounds("empty-session").is_some());
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([{ "id": "u", "role": "user", "text": "Go" }])),
            cx,
        );
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    assert!(opened.cx.debug_bounds("empty-session").is_none());
}

fn long_conversation() -> Result<Step<SessionTopic>, CommandError> {
    let reply = "A line of the reply.\n\n".repeat(40);
    let blocks: Vec<serde_json::Value> = (0..3)
        .flat_map(|turn| {
            [
                json!({ "id": format!("u{turn}"), "role": "user", "text": format!("Prompt {turn}") }),
                json!({ "id": format!("a{turn}"), "role": "assistant", "text": reply }),
            ]
        })
        .collect();
    snapshot(json!(blocks))
}

#[gpui::test]
fn the_prompt_list_jumps_to_a_prompt_and_jump_to_latest_returns_to_the_end(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(long_conversation(), cx);
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    assert!(
        opened.cx.debug_bounds("prompt-next").is_none(),
        "the end reads the last prompt"
    );
    assert!(opened.cx.debug_bounds("jump-to-latest").is_none());
    click(opened.cx, "prompt-count");
    click(opened.cx, "prompt-history-row-1");
    finish_glide(&opened.view, opened.cx);
    assert!(opened.cx.debug_bounds("prompt-history-list").is_none());
    assert!(opened.cx.debug_bounds("prompt-previous").is_some());
    assert!(
        opened.cx.debug_bounds("prompt-next").is_some(),
        "the middle prompt is read"
    );
    let top = opened.view.read_with(opened.cx, |view, _| {
        view.transcript().feed().state().logical_scroll_top()
    });
    assert!(
        (1..=2).contains(&top.item_ix),
        "the jump leaves the prompt under the controls: {top:?}"
    );
    click(opened.cx, "jump-to-latest");
    finish_glide(&opened.view, opened.cx);
    let following = opened
        .view
        .read_with(opened.cx, |view, _| view.transcript().feed().is_following());
    assert!(following);
    assert!(opened.cx.debug_bounds("jump-to-latest").is_none());
}

#[gpui::test]
fn find_opens_from_its_command_counts_matches_moves_to_one_and_escape_closes(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(long_conversation(), cx);
    });
    opened.cx.update(|window, cx| {
        let composer = opened.view.read(cx).composer().clone();
        window.focus(&composer.focus_handle(cx), cx);
    });
    opened.cx.run_until_parked();
    opened.cx.dispatch_action(Invoke {
        command: "Editor: Find".into(),
    });
    opened.cx.run_until_parked();
    assert!(opened.cx.debug_bounds("transcript-find").is_some());
    opened.cx.simulate_input("prompt");
    opened.cx.run_until_parked();
    let found = opened.view.read_with(opened.cx, |view, _| {
        (view.find().matches.clone(), view.find().shown.clone())
    });
    assert_eq!(found.0, ["u0", "u1", "u2"]);
    assert_eq!(found.1.as_deref(), Some("u0"));
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let top = opened.view.read_with(opened.cx, |view, _| {
        view.transcript()
            .feed()
            .state()
            .logical_scroll_top()
            .item_ix
    });
    assert_eq!(top, 0, "the first match is brought into view");
    opened.cx.simulate_keystrokes("enter");
    let shown = opened
        .view
        .read_with(opened.cx, |view, _| view.find().shown.clone());
    assert_eq!(shown.as_deref(), Some("u1"));
    opened.cx.simulate_keystrokes("escape");
    assert!(opened.cx.debug_bounds("transcript-find").is_none());
}

#[gpui::test]
fn a_link_in_a_message_is_previewed_once_and_drawn_in_place(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                { "id": "u", "role": "user", "text": "Read https://example.com/docs please" },
                { "id": "a", "role": "assistant", "text": "Done" }
            ])),
            cx,
        );
    });
    opened.cx.run_until_parked();
    let again = opened
        .view
        .update(opened.cx, |view, _| view.transcript.unloaded_links());
    assert!(again.is_empty(), "the link was asked for once: {again:?}");
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let turn = opened.view.read_with(opened.cx, |view, _| {
        view.transcript()
            .turns()
            .iter()
            .find_map(|turn| match turn {
                minicode_app_client::rules::session_turns::Turn::User(user) => {
                    Some(user.id.clone())
                }
                _ => None,
            })
            .expect("a user turn")
    });
    let selector: &'static str = format!("{turn}-text-link").leak();
    assert!(opened.cx.debug_bounds(selector).is_some());
}

fn settle(cx: &mut gpui::VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn prompt_top(opened: &mut Opened) -> (gpui::Pixels, gpui::Pixels) {
    let viewport = opened.view.read_with(opened.cx, |view, _| {
        view.transcript().feed().state().viewport_bounds()
    });
    let bubble = opened
        .cx
        .debug_bounds("bubble-user:u1")
        .expect("the new prompt is drawn");
    (bubble.top() - viewport.top(), viewport.size.height)
}

fn send_next_prompt(opened: &mut Opened) {
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                { "id": "u0", "role": "user", "text": "First" },
                { "id": "a0", "role": "assistant", "text": "A line of the reply.\n\n".repeat(40) }
            ])),
            cx,
        );
    });
    settle(opened.cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                { "id": "u0", "role": "user", "text": "First" },
                { "id": "a0", "role": "assistant", "text": "A line of the reply.\n\n".repeat(40) },
                { "id": "u1", "role": "user", "text": "Next" },
                { "id": "a1", "role": "assistant", "text": "Done." }
            ])),
            cx,
        );
    });
    settle(opened.cx);
}

#[gpui::test]
fn a_new_prompt_is_anchored_at_the_top_with_room_below_its_reply(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    send_next_prompt(&mut opened);
    let (rising, height) = prompt_top(&mut opened);
    let measured = opened.view.read_with(opened.cx, |view, _| {
        view.anchor.rise().and_then(|rise| rise.from)
    });
    assert!(
        measured.is_some_and(|from| from > px(0.) && from < height),
        "the rise starts from the row's measured top: {measured:?}"
    );
    assert!(
        rising > height / 4.,
        "a sent prompt starts its rise in the upper screen: {rising:?} of {height:?}"
    );
    opened.cx.executor().advance_clock(
        crate::transcript_prefs::PROMPT_RISE + crate::transcript_prefs::PROMPT_REVEAL,
    );
    settle(opened.cx);
    let (top, height) = prompt_top(&mut opened);
    assert!(
        top < height / 4.,
        "the prompt lands at the top: {top:?} of {height:?}"
    );
}

#[gpui::test]
fn with_prompt_anchoring_off_a_new_prompt_stays_by_the_composer(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Preferences {
            transcript_anchor: false,
            ..Preferences::default()
        })
    });
    let mut opened = opened(cx);
    send_next_prompt(&mut opened);
    let (top, height) = prompt_top(&mut opened);
    assert!(
        top > height / 2.,
        "the prompt sits by the composer: {top:?} of {height:?}"
    );
}

#[gpui::test]
fn the_full_layout_spreads_the_prompt_bubble_across_the_row_once_chosen(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([{ "id": "u0", "role": "user", "text": "Hi" }])),
            cx,
        );
    });
    settle(opened.cx);
    let widths = |cx: &mut gpui::VisualTestContext| {
        let bubble = cx
            .debug_bounds("bubble-user:u0")
            .expect("the bubble is drawn");
        let row = cx
            .debug_bounds("user-turn-user:u0")
            .expect("the row is drawn");
        (bubble.size.width, row.size.width)
    };
    let (bubble, row) = widths(opened.cx);
    assert!(
        bubble < row / 4.,
        "chat fits the bubble to its text: {bubble:?} in {row:?}"
    );
    opened.cx.update(|_, cx| {
        cx.set_global(Preferences {
            transcript_layout: "full".into(),
            ..Preferences::default()
        })
    });
    settle(opened.cx);
    let (bubble, row) = widths(opened.cx);
    assert_eq!(
        bubble,
        row - px(12.),
        "full spans the row inside its 6px padding"
    );
}

fn with_objectives() -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0,
            "objectives": [{ "id": "o1", "text": "Ship the overview", "createdAt": 0, "updatedAt": 0 }],
            "checkpoint": { "files": [
                { "path": "/work/atlas/src/app.rs", "relative": "src/app.rs", "status": "modified",
                  "additions": 3, "deletions": 1, "exact": true, "undoable": true },
                { "path": "/work/atlas/gone.rs", "relative": "gone.rs", "status": "deleted",
                  "additions": 0, "deletions": 9, "exact": true, "undoable": true }
            ] },
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                "blocks": [{ "id": "u0", "role": "user", "text": "Hi" }]
            }
        }}))
        .expect("a session snapshot"),
        cursor: "c1".into(),
    })
}

fn open_overview(opened: &mut Opened) {
    opened.view.update(opened.cx, |view, cx| {
        view.step(with_objectives(), cx);
    });
    settle(opened.cx);
    click(opened.cx, "overview-toggle");
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::ToggleOverview)
    ));
    opened
        .overview
        .update(opened.cx, |overview, cx| overview.toggle(cx));
    settle(opened.cx);
}

#[gpui::test]
fn the_overview_opens_on_objectives_and_its_close_button_unpresses_the_toggle(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    assert!(
        opened
            .cx
            .debug_bounds("overview-count-objectives")
            .is_none()
    );
    open_overview(&mut opened);
    assert!(
        opened
            .cx
            .debug_bounds("overview-count-objectives")
            .is_some()
    );
    assert!(opened.cx.debug_bounds("session-overview").is_some());
    assert!(
        opened
            .cx
            .debug_bounds("overview-section-objectives")
            .is_some()
    );
    assert!(opened.cx.debug_bounds("overview-objective-0").is_some());
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.overview_open)
    );
    click(opened.cx, "overview-close");
    assert!(opened.cx.debug_bounds("session-overview").is_none());
    assert!(
        !opened
            .view
            .read_with(opened.cx, |view, _| view.overview_open)
    );
}

#[gpui::test]
fn deleting_an_objective_asks_the_machine_and_shows_its_refusal(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let mut opened = opened(cx);
    open_overview(&mut opened);
    let row = opened
        .cx
        .debug_bounds("overview-objective-0")
        .expect("the objective row");
    opened
        .cx
        .simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    click(opened.cx, "overview-objective-0-delete");
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("overview-error").is_some(),
        "the unknown machine's refusal is shown"
    );
}

#[gpui::test]
fn the_objective_editor_names_the_limit_a_new_objective_would_pass(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    open_overview(&mut opened);
    click(opened.cx, "overview-new-objective");
    assert!(opened.cx.debug_bounds("objective-editor-modal").is_some());
    assert!(opened.cx.debug_bounds("objective-editor-error").is_none());
    opened.overview.update(opened.cx, |overview, cx| {
        let field = overview.editor_field(cx).expect("the editor's field");
        field.update(cx, |field, cx| {
            field.set_text(
                "x".repeat(minicode_display::objectives::OBJECTIVES_CHARS),
                cx,
            )
        });
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("objective-editor-error").is_some(),
        "8000 new characters beside the existing objective pass the cap"
    );
}

#[gpui::test]
fn a_changed_file_opens_its_changes_or_the_file_and_review_all_opens_every_change(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    open_overview(&mut opened);
    assert!(opened.cx.debug_bounds("overview-count-changes").is_some());
    click(opened.cx, "overview-tab-changes");
    assert!(opened.cx.debug_bounds("overview-section-changes").is_some());
    click(opened.cx, "overview-change-src/app.rs");
    click(opened.cx, "overview-review-all");
    let row = opened
        .cx
        .debug_bounds("overview-change-src/app.rs")
        .expect("the changed file");
    opened
        .cx
        .simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    click(opened.cx, "overview-change-src/app.rs-open");
    assert!(
        opened
            .cx
            .debug_bounds("overview-change-gone.rs-open")
            .is_none(),
        "a deleted file has nothing to open"
    );
    let events = opened.events.borrow();
    let opened_changes: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::OpenSessionChanges { cwd, path } => Some((cwd.clone(), path.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened_changes,
        [
            (
                "/work/atlas".to_owned(),
                Some("/work/atlas/src/app.rs".to_owned())
            ),
            ("/work/atlas".to_owned(), None),
        ]
    );
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::OpenFile(path) if path.path == "/work/atlas/src/app.rs"
    )));
}

#[gpui::test]
fn a_chosen_tab_opens_its_label_over_the_motion_as_the_last_one_folds(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.artifacts = serde_json::from_value(json!([{
            "id": "a1", "kind": "document", "title": "Plan", "sessionId": "s-1",
            "createdAt": 0, "updatedAt": 0
        }]))
        .expect("artifact summaries");
        cx.notify();
    });
    open_overview(&mut opened);
    let width = |cx: &mut gpui::VisualTestContext, key: &str| {
        cx.debug_bounds(format!("overview-tab-label-{key}").leak())
            .unwrap_or_else(|| panic!("the {key} label is drawn"))
            .size
            .width
    };
    let objectives = width(opened.cx, "objectives");
    assert!(objectives > px(0.));
    assert_eq!(width(opened.cx, "artifacts"), px(0.));
    click(opened.cx, "overview-tab-artifacts");
    opened
        .cx
        .executor()
        .advance_clock(minicode_theme::MOTION.base / 2);
    settle(opened.cx);
    let (opening, folding) = (
        width(opened.cx, "artifacts"),
        width(opened.cx, "objectives"),
    );
    assert!(
        opening > px(0.) && folding > px(0.) && folding < objectives,
        "{opening:?} {folding:?}"
    );
    opened
        .cx
        .executor()
        .advance_clock(minicode_theme::MOTION.base);
    settle(opened.cx);
    assert!(width(opened.cx, "artifacts") > opening);
    assert_eq!(width(opened.cx, "objectives"), px(0.));
}

#[gpui::test]
fn an_artifact_row_opens_its_tab_with_its_title_and_kind(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.artifacts = serde_json::from_value(json!([{
            "id": "a1", "kind": "html", "title": "Chart", "sessionId": "s-1",
            "createdAt": 0, "updatedAt": 0
        }]))
        .expect("artifact summaries");
        cx.notify();
    });
    open_overview(&mut opened);
    assert!(opened.cx.debug_bounds("overview-count-artifacts").is_some());
    click(opened.cx, "overview-tab-artifacts");
    click(opened.cx, "overview-artifact-a1");
    let events = opened.events.borrow();
    assert!(
        events.iter().any(|event| matches!(
            event,
            SessionEvent::OpenArtifact(source)
                if source.id == "a1" && source.title == "Chart"
                    && source.kind == minicode_connection::minicode_protocol::artifacts::ArtifactKind::Html
                    && source.env.is_none()
        )),
        "{events:?}"
    );
}

fn asking() -> Result<Step<SessionTopic>, CommandError> {
    Ok(Step::Snapshot {
        data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas", "blocks": [],
                "pendingQuestion": {
                    "requestId": "q-1", "title": "Next",
                    "questions": [{ "id": "next", "prompt": "Which approach?", "multiSelect": false,
                        "allowCustom": true, "options": [{ "id": "small", "label": "Small" }] }]
                }
            }
        }}))
        .expect("a session snapshot with a pending question"),
        cursor: "c1".into(),
    })
}

#[gpui::test]
fn an_open_question_marks_the_names_the_composer_learns_later_without_redrawing_the_composer(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(asking(), cx));
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let form = opened
        .view
        .read_with(opened.cx, |view, _| view.question_forms().first().cloned())
        .expect("the pending question is asked");
    form.update(opened.cx, |form, cx| {
        form.other_answer()
            .update(cx, |field, cx| field.set_text("/review", cx))
    });
    let composer = opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone());
    let redraws = Rc::new(std::cell::Cell::new(0));
    let counted = redraws.clone();
    let _watching = opened
        .cx
        .update(|_, cx| cx.observe(&composer, move |_, _| counted.set(counted.get() + 1)));
    composer.update(opened.cx, |composer, cx| {
        composer.set_vocabulary(
            HashMap::from([(
                "review".to_owned(),
                minicode_app_client::rules::skills::SlashKind::Skill,
            )]),
            std::collections::HashSet::new(),
            cx,
        )
    });
    opened.cx.run_until_parked();
    let marked = form.read_with(opened.cx, |form, cx| {
        form.other_answer()
            .read(cx)
            .highlights()
            .iter()
            .map(|highlight| highlight.range.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(marked, vec![0..7usize], "the open form marks the skill");
    assert_eq!(
        redraws.get(),
        0,
        "a new vocabulary does not redraw the composer"
    );
}

mod agents;
mod agents_head;
mod appends;
mod approvals;
mod artifact_chips;
mod drop_light;
mod feed_edges;
mod feed_questions;
mod find_history;
mod floating;
mod glide;
mod head_orb;
mod jobs;
mod limits;
mod live;
mod media_and_changes;
mod motion;
mod pins;
mod prompts;
mod qa_history;
mod row_work;
mod scroll;
mod sending;
mod simple_feed;
mod tools;
mod windowed_open;
use glide::{finish_glide, glide_frame};

#[gpui::test]
fn the_changes_card_and_the_composer_keep_to_the_transcript_column(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            Ok(Step::Snapshot {
                data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                    "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                    "createdAt": 0, "updatedAt": 0,
                    "checkpoint": { "files": [
                        { "path": "/work/atlas/src/app.rs", "relative": "src/app.rs", "status": "modified",
                          "additions": 3, "deletions": 1, "exact": true, "undoable": true }
                    ] },
                    "session": {
                        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                        "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                        "blocks": [{ "id": "u0", "role": "user", "text": "Fix it" }]
                    }
                }}))
                .expect("a session snapshot"),
                cursor: "c1".into(),
            }),
            cx,
        );
    });
    settle(opened.cx);
    let bounds = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"))
    };
    let column = bounds(opened.cx, "user-turn-user:u0");
    let card = bounds(opened.cx, "session-review");
    let dock = bounds(opened.cx, "session-dock");
    assert!(
        column.size.width <= px(896.),
        "the transcript keeps its column: {column:?}"
    );
    assert_eq!(
        (card.left(), card.right()),
        (column.left(), column.right()),
        "the changes card's px-4 shell spans the column, outside the approvals' inset"
    );
    assert_eq!(
        (dock.left(), dock.right()),
        (column.left(), column.right()),
        "the composer dock follows the transcript's column"
    );
}

#[gpui::test]
fn an_unconfirmed_send_raises_the_uncertain_notice_whose_retry_sends_it_again(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([{ "id": "u0", "role": "user", "text": "Hi" }])),
            cx,
        );
        view.outgoing.push(Outgoing {
            local: 7,
            text: "Then check keyboard navigation.".into(),
            attachments: Vec::new(),
            method: FollowUpMethod::Queue,
            delivery: Delivery::Uncertain {
                command_id: "c-7".into(),
            },
        });
        view.problem("Sending failed: offline".into(), cx);
    });
    settle(opened.cx);
    let notice = opened
        .view
        .update(opened.cx, |view, cx| view.notice(cx))
        .expect("a notice");
    assert_eq!(
        (
            notice.text.as_str(),
            notice.detail.as_deref(),
            notice.disabled
        ),
        (UNCERTAIN_NOTICE, Some("Sending failed: offline"), false),
        "the uncertain send leads the pane's notice and carries the failure"
    );
    assert!(
        opened.cx.debug_bounds("retry-7").is_none(),
        "the queued row keeps only Discard, as React's does"
    );
    click(opened.cx, "session-notice-retry");
    let (delivery, notice) = opened.view.update(opened.cx, |view, cx| {
        (
            view.outgoing.first().map(|item| item.delivery.clone()),
            view.notice(cx)
                .map(|notice| (notice.detail, notice.disabled)),
        )
    });
    assert!(
        matches!(
            delivery,
            Some(Delivery::Retrying { .. }) | Some(Delivery::Uncertain { .. })
        ),
        "Retry resends the same command: {delivery:?}"
    );
    assert_ne!(
        notice,
        Some((Some("Sending failed: offline".to_owned()), false)),
        "pressing Retry clears the last failure"
    );
}
