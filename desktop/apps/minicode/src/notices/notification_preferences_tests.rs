use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::click;
use gpui::{TestAppContext, VisualTestContext};
use minicode_connection::minicode_protocol::settings::NotificationCategory;

fn notifications(
    cx: &mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<crate::notifications::prefs::ProjectNotifications>,
    String,
    Fixture,
    &mut VisualTestContext,
) {
    let (workspace, cx, fixture) = crate::workspace::linked_panels::tests::shell(cx);
    let store =
        cx.update(|_, cx| crate::notifications::prefs::install(fixture.machine.clone(), cx));
    until(cx, "notification preferences loaded", |cx| {
        store.read(cx).loaded()
    });
    let path = "/Users/demo/code/minicode";
    let project = store.read_with(cx, |store, _| store.project_for(path).expect("project").id);
    cx.update(|_, cx| crate::notifications::settings::request_target(path, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_inbox_settings(window, cx)
    });
    minicode_launch::testing::render_frame(cx);
    (workspace, store, project, fixture, cx)
}

fn reminders_disabled(
    store: &Entity<crate::notifications::prefs::ProjectNotifications>,
    project: &str,
    cx: &gpui::App,
) -> bool {
    store
        .read(cx)
        .preference(project)
        .is_some_and(|preference| {
            preference
                .disabled
                .contains(&NotificationCategory::Reminders)
        })
}

#[gpui::test]
fn a_refused_notification_category_rolls_back_and_reports_globally_without_leaving_settings(
    cx: &mut TestAppContext,
) {
    let (workspace, store, project, fixture, cx) = notifications(cx);
    let before = cx.read(|cx| reminders_disabled(&store, &project, cx));
    fixture.faults().send(serde_json::json!({"action":"fail", "method":"settings.set", "match":{"key":"notifications.projects"}, "times":1,
        "error":crate::support::mock_fault::wire_error("unavailable", "Synthetic notification preference refusal")}));
    click(cx, "Reminders for minicode");
    until(cx, "preference refused", |cx| {
        store.read(cx).error().is_some()
    });
    assert_eq!(
        cx.read(|cx| reminders_disabled(&store, &project, cx)),
        before,
        "a refused category edit must not remain effective"
    );
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("frame")
            .controls()
    });
    assert!(
        controls
            .iter()
            .any(|control| control.name == "Dismiss: Couldn’t save notifications"),
        "a failure must be visible outside the preference form too: {controls:?}"
    );
    assert!(workspace.read_with(cx, |workspace, _| workspace.settings_view.is_some()));
    click(cx, "General");
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("settings-project-notifications").is_none());
    click(cx, "Dismiss: Couldn’t save notifications");
    assert_eq!(
        cx.read(|cx| reminders_disabled(&store, &project, cx)),
        before
    );
}

#[gpui::test]
fn rapid_notification_category_edits_serialize_and_keep_the_latest_choice(cx: &mut TestAppContext) {
    let (_workspace, store, project, fixture, cx) = notifications(cx);
    let before = cx.read(|cx| reminders_disabled(&store, &project, cx));
    let faults = fixture.faults();
    faults.send(serde_json::json!({"action":"hold", "method":"settings.set", "match":{"key":"notifications.projects"}}));
    let calls = || {
        fixture
            .calls("settings.set")
            .into_iter()
            .filter(|call| call["params"]["key"] == "notifications.projects")
            .collect::<Vec<_>>()
    };
    click(cx, "Reminders for minicode");
    until(cx, "first preference write held", |_| !calls().is_empty());
    click(cx, "Reminders for minicode");
    assert_eq!(
        calls().len(),
        1,
        "the second category snapshot must wait for the first write"
    );
    assert_eq!(
        cx.read(|cx| reminders_disabled(&store, &project, cx)),
        before
    );
    faults.send(serde_json::json!({"action":"release", "method":"settings.set", "match":{"key":"notifications.projects"}}));
    until(cx, "both writes complete", |_| calls().len() == 2);
    let data = cx.update(|_, cx| {
        minicode_app_core::machine_settings::Data::shared(fixture.machine.clone(), cx)
    });
    until(cx, "settings settled", |cx| {
        !data.read(cx).pending.contains("notifications.projects")
    });
    assert_eq!(
        cx.read(|cx| reminders_disabled(&store, &project, cx)),
        before
    );
}
