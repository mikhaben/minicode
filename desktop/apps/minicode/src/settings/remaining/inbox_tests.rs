use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::{
    runtime::SettingsRuntime,
    view::{SettingsTarget, SettingsView},
};
use minicode_connection::minicode_protocol::settings::NotificationCategory;

#[gpui::test]
fn inbox_mounts_project_notifications_and_saves_the_category_for_the_displayed_project(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let store = cx.update(|cx| prefs::install(fixture.machine.clone(), cx));
    until(cx, "project preferences arrive", |cx| {
        store.read(cx).loaded()
    });
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = SettingsView::new(
            vec![SettingsTarget {
                name: "Test machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        );
        view.configure_remaining(
            super::super::context::PageContext {
                notification_paths: vec!["/work/notify".into()],
                ..Default::default()
            },
            false,
            cx,
        );
        view.select("inbox".into(), cx);
        view
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-project-notifications").is_some());
    let row = cx
        .debug_bounds("project-notifications-local:/work/notify")
        .expect("the workspace project reaches Inbox notification settings");
    cx.simulate_click(row.center(), gpui::Modifiers::none());
    let reminders = cx
        .debug_bounds("project-notifications-local:/work/notify-Reminders")
        .expect("project reminder preference");
    cx.simulate_click(reminders.center(), gpui::Modifiers::none());
    until(cx, "reminder category saved", |cx| {
        store
            .read(cx)
            .preference("local:/work/notify")
            .is_some_and(|preference| {
                preference
                    .disabled
                    .contains(&NotificationCategory::Reminders)
            })
    });
    until(cx, "project settings reach the machine", |_| {
        fixture
            .calls("settings.set")
            .iter()
            .any(|call| call["params"]["key"] == "notifications.projects")
    });
    view.update(cx, |view, cx| {
        view.configure_remaining(
            super::super::context::PageContext {
                notification_paths: vec!["/work/another".into()],
                ..Default::default()
            },
            false,
            cx,
        )
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-notifications-local:/work/another")
            .is_some(),
        "an already-open Inbox follows the workspace's project context"
    );
}

#[gpui::test]
fn unread_project_preferences_never_offer_category_mutations(cx: &mut gpui::TestAppContext) {
    let fixture = crate::settings::flow_tests::offline(cx);
    let mut machine = fixture.machine.clone();
    machine.id = minicode_connection::machines::MachineId("unopened-test-machine".into());
    let store = cx.update(|cx| prefs::install(machine.clone(), cx));
    let (_, cx) = cx.add_window_view(|_, cx| Inbox::new(machine, cx));
    cx.run_until_parked();
    assert!(!store.read_with(cx, |store, _| store.loaded()));
    assert!(
        cx.debug_bounds("settings-project-notifications").is_none(),
        "unread project preferences must not be replaced by edits based on defaults"
    );
    assert!(
        cx.debug_bounds("inbox-notifications-state").is_some(),
        "the missing settings are a visible loading or failure state"
    );
}

#[gpui::test]
fn the_gitlab_form_lines_its_inputs_up_with_connect_and_centres_their_text(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_ui::locator::{Find, Target};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|_, cx| Inbox::new(fixture.machine.clone(), cx));
    cx.simulate_resize(gpui::size(px(900.), px(900.)));
    until(cx, "GitLab status arrives", |cx| {
        !page.read(cx).providers["gitlab"].busy
    });
    page.update(cx, |page, cx| page.configure(true, cx));
    until(cx, "GitLab disconnects", |cx| {
        let gitlab = &page.read(cx).providers["gitlab"];
        !gitlab.busy
            && gitlab
                .status
                .as_ref()
                .is_some_and(|status| !status.connected)
    });
    let locate = |cx: &mut gpui::VisualTestContext, find: Find, target| {
        minicode_launch::testing::locate(cx, &find, Some(target))
            .unwrap_or_else(|| panic!("{find} on the GitLab form"))
            .bounds
    };
    let connect = locate(cx, Find::Id("connect-gitlab".into()), Target::Surface);
    for label in ["GitLab URL", "GitLab access token"] {
        let field = locate(cx, Find::Label(label.into()), Target::Field);
        assert!(
            (field.center().y - connect.center().y).abs() < px(1.),
            "{label} text centre {:?} is not level with Connect's {:?}",
            field.center(),
            connect.center()
        );
    }
}
