use minicode_notifications::testing::run_delivery_trace;
use minicode_notifications::{AlertToggles, Permission, ShouldNotify, should_notify};
use minicode_protocol::notifications::NotificationKind;
use minicode_protocol::settings::NotificationCategory;
use serde_json::{Value, json};

fn finished(id: &str, extra: Value) -> Value {
    let mut row =
        json!({ "id": id, "kind": "finished", "title": id, "sessionId": "s1", "createdAt": 1 });
    if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
        row.extend(extra.clone());
    }
    row
}

fn trace(steps: Value) -> Vec<Vec<Value>> {
    serde_json::from_value(run_delivery_trace(&steps).expect("trace runs")).expect("effects")
}

fn base() -> ShouldNotify {
    ShouldNotify {
        enabled: true,
        permission: Permission::Granted,
        window_focused: true,
        session_visible: false,
        alerts: AlertToggles::ALL,
        kind: NotificationKind::Finished,
        category: Some(NotificationCategory::AgentFinished),
    }
}

#[test]
fn a_focused_window_still_notifies_for_another_session() {
    assert!(should_notify(base()));
    assert!(!should_notify(ShouldNotify {
        session_visible: true,
        ..base()
    }));
    assert!(should_notify(ShouldNotify {
        window_focused: false,
        session_visible: true,
        ..base()
    }));
}

#[test]
fn a_disabled_toggle_or_a_denied_permission_suppresses() {
    assert!(!should_notify(ShouldNotify {
        alerts: AlertToggles {
            finished: false,
            ..AlertToggles::ALL
        },
        ..base()
    }));
    assert!(!should_notify(ShouldNotify {
        permission: Permission::Denied,
        ..base()
    }));
}

#[test]
fn a_reconnect_redelivers_nothing_already_claimed() {
    let effects = trace(json!([
        { "do": "attach", "key": "local" },
        { "do": "taken", "ids": [] },
        { "do": "rows", "key": "local", "rows": [finished("n1", json!({}))] },
        { "do": "opened", "key": "local" },
        { "do": "rows", "key": "local", "rows": [finished("n1", json!({ "acknowledgedAt": 4 }))] },
    ]));
    let shown: Vec<&Value> = effects
        .iter()
        .flatten()
        .filter(|effect| effect.get("show").is_some())
        .collect();
    assert_eq!(shown.len(), 1, "{effects:?}");
}

#[test]
fn a_click_opens_on_the_machine_its_identifier_names() {
    let effects = trace(json!([
        { "do": "attach", "key": "a", "env": "A" },
        { "do": "attach", "key": "b", "env": "B" },
        { "do": "taken", "ids": ["remote:A:n1"] },
    ]));
    assert_eq!(
        effects[2],
        vec![
            json!({ "call": { "key": "a", "method": "notifications.open", "params": { "id": "n1" } } })
        ]
    );
}

#[test]
fn a_click_taken_during_an_attach_replacement_is_persisted_once() {
    let effects = trace(json!([
        { "do": "attach", "key": "local" },
        { "do": "dispose", "key": "local" },
        { "do": "attach", "key": "local" },
        { "do": "taken", "ids": ["c1"] },
        { "do": "taken", "ids": [] },
        { "do": "rows", "key": "local", "rows": [] },
    ]));
    let opens = effects
        .iter()
        .flatten()
        .filter(|effect| effect["call"]["method"] == "notifications.open")
        .count();
    assert_eq!(opens, 1, "{effects:?}");
}
