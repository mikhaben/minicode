use gpui::{TestAppContext, VisualTestContext};
use minicode_app_client::rules::automation_drafts::MAX_AUTOMATION_TRIGGERS;
use minicode_app_client::rules::automation_templates::{TemplateCategory, templates_for};
use minicode_connection::minicode_protocol::automations::{
    AutomationScheduleKind, AutomationTrigger, AutomationTriggerKind, AutomationUpsert,
};
use serde_json::{Value, json};

use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press};

fn mounted(cx: &mut TestAppContext) -> (Entity<AutomationsView>, &mut VisualTestContext, Fixture) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let machine = fixture.machine.clone();
    let fallback = machine.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut view = AutomationsView::new(
            machine,
            Rc::new(move |_, _| Some(fallback.clone())),
            Rc::new(|_, _| None),
            None,
            cx,
        );
        view.set_draft_sources(DraftSources {
            current: Rc::new(|_| Some("/Users/demo/code/atlas-api".to_owned())),
            ..DraftSources::default()
        });
        view
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1000.)));
    cx.simulate_a11y_activation();
    until(cx, "automations loaded", |cx| {
        view.read(cx).rows().is_some_and(|rows| !rows.is_empty())
    });
    (view, cx, fixture)
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .controls()
        .into_iter()
        .map(|control| control.name)
        .collect()
}

fn type_into(cx: &mut VisualTestContext, field: &str, text: &str) {
    click(cx, field);
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn upserts(fixture: &Fixture) -> Vec<Value> {
    fixture.calls("automations.upsert")
}

fn draft(view: &Entity<AutomationsView>, cx: &mut VisualTestContext) -> AutomationUpsert {
    view.read_with(cx, |view, _| {
        view.editor().expect("an editor").draft.clone()
    })
}

#[gpui::test]
fn opening_without_an_id_shows_reacts_new_automation_picker(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    assert!(view.read_with(cx, |view, _| view.picker_open()));
    let shown = names(cx);
    for name in [
        SCRATCH,
        "Popular",
        "Code Review",
        "Security",
        "Incidents & Triage",
        "Data & Research",
        "Environment",
    ] {
        assert!(
            shown.iter().any(|shown| shown == name),
            "{name} in {shown:?}"
        );
    }
    for template in templates_for(TemplateCategory::Popular) {
        assert!(
            shown.iter().any(|shown| shown == template.name),
            "{}",
            template.name
        );
    }
    click(cx, "Security");
    assert_eq!(
        view.read_with(cx, |view, _| view.category()),
        TemplateCategory::Security
    );
    let shown = names(cx);
    for template in templates_for(TemplateCategory::Security) {
        assert!(
            shown.iter().any(|shown| shown == template.name),
            "{}",
            template.name
        );
    }
    let name = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.name.clone()
    });
    click(cx, &format!("Open {name}"));
    assert!(!view.read_with(cx, |view, _| view.picker_open()));
    click(cx, "New automation");
    assert!(view.read_with(cx, |view, _| view.new_menu_open()));
    click(cx, super::view::MANUAL);
    assert!(
        view.read_with(cx, |view, _| !view.picker_open()
            && view.editor().is_some_and(|editor| editor.is_new())),
        "Manual opens a blank new automation, even from another automation's page"
    );
    click(cx, "Cancel");
    assert!(
        view.read_with(cx, |view, _| view.picker_open() && view.editor().is_none()),
        "cancelling the blank automation returns to the templates"
    );
}

#[gpui::test]
fn a_template_creates_through_upsert_and_then_saves_an_edit_of_the_same_automation(
    cx: &mut TestAppContext,
) {
    let (view, cx, fixture) = mounted(cx);
    let template = templates_for(TemplateCategory::Popular)[0];
    click(cx, template.name);
    let created = draft(&view, cx);
    assert_eq!(created.name, template.name);
    assert_eq!(created.prompt, template.prompt);
    assert_eq!(created.cwd, "/Users/demo/code/atlas-api");
    assert_eq!(created.triggers.len(), 1);
    assert!(names(cx).iter().any(|name| name == "Cancel"));
    until(cx, "the default model fills the draft", |cx| {
        view.read(cx).can_save()
    });
    let before = upserts(&fixture).len();
    click(cx, "Create");
    until(cx, "the draft is created", |_| {
        upserts(&fixture).len() > before
    });
    let sent = upserts(&fixture).last().cloned().expect("an upsert");
    assert_eq!(sent["params"]["mustExist"], false);
    assert_eq!(sent["params"]["automation"]["name"], template.name);
    until(cx, "the editor shows the saved automation", |cx| {
        view.read(cx)
            .editor()
            .is_some_and(|editor| !editor.is_new() && editor.draft.id == created.id)
    });
    assert!(
        !view.read_with(cx, |view, _| view.can_save()),
        "an unchanged saved automation cannot be saved again"
    );
    type_into(cx, "Automation name", "Renamed synthetic automation");
    assert!(view.read_with(cx, |view, _| view.can_save()));
    assert!(names(cx).iter().any(|name| name == "Reset"));
    let before = upserts(&fixture).len();
    click(cx, "Save");
    until(cx, "the edit is saved", |_| {
        upserts(&fixture).len() > before
    });
    let sent = upserts(&fixture).last().cloned().expect("an upsert");
    assert_eq!(sent["params"]["mustExist"], true);
    assert_eq!(sent["params"]["automation"]["id"], created.id);
    assert_eq!(
        sent["params"]["automation"]["name"],
        "Renamed synthetic automation"
    );
}

#[gpui::test]
fn cancel_returns_to_the_picker_and_reset_discards_an_unsaved_edit(cx: &mut TestAppContext) {
    let (view, cx, fixture) = mounted(cx);
    click(cx, SCRATCH);
    assert!(view.read_with(cx, |view, cx| {
        view.editor()
            .is_some_and(|editor| editor.is_new() && editor.name.read(cx).text().is_empty())
    }));
    assert!(
        !view.read_with(cx, |view, _| view.can_save()),
        "a nameless draft cannot be created"
    );
    click(cx, "Cancel");
    assert!(view.read_with(cx, |view, _| view.picker_open() && view.editor().is_none()));
    let original = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.clone()
    });
    click(cx, &format!("Open {}", original.name));
    type_into(cx, "Automation name", "Unsaved rename");
    assert_eq!(draft(&view, cx).name, "Unsaved rename");
    click(cx, "Reset");
    assert_eq!(draft(&view, cx), original);
    assert!(view.read_with(cx, |view, cx| {
        view.editor()
            .is_some_and(|editor| editor.name.read(cx).text() == original.name)
    }));
    assert!(
        upserts(&fixture)
            .iter()
            .all(|call| call["params"]["automation"]["name"] != "Unsaved rename")
    );
}

#[gpui::test]
fn an_agent_set_trigger_reads_custom_schedule_and_survives_a_save_unchanged(
    cx: &mut TestAppContext,
) {
    let (view, cx, fixture) = mounted(cx);
    let mut agent = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.clone()
    });
    agent.id = "agent-set".into();
    agent.name = "Agent set triggers".into();
    let triggers: Vec<AutomationTrigger> = serde_json::from_value(json!([
        {"id": "cron", "kind": "time", "event": "custom", "scheduleKind": "daily", "time": "09:00",
         "cron": "15 */2 * * 1-5"},
        {"id": "labelled", "kind": "github", "event": "pull_request_opened", "scheduleKind": "weekdays",
         "repos": ["synthetic/repo"], "labels": ["triage"], "actor": "anyone"}
    ]))
    .expect("synthetic triggers");
    minicode_app_client::rules::automations::apply_triggers(&mut agent, triggers.clone());
    fixture
        .faults()
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: agent.clone(),
            must_exist: false,
            app: None,
        });
    until(cx, "the agent's automation listed", |cx| {
        view.read(cx)
            .rows()
            .is_some_and(|rows| rows.iter().any(|row| row.definition.id == "agent-set"))
    });
    click(cx, "Open Agent set triggers");
    minicode_launch::testing::render_frame(cx);
    for id in ["trigger-custom-cron", "trigger-custom-labelled"] {
        assert!(
            cx.debug_bounds(id).is_some(),
            "{id} reads {CUSTOM_SCHEDULE}"
        );
    }
    let saved = draft(&view, cx).triggers;
    type_into(cx, "Automation name", "Agent set, renamed");
    let before = upserts(&fixture).len();
    click(cx, "Save");
    until(cx, "the rename is saved", |_| {
        upserts(&fixture).len() > before
    });
    let sent: Vec<AutomationTrigger> = serde_json::from_value(
        upserts(&fixture).last().expect("an upsert")["params"]["automation"]["triggers"].clone(),
    )
    .expect("sent triggers");
    assert_eq!(
        sent, saved,
        "the agent's triggers survive the save unchanged"
    );
    assert_eq!(sent[0].cron.as_deref(), Some("15 */2 * * 1-5"));
    assert_eq!(sent[1].labels, ["triage"]);
}

#[gpui::test]
fn add_trigger_needs_a_connected_forge_and_stops_at_the_daemons_limit(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    click(cx, SCRATCH);
    view.update(cx, |view, cx| {
        view.forges = Forges {
            github: false,
            gitlab: true,
        };
        view.add_trigger(AutomationTriggerKind::Github, "pull_request_opened", cx);
    });
    assert!(
        draft(&view, cx).triggers.is_empty(),
        "a disconnected forge adds nothing"
    );
    click(cx, ADD_TRIGGER);
    let shown = names(cx);
    assert!(shown.iter().any(|name| name == "Scheduled"), "{shown:?}");
    view.update(cx, |view, cx| {
        view.add_trigger(AutomationTriggerKind::Time, "hourly", cx)
    });
    let added = draft(&view, cx).triggers;
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].schedule_kind, AutomationScheduleKind::Hourly);
    assert!(!view.read_with(cx, |view, _| view.editor().expect("editor").trigger_open));
    view.update(cx, |view, cx| {
        for _ in 1..MAX_AUTOMATION_TRIGGERS {
            view.add_trigger(AutomationTriggerKind::Time, "daily", cx);
        }
        view.add_trigger(AutomationTriggerKind::Time, "weekly", cx);
    });
    assert_eq!(draft(&view, cx).triggers.len(), MAX_AUTOMATION_TRIGGERS);
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-trigger-limit").is_some(),
        "the limit names itself"
    );
    let removed = draft(&view, cx).triggers[0].id.clone();
    press(cx, &format!("trigger-remove-{removed}"));
    assert_eq!(draft(&view, cx).triggers.len(), MAX_AUTOMATION_TRIGGERS - 1);
}

#[gpui::test]
fn run_now_starts_a_manual_run_of_the_open_automation(cx: &mut TestAppContext) {
    let (view, cx, fixture) = mounted(cx);
    let id = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.id.clone()
    });
    let name = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.name.clone()
    });
    click(cx, &format!("Open {name}"));
    click(cx, RUN_NOW);
    until(cx, "the run is requested", |_| {
        !fixture.calls("automations.runNow").is_empty()
    });
    assert_eq!(fixture.calls("automations.runNow")[0]["params"]["id"], id);
    until(cx, "the run settles", |cx| !view.read(cx).running());
    click(cx, HISTORY_TAB);
    until(cx, "the manual run is listed", |cx| {
        !view.read(cx).runs().is_empty()
    });
}

#[gpui::test]
fn ac1_s53_a_new_automation_has_full_access_and_its_line_shows_only_with_it(
    cx: &mut TestAppContext,
) {
    use crate::access_picker::{ACCESS_PICKER, AccessPicked};
    use minicode_connection::minicode_protocol::sessions::RuntimeMode;
    let (view, cx, _fixture) = mounted(cx);
    click(cx, SCRATCH);
    assert_eq!(draft(&view, cx).runtime_mode, RuntimeMode::FullAccess);
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds(ACCESS_PICKER).is_some(),
        "the access control"
    );
    assert!(
        cx.debug_bounds("automation-full-access-hint").is_some(),
        "Full access says so"
    );
    let access = view.read_with(cx, |view, _| {
        view.editor().expect("an editor").access.clone()
    });
    access.update(cx, |_, cx| cx.emit(AccessPicked(RuntimeMode::Supervised)));
    minicode_launch::testing::render_frame(cx);
    assert_eq!(draft(&view, cx).runtime_mode, RuntimeMode::Supervised);
    assert_eq!(
        access.read_with(cx, |access, _| access.value()),
        RuntimeMode::Supervised,
        "the control names the access it saves"
    );
    assert!(
        cx.debug_bounds("automation-full-access-hint").is_none(),
        "the line belongs to Full access alone"
    );
}

#[gpui::test]
fn automations_shared_picker_recovers_a_failed_provider_and_updates_fallbacks(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::catalog::HARNESSES;
    use minicode_app_client::rules::models::{CatalogPhase, ModelCatalogState};
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_connection::minicode_protocol::sessions::HostModelCatalog;

    let (view, cx, fixture) = mounted(cx);
    click(cx, SCRATCH);
    let antigravity = HarnessId::new("antigravity");
    let claude = HarnessId::new("claude");
    until(cx, "machine-wide catalog settles", |cx| {
        view.read(cx)
            .catalogs
            .read(cx)
            .state(&fixture.machine.id, None)
            .is_some_and(|state| state.settled(&HARNESSES))
    });

    let failed_catalog: HostModelCatalog = serde_json::from_value(json!({
        "models": {
            "claude": [{"id": "claude:sonnet-5", "harness": "claude", "name": "Sonnet 5"}]
        },
        "errors": {
            "antigravity": "agy timed out"
        }
    }))
    .expect("synthetic mixed catalog");
    let failed_state =
        HARNESSES
            .into_iter()
            .fold(ModelCatalogState::default(), |state, harness| {
                state
                    .read(harness, &failed_catalog)
                    .expect("catalog transition")
            });
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &fixture.machine.machines,
                &fixture.machine.id,
                None,
                failed_state,
                cx,
            )
        });
    });
    cx.run_until_parked();

    assert!(
        !view
            .read_with(cx, |view, cx| view.fallback_candidates(cx))
            .iter()
            .any(|entry| entry.harness == antigravity),
        "failed Antigravity stays out of automation fallbacks before recovery"
    );
    let picker = view.read_with(cx, |view, _| {
        view.editor().expect("an editor").models.clone()
    });
    picker.update_in(cx, |picker, window, cx| {
        picker.toggle_card(window, cx);
        picker.open_beside(crate::model_picker::Submenu::Models, window, cx);
    });
    until(
        cx,
        "automation picker recovers Antigravity and refreshes fallback candidates",
        |cx| {
            let state = view
                .read(cx)
                .catalogs
                .read(cx)
                .state(&fixture.machine.id, None);
            state.is_some_and(|state| {
                state.phase(&claude) == CatalogPhase::Ready
                    && state.phase(&antigravity) == CatalogPhase::Ready
            }) && view
                .read(cx)
                .fallback_candidates(cx)
                .iter()
                .any(|entry| entry.harness == antigravity)
        },
    );
}

fn upsert_synthetic(
    view: &Entity<AutomationsView>,
    cx: &mut VisualTestContext,
    fixture: &Fixture,
    automation: AutomationUpsert,
) {
    let id = automation.id.clone();
    fixture
        .faults()
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation,
            must_exist: false,
            app: None,
        });
    until(cx, "synthetic automation listed", |cx| {
        view.read(cx)
            .rows()
            .is_some_and(|rows| rows.iter().any(|row| row.definition.id == id))
    });
}

#[gpui::test]
fn cron_triggers_show_plain_language_alongside_the_raw_expression(cx: &mut TestAppContext) {
    let (view, cx, fixture) = mounted(cx);
    let mut job = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.clone()
    });
    job.id = "holiday-cron".into();
    job.name = "Holiday check".into();
    let triggers: Vec<AutomationTrigger> = serde_json::from_value(json!([
        {"id": "xmas", "kind": "time", "event": "cron", "scheduleKind": "cron", "cron": "30 17 24,25 12 *"},
        {"id": "raw-only", "kind": "time", "event": "cron", "scheduleKind": "cron", "cron": "*/7 * * * *"}
    ]))
    .expect("synthetic cron triggers");
    minicode_app_client::rules::automations::apply_triggers(&mut job, triggers);
    upsert_synthetic(&view, cx, &fixture, job);
    click(cx, "Open Holiday check");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("trigger-cron-raw-xmas").is_some(),
        "described cron trigger displays its raw expression chip alongside the words"
    );
    assert!(
        cx.debug_bounds("trigger-cron-raw-raw-only").is_some(),
        "undescribed cron trigger displays its raw expression chip alongside Custom schedule"
    );
}

#[gpui::test]
fn long_instructions_fold_non_scrolling_and_expand_preserving_draft_and_cursor(
    cx: &mut TestAppContext,
) {
    let (view, cx, fixture) = mounted(cx);
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(520.)));
    let mut job = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.clone()
    });
    let long_prompt = (1..=18)
        .map(|n| format!("Step {n}: inspect overnight build logs and summarise regressions."))
        .collect::<Vec<_>>()
        .join("\n");
    job.id = "long-prompt-job".into();
    job.name = "Long prompt job".into();
    job.prompt = long_prompt.clone();
    upsert_synthetic(&view, cx, &fixture, job);
    click(cx, "Open Long prompt job");
    minicode_launch::testing::render_frame(cx);

    let shown = names(cx);
    assert!(
        shown.iter().any(|name| name == "Show more"),
        "long prompt starts collapsed with Show more: {shown:?}"
    );
    let preview = cx
        .debug_bounds("automation-prompt-preview")
        .expect("collapsed preview box");
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: preview.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-220.))),
        ..Default::default()
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        view.read_with(cx, |view, _| view.detail_scroll.offset().y) < gpui::px(0.),
        "wheel scrolling over collapsed instructions reaches the outer page"
    );

    view.update(cx, |view, cx| {
        view.detail_scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let collapsed_height = cx
        .debug_bounds("automation-prompt-box")
        .expect("instructions container")
        .size
        .height;

    click(cx, "Show more");
    minicode_launch::testing::render_frame(cx);
    let expanded_names = names(cx);
    assert!(
        expanded_names.iter().any(|name| name == "Show less"),
        "expanded prompt offers Show less: {expanded_names:?}"
    );
    let expanded_height = cx
        .debug_bounds("automation-prompt-box")
        .expect("expanded instructions container")
        .size
        .height;
    assert!(
        expanded_height > collapsed_height + gpui::px(60.),
        "Show more opens a noticeably larger editor ({expanded_height:?} vs {collapsed_height:?})"
    );

    click(cx, "Instructions");
    cx.simulate_keystrokes("cmd-right");
    cx.simulate_input(" EXTRA");
    cx.run_until_parked();
    let edited = draft(&view, cx).prompt;
    let cursor_before = view.read_with(cx, |view, cx| {
        view.editor()
            .expect("editor")
            .prompt
            .read(cx)
            .selection()
            .clone()
    });
    assert!(edited.contains("EXTRA"));
    assert!(view.read_with(cx, |view, _| view.editor().expect("editor").dirty));

    click(cx, "Show less");
    minicode_launch::testing::render_frame(cx);
    assert_eq!(draft(&view, cx).prompt, edited);
    assert!(view.read_with(cx, |view, _| view.editor().expect("editor").dirty));

    click(cx, "Show more");
    minicode_launch::testing::render_frame(cx);
    let cursor_after = view.read_with(cx, |view, cx| {
        view.editor()
            .expect("editor")
            .prompt
            .read(cx)
            .selection()
            .clone()
    });
    assert_eq!(
        cursor_after, cursor_before,
        "collapsing and reopening preserves cursor selection"
    );
    assert_eq!(draft(&view, cx).prompt, edited);
}

#[gpui::test]
fn short_instructions_stay_editable_and_compact_without_show_more(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    let name = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.name.clone()
    });
    click(cx, &format!("Open {name}"));
    minicode_launch::testing::render_frame(cx);
    let shown = names(cx);
    assert!(
        !shown
            .iter()
            .any(|name| name == "Show more" || name == "Show less"),
        "short prompt omits Show more/less: {shown:?}"
    );
    assert!(
        shown.iter().any(|name| name == "Instructions"),
        "short prompt stays directly editable"
    );
}

#[gpui::test]
fn archived_target_actions_fit_a_narrow_details_pane(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    let mut row = view.read_with(cx, |view, _| view.rows().expect("rows")[0].clone());
    click(cx, &format!("Open {}", row.definition.name));
    row.status =
        minicode_connection::minicode_protocol::automations::AutomationStatus::BrokenArchived;
    view.update(cx, |view, cx| view.set_rows(vec![row], cx));
    cx.simulate_resize(gpui::size(gpui::px(630.), gpui::px(850.)));
    minicode_launch::testing::render_frame(cx);
    let nodes = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("tree")
        .measurements();
    for action in [UNARCHIVE_AND_RESUME, FIX, ASK_AGENT_TO_FIX] {
        let item = nodes
            .iter()
            .find(|node| node.control.name == action)
            .expect(action);
        let [x, _, width, _] = item.bounds;
        assert!(x + width <= 630., "{action} at {x} with width {width}");
    }
}

#[gpui::test]
fn state_banners_cover_running_succeeded_and_stopped_states_from_real_runs(
    cx: &mut TestAppContext,
) {
    let (view, cx, _fixture) = mounted(cx);
    let base = view.read_with(cx, |view, _| view.rows().expect("rows")[0].clone());
    let id = base.definition.id.clone();
    let name = base.definition.name.clone();
    click(cx, &format!("Open {name}"));

    let mut running = base.clone();
    running.status = minicode_connection::minicode_protocol::automations::AutomationStatus::Running;
    running.run_in_progress = true;
    let active_run: AutomationRun = serde_json::from_value(json!({
        "id": "run-live",
        "automationId": id,
        "trigger": "manual",
        "scheduledFor": 0,
        "createdAt": 1_760_000_000_000_i64,
        "startedAt": 1_760_000_000_000_i64,
        "status": "running",
        "path": "runSession",
        "sessionId": "live-session",
        "session": { "sessionId": "live-session", "title": name, "state": "live" }
    }))
    .expect("live run");
    view.update(cx, |view, cx| {
        view.set_rows(vec![running], cx);
        view._runs = None;
        let mut queued = active_run.clone();
        queued.status = AutomationRunStatus::Waiting;
        queued.id = "queued".into();
        queued.session = None;
        queued.session_id = None;
        view.runs = vec![queued, active_run];
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-banner-A6").is_some(),
        "running state shows its banner"
    );
    let shown = names(cx);
    assert!(shown.iter().any(|n| n == "Open run"), "{shown:?}");
    assert!(shown.iter().any(|n| n == "Stop"), "{shown:?}");

    let mut ok = base.clone();
    ok.status = minicode_connection::minicode_protocol::automations::AutomationStatus::Ok;
    ok.last_run_status = Some(AutomationRunStatus::Succeeded);
    let ok_run: AutomationRun = serde_json::from_value(json!({
        "id": "run-ok",
        "automationId": id,
        "trigger": "scheduled",
        "scheduledFor": 0,
        "createdAt": 1_760_000_000_000_i64,
        "startedAt": 1_760_000_000_000_i64,
        "completedAt": 1_760_000_130_000_i64,
        "status": "succeeded",
        "path": "newSession",
        "sessionId": "ok-session",
        "session": { "sessionId": "ok-session", "title": name, "state": "live" }
    }))
    .expect("succeeded run");
    view.update(cx, |view, cx| {
        view.set_rows(vec![ok], cx);
        view._runs = None;
        view.runs = vec![ok_run];
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-banner-A8").is_some()
            || cx.debug_bounds("automation-banner-A9").is_some(),
        "succeeded state shows its banner"
    );
    let shown = names(cx);
    assert!(shown.iter().any(|n| n == "Open run"), "{shown:?}");
    assert!(!shown.iter().any(|n| n == "Stop"), "{shown:?}");

    let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = opened.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &AutomationsEvent, _| {
            sink.borrow_mut().push(event.clone());
        })
    });
    click(cx, "Open run");
    assert!(
        opened.borrow().iter().any(|event| matches!(
            event,
            AutomationsEvent::Action(AutomationAction::OpenRun { session_id, .. })
                if session_id == "ok-session"
        )),
        "Open run on the succeeded banner routes to the run session"
    );

    let mut stopped = base.clone();
    stopped.status = minicode_connection::minicode_protocol::automations::AutomationStatus::Ok;
    stopped.last_run_status = Some(AutomationRunStatus::Cancelled);
    let stopped_run: AutomationRun = serde_json::from_value(json!({
        "id": "run-stop",
        "automationId": id,
        "trigger": "manual",
        "scheduledFor": 0,
        "createdAt": 1_760_000_000_000_i64,
        "startedAt": 1_760_000_000_000_i64,
        "completedAt": 1_760_000_060_000_i64,
        "status": "cancelled",
        "path": "runSession",
        "sessionId": "stop-session",
        "session": { "sessionId": "stop-session", "title": name, "state": "live" }
    }))
    .expect("stopped run");
    view.update(cx, |view, cx| {
        view.set_rows(vec![stopped], cx);
        view._runs = None;
        view.runs = vec![stopped_run];
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-banner-A8").is_some()
            || cx.debug_bounds("automation-banner-A9").is_some(),
        "stopped state shows its banner"
    );
    let stale_run: AutomationRun = serde_json::from_value(json!({
        "id": "other-run",
        "automationId": "different-automation-id",
        "trigger": "manual",
        "scheduledFor": 0,
        "createdAt": 1_760_000_000_000_i64,
        "status": "succeeded",
        "path": "newSession",
        "sessionId": "other-session",
        "session": { "sessionId": "other-session", "title": "Other", "state": "live" }
    }))
    .expect("stale run");
    let mut never = base;
    never.status = minicode_connection::minicode_protocol::automations::AutomationStatus::Ok;
    never.last_run_status = None;
    never.last_run_at = None;
    view.update(cx, |view, cx| {
        view.set_rows(vec![never], cx);
        view._runs = None;
        view.runs = vec![stale_run];
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-banner-A8").is_none()
            && cx.debug_bounds("automation-banner-A9").is_none(),
        "stale runs from another automation never leak into the current automation's banner"
    );
}

#[gpui::test]
fn typing_past_the_long_threshold_keeps_focus_and_clicking_preview_opens_editor(
    cx: &mut TestAppContext,
) {
    let (view, cx, fixture) = mounted(cx);
    let name = view.read_with(cx, |view, _| {
        view.rows().expect("rows")[0].definition.name.clone()
    });
    click(cx, &format!("Open {name}"));
    click(cx, "Instructions");
    let long = (1..=8)
        .map(|n| format!("Line {n}: check status"))
        .collect::<Vec<_>>()
        .join("\n");
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input(&long);
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    assert!(
        view.read_with(cx, |view, _| view.editor().expect("editor").prompt_expanded),
        "typing past the threshold keeps the editor expanded instead of collapsing under the cursor"
    );
    assert!(
        names(cx).iter().any(|name| name == "Show less"),
        "typing a long prompt reveals Show less"
    );
    click(cx, "Show less");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("automation-prompt-preview").is_some(),
        "Show less folds back to the preview"
    );
    click(cx, "Edit instructions");
    minicode_launch::testing::render_frame(cx);
    assert!(
        view.read_with(cx, |view, _| view.editor().expect("editor").prompt_expanded),
        "clicking the collapsed preview expands the editor"
    );
    assert!(
        view.read_with(cx, |view, cx| {
            let prompt = &view.editor().expect("editor").prompt;
            prompt.read(cx).text().contains("Line 8")
        }),
        "draft text survives fold and click-to-edit"
    );
    let _ = fixture;
}
