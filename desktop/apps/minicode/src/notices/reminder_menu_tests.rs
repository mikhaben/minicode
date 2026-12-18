use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{Modifiers, TestAppContext, point, px};
use minicode_ui::locator::{Find, find, located, start_locating};

#[gpui::test]
fn hovering_remind_me_keeps_the_session_menu_and_picking_a_preset_schedules_its_session(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(start_locating);
    let root = tempfile::tempdir().expect("isolated window preferences");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    until(cx, "session list arrives", |cx| {
        workspace.read(cx).sessions.rows().next().is_some()
    });
    let id = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| !row.archived && row.parent_session_id.is_none())
            .expect("a listed session")
            .id
            .clone()
    });
    workspace.update(cx, |workspace, cx| {
        workspace.open_session_menu(&id, point(px(80.), px(80.)), cx)
    });
    cx.run_until_parked();
    let bounds = cx.read(|cx| {
        find(located(cx), &Find::Label("Remind me".into()), None)
            .expect("Remind me action")
            .bounds
    });
    cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.picks.menu.is_some()),
        "hover retains the parent menu"
    );
    let preset = cx.read(|cx| {
        find(located(cx), &Find::Label("In 1 hour (".into()), None)
            .expect("hovered submenu preset")
            .bounds
    });
    let before = crate::notice::cards::now();
    cx.simulate_click(preset.center(), Modifiers::none());
    until(cx, "reminder is sent", |_| {
        !fixture.calls("reminders.set").is_empty()
    });
    let after = crate::notice::cards::now();
    let calls = fixture.calls("reminders.set");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["sessionId"], unscoped(&id).1);
    let due = calls[0]["params"]["dueAt"].as_i64().expect("due time");
    assert!(
        due >= before + 3_600_000 && due <= after + 3_600_000,
        "{before} <= {due} - one hour <= {after}"
    );
    assert!(workspace.read_with(cx, |workspace, _| workspace.picks.menu.is_none()));
}

#[gpui::test]
fn a_reminder_set_on_a_remote_session_goes_to_that_sessions_machine(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated window preferences");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    workspace.update(cx, |workspace, cx| {
        let mut rows = workspace.machine_rows.clone();
        rows.push(
            serde_json::from_value(serde_json::json!({
                "id": "remote-row", "name": "Studio", "environmentId": "mock-remote",
                "ssh": { "target": "synthetic@invalid" }, "target": "linux-x64",
                "createdAt": 0, "connection": "connected"
            }))
            .expect("a remote machine row"),
        );
        workspace.set_machines(rows, cx);
    });
    until(cx, "the remote machine is routed", |cx| {
        workspace.read(cx).machine_of(Some("mock-remote")).is_some()
    });
    let remote = crate::scope::Scope {
        env: Some("mock-remote".into()),
    }
    .id("session-remote");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.remind_sessions(
            &[remote, "session-local".into()],
            4_000_000_000_000,
            window,
            cx,
        )
    });
    until(cx, "both reminders are sent", |_| {
        fixture.calls("reminders.set").len() == 2
    });
    let sent = fixture
        .calls("reminders.set")
        .into_iter()
        .map(|call| {
            (
                call["env"].as_str().map(str::to_owned),
                call["params"]["sessionId"]
                    .as_str()
                    .expect("a session id")
                    .to_owned(),
            )
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        sent,
        [
            (None, "session-local".to_owned()),
            (Some("mock-remote".to_owned()), "session-remote".to_owned()),
        ]
        .into_iter()
        .collect()
    );
}
