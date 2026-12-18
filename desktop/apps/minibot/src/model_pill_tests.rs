use gpui::{Modifiers, TestAppContext, VisualTestContext};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_theme::MiniMode;
use minicode_ui::effort_rail::EFFORT_RAIL;
use serde_json::json;

use super::*;
use crate::live::Status;
use crate::session_agent::tests::options;

fn sonnet_with_effort_and_fast() -> minicode_connection::minicode_protocol::sessions::AgentModel {
    serde_json::from_value(json!({
        "id": "sonnet", "name": "Claude Sonnet 5.5", "harness": "claude",
        "settings": [
            { "id": "effort", "label": "Effort", "kind": "select", "value": "high",
              "options": [{ "value": "low", "label": "Low" }, { "value": "high", "label": "High" },
                          { "value": "max", "label": "Max" }] },
            { "id": "fast", "label": "Fast", "kind": "select", "value": "false",
              "options": [{ "value": "false", "label": "Off" }, { "value": "true", "label": "On" }] }
        ]
    }))
    .expect("a synthetic model")
}

fn pill(cx: &mut TestAppContext) -> (Entity<ModelPill>, &mut VisualTestContext) {
    cx.update(|cx| crate::app::apply_theme(MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.profile = Some(
            serde_json::from_value(json!({
                "name": "Pip", "shape": "round", "color": "mint", "tone": "warm", "keepInMind": "",
                "onboarded": true, "updatedAt": 1,
                "home": { "sessionId": "home-1", "projectId": "p-home", "cwd": "/synthetic" }
            }))
            .expect("a synthetic profile"),
        );
        live.home = Some(
            serde_json::from_value(json!({
                "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0,
                "status": "idle",
                "session": { "id": "home-1", "title": "Pip", "cwd": "/synthetic", "harness": "claude",
                    "model": "sonnet", "modelSettings": { "effort": "max" }, "runtimeMode": "supervised",
                    "blocks": [] }
            }))
            .expect("a synthetic home session"),
        );
    });
    let (pill, cx) = cx.add_window_view(move |_, cx| ModelPill::new(live, cx));
    cx.update(|_, cx| {
        let agent = pill.read(cx).agent.clone();
        let mut ready = options();
        if let Some(models) = ready.catalog.models.get_mut(&HarnessId::new("claude")) {
            models.retain(|model| model.id != "sonnet");
            models.push(sonnet_with_effort_and_fast());
        }
        agent.update(cx, |agent, cx| agent.ready(ready, cx));
    });
    cx.run_until_parked();
    (pill, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn an_unavailable_harness_rejoins_mini_model_tabs_after_recovery(cx: &mut TestAppContext) {
    let (pill, cx) = pill(cx);
    let antigravity = HarnessId::new("antigravity");
    let mut catalog = options().catalog;
    catalog.models.insert(
        antigravity,
        vec![
            serde_json::from_value(json!({
                "id": "gemini", "name": "Gemini", "harness": "antigravity"
            }))
            .expect("a synthetic Gemini model"),
        ],
    );
    catalog
        .errors
        .insert(antigravity, "Sign in to Antigravity".into());
    let set = |catalog: &_, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let agent = pill.read(cx).agent.clone();
            let ready = minicode_minibot_logic::rules::agent_options::agent_options(
                &Default::default(),
                catalog,
            );
            agent.update(cx, |agent, cx| agent.ready(ready, cx));
        })
    };
    set(&catalog, cx);
    cx.run_until_parked();
    click(cx, PILL);
    click(cx, "composer-card-model");
    assert!(cx.debug_bounds("composer-model-list-empty").is_none());
    assert!(cx.debug_bounds("composer-tab-pi").is_none());
    assert!(cx.debug_bounds("composer-tab-antigravity").is_none());
    catalog.errors.clear();
    set(&catalog, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-tab-antigravity").is_some());
}

#[gpui::test]
fn the_pill_names_the_model_and_its_effort_and_opens_the_card_first(cx: &mut TestAppContext) {
    let (_pill, cx) = pill(cx);
    assert!(
        cx.debug_bounds("model-pill-effort").is_some(),
        "the pill shows the effort beside the model"
    );
    click(cx, PILL);
    assert!(cx.debug_bounds("composer-model-card").is_some());
    assert!(cx.debug_bounds("composer-card-effort").is_some());
    assert!(cx.debug_bounds(EFFORT_RAIL).is_some(), "effort is a rail");
    assert!(
        cx.debug_bounds("composer-card-fast").is_some(),
        "a model with a fast setting offers the fast-mode bolt"
    );
    assert!(
        cx.debug_bounds("composer-model-browser").is_none(),
        "the model list opens from the card's model name"
    );
}

#[gpui::test]
fn the_pill_is_named_by_the_full_catalog_name_not_the_shortened_face(cx: &mut TestAppContext) {
    let (pill, cx) = pill(cx);
    let name = cx.update(|_, cx| accessible_name(pill.read(cx).picker.read(cx)));
    assert_eq!(name.as_ref(), "Model: Claude Sonnet 5.5");
}

#[gpui::test]
fn the_fast_bolt_sends_the_models_fast_setting(cx: &mut TestAppContext) {
    let (pill, cx) = pill(cx);
    click(cx, PILL);
    click(cx, "composer-card-fast");
    let face = cx.update(|_, cx| pill.read(cx).picker.read(cx).face());
    assert!(
        face.is_some_and(|face| face.fast),
        "turning fast on holds the model's on value"
    );
}

#[gpui::test]
fn the_model_list_groups_by_harness_without_favorites(cx: &mut TestAppContext) {
    let (_pill, cx) = pill(cx);
    click(cx, PILL);
    click(cx, "composer-card-model");
    assert!(cx.debug_bounds("composer-model-browser").is_some());
    assert!(cx.debug_bounds("composer-tab-claude").is_some());
    assert!(cx.debug_bounds("composer-tab-codex").is_some());
    assert!(
        cx.debug_bounds("composer-model-opus").is_some(),
        "the current model's harness opens"
    );
    assert!(cx.debug_bounds("composer-model-gpt").is_none());
    assert!(cx.debug_bounds("model-favorites").is_none());
    assert!(cx.debug_bounds("composer-tab-favorites").is_none());
    click(cx, "composer-tab-codex");
    assert!(cx.debug_bounds("composer-model-gpt").is_some());
    assert!(cx.debug_bounds("composer-model-opus").is_none());
}

#[gpui::test]
fn picking_another_harness_asks_before_switching(cx: &mut TestAppContext) {
    let (pill, cx) = pill(cx);
    cx.simulate_a11y_activation();
    click(cx, PILL);
    click(cx, "composer-card-model");
    click(cx, "composer-tab-codex");
    click(cx, "composer-model-gpt");
    assert!(
        cx.debug_bounds("composer-model-card").is_none(),
        "picking closes the picker"
    );
    assert!(cx.debug_bounds("confirm-model-switch").is_some());
    crate::dialog_audit::assert_dialog_buttons(cx, "model switch");
    click(cx, "cancel-model-switch");
    assert!(cx.debug_bounds("confirm-model-switch").is_none());
    let switching = cx.update(|_, cx| pill.read(cx).agent.read(cx).switching.clone());
    assert_eq!(switching, None);
}

#[gpui::test]
fn the_in_chat_setting_can_hide_the_pill(cx: &mut TestAppContext) {
    let (_pill, cx) = pill(cx);
    assert!(cx.debug_bounds(PILL).is_some());
    cx.update(|_, cx| cx.set_global(ShowModelPicker(false)));
    cx.run_until_parked();
    assert!(cx.debug_bounds(PILL).is_none());
}
