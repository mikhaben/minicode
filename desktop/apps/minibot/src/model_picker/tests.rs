use std::cell::RefCell;
use std::rc::Rc;

use gpui::TestAppContext;
use serde_json::json;

use super::*;

fn catalog() -> HostModelCatalog {
    serde_json::from_value(json!({
        "models": {
            "claude": [{ "id": "opus", "name": "Claude Opus 5.5", "harness": "claude",
                "settings": [{ "id": "effort", "label": "Effort", "kind": "select", "value": "high",
                    "options": [{ "value": "low", "label": "Low" }, { "value": "high", "label": "High" }] }] }],
            "codex": [{ "id": "gpt", "name": "GPT", "harness": "codex", "settings": [] }]
        },
        "errors": {}
    }))
    .expect("a synthetic catalog")
}

fn picker(cx: &mut TestAppContext, harnesses: &[&str], model: &str) -> Entity<ModelPicker> {
    let harnesses: Vec<HarnessId> = harnesses.iter().map(|name| HarnessId::new(name)).collect();
    let (harness, model) = model.split_once('/').expect("harness/model");
    let choice = ModelChoice {
        harness: HarnessId::new(harness),
        model: model.to_owned(),
        values: BTreeMap::new(),
    };
    cx.new(|cx| {
        let mut picker = ModelPicker::new("test", Side::Top, cx);
        picker.set_models(&catalog(), &harnesses, cx);
        picker.set_choice(Some(choice), cx);
        picker
    })
}

#[gpui::test]
fn the_face_names_the_model_without_claudes_prefix_and_shows_its_default_effort(
    cx: &mut TestAppContext,
) {
    let picker = picker(cx, &["claude", "codex"], "claude/opus");
    let face = picker
        .read_with(cx, |picker, _| picker.face())
        .expect("a face");
    assert_eq!(face.name, "Opus 5.5");
    assert_eq!(face.effort.map(|(label, _)| label).as_deref(), Some("High"));
    assert_eq!(face.label, "Opus 5.5, High");
}

#[gpui::test]
fn an_unlisted_model_keeps_a_readable_name_instead_of_vanishing(cx: &mut TestAppContext) {
    let picker = picker(cx, &["claude"], "claude/claude:retired");
    let face = picker
        .read_with(cx, |picker, _| picker.face())
        .expect("a face");
    assert_eq!(face.name, "retired");
}

#[gpui::test]
fn the_browser_opens_on_the_current_models_harness_and_a_hidden_one_falls_to_the_first(
    cx: &mut TestAppContext,
) {
    let current = picker(cx, &["claude", "codex"], "codex/gpt");
    assert_eq!(
        current.read_with(cx, |picker, _| picker.shown_tab()),
        Some(HarnessId::new("codex"))
    );
    let hidden = picker(cx, &["claude"], "codex/gpt");
    assert_eq!(
        hidden.read_with(cx, |picker, _| picker.shown_tab()),
        Some(HarnessId::new("claude"))
    );
}

#[gpui::test]
fn changing_a_setting_sends_every_held_value_and_shows_it_at_once(cx: &mut TestAppContext) {
    let picker = picker(cx, &["claude"], "claude/opus");
    let sent = Rc::new(RefCell::new(Vec::new()));
    let seen = sent.clone();
    cx.update(|cx| {
        cx.subscribe(&picker, move |_, event: &ModelPickerEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    picker.update(cx, |picker, cx| {
        picker.set_choice(
            Some(ModelChoice {
                harness: HarnessId::new("claude"),
                model: "opus".into(),
                values: BTreeMap::from([("tone".to_owned(), "dry".to_owned())]),
            }),
            cx,
        );
        picker.set_setting("effort", "low", cx);
    });
    cx.run_until_parked();
    assert_eq!(
        sent.borrow().as_slice(),
        [ModelPickerEvent::Settings(BTreeMap::from([
            ("effort".to_owned(), "low".to_owned()),
            ("tone".to_owned(), "dry".to_owned()),
        ]))]
    );
    let face = picker
        .read_with(cx, |picker, _| picker.face())
        .expect("a face");
    assert_eq!(face.effort.map(|(label, _)| label).as_deref(), Some("Low"));
}

#[gpui::test]
fn a_disabled_picker_does_not_open(cx: &mut TestAppContext) {
    let picker = picker(cx, &["claude"], "claude/opus");
    let window = cx.add_window(|_, _| gpui::Empty);
    window
        .update(cx, |_, window, cx| {
            picker.update(cx, |picker, cx| {
                picker.set_enabled(false, cx);
                picker.toggle(window, cx);
            })
        })
        .expect("the window is open");
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
}
