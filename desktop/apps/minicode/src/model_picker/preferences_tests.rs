use super::*;
use crate::settings::flow_tests::Fixture;
use gpui::{TestAppContext, VisualTestContext};
use minicode_connection::minicode_protocol::settings::SettingsSet;
use std::time::{Duration, Instant};

fn wait(
    picker: &Entity<ModelPicker>,
    cx: &mut VisualTestContext,
    label: &str,
    ready: impl Fn(&ModelPicker, &App) -> bool,
) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if picker.read_with(cx, |picker, cx| ready(picker, cx)) {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{label}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn open<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<ModelPicker>, &'a mut VisualTestContext) {
    let (picker, cx) = cx.add_window_view(|_, cx| {
        ModelPicker::new(
            fixture.machine.clone(),
            None,
            HarnessId::new("claude"),
            "claude:sonnet-5".into(),
            cx,
        )
    });
    picker.update_in(cx, |picker, window, cx| {
        picker.open_beside(super::Submenu::Models, window, cx)
    });
    wait(&picker, cx, "initial favorites load", |picker, _| {
        picker.favorites_loaded
    });
    (picker, cx)
}

fn external(fixture: &Fixture, key: &str, value: serde_json::Value) {
    fixture.faults().call::<SettingsSet>(
        serde_json::from_value(serde_json::json!({"key": key, "value": value}))
            .expect("setting change"),
    );
}

fn subscriptions(fixture: &Fixture) -> usize {
    fixture
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame["topic"] == "settings")
        .count()
}

#[gpui::test]
fn an_open_model_menu_follows_another_devices_favorites_without_reopening(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    external(&fixture, "models.favorites", serde_json::json!([]));
    let (picker, cx) = open(&fixture, cx);
    external(
        &fixture,
        "models.favorites",
        serde_json::json!([{"harness":"claude","model":"claude:sonnet-5"}]),
    );
    wait(
        &picker,
        cx,
        "open menu receives the external favorite",
        |picker, _| picker.favorite_ids() == ["claude:sonnet-5"],
    );
    assert!(picker.read_with(cx, |picker, _| picker.is_open()));
}

#[gpui::test]
fn an_open_model_menu_follows_hidden_harnesses_and_last_used_from_the_same_feed(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (picker, cx) = open(&fixture, cx);
    external(&fixture, "models.pickerHidden", serde_json::json!(["pi"]));
    external(
        &fixture,
        "models.lastUsed",
        serde_json::json!({"harness":"pi","model":"pi:default","settingsByHarness":{}}),
    );
    wait(
        &picker,
        cx,
        "open menu receives hidden and last-used changes",
        |picker, _| {
            picker.hidden == ["pi"]
                && picker.last_used().and_then(|last| last.model.as_deref()) == Some("pi:default")
        },
    );
}

#[gpui::test]
fn an_open_model_menu_follows_external_favorites_after_its_machine_reconnects(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    external(&fixture, "models.favorites", serde_json::json!([]));
    let (picker, cx) = open(&fixture, cx);
    let faults = fixture.faults();
    faults.drop_link();
    wait(&picker, cx, "the machine disconnects", |picker, cx| {
        !matches!(
            picker.machine.status(cx),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        )
    });
    faults.call::<SettingsSet>(
        serde_json::from_value(serde_json::json!({
            "key":"models.favorites", "value":[{"harness":"claude","model":"claude:sonnet-5"}]
        }))
        .expect("external favorite"),
    );
    faults.release_link();
    wait(
        &picker,
        cx,
        "the reconnected feed carries the missed edit",
        |picker, cx| {
            matches!(
                picker.machine.status(cx),
                Some(minicode_connection::link::MachineStatus::Open { .. })
            ) && picker.favorite_ids() == ["claude:sonnet-5"]
        },
    );
    assert!(picker.read_with(cx, |picker, _| picker.is_open()));
}

#[gpui::test]
fn a_shared_favorites_failure_is_not_consumed_by_the_autosave_menu(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    external(&fixture, "models.favorites", serde_json::json!([]));
    cx.update(|cx| crate::app_menu::install(Some(fixture.machine.clone()), cx));
    let (picker, cx) = open(&fixture, cx);
    fixture.faults().send(serde_json::json!({
        "action":"fail", "method":"settings.set", "times":1,
        "error":crate::support::mock_fault::wire_error("internal", "favorite save refused")
    }));
    picker.update(cx, |picker, cx| {
        let model = picker.current(cx);
        picker.toggle_favorite(&model, cx);
    });
    wait(
        &picker,
        cx,
        "the favorite refusal belongs to the picker",
        |picker, cx| {
            let data = picker.preferences.read(cx);
            data.pending.is_empty() && data.error.is_some() && picker.preference_error.is_some()
        },
    );
    assert!(picker.read_with(cx, |picker, _| picker.favorite_ids().is_empty()));
}

#[gpui::test]
fn opening_another_picker_during_a_pending_favorite_write_keeps_the_latest_edit(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    external(&fixture, "models.favorites", serde_json::json!([]));
    let (picker, cx) = open(&fixture, cx);
    let before = subscriptions(&fixture);
    let other = cx.new(|cx| {
        ModelPicker::new(
            fixture.machine.clone(),
            None,
            HarnessId::new("claude"),
            "claude:sonnet-5".into(),
            cx,
        )
    });
    other.update(cx, |picker, cx| picker.read_settings(cx));
    wait(&other, cx, "second picker loads", |picker, _| {
        picker.favorites_loaded
    });
    fixture
        .faults()
        .send(serde_json::json!({"action":"hold","method":"settings.set", "match":{"key":"models.favorites"}}));
    picker.update(cx, |picker, cx| {
        let model = picker.current(cx);
        picker.toggle_favorite(&model, cx);
    });
    external(&fixture, "models.pickerHidden", serde_json::json!(["pi"]));
    other.update(cx, |picker, cx| picker.read_settings(cx));
    cx.run_until_parked();
    assert_eq!(
        other.read_with(cx, |picker, _| picker.favorite_ids()),
        ["claude:sonnet-5"],
        "a read while a write is pending must not replace the optimistic shared value"
    );
    other.update(cx, |picker, cx| {
        let model = picker.current(cx);
        picker.toggle_favorite(&model, cx);
    });
    fixture
        .faults()
        .send(serde_json::json!({"action":"release","method":"settings.set"}));
    wait(
        &other,
        cx,
        "both pickers settle to the accepted edit",
        |picker, cx| {
            picker.favorite_ids().is_empty()
                && !picker
                    .preferences
                    .read(cx)
                    .pending
                    .contains("models.favorites")
        },
    );
    let saved: Vec<_> = fixture
        .calls("settings.set")
        .into_iter()
        .filter(|call| call["params"]["key"] == "models.favorites")
        .map(|call| call["params"]["value"].clone())
        .collect();
    assert_eq!(
        saved,
        [
            serde_json::json!([{"harness":"claude","model":"claude:sonnet-5"}]),
            serde_json::json!([])
        ]
    );
    assert_eq!(
        subscriptions(&fixture),
        before,
        "another picker and its reads reuse the settings-page feed"
    );
}
