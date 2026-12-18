use minicode_app_client::rules::inbox_start::linked_work_item;
use minicode_app_client::rules::linked_activity::SEEN_KEY;
use minicode_connection::minicode_protocol::automations::{
    RemindersList, RemindersListParams, RemindersSet, RemindersSetParams,
};
use minicode_connection::minicode_protocol::inbox::InboxKind;
use serde_json::json;

use super::inbox_activity::{post_comment, snapshot_item};
use super::journeys::{SAVED, restored, until_drawn};
use super::*;
use crate::support::mock_fault::FaultControl;

fn saved_reminders(flow: &mut Flow) -> Vec<i64> {
    flow.call::<RemindersList>(RemindersListParams { app: None })
        .into_iter()
        .filter(|reminder| reminder.session_id == SAVED)
        .map(|reminder| reminder.due_at)
        .collect()
}

fn cleared(flow: &Flow) -> bool {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .any(|frame| frame.contains("\"method\":\"reminders.clear\""))
}

#[gpui::test]
fn dismisses_due_reminders_and_linked_item_notices_only_after_a_continued_turn_is_accepted(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(crate::device::UNDO_SEND, "0")
            .expect("Undo send off")
    });
    restored(&mut flow);
    let due = crate::notice::cards::now() + 2_000;
    flow.call::<RemindersSet>(RemindersSetParams {
        session_id: SAVED.into(),
        due_at: due,
        app: None,
    });
    until_drawn(&mut flow, "due-reminder-list");
    let item = snapshot_item(&mut flow, InboxKind::Pr);
    let linked = linked_work_item(&item).expect("a GitHub PR links");
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_linked_work_item(SAVED, Some(linked), cx)
    });
    flow.until("the session holds its link", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == SAVED && row.linked_work_item.is_some())
            .map(|_| ())
    });
    post_comment(&mut flow, &item, "Linked activity");
    flow.until("the linked item has news", |workspace, _| {
        workspace.linked_update(SAVED).map(|_| ())
    });
    flow.open(SAVED);
    let shown_at = flow.until("the linked item's notice shows", |workspace, _| {
        workspace.linked_card(SAVED).map(|card| card.updated_at)
    });
    control.send(json!({ "action": "hold", "method": "sessions.send" }));
    flow.send("Continue after the notice");
    flow.until_sent_with(
        "\"method\":\"sessions.send\"",
        &["Continue after the notice"],
    );
    flow.cx.run_until_parked();
    assert_eq!(
        saved_reminders(&mut flow),
        vec![due],
        "the reminder waits for the send"
    );
    assert!(
        !cleared(&flow),
        "nothing clears before the daemon accepts the turn"
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .linked_card(SAVED)
            .is_some()),
        "the linked notice waits for the send"
    );
    control.send(json!({ "action": "release", "method": "sessions.send" }));
    flow.until_sent_with(
        "\"method\":\"reminders.clear\"",
        &[
            &format!("\"sessionId\":\"{SAVED}\""),
            &format!("\"expectedDueAt\":{due}"),
        ],
    );
    flow.until("the linked notice clears", |workspace, _| {
        workspace.linked_card(SAVED).is_none().then_some(())
    });
    let seen = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .settings
            .get(SEEN_KEY)
            .and_then(|raw| {
                serde_json::from_str::<std::collections::BTreeMap<String, i64>>(raw).ok()
            })
            .and_then(|seen| seen.get(SAVED).copied())
    });
    assert_eq!(
        seen,
        Some(shown_at),
        "the continued turn marks the activity seen"
    );
    let started = Instant::now();
    while !saved_reminders(&mut flow).is_empty() {
        assert!(
            started.elapsed() < WAIT,
            "the reminder stays within {WAIT:?}"
        );
        std::thread::sleep(POLL);
    }
}
