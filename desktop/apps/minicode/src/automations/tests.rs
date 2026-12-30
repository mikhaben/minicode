use minicode_app_client::rules::time::ClockFormat;
use serde_json::{Value, json};

use super::*;

#[gpui::test]
fn a_gone_automation_save_refreshes_the_list_instead_of_leaving_a_stale_row(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::flow_tests::{Fixture, until};
    let fixture = Fixture::new(cx);
    let machine = fixture.machine.clone();
    let fallback = machine.clone();
    let view = cx.new(|cx| {
        AutomationsView::new(
            machine,
            Rc::new(move |_, _| Some(fallback.clone())),
            Rc::new(|_, _| None),
            None,
            cx,
        )
    });
    until(cx, "automation snapshot", |cx| {
        view.read(cx).rows().is_some_and(|rows| !rows.is_empty())
    });
    let subscriptions = || {
        fixture
            .sent
            .frames
            .lock()
            .expect("frames")
            .iter()
            .filter(|text| {
                serde_json::from_str::<Value>(text)
                    .is_ok_and(|frame| frame["t"] == "sub" && frame["topic"] == "automations")
            })
            .count()
    };
    let before = subscriptions();
    assert!(
        before > 0,
        "the initial automation subscription was observed"
    );
    fixture.faults().send(json!({"action":"fail", "method":"automations.upsert", "times":1,
        "error":{"code":"not_found","reason":"automation_not_found","message":"gone","retryable":false,"uncertain":false}}));
    view.update(cx, |view, cx| {
        let id = view.rows().expect("rows")[0].definition.id.clone();
        view.set_enabled(&id, false, cx);
    });
    until(cx, "save refusal is visible", |cx| {
        view.read(cx).error().is_some()
    });
    until(cx, "a gone save asks for a new automation snapshot", |_| {
        subscriptions() > before
    });
}

fn automation(id: &str, extra: Value) -> Automation {
    let mut base = json!({
        "id": id, "name": format!("Job {id}"), "prompt": "Summarise the day",
        "harness": "claude", "model": "opus", "cwd": "/Users/demo/code/atlas-api",
        "workspaceMode": "current", "runtimeMode": "full-access", "scheduleKind": "daily",
        "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 720,
        "triggers": [{ "kind": "time", "scheduleKind": "daily", "time": "09:00" }],
        "app": "minicode", "createdAt": 1, "updatedAt": 1
    });
    base.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(base).expect("a synthetic automation")
}

fn run(extra: Value) -> AutomationRun {
    let mut base = json!({
        "id": "r", "automationId": "a", "trigger": "scheduled", "scheduledFor": 0,
        "createdAt": 1, "status": "succeeded"
    });
    base.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(base).expect("a synthetic run")
}

#[test]
fn the_selection_keeps_a_listed_choice_and_otherwise_falls_to_the_first() {
    let rows = vec![automation("a", json!({})), automation("b", json!({}))];
    assert_eq!(
        chosen_automation(&rows, Some("b"), Some("a")).as_deref(),
        Some("b")
    );
    assert_eq!(
        chosen_automation(&rows, None, Some("b")).as_deref(),
        Some("b"),
        "reopening the screen returns to the automation last shown"
    );
    assert_eq!(
        chosen_automation(&rows, Some("deleted"), None).as_deref(),
        Some("a"),
        "a deleted selection moves to the first automation"
    );
    assert_eq!(chosen_automation(&[], Some("a"), None), None);
}

#[test]
fn the_filter_matches_name_prompt_and_project_case_blind() {
    let rows = vec![
        automation("a", json!({ "name": "Nightly triage" })),
        automation(
            "b",
            json!({ "prompt": "Bump DEPENDENCIES", "cwd": "/w/zeron" }),
        ),
    ];
    let ids = |query: &str| -> Vec<String> {
        visible_automations(&rows, query, project_label)
            .into_iter()
            .map(|row| row.definition.id.clone())
            .collect()
    };
    assert_eq!(ids("triage"), ["a"]);
    assert_eq!(ids("dependencies"), ["b"]);
    assert_eq!(ids("ZERON"), ["b"]);
    assert_eq!(ids("  ").len(), 2);
}

#[test]
fn only_a_failed_or_interrupted_last_run_shows_its_error_on_the_card() {
    let with = |status: &str| {
        automation(
            "a",
            json!({ "lastRunStatus": status, "lastRunError": "token expired" }),
        )
    };
    assert_eq!(card_failure(&with("failed")), Some("token expired"));
    assert_eq!(card_failure(&with("interrupted")), Some("token expired"));
    assert_eq!(card_failure(&with("skipped")), None);
    let two = automation(
        "a",
        json!({ "triggers": [
            { "kind": "time", "scheduleKind": "daily", "time": "09:00" },
            { "kind": "github", "event": "issue_opened" }
        ] }),
    );
    assert!(card_trigger_label(&two, ClockFormat::TwentyFourHour).ends_with(" +1"));
    let none = automation("a", json!({ "triggers": [] }));
    assert_eq!(
        card_trigger_label(&none, ClockFormat::TwentyFourHour),
        "No trigger"
    );
}

#[test]
fn a_run_names_what_started_it() {
    let job = automation(
        "a",
        json!({ "triggerKind": "github", "triggerEvent": "issue_opened" }),
    );
    let clock = ClockFormat::TwentyFourHour;
    assert_eq!(
        run_trigger(&run(json!({ "trigger": "manual" })), &job, clock).1,
        "Run now"
    );
    assert_eq!(
        run_trigger(
            &run(
                json!({ "trigger": "event", "eventKind": "gitlab", "event": "merge_request_opened" })
            ),
            &job,
            clock
        ),
        (
            AutomationTriggerKind::Gitlab,
            "Merge request opened".to_owned()
        )
    );
    assert_eq!(
        run_trigger(&run(json!({ "trigger": "event" })), &job, clock).1,
        "Issue opened",
        "an event run without its own event falls back to the automation's"
    );
    let scheduled = run_trigger(&run(json!({})), &job, clock).1;
    assert!(scheduled.starts_with("Daily at "), "{scheduled}");
    assert_eq!(
        skipped_label(&run(
            json!({ "missed": { "count": 4, "capped": true, "first": 1, "last": 2 } })
        ))
        .as_deref(),
        Some("Skipped more than 4 times")
    );
    assert_eq!(
        skipped_label(&run(
            json!({ "missed": { "count": 1, "capped": false, "first": 1, "last": 1 } })
        )),
        None
    );
}

#[gpui::test]
fn visible_automation_controls_filter_select_toggle_copy_and_delete(cx: &mut gpui::TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};
    use crate::settings::view::control_tests::{click, press};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let machine = fixture.machine.clone();
    let fallback = machine.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AutomationsView::new(
            machine,
            Rc::new(move |_, _| Some(fallback.clone())),
            Rc::new(|_, _| None),
            None,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(860.)));
    cx.simulate_a11y_activation();
    until(cx, "automations loaded", |cx| {
        view.read(cx).rows().is_some_and(|rows| !rows.is_empty())
    });
    let entries = view.read_with(cx, |view, _| {
        view.rows()
            .expect("rows")
            .iter()
            .map(|row| (row.definition.id.clone(), row.definition.name.clone()))
            .collect::<Vec<_>>()
    });
    for (id, name) in &entries {
        click(cx, &format!("Open {name}"));
        view.read_with(cx, |view, _| {
            assert_eq!(view.selected_id(), Some(id.as_str()))
        });
    }
    let id = entries[0].0.clone();
    click(cx, &format!("Open {}", entries[0].1));
    until(cx, "automation runs loaded", |cx| {
        !view.read(cx).runs().is_empty()
    });
    assert!(view.read_with(cx, |view, _| view.runs()[0].session_id.is_none()));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &AutomationsEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    click(cx, HISTORY_TAB);
    let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::settings::view::control_tests::press_debug(cx, "automation-run-0");
    }))
    .expect_err("a run without a session is not clickable");
    let message = refusal
        .downcast_ref::<String>()
        .expect("helper refusal message");
    assert!(message.contains("automation-run-0"), "{message}");
    assert!(
        opened.borrow().is_empty(),
        "a run without a session must not navigate"
    );
    click(cx, SETTINGS_TAB);
    let before = view.read_with(cx, |view, _| {
        view.selected().expect("selected").definition.enabled
    });
    press(cx, "automation-pause");
    until(cx, "the pause button saved", |cx| {
        view.read(cx)
            .selected()
            .expect("selected")
            .definition
            .enabled
            != before
    });
    press(cx, "automation-pause");
    until(cx, "the resume button saved", |cx| {
        view.read(cx)
            .selected()
            .expect("selected")
            .definition
            .enabled
            == before
    });
    let before = view.read_with(cx, |view, _| {
        view.selected()
            .expect("selected")
            .definition
            .fallback_models
            .clone()
    });
    press(cx, "automation-add-fallback");
    click(cx, "Save");
    until(cx, "fallback saved", |cx| {
        view.read(cx)
            .selected()
            .expect("selected")
            .definition
            .fallback_models
            != before
    });
    click(cx, "Copy automation ID");
    assert!(view.read_with(cx, |view, _| view.copied()));
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().expect("test clipboard").text()),
        Some(id.clone())
    );
    click(cx, SEARCH_LABEL);
    cx.simulate_input("no such automation");
    view.read_with(cx, |view, cx| {
        assert!(
            visible_automations(
                view.rows().expect("rows"),
                view.query.read(cx).text(),
                project_label
            )
            .is_empty()
        )
    });
    cx.simulate_keystrokes("cmd-a backspace");
    click(cx, DELETE);
    assert!(view.read_with(cx, |view, _| view.confirming_delete()));
    click(cx, "Cancel");
    cx.run_until_parked();
    assert!(fixture.calls("automations.delete").is_empty());
    click(cx, DELETE);
    press(cx, "automation-delete-dialog-confirm");
    until(cx, "confirmed delete sent", |_| {
        !fixture.calls("automations.delete").is_empty()
    });
    assert_eq!(fixture.calls("automations.delete")[0]["params"]["id"], id);
}

fn mounted(
    cx: &mut gpui::TestAppContext,
    project_for: ProjectFor,
) -> (
    Entity<AutomationsView>,
    &mut gpui::VisualTestContext,
    crate::settings::flow_tests::Fixture,
) {
    use crate::settings::flow_tests::{Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let machine = fixture.machine.clone();
    let fallback = machine.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AutomationsView::new(
            machine,
            Rc::new(move |_, _| Some(fallback.clone())),
            project_for,
            None,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(860.)));
    cx.simulate_a11y_activation();
    until(cx, "automations loaded", |cx| {
        view.read(cx).rows().is_some_and(|rows| !rows.is_empty())
    });
    let mut second = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.clone()
    });
    second.id = "synthetic-second".into();
    second.name = "Synthetic second automation".into();
    fixture
        .faults()
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: second,
            must_exist: false,
            app: None,
        });
    until(cx, "the second automation listed", |cx| {
        view.read(cx).rows().is_some_and(|rows| rows.len() > 1)
    });
    (view, cx, fixture)
}

#[gpui::test]
fn a_renamed_project_labels_and_finds_its_automations(cx: &mut gpui::TestAppContext) {
    use crate::settings::view::control_tests::click;
    let (view, cx, _fixture) = mounted(
        cx,
        Rc::new(|cwd, _| {
            Some(PickerProject {
                path: cwd.to_owned(),
                label: "Renamed audit project".into(),
                mark: plain_mark(cwd),
                listed: true,
            })
        }),
    );
    let (cwd, name) = view.read_with(cx, |view, _| {
        let first = &view.rows().expect("rows")[0].definition;
        (first.cwd.clone(), first.name.clone())
    });
    assert_eq!(
        view.read_with(cx, |view, cx| view.project_look(&cwd, cx).0),
        "Renamed audit project"
    );
    click(cx, SEARCH_LABEL);
    cx.simulate_input("renamed audit");
    click(cx, &format!("Open {name}"));
}

#[gpui::test]
fn copied_feedback_stays_with_the_automation_that_was_copied(cx: &mut gpui::TestAppContext) {
    use crate::settings::view::control_tests::click;
    let (view, cx, _fixture) = mounted(cx, Rc::new(|_, _| None));
    let names = view.read_with(cx, |view, _| {
        view.rows()
            .expect("rows")
            .iter()
            .map(|row| row.definition.name.clone())
            .collect::<Vec<_>>()
    });
    click(cx, &format!("Open {}", names[0]));
    click(cx, "Copy automation ID");
    assert!(view.read_with(cx, |view, _| view.copied()));
    click(cx, &format!("Open {}", names[1]));
    assert!(
        !view.read_with(cx, |view, _| view.copied()),
        "another automation does not say Copied"
    );
}

#[gpui::test]
fn an_unavailable_feed_stops_the_initial_loading_spinners(cx: &mut gpui::TestAppContext) {
    let (view, cx, _fixture) = mounted(cx, Rc::new(|_, _| None));
    view.update(cx, |view, cx| {
        view.rows = None;
        view.feed_error = Some("Automations unavailable: synthetic".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("automations-loading").is_none());
    assert!(cx.debug_bounds("automation-loading").is_none());
}

#[gpui::test]
fn tab_selects_copies_deletes_and_opens_an_automations_run(cx: &mut gpui::TestAppContext) {
    use crate::settings::flow_tests::until;
    use minicode_app_core::testing::keyboard::tab_activate;
    let (workspace, cx, fixture) = crate::workspace::linked_panels::tests::shell(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_automations(None, window, cx)
    });
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.automations_view().expect("Automations")
    });
    cx.update(|window, cx| window.focus(&view.read(cx).focus_handle(cx), cx));
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1000.)));
    cx.simulate_a11y_activation();
    until(cx, "automations loaded", |cx| {
        view.read(cx).rows().is_some_and(|rows| !rows.is_empty())
    });
    let second = automation("keyboard-second", json!({"name": "Keyboard second"}));
    fixture
        .faults()
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: second.definition,
            must_exist: false,
            app: None,
        });
    until(cx, "second automation listed", |cx| {
        view.read(cx).rows().is_some_and(|rows| rows.len() > 1)
    });
    tab_activate(cx, "Button", "Open Keyboard second", "enter");
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_id().map(str::to_owned)),
        Some("keyboard-second".into())
    );
    tab_activate(cx, "Button", "Copy automation ID", "space");
    assert!(view.read_with(cx, |view, _| view.copied()));
    assert_eq!(
        cx.read(|cx| cx
            .read_from_clipboard()
            .expect("synthetic clipboard")
            .text()),
        Some("keyboard-second".into())
    );
    let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &AutomationsEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    view.update(cx, |view, cx| {
        view._runs = None;
        view.runs = vec![run(json!({"sessionId":"keyboard-session", "path": "runSession",
            "session": {"sessionId": "keyboard-session", "title": "Keyboard run", "state": "live"}}))];
        cx.notify();
    });
    tab_activate(cx, "Tab", HISTORY_TAB, "enter");
    crate::settings::view::control_tests::press_debug(cx, "automation-run-0");
    assert!(opened.borrow().iter().any(|event| matches!(event, AutomationsEvent::Action(AutomationAction::OpenRun {session_id, ..}) if session_id == "keyboard-session")));
    tab_activate(cx, "Button", DELETE, "space");
    assert!(view.read_with(cx, |view, _| view.confirming_delete()));
    crate::settings::view::control_tests::press(cx, "automation-delete-dialog-confirm");
    until(cx, "delete requested", |_| {
        fixture
            .calls("automations.delete")
            .iter()
            .any(|frame| frame["params"]["id"] == "keyboard-second")
    });
}

fn with_issue(row: &Automation, at: i64) -> Automation {
    let mut row = row.clone();
    row.issue = Some(
        serde_json::from_value(json!({ "kind": "failure", "at": at, "unseen": true }))
            .expect("a synthetic issue"),
    );
    row
}

#[gpui::test]
fn at10_an_issue_arriving_while_its_page_is_open_is_marked_seen_once(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::flow_tests::until;
    use crate::settings::view::control_tests::click;
    let (view, cx, fixture) = mounted(cx, Rc::new(|_, _| None));
    let row = view.read_with(cx, |view, _| view.rows().expect("rows")[0].clone());
    view.update(cx, |view, cx| {
        view.begin_blank(cx);
        view.close_editor(cx);
        view.set_rows(vec![with_issue(&row, 40)], cx);
    });
    cx.run_until_parked();
    assert!(
        fixture.calls("automations.markIssueSeen").is_empty(),
        "AT4: an issue stays unseen while its page is closed"
    );
    click(cx, &format!("Open {}", row.definition.name));
    view.update(cx, |view, cx| view.set_rows(vec![with_issue(&row, 50)], cx));
    until(cx, "the shown issue is marked seen", |_| {
        fixture
            .calls("automations.markIssueSeen")
            .iter()
            .any(|call| call["params"]["at"] == 50)
    });
    let sent = fixture.calls("automations.markIssueSeen").len();
    view.update(cx, |view, cx| view.set_rows(vec![with_issue(&row, 50)], cx));
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("automations.markIssueSeen").len(),
        sent,
        "one request per issue, not per snapshot"
    );
}

#[gpui::test]
fn the_details_page_scrolls_when_it_is_taller_than_the_window(cx: &mut gpui::TestAppContext) {
    use crate::settings::view::control_tests::click;
    let (view, cx, _fixture) = mounted(cx, Rc::new(|_, _| None));
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(420.)));
    let name = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.name.clone()
    });
    click(cx, &format!("Open {name}"));
    minicode_launch::testing::render_frame(cx);
    let detail = cx
        .debug_bounds("automation-detail")
        .expect("the scrolling body");
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: detail.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-300.))),
        ..Default::default()
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        view.read_with(cx, |view, _| view.detail_scroll.offset().y) < gpui::px(0.),
        "the settings below the fold scroll into view"
    );
}

#[gpui::test]
fn the_instructions_box_draws_the_model_button(cx: &mut gpui::TestAppContext) {
    use crate::settings::view::control_tests::click;
    let (view, cx, _fixture) = mounted(cx, Rc::new(|_, _| None));
    let name = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.name.clone()
    });
    click(cx, &format!("Open {name}"));
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-model-model").is_some(),
        "the editor shows which model its runs use"
    );
}

#[gpui::test]
fn the_new_automation_page_keeps_its_title_and_every_card_inside_a_narrow_window(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_app_client::rules::automation_templates::{TemplateCategory, templates_for};
    let (view, cx, _fixture) = mounted(cx, Rc::new(|_, _| None));
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));
    view.update(cx, |view, cx| {
        view.begin_blank(cx);
        view.close_editor(cx);
    });
    minicode_launch::testing::render_frame(cx);
    let page = cx.debug_bounds("automation-picker").expect("the picker");
    for template in templates_for(TemplateCategory::Popular) {
        let card = cx
            .debug_bounds(Box::leak(
                format!("automation-template-{}", template.id).into_boxed_str(),
            ))
            .expect("a template card");
        assert!(
            card.left() >= page.left() && card.right() <= page.right(),
            "{} is cut off: {card:?} outside {page:?}",
            template.name
        );
    }
    let scratch = cx.debug_bounds("automation-scratch").expect("scratch card");
    assert!(scratch.top() > page.top(), "the title sits above the cards");
}

#[gpui::test]
fn opening_another_automation_from_inside_the_workspace_selects_it(cx: &mut gpui::TestAppContext) {
    use crate::settings::flow_tests::until;
    let (workspace, cx, fixture) = crate::workspace::linked_panels::tests::shell(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_automations(None, window, cx)
    });
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.automations_view().expect("Automations")
    });
    until(cx, "automations loaded", |cx| {
        view.read(cx).rows().is_some_and(|rows| !rows.is_empty())
    });
    let second = automation("reentrant-second", json!({"name": "Reentrant second"}));
    fixture
        .faults()
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: second.definition,
            must_exist: false,
            app: None,
        });
    until(cx, "second automation listed", |cx| {
        view.read(cx).rows().is_some_and(|rows| rows.len() > 1)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_automations(Some("reentrant-second".into()), window, cx)
    });
    until(cx, "the second automation is selected", |cx| {
        view.read(cx).selected_id() == Some("reentrant-second")
    });
}
