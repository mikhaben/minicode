use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, point, px};
use minibot_native::settings::DefaultModel;
use minibot_native::settings::engine::{Engine, EngineEvent};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{AgentModel, HostModelCatalog};
use minicode_connection::minicode_protocol::settings::FallbackModel;
use minicode_theme::MiniMode;
use minicode_ui::effort_rail::EFFORT_RAIL;

#[gpui::test]
fn moving_one_backup_preserves_the_other_models_and_their_settings(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let backups: Vec<FallbackModel> = serde_json::from_value(serde_json::json!([
        {"harness":"pi","model":"a","modelSettings":{"thinking":"high"}},
        {"harness":"codex","model":"b"},
        {"harness":"claude","model":"c"}
    ]))
    .expect("synthetic backups");
    let received = Rc::new(RefCell::new(Vec::new()));
    let output = received.clone();
    let (engine, cx) = cx.add_window_view(|_, cx| {
        let mut engine = Engine::new(cx);
        engine.backups = backups;
        engine.catalog = serde_json::from_value(serde_json::json!({"models": {
            "codex": [{"id":"b","harness":"codex","name":"B"}],
            "claude": [{"id":"c","harness":"claude","name":"C"}]
        }, "errors":{"pi":"Synthetic Pi catalog failure"}}))
        .expect("synthetic available models");
        engine.harnesses = vec![HarnessId::new("codex"), HarnessId::new("claude")];
        engine.catalog_loaded = true;
        engine.settings_loaded = true;
        engine.model = Some(
            serde_json::from_value(serde_json::json!({"id":"a","harness":"pi","name":"A"}))
                .expect("synthetic model"),
        );
        engine
    });
    cx.update(|_, cx| {
        cx.subscribe(&engine, move |_, event: &EngineEvent, _| {
            if let EngineEvent::Backups(backups) = event {
                *output.borrow_mut() = backups.clone();
            }
        })
        .detach()
    });
    cx.run_until_parked();
    let more = cx.debug_bounds("backup-more-1").expect("backup actions");
    cx.simulate_click(more.center(), Modifiers::none());
    assert!(
        cx.debug_bounds("backup-1-model-card").is_none(),
        "the actions button does not open the model card"
    );
    assert!(
        cx.debug_bounds("backup-change-1").is_none(),
        "changing the model is the row's own job"
    );
    let button = cx.debug_bounds("backup-up-1").expect("Move up action");
    cx.simulate_click(button.center(), Modifiers::none());
    let result = received.borrow();
    assert_eq!(
        result
            .iter()
            .map(|backup| backup.model.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "c", "b"]
    );
    assert_eq!(
        result[0].model_settings.get("thinking").map(String::as_str),
        Some("high")
    );
}

#[gpui::test]
fn an_unready_engine_never_shows_an_empty_usable_model_list(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (engine, cx) = cx.add_window_view(|_, cx| {
        let mut engine = Engine::new(cx);
        engine.unavailable = Some("Finish setting up Pip first".into());
        engine
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("engine-unavailable").is_some());
    assert!(cx.debug_bounds("same-as-mini").is_none());
    engine.update(cx, |engine, cx| {
        engine.unavailable = None;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("engine-reading").is_some());
}

#[gpui::test]
fn a_catalog_success_does_not_hide_a_settings_read_failure(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut engine = Engine::new(cx);
        engine.catalog_loaded = true;
        engine.settings_error = Some("Synthetic settings failure".into());
        engine
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("engine-unavailable").is_some());
    assert!(cx.debug_bounds("engine-reading").is_none());
    assert!(cx.debug_bounds("same-as-mini").is_none());
}

fn listed_engine(
    cx: &mut TestAppContext,
    pinned: bool,
) -> (
    gpui::Entity<Engine>,
    &mut gpui::VisualTestContext,
    Rc<RefCell<Vec<EngineEvent>>>,
) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let listed: AgentModel = serde_json::from_value(serde_json::json!({"id":"a","harness":"pi","name":"Listed A","settings":[{"id":"thinking","kind":"select","label":"Thinking","value":"low","options":[{"value":"low","label":"Low"},{"value":"high","label":"High"}]}]})).expect("synthetic model");
    let session_only: AgentModel =
        serde_json::from_value(serde_json::json!({"id":"a","harness":"pi","name":"a"}))
            .expect("synthetic fallback");
    let received = Rc::new(RefCell::new(Vec::new()));
    let output = received.clone();
    let (engine, cx) = cx.add_window_view(move |_, cx| {
        let mut engine = Engine::new(cx);
        engine.catalog_loaded = true;
        engine.settings_loaded = true;
        engine.model = Some(session_only);
        engine.pinned = pinned.then(|| DefaultModel {
            harness: HarnessId::new("pi"),
            model: "a".into(),
            model_settings: Default::default(),
        });
        engine.harnesses = vec![HarnessId::new("pi")];
        engine.catalog = HostModelCatalog {
            models: [(HarnessId::new("pi"), vec![listed])].into_iter().collect(),
            errors: Default::default(),
        };
        engine
    });
    cx.update(|_, cx| {
        cx.subscribe(&engine, move |_, event: &EngineEvent, _| {
            output.borrow_mut().push(event.clone())
        })
        .detach()
    });
    cx.run_until_parked();
    (engine, cx, received)
}

#[gpui::test]
fn reusing_the_last_model_shows_only_the_toggle_and_no_effort_row(cx: &mut TestAppContext) {
    let (_, cx, _) = listed_engine(cx, false);
    assert!(cx.debug_bounds("use-last-used").is_some());
    assert!(cx.debug_bounds("engine-model").is_none());
    assert!(cx.debug_bounds("engine-effort").is_none());
    assert!(cx.debug_bounds("effort-false").is_none());
}

#[gpui::test]
fn the_default_row_names_the_listed_model_with_its_effort_in_one_row(cx: &mut TestAppContext) {
    let (engine, cx, _) = listed_engine(cx, true);
    assert!(cx.debug_bounds("engine-model").is_some());
    assert!(cx.debug_bounds("engine-effort").is_none());
    let face = cx.update(|_, cx| engine.read(cx).main_picker().read(cx).face());
    let face = face.expect("the default row has a face");
    assert_eq!(
        face.name, "Listed A",
        "the catalog's name, not the session id"
    );
    assert_eq!(
        face.effort.map(|(label, _)| label).as_deref(),
        Some("Low"),
        "the effort shows in the same row"
    );
}

#[gpui::test]
fn the_default_rows_effort_rail_sends_the_picked_level(cx: &mut TestAppContext) {
    let (_, cx, received) = listed_engine(cx, true);
    let row = cx.debug_bounds("engine-model").expect("the default row");
    cx.simulate_click(row.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("engine-model-model-card").is_some());
    let rail = cx.debug_bounds(EFFORT_RAIL).expect("the effort rail");
    cx.simulate_click(
        point(rail.right() - px(4.), rail.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(matches!(
        received.borrow().as_slice(),
        [EngineEvent::Settings { side: false, values }]
            if values.get("thinking").map(String::as_str) == Some("high")
    ));
}

#[gpui::test]
fn add_backup_opens_the_model_list_and_a_pick_adds_it(cx: &mut TestAppContext) {
    let (_, cx, received) = listed_engine(cx, false);
    let add = cx.debug_bounds("add-backup").expect("Add backup model");
    cx.simulate_click(add.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("add-backup-model-browser").is_some());
    let model = cx
        .debug_bounds("add-backup-model-a")
        .expect("the listed model");
    cx.simulate_click(model.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(matches!(
        received.borrow().as_slice(),
        [EngineEvent::Backups(backups)] if backups.len() == 1 && backups[0].model == "a"
    ));
}
