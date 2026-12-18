use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext, Entity, FocusHandle, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, div, prelude::*, px,
};
use minicode_app_client::rules::models::ModelCatalogState;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::AnchorSlot;
use minicode_ui::type_scale::TypeScaled;

use super::{ModelPicker, ModelPickerEvent, Submenu};
use crate::composer::test_keys::{activate, tab_to};
use crate::machine::Machine;

struct Host {
    picker: Entity<ModelPicker>,
    restore: FocusHandle,
    button: AnchorSlot,
    card: AnchorSlot,
}

impl Render for Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .root_type()
            .on_key_down(minicode_ui::focus::traverse)
            .size_full()
            .relative()
            .child(
                div()
                    .absolute()
                    .top(px(40.))
                    .left(px(20.))
                    .w(px(260.))
                    .h(px(220.))
                    .track_focus(&self.restore)
                    .child(self.button.probe())
                    .child(self.card.probe()),
            )
            .child(self.picker.clone())
    }
}

fn synthetic() -> serde_json::Value {
    serde_json::json!([{"id": "claude:synthetic", "harness": "claude", "name": "Synthetic"}])
}

fn many_models() -> serde_json::Value {
    let mut models = vec![
        serde_json::json!({"id": "claude:synthetic", "harness": "claude", "name": "Synthetic"}),
    ];
    models.extend((0..30).map(|index| {
        serde_json::json!({"id": format!("claude:extra-{index:02}"), "harness": "claude", "name": format!("Extra {index:02}")})
    }));
    serde_json::Value::Array(models)
}

fn open_with(
    models: serde_json::Value,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    let runtime = minicode_connection::runtime().expect("runtime");
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let restore = cx.focus_handle();
        let (button, card) = (AnchorSlot::default(), AnchorSlot::default());
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let harness = HarnessId::new("claude");
        let picker = cx.new(|cx| {
            let mut picker = ModelPicker::new(
                Machine {
                    machines: machines.clone(),
                    id: MachineId::local(),
                },
                None,
                harness,
                "claude:synthetic".into(),
                cx,
            );
            picker.restore_focus_to(restore.clone());
            picker.attach(button.clone(), card.clone());
            picker
        });
        let catalog = serde_json::from_value(serde_json::json!({
            "models": {"claude": models}, "errors": {"antigravity": "Antigravity isn't signed in on this machine."}
        }))
        .expect("catalog");
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &machines,
                &MachineId::local(),
                None,
                ModelCatalogState::default()
                    .read(harness, &catalog)
                    .expect("catalog state")
                    .read(HarnessId::new("antigravity"), &catalog)
                    .expect("failed catalog state"),
                cx,
            )
        });
        Host {
            picker,
            restore,
            button,
            card,
        }
    });
    host.update_in(cx, |host, window, cx| window.focus(&host.restore, cx));
    cx.run_until_parked();
    (host, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn open_list(host: &Entity<Host>, cx: &mut VisualTestContext) -> Entity<ModelPicker> {
    let picker = host.read_with(cx, |host, _| host.picker.clone());
    picker.update_in(cx, |picker, window, cx| {
        picker.open_beside(Submenu::Models, window, cx)
    });
    draw(cx);
    assert!(
        cx.debug_bounds("model-flyout").is_some(),
        "the model list opens beside the card"
    );
    picker
}

fn star(cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    cx.debug_bounds("model-star-claude:synthetic")
        .expect("the row's star")
        .center()
}

#[gpui::test]
fn an_unavailable_harness_stays_out_of_the_picker_until_its_catalog_returns(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open_with(synthetic(), cx);
    let picker = open_list(&host, cx);
    assert!(cx.debug_bounds("model-row-claude:synthetic").is_some());
    assert!(cx.debug_bounds("model-tab-pi").is_none());
    assert!(cx.debug_bounds("model-tab-antigravity").is_none());
    cx.update(|_, cx| {
        let picker = picker.read(cx);
        let machine = picker.machine.clone();
        let recovered = serde_json::from_value(serde_json::json!({
            "models": {"antigravity": [{"id": "antigravity:gemini", "name": "Gemini", "harness": "antigravity"}]},
            "errors": {}
        })).expect("recovered models");
        let state = picker.state(cx).expect("catalog state").read(HarnessId::new("antigravity"), &recovered).expect("updated catalog");
        picker.catalogs.clone().update(cx, |catalogs, cx| {
            catalogs.set_state(&machine.machines, &machine.id, None, state, cx)
        });
    });
    draw(cx);
    assert!(cx.debug_bounds("model-tab-antigravity").is_some());
}

#[gpui::test]
fn a_star_the_machine_refuses_does_not_stay_lit_and_the_list_names_the_refusal(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open_with(synthetic(), cx);
    let picker = open_list(&host, cx);
    let star = star(cx);
    picker.update(cx, |picker, _| picker.favorites_loaded = true);
    cx.simulate_click(star, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        picker.read_with(cx, |picker, _| picker.favorites.is_empty()),
        "a refused favorite must roll back to the confirmed list"
    );
    assert!(
        picker.read_with(cx, |picker, _| picker.preference_error.is_some()),
        "the refusal must not be silent"
    );
    draw(cx);
    assert!(cx.debug_bounds("model-preference-error").is_some());
}

#[gpui::test]
fn a_star_before_the_machines_favorites_load_cannot_overwrite_them(cx: &mut TestAppContext) {
    let (host, cx) = open_with(synthetic(), cx);
    let picker = open_list(&host, cx);
    let star = star(cx);
    cx.simulate_click(star, gpui::Modifiers::none());
    cx.run_until_parked();
    picker.read_with(cx, |picker, cx| {
        assert!(
            picker.favorites.is_empty(),
            "an unloaded list must not become just this star"
        );
        assert!(
            picker.preferences.read(cx).pending.is_empty(),
            "no write may replace the machine's real favorites"
        );
        assert!(
            picker
                .preference_error
                .as_ref()
                .is_some_and(|error| error.contains("loaded")),
            "the list says why the star did nothing"
        );
    });
}

#[gpui::test]
fn the_list_beside_the_card_shows_a_failed_preference_read(cx: &mut TestAppContext) {
    let (host, cx) = open_with(synthetic(), cx);
    let picker = open_list(&host, cx);
    picker.update(cx, |picker, cx| picker.read_settings(cx));
    draw(cx);
    assert!(
        picker.read_with(cx, |picker, _| picker.preference_error.is_some()),
        "a failed favorites read must not look like an empty list"
    );
    assert!(cx.debug_bounds("model-preference-error").is_some());
}

#[gpui::test]
fn arrowing_down_the_list_beside_the_card_keeps_the_highlighted_row_in_view(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open_with(many_models(), cx);
    open_list(&host, cx);
    let list = cx.debug_bounds("model-list").expect("the model list");
    for _ in 0..25 {
        cx.simulate_keystrokes("down");
    }
    draw(cx);
    let row = cx
        .debug_bounds("model-row-claude:extra-24")
        .expect("the highlighted row is drawn");
    assert!(
        row.top() >= list.top() && row.bottom() <= list.bottom(),
        "the highlight scrolled out of the list: {row:?} outside {list:?}"
    );
}

#[gpui::test]
fn enter_after_arrowing_from_a_focused_row_picks_the_highlight_not_the_focused_row(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open_with(many_models(), cx);
    cx.update(|window, _| window.activate_window());
    let picker = host.read_with(cx, |host, _| host.picker.clone());
    let selected = Rc::new(RefCell::new(Vec::new()));
    let observed = selected.clone();
    cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &ModelPickerEvent, _| {
            if let ModelPickerEvent::Model { model, .. } = event {
                observed.borrow_mut().push(model.clone());
            }
        })
        .detach();
    });
    open_list(&host, cx);
    tab_to("Synthetic, Claude Code", cx);
    cx.simulate_keystrokes("down");
    activate("enter", cx);
    assert_eq!(
        *selected.borrow(),
        ["claude:extra-00"],
        "Enter must choose the arrowed highlight, not the stale focused row"
    );
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
    host.update_in(cx, |host, window, _| {
        assert!(
            host.restore.is_focused(window),
            "focus returns to the card's button"
        );
    });
}
