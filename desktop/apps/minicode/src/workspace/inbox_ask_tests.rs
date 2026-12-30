use super::*;
use crate::inbox::workspace_tests::mount_shell;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{TestAppContext, VisualTestContext};
use minicode_app_core::testing::keyboard::tab_activate;
use minicode_connection::minicode_protocol::sessions::{HostSession, RuntimeMode, SessionStatus};

fn live_ask(
    cx: &mut TestAppContext,
    running: bool,
) -> (
    Entity<Workspace>,
    &mut VisualTestContext,
    Fixture,
    InboxItem,
    HostSession,
) {
    let (inbox, cx, fixture) = mount_shell(cx);
    let workspace = fixture.workspace().clone();
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox.detail().expect("detail").read(cx).item().clone()
    });
    let row = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-rich")
            .expect("session")
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| workspace.open(&row, window, cx));
    let view = workspace.read_with(cx, |workspace, _| workspace.open.clone().expect("view"));
    until(cx, "session loaded", |cx| {
        view.read(cx).live().value().is_some()
    });
    let mut host = view.read_with(cx, |view, _| view.live().value().expect("snapshot").clone());
    host.run_id = Some(
        if running {
            "synthetic-ask-run"
        } else {
            "synthetic-finished-run"
        }
        .into(),
    );
    host.status = if running {
        SessionStatus::Running
    } else {
        SessionStatus::Idle
    };
    host.session.runtime_mode = RuntimeMode::FullAccess;
    host.session
        .model_settings
        .insert("effort".into(), "high".into());
    host.session.title = "Preserved Ask title".into();
    host.session.blocks.clear();
    host.session.inbox_ask =
        ask_presentation(&item, Some("Preserved item context".into())).inbox_ask;
    view.update(cx, |view, cx| view.seed(host.clone(), cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_inbox(window, cx);
    });
    let inbox = workspace.read_with(cx, |workspace, _| workspace.inbox().expect("Inbox").clone());
    crate::workspace::linked_panels::tests::isolate_surface(&workspace, inbox.clone().into(), cx);
    until(cx, "Ask item ready", |cx| inbox.read(cx).detail().is_some());
    crate::settings::view::control_tests::click_role(cx, "Button", "Ask");
    until(cx, "Ask panel mounted", |cx| {
        workspace
            .read(cx)
            .inbox()
            .is_some_and(|inbox| inbox.read(cx).discussion().is_some())
    });
    workspace.update(cx, |workspace, cx| {
        let ask = workspace.inbox_asks.get_mut(&ask_key(&item)).expect("ask");
        ask.session_id = Some(host.session.id.clone());
        ask.project_id = host.project_id.clone();
        ask.body = AskBody::Live(view.clone());
        ask.panel
            .upgrade()
            .expect("panel")
            .update(cx, |panel, cx| panel.set_body(view.clone().into(), cx));
    });
    minicode_launch::testing::render_frame(cx);
    (workspace, cx, fixture, item, host)
}

#[gpui::test]
fn restarting_a_running_ask_must_cancel_before_deleting_and_keep_the_session_on_refusal(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, fixture, item, host) = live_ask(cx, true);
    let faults = fixture.faults();
    faults.send(serde_json::json!({"action":"fail", "method":"sessions.cancel", "times":1,
        "error": crate::support::mock_fault::wire_error("unavailable", "Synthetic cancel refusal")}));
    faults.send(serde_json::json!({"action":"hold", "method":"sessions.delete"}));
    tab_activate(cx, "Button", minicode_inbox::discussion::RESTART, "enter");
    until(cx, "restart request", |_| {
        !fixture.calls("sessions.cancel").is_empty() || !fixture.calls("sessions.delete").is_empty()
    });
    assert!(
        fixture.calls("sessions.delete").is_empty(),
        "the old conversation must not be deleted before cancel succeeds"
    );
    until(cx, "cancel refusal visible", |cx| {
        workspace
            .read(cx)
            .inbox_asks
            .get(&ask_key(&item))
            .and_then(|ask| ask.panel.upgrade())
            .is_some_and(|panel| panel.read(cx).error().is_some())
    });
    assert_eq!(
        fixture.calls("sessions.cancel")[0]["params"]["runId"],
        "synthetic-ask-run"
    );
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .inbox_ask_session(&item)
            .map(str::to_owned)),
        Some(host.session.id.clone())
    );
    assert!(workspace.read_with(cx, |workspace, _| workspace.ask_draft(&item).is_none()));
    faults.send(serde_json::json!({"action":"release", "method":"sessions.delete"}));
}

#[gpui::test]
fn restarting_an_idle_ask_preserves_its_model_access_and_presentation_and_focuses_the_new_composer(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, fixture, item, host) = live_ask(cx, false);
    tab_activate(cx, "Button", minicode_inbox::discussion::RESTART, "space");
    until(cx, "fresh Ask choices loaded", |cx| {
        workspace
            .read(cx)
            .ask_draft(&item)
            .is_some_and(|draft| draft.read(cx).start().is_some())
    });
    let draft = workspace.read_with(cx, |workspace, _| {
        workspace.ask_draft(&item).expect("new draft")
    });
    let start = draft.read_with(cx, |draft, _| draft.start().expect("start").clone());
    assert_eq!(start.choice.harness, host.session.harness);
    assert_eq!(start.choice.model, host.session.model);
    assert_eq!(start.choice.model_settings, host.session.model_settings);
    assert_eq!(start.access, host.session.runtime_mode);
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    let presentation = composer.read_with(cx, |composer, _| {
        composer
            .inbox_draft()
            .expect("context")
            .presentation
            .clone()
    });
    assert_eq!(
        presentation.title.as_deref(),
        Some(host.session.title.as_str())
    );
    assert_eq!(presentation.inbox_ask, host.session.inbox_ask);
    assert!(cx.update(|window, cx| composer.read(cx).focus_handle(cx).is_focused(window)));
    assert!(fixture.calls("sessions.cancel").is_empty());
    assert_eq!(fixture.calls("sessions.delete").len(), 1);
}

#[gpui::test]
fn a_reopened_ask_keeps_restart_pending_and_mounts_the_replacement_in_the_current_panel(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, fixture, item, _) = live_ask(cx, false);
    let faults = fixture.faults();
    faults.send(serde_json::json!({"action":"hold", "method":"sessions.delete"}));
    tab_activate(cx, "Button", minicode_inbox::discussion::RESTART, "enter");
    until(cx, "delete held", |_| {
        fixture.calls("sessions.delete").len() == 1
    });
    tab_activate(cx, "Button", minicode_inbox::discussion::CLOSE, "space");
    tab_activate(cx, "Button", "Ask", "enter");
    tab_activate(cx, "Button", minicode_inbox::discussion::RESTART, "space");
    assert_eq!(
        fixture.calls("sessions.delete").len(),
        1,
        "reopening must not allow a second deletion"
    );
    faults.send(serde_json::json!({"action":"release", "method":"sessions.delete"}));
    until(cx, "replacement created", |cx| {
        workspace.read(cx).ask_draft(&item).is_some()
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("new-session").is_some(),
        "the current panel must draw the replacement draft"
    );
    assert!(
        cx.update(|window, _| window.focus_is_drawn()),
        "restart must focus a mounted composer"
    );
}
