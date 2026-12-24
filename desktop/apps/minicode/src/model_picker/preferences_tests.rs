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

fn harness_list_calls(fixture: &Fixture, project_id: &str, harness: &str) -> usize {
    fixture
        .calls("models.list")
        .into_iter()
        .filter(|call| {
            call["params"]["projectId"].as_str() == Some(project_id)
                && call["params"]["harnesses"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry.as_str() == Some(harness)))
        })
        .count()
}

#[gpui::test]
fn reopening_the_picker_recovers_a_failed_provider_without_flickering_or_hammering_healthy_and_hidden_ones(
    cx: &mut TestAppContext,
) {
    use crate::new_session::NewSession;
    use minicode_app_client::rules::composer_action::ComposerPrimaryAction;
    use minicode_app_client::rules::models::CatalogPhase;

    let fixture = Fixture::new(cx);
    external(&fixture, "models.pickerHidden", serde_json::json!(["pi"]));
    let faults = fixture.faults();
    faults.send(serde_json::json!({
        "action": "fail",
        "method": "models.list",
        "times": 1,
        "match": { "projectId": "project-atlas", "harnesses": ["antigravity"] },
        "error": crate::support::mock_fault::wire_error("unavailable", "agy timed out"),
    }));
    faults.send(serde_json::json!({
        "action": "fail",
        "method": "models.list",
        "times": 3,
        "match": { "projectId": "project-atlas", "harnesses": ["pi"] },
        "error": crate::support::mock_fault::wire_error("unavailable", "pi failed"),
    }));
    let (draft, cx) = cx.add_window_view(|_, cx| {
        NewSession::new(
            fixture.machine.clone(),
            "Mac".into(),
            Some("project-atlas".into()),
            "/Users/demo/code/atlas-api".into(),
            cx,
        )
    });
    let antigravity = HarnessId::new("antigravity");
    let pi = HarnessId::new("pi");
    let claude = HarnessId::new("claude");
    let codex = HarnessId::new("codex");
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = draft.read_with(cx, |draft, cx| {
            let Some(picker) = draft.composer().read(cx).model_picker() else {
                return false;
            };
            let picker = picker.read(cx);
            let Some(state) = picker.state(cx) else {
                return false;
            };
            draft.start().is_some()
                && picker.favorites_loaded
                && picker.hidden == ["pi"]
                && state.phase(&claude) == CatalogPhase::Ready
                && state.phase(&codex) == CatalogPhase::Ready
                && state.phase(&antigravity) == CatalogPhase::Failed
                && state.phase(&pi) == CatalogPhase::Failed
        });
        if ready {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "initial mixed-provider NewSession catalog did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let (picker, healthy_start) = draft.update(cx, |draft, cx| {
        draft
            .composer()
            .update(cx, |composer, cx| composer.set_text("ship it", cx));
        assert_eq!(
            draft.composer().read(cx).primary_action(cx),
            ComposerPrimaryAction::Send
        );
        let picker = draft
            .composer()
            .read(cx)
            .model_picker()
            .expect("draft model picker")
            .clone();
        let harnesses = picker.read(cx).harnesses(cx);
        assert!(harnesses.contains(&claude));
        assert!(!harnesses.contains(&antigravity));
        assert!(!harnesses.contains(&pi));
        (picker, draft.start().expect("healthy start").clone())
    });

    let claude_before = harness_list_calls(&fixture, "project-atlas", "claude");
    let codex_before = harness_list_calls(&fixture, "project-atlas", "codex");
    let pi_before = harness_list_calls(&fixture, "project-atlas", "pi");
    let agy_before = harness_list_calls(&fixture, "project-atlas", "antigravity");

    faults.send(serde_json::json!({
        "action": "hold",
        "method": "models.list",
        "match": { "projectId": "project-atlas", "harnesses": ["antigravity"] },
    }));
    picker.update_in(cx, |picker, window, cx| {
        picker.toggle_card(window, cx);
        picker.open_beside(super::Submenu::Models, window, cx);
    });
    let started = Instant::now();
    while harness_list_calls(&fixture, "project-atlas", "antigravity") <= agy_before {
        cx.run_until_parked();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "reopening the picker did not retry the failed Antigravity catalog"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    draft.read_with(cx, |draft, cx| {
        assert_eq!(
            draft.start(),
            Some(&healthy_start),
            "healthy New Chat selection must not flicker while a failed provider retries"
        );
        assert_eq!(
            draft.composer().read(cx).primary_action(cx),
            ComposerPrimaryAction::Send,
            "Send must stay enabled while a failed provider retries"
        );
    });

    picker.update_in(cx, |picker, window, cx| {
        picker.close_card(false, window, cx);
        picker.toggle_card(window, cx);
        picker.open_beside(super::Submenu::Models, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "antigravity"),
        agy_before + 1,
        "reopening while recovery is in flight must coalesce instead of hammering"
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "claude"),
        claude_before,
        "healthy Claude catalog must not reload on picker reopen"
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "codex"),
        codex_before,
        "healthy Codex catalog must not reload on picker reopen"
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "pi"),
        pi_before,
        "hidden Pi catalog must not be probed on picker reopen"
    );

    faults.send(serde_json::json!({
        "action": "release",
        "method": "models.list",
        "match": { "projectId": "project-atlas", "harnesses": ["antigravity"] },
    }));
    wait(
        &picker,
        cx,
        "Antigravity recovers and appears in the picker",
        |picker, cx| {
            picker
                .state(cx)
                .is_some_and(|state| state.phase(&antigravity) == CatalogPhase::Ready)
                && picker.harnesses(cx).contains(&antigravity)
        },
    );
    draft.read_with(cx, |draft, cx| {
        assert_eq!(draft.start(), Some(&healthy_start));
        assert!(!picker.read(cx).harnesses(cx).contains(&pi));
    });
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "claude"),
        claude_before
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "codex"),
        codex_before
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "pi"),
        pi_before
    );
}

#[gpui::test]
fn repeated_picker_reopens_throttle_a_persistently_failing_provider_until_backoff_elapses(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::models::CatalogPhase;

    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({
        "action": "fail",
        "method": "models.list",
        "times": 1,
        "match": { "projectId": "project-atlas", "harnesses": ["antigravity"] },
        "error": crate::support::mock_fault::wire_error("unavailable", "agy fail 1"),
    }));
    faults.send(serde_json::json!({
        "action": "fail",
        "method": "models.list",
        "times": 1,
        "match": { "projectId": "project-atlas", "harnesses": ["antigravity"] },
        "error": crate::support::mock_fault::wire_error("unavailable", "agy fail 2"),
    }));
    let (picker, cx) = cx.add_window_view(|_, cx| {
        ModelPicker::new(
            fixture.machine.clone(),
            Some("project-atlas".into()),
            HarnessId::new("claude"),
            "claude:sonnet-5".into(),
            cx,
        )
    });
    let antigravity = HarnessId::new("antigravity");
    wait(
        &picker,
        cx,
        "initial Antigravity failure settles",
        |picker, cx| {
            picker.state(cx).is_some_and(|state| {
                state.read_errors.get(&antigravity).map(String::as_str) == Some("agy fail 1")
            })
        },
    );
    let after_initial = harness_list_calls(&fixture, "project-atlas", "antigravity");

    picker.update_in(cx, |picker, window, cx| {
        picker.toggle_card(window, cx);
        picker.open_beside(super::Submenu::Models, window, cx);
    });
    wait(
        &picker,
        cx,
        "first picker reopen attempts recovery immediately",
        |picker, cx| {
            picker.state(cx).is_some_and(|state| {
                state.read_errors.get(&antigravity).map(String::as_str) == Some("agy fail 2")
            })
        },
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "antigravity"),
        after_initial + 1
    );

    for _ in 0..3 {
        picker.update_in(cx, |picker, window, cx| {
            picker.close_card(false, window, cx);
            picker.toggle_card(window, cx);
            picker.open_beside(super::Submenu::Models, window, cx);
        });
        cx.run_until_parked();
    }
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "antigravity"),
        after_initial + 1,
        "rapid reopens within backoff must not hammer a persistently failing provider"
    );

    cx.executor()
        .advance_clock(minicode_connection::model_catalogs::RESUBSCRIBE);
    picker.update_in(cx, |picker, window, cx| {
        picker.close_card(false, window, cx);
        picker.toggle_card(window, cx);
        picker.open_beside(super::Submenu::Models, window, cx);
    });
    wait(
        &picker,
        cx,
        "Antigravity recovers on reopen after backoff elapses",
        |picker, cx| {
            picker
                .state(cx)
                .is_some_and(|state| state.phase(&antigravity) == CatalogPhase::Ready)
                && picker.harnesses(cx).contains(&antigravity)
        },
    );
    assert_eq!(
        harness_list_calls(&fixture, "project-atlas", "antigravity"),
        after_initial + 2
    );
}
