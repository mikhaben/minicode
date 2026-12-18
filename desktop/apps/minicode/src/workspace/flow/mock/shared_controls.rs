mod feed;
mod folder_new;
mod navigator;
mod notices;
mod review_failures;
mod terminal;

use super::journeys::{SAVED, demo_flow};
use super::journeys_deck::requests;
use super::*;
use gpui::{Focusable, Modifiers, px, size};

fn prepare(flow: &mut Flow) {
    flow.cx.update(|window, cx| {
        window.activate_window();
        minicode_ui::field::bind_keys(cx);
        minicode_ui::locator::start_locating(cx);
    });
    flow.cx.simulate_resize(size(px(1440.), px(900.)));
    flow.cx.simulate_a11y_activation();
}

fn press(flow: &mut Flow, selector: &str) {
    minicode_launch::testing::render_frame(flow.cx);
    if minicode_launch::testing::locate(
        flow.cx,
        &minicode_ui::locator::Find::Id(selector.into()),
        None,
    )
    .is_some()
    {
        super::journeys::press_found(flow, minicode_ui::locator::Find::Id(selector.into()));
    } else {
        super::journeys::click(flow, selector);
    }
}

fn named(flow: &mut Flow, label: &str) {
    crate::settings::view::control_tests::click(flow.cx, label);
}

fn role_prefix(flow: &mut Flow, role: &str, prefix: &str) {
    minicode_launch::testing::render_frame(flow.cx);
    let label = flow.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("control tree")
            .controls()
            .into_iter()
            .find(|control| control.role == role && control.name.starts_with(prefix))
            .unwrap_or_else(|| panic!("visible {role} starting {prefix}"))
            .name
    });
    crate::settings::view::control_tests::click_role(flow.cx, role, &label);
}

fn ready_models(flow: &mut Flow) {
    flow.until("the real model catalog is ready", |workspace, cx| {
        (open_view(workspace)
            .read(cx)
            .composer()
            .read(cx)
            .models_phase(cx)
            == Some(minicode_app_client::rules::models::CatalogPhase::Ready))
        .then_some(())
    });
}

fn calls(flow: &Flow, method: &str) -> Vec<serde_json::Value> {
    requests(&flow.sent, method)
}

#[gpui::test]
fn the_composer_model_browser_picks_a_model_and_real_typing_sends_it_to_the_daemon(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    ready_models(&mut flow);
    press(&mut flow, "composer-model");
    press(&mut flow, "composer-card-model");
    press(&mut flow, "model-tab-codex");
    press(&mut flow, "model-row-codex:gpt-5.4");
    flow.until("the clicked model is served", |workspace, cx| {
        (live_value(workspace, cx)?.session.model == "codex:gpt-5.4").then_some(())
    });
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update_in(flow.cx, |composer, window, cx| {
        window.focus(&composer.focus_handle(cx), cx)
    });
    flow.cx.simulate_input("Rendered composer control audit");
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft(cx)
            .expect("typed draft")
            .text),
        "Rendered composer control audit"
    );
    press(&mut flow, "composer-send");
    let sent = flow.sent.clone();
    flow.until("the clicked Send reaches the daemon", |_, _| {
        requests(&sent, "sessions.send")
            .iter()
            .any(|call| {
                call["params"]["sessionId"] == SAVED
                    && call["params"]["text"] == "Rendered composer control audit"
            })
            .then_some(())
    });
}

#[gpui::test]
fn an_antigravity_draft_launch_uses_the_model_and_permission_picked_in_the_composer(
    cx: &mut TestAppContext,
) {
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    prepare(&mut flow);
    flow.open(SAVED);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the draft catalog is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });

    press(&mut flow, "composer-model");
    press(&mut flow, "composer-card-model");
    press(&mut flow, "model-tab-antigravity");
    press(&mut flow, "model-row-antigravity:gemini-3.5-pro");
    flow.until(
        "the draft selects the offered Antigravity model",
        |_, cx| {
            (draft.read(cx).start()?.choice.model == "antigravity:gemini-3.5-pro").then_some(())
        },
    );
    flow.cx.simulate_keystrokes("escape");
    press(&mut flow, "access-picker");
    press(&mut flow, "access-mode-Auto-accept edits");
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update_in(flow.cx, |composer, window, cx| {
        window.focus(&composer.focus_handle(cx), cx);
    });
    let prompt = "Launch with these Antigravity controls";
    flow.cx.simulate_input(prompt);
    press(&mut flow, "composer-send");
    flow.until_sent_with("\"method\":\"sessions.create\"", &[prompt]);
    let calls = calls(&flow, "sessions.create");
    let params = &calls.last().expect("new session request")["params"];
    assert_eq!(params["harness"], "antigravity");
    assert_eq!(params["model"], "antigravity:gemini-3.5-pro");
    assert_eq!(params["runtimeMode"], "auto-accept-edits");
}
