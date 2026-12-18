use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase,
    VisualTestContext, point, px,
};
use jiff::tz::TimeZone;
use minibot_native::routines::{
    MAY_HAVE_COMPLETED, RoutineCall, RoutineLeave, RoutineTab, Routines, RunNow,
    UNATTENDED_FULL_ACCESS,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationRun, AutomationUpsert,
};
use minicode_connection::minicode_protocol::minibot::MinibotProfile;
use minicode_connection::minicode_protocol::sessions::RuntimeMode;
use minicode_minibot_logic::rules::routines::NewRoutine;
use minicode_platform::date::SystemDateText;
use minicode_theme::MiniMode;
use serde_json::{Value, json};

fn profile() -> MinibotProfile {
    serde_json::from_value(json!({
        "name": "Mini", "shape": "round", "color": "", "tone": "warm", "keepInMind": "",
        "onboarded": true, "updatedAt": 1,
        "home": { "sessionId": "home-1", "projectId": "p", "cwd": "/synthetic/minibot" }
    }))
    .expect("a synthetic profile")
}

fn agent() -> NewRoutine {
    NewRoutine {
        home_session_id: "home-1".into(),
        home_cwd: "/synthetic/minibot".into(),
        harness: "claude".parse().expect("a harness"),
        model: "claude:opus".into(),
        model_settings: Default::default(),
    }
}

fn automation(definition: Value) -> Automation {
    let mut wire = definition;
    wire["app"] = json!("minibot");
    wire["createdAt"] = json!(1);
    wire["updatedAt"] = json!(1);
    serde_json::from_value(wire).expect("a synthetic automation")
}

fn agent_created() -> Value {
    json!({
        "id": "brief", "name": "Morning brief", "prompt": "Summarize my day",
        "harness": "codex", "model": "codex:gpt-6", "modelSettings": { "reasoning": "high" },
        "cwd": "/synthetic/agent-folder", "workspaceMode": "worktree", "worktreeCwd": "/synthetic/tree",
        "sessionFolderId": "folder-9", "reuseSession": true, "runtimeMode": "supervised",
        "triggerKind": "time", "triggerEvent": "daily", "scheduleKind": "daily", "minute": 0, "time": "08:30",
        "dayOfWeek": 1,
        "triggers": [{ "id": "t1", "kind": "time", "event": "", "scheduleKind": "daily", "minute": 0,
            "time": "08:30", "dayOfWeek": 1, "repos": [], "repo": "", "branch": "", "actor": "anyone",
            "labels": [], "ignoreBots": false }],
        "missedRunGraceMinutes": 30, "enabled": true, "fallbackModels": [],
        "targetSessionId": "home-1", "worktreeBase": "main", "title": "Brief", "agentMode": "operator",
        "mascot": "owl", "creatorSessionId": "agent-7"
    })
}

fn screen(
    cx: &mut TestAppContext,
    rows: Vec<Automation>,
) -> (
    Entity<Routines>,
    Rc<RefCell<Vec<RoutineCall>>>,
    &mut VisualTestContext,
) {
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let (routines, cx) = cx.add_window_view(|_, _| {
        Routines::new(
            "Studio".into(),
            Box::new(SystemDateText::new(Some("en-US"))),
            TimeZone::UTC,
        )
    });
    cx.update(|_, cx| {
        cx.subscribe(&routines, move |_, call: &RoutineCall, _| {
            seen.borrow_mut().push(call.clone())
        })
        .detach();
        routines.update(cx, |routines, cx| {
            routines.set_profile(profile(), cx);
            routines.set_agent(agent(), cx);
            routines.set_routines(rows, cx);
        });
    });
    cx.run_until_parked();
    (routines, calls, cx)
}

fn routines_time(routines: &Entity<Routines>, cx: &gpui::App) -> Option<(u32, u32)> {
    routines.read(cx).wheel()
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn editing_an_agent_created_routine_keeps_its_agent_set_fields(cx: &mut TestAppContext) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "routine-brief");
    assert!(
        cx.debug_bounds("routine-full-access").is_none(),
        "a supervised routine shows no full-access line"
    );
    click(cx, "routine-time");
    click(cx, "hours-10");
    assert_eq!(
        cx.update(|_, cx| routines_time(&routines, cx)),
        Some((10, 30)),
        "the wheel picks the hour"
    );
    click(cx, "done-time");
    click(cx, "save-routine");
    let saved = calls
        .borrow()
        .iter()
        .find_map(|call| match call {
            RoutineCall::Upsert {
                automation,
                must_exist,
            } => Some((automation.as_ref().clone(), *must_exist)),
            _ => None,
        })
        .expect("Save changes sends the routine");
    let (saved, must_exist) = saved;
    assert!(must_exist, "an edit never recreates a deleted routine");
    let original: AutomationUpsert =
        serde_json::from_value(agent_created()).expect("the agent's routine");
    assert_eq!(saved.time, "10:30");
    assert_eq!(saved.runtime_mode, RuntimeMode::Supervised);
    assert_eq!(saved.triggers.len(), 1);
    assert_eq!(saved.triggers[0].id, "t1");
    assert_eq!(saved.triggers[0].time, "10:30");
    let unchanged = AutomationUpsert {
        time: original.time.clone(),
        triggers: original.triggers.clone(),
        ..saved
    };
    assert_eq!(unchanged, original);
}

#[gpui::test]
fn scrolling_or_arrowing_the_time_wheel_changes_the_time_that_done_saves(cx: &mut TestAppContext) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    cx.update(|window, _| window.activate_window());
    click(cx, "routine-brief");
    click(cx, "routine-time");
    let hours = cx.debug_bounds("hours").expect("the hour wheel");
    cx.simulate_event(ScrollWheelEvent {
        position: hours.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-80.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| routines_time(&routines, cx)),
        Some((10, 30)),
        "scrolling two rows down picks two hours later"
    );
    click(cx, "minutes-30");
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| routines_time(&routines, cx)),
        Some((10, 35)),
        "Down on the focused minute wheel picks the next five minutes"
    );
    click(cx, "done-time");
    click(cx, "save-routine");
    let saved = calls.borrow().iter().find_map(|call| match call {
        RoutineCall::Upsert { automation, .. } => Some(automation.time.clone()),
        _ => None,
    });
    assert_eq!(saved.as_deref(), Some("10:35"));
}

#[gpui::test]
fn a_custom_schedule_labels_as_routine_schedule_label_does(cx: &mut TestAppContext) {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../packages/core/vectors/minibot-routines/schedule-label.json"
    );
    let cases: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(path).expect("the shared vector"))
            .expect("vector cases");
    let custom = cases
        .iter()
        .find(|case| case["input"]["triggers"][0]["kind"] == "gitlab")
        .expect("a custom-schedule case");
    let mut definition = custom["input"].clone();
    definition["targetSessionId"] = json!("home-1");
    let (routines, _, cx) = screen(cx, vec![automation(definition.clone())]);
    assert_eq!(definition["id"], "morning-brief");
    assert!(cx.debug_bounds("routine-morning-brief").is_some());
    let shown = cx.update(|_, cx| {
        let routines = routines.read(cx);
        let row = routines.shown().expect("the home's routines")[0];
        routines.schedule_label(&row.definition)
    });
    assert_eq!(Value::String(shown), custom["output"]);
}

#[gpui::test]
fn dismissing_closes_the_delete_question_or_the_time_wheel_and_keeps_the_editor(
    cx: &mut TestAppContext,
) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    let dismiss = |routines: &Entity<Routines>, cx: &mut VisualTestContext| {
        routines.update(cx, |routines, cx| routines.dismiss_dialog(cx))
    };
    click(cx, "routine-brief");
    click(cx, "delete-routine");
    assert!(cx.debug_bounds("confirm-delete").is_some());
    assert!(dismiss(&routines, cx), "the delete question closes");
    cx.run_until_parked();
    assert!(cx.debug_bounds("confirm-delete").is_none());
    click(cx, "routine-time");
    assert!(dismiss(&routines, cx), "the time wheel closes");
    assert_eq!(cx.update(|_, cx| routines_time(&routines, cx)), None);
    assert!(!dismiss(&routines, cx), "the editor itself is not a dialog");
    assert!(cx.update(|_, cx| routines.read(cx).editing().is_some()));
    assert!(
        !calls
            .borrow()
            .iter()
            .any(|call| matches!(call, RoutineCall::Delete(_) | RoutineCall::Upsert { .. })),
        "dismissing deletes and saves nothing"
    );
}

fn writes(calls: &RefCell<Vec<RoutineCall>>) -> Vec<RoutineCall> {
    calls
        .borrow()
        .iter()
        .filter(|call| matches!(call, RoutineCall::Upsert { .. } | RoutineCall::Delete(_)))
        .cloned()
        .collect()
}

#[gpui::test]
fn a_new_routine_left_by_back_creates_nothing(cx: &mut TestAppContext) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "new-routine");
    click(cx, "routine-name-field");
    cx.simulate_input("Not created");
    cx.run_until_parked();
    click(cx, "routines-back");
    assert!(
        writes(&calls).is_empty(),
        "leaving a new routine saves nothing"
    );
    assert!(cx.update(|_, cx| routines.read(cx).editing().is_none()));
    let names: Vec<String> = cx.update(|_, cx| {
        routines
            .read(cx)
            .shown()
            .into_iter()
            .flatten()
            .map(|routine| routine.definition.name.clone())
            .collect()
    });
    assert_eq!(names, ["Morning brief"]);
}

#[gpui::test]
fn a_routines_switch_saves_without_opening_it_and_delete_asks_then_returns_to_the_list(
    cx: &mut TestAppContext,
) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "routine-enabled-brief");
    assert!(
        cx.update(|_, cx| routines.read(cx).editing().is_none()),
        "the switch does not open the routine"
    );
    match writes(&calls).as_slice() {
        [
            RoutineCall::Upsert {
                automation,
                must_exist,
            },
        ] => {
            assert!(!automation.enabled);
            assert_eq!(automation.id, "brief");
            assert!(*must_exist);
        }
        other => panic!("one save of the switched routine, got {other:?}"),
    }
    calls.borrow_mut().clear();
    click(cx, "routine-brief");
    click(cx, "delete-routine");
    assert!(
        cx.debug_bounds("confirm-delete").is_some(),
        "Delete asks first"
    );
    assert!(writes(&calls).is_empty(), "asking deletes nothing");
    click(cx, "confirm-delete");
    assert!(
        matches!(writes(&calls).as_slice(), [RoutineCall::Delete(id)] if id == "brief"),
        "{:?}",
        writes(&calls)
    );
    routines.update(cx, |routines, cx| routines.deleted(Ok(()), cx));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| routines.read(cx).editing().is_none()));
    assert!(cx.debug_bounds("new-routine").is_some(), "back on the list");
}

#[gpui::test]
fn repeats_and_day_pick_from_choice_dialogs_and_the_pick_is_saved(cx: &mut TestAppContext) {
    let (_routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "routine-brief");
    assert!(
        cx.debug_bounds("routine-day").is_none(),
        "a daily routine has no day"
    );
    click(cx, "routine-repeats");
    assert!(cx.debug_bounds("routine-repeats-dialog").is_some());
    click(cx, "repeats-weekly");
    assert!(
        cx.debug_bounds("routine-repeats-dialog").is_none(),
        "a pick closes the dialog"
    );
    click(cx, "routine-day");
    click(cx, "day-friday");
    click(cx, "save-routine");
    let saved = calls.borrow().iter().find_map(|call| match call {
        RoutineCall::Upsert { automation, .. } => {
            Some((automation.schedule_kind, automation.day_of_week))
        }
        _ => None,
    });
    let weekly = serde_json::from_value(json!("weekly")).expect("a schedule kind");
    assert_eq!(saved, Some((weekly, 5)));
}

#[gpui::test]
fn run_now_waits_for_its_answer_and_a_lost_answer_retries_the_same_command(
    cx: &mut TestAppContext,
) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "routine-brief");
    let runs = |calls: &RefCell<Vec<RoutineCall>>| {
        calls
            .borrow()
            .iter()
            .filter(|call| {
                matches!(
                    call,
                    RoutineCall::RunNow(_) | RoutineCall::RetryRunNow { .. }
                )
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    click(cx, "run-routine");
    click(cx, "run-routine");
    assert_eq!(
        runs(&calls),
        [RoutineCall::RunNow("brief".into())],
        "one run while waiting"
    );
    routines.update(cx, |routines, cx| {
        let lost = CommandError::Uncertain {
            command_id: "run-1".into(),
        };
        routines.ran("brief", Err(lost), cx);
    });
    assert_eq!(
        routines.read_with(cx, |routines, _| routines.run_now("brief").cloned()),
        Some(RunNow::Uncertain("run-1".into()))
    );
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("retry-run-routine").is_some(),
        "{MAY_HAVE_COMPLETED}"
    );
    click(cx, "run-routine");
    click(cx, "retry-run-routine");
    assert_eq!(
        runs(&calls),
        [
            RoutineCall::RunNow("brief".into()),
            RoutineCall::RetryRunNow {
                id: "brief".into(),
                command_id: "run-1".into()
            }
        ],
        "Run now waits on the uncertain run and Retry action repeats its command"
    );
}

#[gpui::test]
fn a_routine_made_here_runs_with_full_access_and_says_so(cx: &mut TestAppContext) {
    let (_routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "new-routine");
    assert!(
        cx.debug_bounds("routine-full-access").is_some(),
        "{UNATTENDED_FULL_ACCESS} shows under the instructions"
    );
    click(cx, "routine-name-field");
    cx.simulate_input("Tidy inbox");
    click(cx, "routine-prompt-field");
    cx.simulate_input("Archive what I read");
    click(cx, "create-routine");
    let created: [RoutineCall; 1] = writes(&calls).try_into().expect("one create");
    let [RoutineCall::Upsert { automation, .. }] = created else {
        panic!("Create routine sends an upsert");
    };
    assert_eq!(automation.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(automation.name, "Tidy inbox");
}

fn with(extra: Value) -> Automation {
    let mut definition = agent_created();
    definition
        .as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    automation(definition)
}

fn run(id: &str, extra: Value) -> AutomationRun {
    let mut wire = json!({
        "id": id, "automationId": "brief", "trigger": "scheduled", "scheduledFor": 1,
        "createdAt": 1_700_000_000_000_i64, "status": "succeeded"
    });
    wire.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(wire).expect("a synthetic run")
}

fn left(routines: &Entity<Routines>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<RoutineLeave>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let kept = seen.clone();
    routines.update(cx, |routines, _| {
        routines.leave = Some(Rc::new(move |leave, _, _| kept.borrow_mut().push(leave)));
    });
    seen
}

fn failed() -> Value {
    json!({ "status": "failed", "lastRunStatus": "failed",
        "failure": { "runId": "r1", "at": 1_700_000_000_000_i64,
            "reason": "The model was overloaded.", "sessionId": "run-s1" } })
}

#[gpui::test]
fn run_history_is_its_own_tab_and_the_banner_stays_on_settings(cx: &mut TestAppContext) {
    let (routines, _, cx) = screen(cx, vec![with(failed())]);
    click(cx, "routine-brief");
    assert!(
        cx.debug_bounds("routine-banner-A7").is_some(),
        "an undismissed failure shows its banner on Settings"
    );
    assert!(cx.debug_bounds("routine-history").is_none());
    click(cx, "routine-tabs-option-1");
    assert_eq!(
        cx.update(|_, cx| routines.read(cx).tab()),
        Some(RoutineTab::History)
    );
    assert!(
        cx.debug_bounds("routine-history").is_some(),
        "Run history draws the runs"
    );
    assert!(
        cx.debug_bounds("routine-banner-A7").is_none()
            && cx.debug_bounds("routine-name-field").is_none(),
        "the history tab replaces the settings, banner included"
    );
}

#[gpui::test]
fn a_run_row_opens_only_when_its_session_exists_and_stop_does_not_open_it(cx: &mut TestAppContext) {
    let (routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    let leaves = left(&routines, cx);
    click(cx, "routine-brief");
    click(cx, "routine-tabs-option-1");
    routines.update(cx, |routines, cx| {
        routines.runs(
            Ok(vec![
                run("live", json!({ "path": "runSession", "sessionId": "s-live", "messageId": "m1",
                    "session": { "sessionId": "s-live", "title": "Morning brief", "state": "live" } })),
                run("gone", json!({ "path": "runSession", "sessionId": "s-gone",
                    "session": { "sessionId": "s-gone", "title": "Morning brief", "state": "deleted" } })),
                run("working", json!({ "status": "running", "path": "runSession", "sessionId": "s-work",
                    "session": { "sessionId": "s-work", "title": "Morning brief", "state": "live" } })),
                run("skipped", json!({ "status": "skipped", "error": "The machine was asleep" })),
            ]),
            cx,
        )
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("routine-run-1").is_none() && cx.debug_bounds("routine-run-3").is_none(),
        "a run whose session was deleted, or that never had one, is not clickable"
    );
    click(cx, "routine-run-2-stop");
    assert!(
        calls
            .borrow()
            .contains(&RoutineCall::StopRun("s-work".into())),
        "Stop cancels the run's session"
    );
    assert!(
        leaves.borrow().is_empty(),
        "Stop does not also open the run"
    );
    click(cx, "routine-run-0");
    assert_eq!(
        *leaves.borrow(),
        [RoutineLeave::OpenRun {
            session_id: "s-live".into(),
            message_id: None,
        }],
        "a run session opens without a message to scroll to"
    );
}

#[gpui::test]
fn without_a_way_to_leave_settings_no_run_row_or_open_run_promises_a_click(
    cx: &mut TestAppContext,
) {
    let (routines, _, cx) = screen(cx, vec![with(failed())]);
    click(cx, "routine-brief");
    assert!(cx.debug_bounds("routine-banner-open-run").is_none());
    assert!(cx.debug_bounds("routine-banner-ask-mini-to-fix").is_none());
    click(cx, "routine-tabs-option-1");
    routines.update(cx, |routines, cx| {
        routines.runs(
            Ok(vec![run(
                "live",
                json!({ "path": "runSession", "sessionId": "s-live",
                "session": { "sessionId": "s-live", "title": "Morning brief", "state": "live" } }),
            )]),
            cx,
        )
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("routine-run-0").is_none());
}

#[gpui::test]
fn a_failure_banner_opens_the_failed_run_and_asks_mini_about_this_routine(cx: &mut TestAppContext) {
    let (routines, _, cx) = screen(cx, vec![with(failed())]);
    let leaves = left(&routines, cx);
    click(cx, "routine-brief");
    click(cx, "routine-banner-open-run");
    click(cx, "routine-banner-ask-mini-to-fix");
    let leaves = leaves.borrow();
    assert_eq!(
        leaves[0],
        RoutineLeave::OpenRun {
            session_id: "run-s1".into(),
            message_id: None
        }
    );
    match &leaves[1] {
        RoutineLeave::AskMini { session_id, text } => assert!(
            session_id == "home-1"
                && text.contains("(automation:brief)")
                && text.contains("the model was overloaded"),
            "{session_id}: {text}"
        ),
        other => panic!("Ask Mini to fix drafts a request, got {other:?}"),
    }
}

#[gpui::test]
fn resume_from_the_header_or_the_banner_saves_the_routine_enabled(cx: &mut TestAppContext) {
    let (routines, calls, cx) = screen(
        cx,
        vec![
            with(json!({ "enabled": false, "status": "paused",
                "pauseCause": "repeatedFailures",
                "failure": { "runId": "r1", "at": 1, "reason": "Tool crashed" } })),
            with(json!({
                "id": "back", "name": "Back again", "enabled": false, "status": "paused",
                "pauseCause": "targetLost",
                "targetSession": { "sessionId": "home-1", "title": "Mini", "state": "live" }
            })),
        ],
    );
    click(cx, "routine-brief");
    assert!(cx.debug_bounds("routine-banner-A3").is_some());
    assert!(
        cx.debug_bounds("routine-banner-resume").is_none(),
        "a pause after failures offers no Resume in its banner"
    );
    click(cx, "pause-routine");
    routines.update(cx, |routines, cx| routines.back(cx));
    click(cx, "routine-back");
    assert!(cx.debug_bounds("routine-banner-A4").is_some());
    click(cx, "routine-banner-resume");
    let resumed: Vec<(String, bool, bool)> = writes(&calls)
        .iter()
        .filter_map(|call| match call {
            RoutineCall::Upsert {
                automation,
                must_exist,
            } => Some((automation.id.clone(), automation.enabled, *must_exist)),
            _ => None,
        })
        .collect();
    assert_eq!(
        resumed,
        [("brief".into(), true, true), ("back".into(), true, true)],
        "Resume in the header and in the restored-session banner each save that routine enabled"
    );
}

#[gpui::test]
fn a_routine_whose_target_is_gone_can_neither_run_nor_resume(cx: &mut TestAppContext) {
    let (_routines, calls, cx) = screen(
        cx,
        vec![with(json!({ "enabled": false, "status": "brokenDeleted",
            "targetSession": { "sessionId": "home-1", "title": "Mini", "state": "deleted" } }))],
    );
    click(cx, "routine-enabled-brief");
    click(cx, "routine-brief");
    click(cx, "run-routine");
    click(cx, "pause-routine");
    assert!(
        calls
            .borrow()
            .iter()
            .all(|call| matches!(call, RoutineCall::Runs(_))),
        "S8: nothing runs or resumes until the target is back, got {:?}",
        calls.borrow()
    );
}

#[gpui::test]
fn pausing_from_the_page_is_kept_by_a_later_save(cx: &mut TestAppContext) {
    let (_routines, calls, cx) = screen(cx, vec![automation(agent_created())]);
    click(cx, "routine-brief");
    click(cx, "pause-routine");
    click(cx, "routine-repeats");
    click(cx, "repeats-weekly");
    click(cx, "save-routine");
    let saved: Vec<bool> = writes(&calls)
        .iter()
        .filter_map(|call| match call {
            RoutineCall::Upsert { automation, .. } => Some(automation.enabled),
            _ => None,
        })
        .collect();
    assert_eq!(
        saved,
        [false, false],
        "Pause saves at once and the edit saved after it does not resume the routine"
    );
}
