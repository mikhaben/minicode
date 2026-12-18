use super::*;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{RuntimeMode, WorkspaceMode};
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsSet, SettingsSetParams,
};
use minicode_native::model_picker::ModelPickerEvent;
use minicode_native::quick_composer::Picker;

const FIXED_MODEL: &str = "claude:opus-5-5";
const OTHER_MODEL: &str = "codex:gpt-5.4";

fn open_with_fixed_defaults(
    view: &Entity<QuickComposer>,
    cx: &mut VisualTestContext,
    served: &Served,
) {
    let faults = support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server);
    faults.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::ModelsDefaults,
        value: serde_json::json!({
            "defaultHarness": "claude",
            "defaultModels": {"claude": FIXED_MODEL},
            "runtimeMode": "supervised"
        }),
    });
    view.update(cx, |view, cx| view.shown(cx));
    until_rendered(view, cx, "both models are available", |view, cx| {
        let picker = view.model_picker()?.read(cx);
        (picker.current(cx).id == FIXED_MODEL
            && view.runtime_mode() == RuntimeMode::Supervised
            && picker
                .state(cx)?
                .catalog
                .models
                .values()
                .flatten()
                .any(|m| m.id == OTHER_MODEL))
        .then_some(())
    });
}

fn pick_full_access(view: &Entity<QuickComposer>, cx: &mut VisualTestContext) {
    view.update_in(cx, |view, window, cx| {
        view.open_picker(Picker::Permissions, window, cx);
        view.choose(3, cx);
        view.focus_prompt(window, cx);
    });
}

fn pick_model(
    view: &Entity<QuickComposer>,
    cx: &mut VisualTestContext,
    harness: &str,
    model: &str,
) {
    let picker = view
        .read_with(cx, |view, _| view.model_picker().cloned())
        .expect("picker");
    picker.update(cx, |_, cx| {
        cx.emit(ModelPickerEvent::Model {
            harness: HarnessId::new(harness),
            model: model.to_owned(),
        })
    });
}

fn launch_and_wait(view: &Entity<QuickComposer>, cx: &mut VisualTestContext, text: &str) {
    view.update_in(cx, |view, window, cx| view.focus_prompt(window, cx));
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    until(view, cx, "the launch settles", |view| {
        (!view.is_busy()).then_some(())
    });
}

pub(super) fn reopen_after_launch(view: &Entity<QuickComposer>, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| view.shown(cx));
    until(view, cx, "the new draft loads", |view| {
        view.is_ready().then_some(())
    });
}

#[gpui::test]
fn a_queued_launch_does_not_carry_its_permissions_into_the_next_draft(cx: &mut TestAppContext) {
    let Some((view, cx, _, served)) = mount(cx) else {
        return;
    };
    open_with_fixed_defaults(&view, cx, &served);
    pick_full_access(&view, cx);
    launch_and_wait(&view, cx, "Send with full access");
    reopen_after_launch(&view, cx);
    launch_and_wait(&view, cx, "Send with the fixed default");
    let [first, second]: [serde_json::Value; 2] = served.creates().try_into().expect("two creates");
    assert_eq!(first["params"]["runtimeMode"], "full-access");
    assert_eq!(second["params"]["runtimeMode"], "supervised");
}

#[gpui::test]
fn a_queued_launch_does_not_carry_its_model_pick_into_the_next_draft(cx: &mut TestAppContext) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    open_with_fixed_defaults(&view, cx, &served);
    pick_model(&view, cx, "codex", OTHER_MODEL);
    launch_and_wait(&view, cx, "Send with my model pick");
    reopen_after_launch(&view, cx);
    launch_and_wait(&view, cx, "Send with the fixed model");
    let [first, second]: [serde_json::Value; 2] = served.creates().try_into().expect("two creates");
    assert_eq!(first["params"]["model"], OTHER_MODEL);
    assert_eq!(second["params"]["model"], FIXED_MODEL);
    assert_eq!(calls.borrow().held[0].picks[0].choice.model, OTHER_MODEL);
}

#[gpui::test]
fn closing_without_sending_keeps_the_text_model_and_permissions_together(cx: &mut TestAppContext) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    open_with_fixed_defaults(&view, cx, &served);
    pick_model(&view, cx, "codex", OTHER_MODEL);
    pick_full_access(&view, cx);
    cx.simulate_input("Keep this unsent draft");
    cx.simulate_keystrokes("escape");
    assert_eq!(calls.borrow().dismissed, 1);
    assert!(served.creates().is_empty());

    view.update(cx, |view, cx| view.shown(cx));
    assert_eq!(prompt_text(&view, cx), "Keep this unsent draft");
    until_rendered(
        &view,
        cx,
        "the model and access picks reopen with the text",
        |view, cx| {
            (view.model_picker()?.read(cx).current(cx).id == OTHER_MODEL
                && view.runtime_mode() == RuntimeMode::FullAccess)
                .then_some(())
        },
    );
    cx.simulate_keystrokes("enter");
    until(&view, cx, "the reopened draft sends", |view| {
        (!view.is_busy()).then_some(())
    });
    let [create]: [serde_json::Value; 1] = served.creates().try_into().expect("one create");
    assert_eq!(
        create["params"]["initialMessage"]["text"],
        "Keep this unsent draft"
    );
    assert_eq!(create["params"]["model"], OTHER_MODEL);
    assert_eq!(create["params"]["runtimeMode"], "full-access");
}

#[gpui::test]
fn effort_is_locked_for_an_automatic_substitute_but_can_be_edited_after_a_model_pick(
    cx: &mut TestAppContext,
) {
    use minicode_connection::model_catalogs::ModelCatalogs;

    let Some((view, cx, _, served)) = mount(cx) else {
        return;
    };
    open_with_fixed_defaults(&view, cx, &served);
    let faults = support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server);
    faults.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::ModelsDefaults,
        value: serde_json::json!({"defaultHarness":"codex","runtimeMode":"supervised"}),
    });
    view.update(cx, |view, cx| view.shown(cx));
    let picker = until_rendered(&view, cx, "the fixed Codex model loads", |view, cx| {
        let picker = view.model_picker()?;
        (picker.read(cx).current(cx).id == OTHER_MODEL).then(|| picker.clone())
    });
    let rejected = picker.read_with(cx, |picker, cx| {
        picker
            .state(cx)
            .expect("catalog")
            .failed(HarnessId::new("codex"), "Cannot start Codex")
            .expect("catalog failed")
    });
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &served.machine.machines,
                &served.machine.id,
                Some("project-atlas"),
                rejected,
                cx,
            );
        });
    });
    until_rendered(&view, cx, "Claude replaces the fixed model", |view, cx| {
        (view.is_ready() && picker.read(cx).current(cx).id == FIXED_MODEL).then_some(())
    });
    cx.simulate_keystrokes("cmd-.");
    let effort_drawn = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds("model-reasoning-bar").is_some()
    };
    assert!(cx.debug_bounds("model-selector").is_some());
    assert!(
        !effort_drawn(cx),
        "an automatic substitute has no editable effort"
    );
    pick_model(&view, cx, "claude", FIXED_MODEL);
    assert!(
        effort_drawn(cx),
        "an explicit model pick restores effort editing"
    );
    picker.update(cx, |picker, cx| picker.set_setting("effort", "low", cx));
    launch_and_wait(&view, cx, "Use the effort I picked");
    let [create]: [serde_json::Value; 1] = served.creates().try_into().expect("one create");
    assert_eq!(create["params"]["modelSettings"]["effort"], "low");
}

fn permissions_survive_catalog_refresh(cx: &mut TestAppContext, during_reload: bool) {
    let Some((view, cx, _calls, served)) = mount(cx) else {
        return;
    };
    let faults = support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server);
    let defaults = |harness: &str| {
        faults.call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::ModelsDefaults,
            value: serde_json::json!({"defaultHarness": harness, "runtimeMode":"full-access"}),
        })
    };
    defaults("claude");
    view.update(cx, |view, cx| view.shown(cx));
    until(&view, cx, "the fixed access loads", |view| {
        (view.runtime_mode() == RuntimeMode::FullAccess).then_some(())
    });
    let pick = |cx: &mut VisualTestContext| {
        view.update_in(cx, |view, window, cx| {
            view.open_picker(Picker::Permissions, window, cx);
            view.choose(0, cx);
            view.focus_prompt(window, cx);
        })
    };
    if !during_reload {
        pick(cx);
    }
    let reads = served.frames("settings.get").len();
    faults.send(serde_json::json!({"action":"hold","method":"settings.get"}));
    defaults("codex");
    let picker = view
        .read_with(cx, |view, _| view.model_picker().cloned())
        .expect("picker");
    let current = picker.read_with(cx, |picker, cx| picker.current(cx));
    let mut catalog = picker.read_with(cx, |picker, cx| {
        picker.state(cx).expect("catalog").catalog.clone()
    });
    catalog
        .models
        .get_mut(&current.harness)
        .expect("current CLI")[0]
        .name = "Refreshed model".into();
    let state = picker.read_with(cx, |picker, cx| {
        picker
            .state(cx)
            .expect("catalog")
            .read(current.harness, &catalog)
            .expect("changed model")
    });
    cx.update(|_, cx| {
        minicode_connection::model_catalogs::ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &served.machine.machines,
                &served.machine.id,
                Some("project-atlas"),
                state,
                cx,
            )
        })
    });
    until(&view, cx, "the reload requests settings", |_| {
        (served.frames("settings.get").len() > reads).then_some(())
    });
    if during_reload {
        pick(cx);
    }
    faults.send(serde_json::json!({"action":"release","method":"settings.get"}));
    until_rendered(
        &view,
        cx,
        "the reload applies its changed default",
        |view, cx| {
            (view.model_picker()?.read(cx).current(cx).harness.as_str() == "codex").then_some(())
        },
    );
    cx.simulate_input("Keep the chosen permissions");
    cx.simulate_keystrokes("enter");
    let params = until(&view, cx, "create on Enter", |_| {
        served.creates().last().cloned()
    });
    assert_eq!(params["params"]["runtimeMode"], "supervised");
}

#[gpui::test]
fn permissions_pick_without_model_pick_survives_catalog_refresh(cx: &mut TestAppContext) {
    permissions_survive_catalog_refresh(cx, false);
}

#[gpui::test]
fn permissions_pick_during_reload_survives_its_completion(cx: &mut TestAppContext) {
    permissions_survive_catalog_refresh(cx, true);
}

#[gpui::test]
fn quick_composer_replaces_a_failed_model_before_sending(cx: &mut TestAppContext) {
    use minicode_connection::model_catalogs::ModelCatalogs;

    let Some((view, cx, _calls, served)) = mount(cx) else {
        return;
    };
    let picker = view
        .read_with(cx, |view, _| view.model_picker().cloned())
        .expect("quick composer picker");
    let current = picker.read_with(cx, |picker, cx| picker.current(cx));
    let rejected = picker.read_with(cx, |picker, cx| {
        picker
            .state(cx)
            .expect("project catalog")
            .failed(current.harness, "Sign in again")
            .expect("catalog failed")
    });
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &served.machine.machines,
                &served.machine.id,
                Some("project-atlas"),
                rejected,
                cx,
            );
        });
    });
    let picked = until_rendered(
        &view,
        cx,
        "the mounted picker follows the available replacement",
        |view, cx| {
            (view.model_picker()? == &picker).then_some(())?;
            let picked = picker.read(cx).current(cx);
            (picked.harness != current.harness).then_some(picked)
        },
    );
    assert_ne!(picked.harness, current.harness);
    view.update(cx, |view, cx| {
        view.prompt()
            .update(cx, |field, cx| field.set_text("Use the available CLI", cx));
        view.submit(false, cx);
    });
    until(&view, cx, "a first message uses the available CLI", |_| {
        served
            .creates()
            .iter()
            .any(|frame| frame["params"]["harness"] == picked.harness.as_str())
            .then_some(())
    });
}

pub(super) fn fit_popup_before_input(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, cx| {
        window.bounds_changed(cx);
    });
    minicode_launch::testing::render_frame(cx);
    let row = cx
        .debug_bounds("workspace-New worktree")
        .expect("the fitted choice");
    cx.update(|window, _| {
        assert_eq!(window.viewport_size(), window.bounds().size);
        assert!(
            gpui::Bounds::new(gpui::Point::default(), window.viewport_size())
                .contains(&row.center()),
            "the choice is inside the fitted viewport"
        );
        assert!(window.is_window_active(), "the popup receives real input");
    });
}

#[gpui::test]
fn copied_message_metadata_pastes_text_and_embedded_files_into_quick_composer(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    view.update_in(cx, |view, window, cx| {
        window.activate_window();
        view.focus_prompt(window, cx);
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_json_metadata(
        "Message".into(),
        serde_json::json!({"text":"Message", "minicodeFiles":[
            {"name":"restored.txt", "mimeType":"text/plain", "bytes":[104,105]}
        ]}),
    ));
    cx.simulate_keystrokes("cmd-v");
    view.read_with(cx, |view, cx| {
        assert_eq!(view.files().len(), 1, "metadata files join the quick draft");
        assert_eq!(&**view.files()[0].read().expect("held file"), b"hi");
        assert_eq!(view.prompt().read(cx).text(), "Message");
    });
    assert_eq!(calls.borrow().dismissed, 0);
    assert!(served.creates().is_empty());
}

#[gpui::test]
fn explicitly_picking_the_same_project_resets_its_quick_workspace_without_losing_the_prompt(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    cx.update(|window, cx| {
        window.activate_window();
        cx.set_reduce_motion(true);
    });
    until(&view, cx, "the git controls load", |view| {
        view.git_enabled().then_some(())
    });
    served.proxy.hold_answers(true);
    click(cx, "quick-workspace".into());
    let popup = view
        .read_with(cx, |view, _| view.git_window())
        .expect("workspace popup");
    let mut popup_cx = VisualTestContext::from_window(popup.into(), &cx.cx);
    popup_cx.update(|window, _| window.activate_window());
    fit_popup_before_input(&mut popup_cx);
    click(&mut popup_cx, "workspace-New worktree".into());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.workspace().mode),
        WorkspaceMode::Worktree
    );
    served.proxy.hold_answers(false);
    cx.update(|window, cx| {
        window.activate_window();
        let focus = view.read(cx).prompt().focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.simulate_input("Keep this question");
    click(cx, "quick-project".into());
    assert_eq!(
        view.read_with(cx, |view, _| view.picker()),
        Some(minicode_native::quick_composer::Picker::Project)
    );
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("Enter"),
    });
    assert_eq!(view.read_with(cx, |view, _| view.picker()), None);
    assert_eq!(
        view.read_with(cx, |view, _| view.cwd().map(str::to_owned)),
        Some(ATLAS.into())
    );
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.workspace().mode,
            WorkspaceMode::Current,
            "an explicit project choice resets workspace selection even for the current project"
        );
        assert!(view.workspace().tree.is_none());
        assert!(view.workspace().base.is_none());
        assert_eq!(view.prompt().read(cx).text(), "Keep this question");
    });
    cx.simulate_input(" after picking");
    assert_eq!(prompt_text(&view, cx), "Keep this question after picking");
    assert_eq!(calls.borrow().dismissed, 0);
    assert!(served.creates().is_empty());
}
