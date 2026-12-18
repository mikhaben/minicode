use gpui::{Entity, TestAppContext, VisualTestContext};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
use serde_json::json;

use super::MiniApp;
use super::drafts_journey::first_side_chat;
use super::journey_app::{app, settled, wait_until};
use crate::accessibility::staged_window;
use crate::search::Picked;

fn row(id: &str, parent: Option<&str>) -> HostSessionSummary {
    let mut row = json!({
        "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 1,
        "updatedAt": 1, "title": id, "harness": "claude", "cwd": "/synthetic",
        "model": "", "runtimeMode": "supervised",
    });
    if let Some(parent) = parent {
        row["parentSessionId"] = json!(parent);
    }
    serde_json::from_value(row).expect("a synthetic session row")
}

fn pick(app: &Entity<MiniApp>, picked: Picked, cx: &mut VisualTestContext) {
    app.update_in(cx, |app, window, cx| app.route_search(&picked, window, cx));
    settled(cx);
}

#[gpui::test]
fn opening_a_notification_target_closes_settings_search_and_new_chat(cx: &mut TestAppContext) {
    let (cx, _kept) = staged_window("minibot-home", cx).expect("mock server prerequisites");
    let app = app(cx);
    let home = app.read_with(cx, |app, cx| {
        app.live.read(cx).home_id().expect("home").to_owned()
    });
    app.update_in(cx, |app, window, cx| {
        app.open_settings(minibot_native::settings::Page::Notifications, cx);
        app.search.update(cx, |search, cx| search.open(window, cx));
        app.new_chat
            .update(cx, |dialog, cx| dialog.open(window, cx));
        app.open_banner("atlas".into(), home, window, cx);
    });
    settled(cx);
    app.read_with(cx, |app, cx| {
        assert!(
            !app.settings.read(cx).is_open(),
            "Settings cannot cover the target"
        );
        assert!(
            !app.search.read(cx).is_open(),
            "Search cannot cover the target"
        );
        assert!(
            !app.new_chat.read(cx).is_open(),
            "New chat cannot cover the target"
        );
    });
}

#[gpui::test]
fn a_helper_found_by_search_opens_in_its_side_chat_owners_panel(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let owner = first_side_chat(&app, cx);
    pick(
        &app,
        Picked {
            machine: MachineId("atlas".into()),
            row: row("helper-1", Some(&owner)),
            block_id: None,
        },
        cx,
    );
    wait_until(cx, "the owner's chat opens", |cx| {
        app.read_with(cx, |app, _| app.chats.contains_key(&owner))
    });
    let subagents = app.read_with(cx, |app, _| app.chats[&owner].subagents.clone());
    assert_eq!(
        subagents.read_with(cx, |subagents, _| subagents.opened().map(str::to_owned)),
        Some("agent:helper-1".to_owned()),
        "the side chat's own panel shows the helper"
    );
}

#[gpui::test]
fn a_nested_helper_found_by_search_opens_in_its_immediate_owners_panel(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let previous = first_side_chat(&app, cx);
    super::drafts_journey::open(&app, &previous, cx);
    let active = app.read_with(cx, |app, _| app.sides.active().cloned());
    pick(
        &app,
        Picked {
            machine: MachineId("atlas".into()),
            row: row("deep-1", Some("helper-1")),
            block_id: Some("b9".into()),
        },
        cx,
    );
    wait_until(cx, "the immediate owner opens", |cx| {
        app.read_with(cx, |app, _| app.chats.contains_key("helper-1"))
    });
    let subagents = app.read_with(cx, |app, _| app.chats["helper-1"].subagents.clone());
    app.read_with(cx, |app, _| {
        assert_eq!(
            app.sides.active(),
            active.as_ref(),
            "the panel leaves the selected conversation alone"
        );
        assert!(
            !app.sides.views().iter().any(
                |view| matches!(view, crate::side_column::SideView::Session(id) if id == "helper-1")
            ),
            "a nested owner is only a panel, not a side chat"
        );
    });
    assert_eq!(
        subagents.read_with(cx, |subagents, _| subagents.opened().map(str::to_owned)),
        Some("agent:deep-1".to_owned())
    );
}
