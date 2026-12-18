use minicode_connection::minicode_protocol::sessions::{SessionsQueue, SessionsQueueRemove};
use serde_json::json;

use super::*;

fn queue(journey: &mut Journey, attachments: Vec<Value>) -> String {
    let receipt = journey.flow.call::<SessionsQueue>(
        serde_json::from_value(json!({
            "sessionId":"session-6", "text":"Fix the header", "attachments": attachments
        }))
        .expect("queued message"),
    );
    let id = receipt.command_id;
    journey
        .flow
        .until("the daemon queue row arrives", |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .queued_messages
                .iter()
                .any(|row| row.id == id)
                .then_some(())
        });
    id
}

fn edit(journey: &mut Journey, id: &str) {
    journey.flow.cx.update(|window, _| window.refresh());
    journey.flow.cx.run_until_parked();
    let control = journey.locate(&format!("edit-backend-{id}"));
    journey
        .flow
        .cx
        .simulate_mouse_move(control.center(), None, Modifiers::none());
    journey.press(&format!("edit-backend-{id}"));
    let input = journey.composer();
    journey.flow.until(
        "the queued editor opens and acquires its hold",
        |workspace, cx| {
            (input.read(cx).queued_input(cx).is_some()
                && live_value(workspace, cx)?
                    .session
                    .editing_queued_message_id
                    .as_deref()
                    == Some(id))
            .then_some(())
        },
    );
}

#[gpui::test]
fn a_queued_edit_saves_text_and_removed_files_to_the_daemon(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    journey.running("Keep running");
    let notes = json!({"name":"notes.md","mimeType":"text/markdown","kind":"file","size":7,"path":"/repo/notes.md","origin":{"kind":"desktop"}});
    let shot = json!({"name":"shot.png","mimeType":"image/png","kind":"image","size":4,"path":"/repo/shot.png","origin":{"kind":"desktop"}});
    let id = queue(&mut journey, vec![notes.clone(), shot.clone()]);
    edit(&mut journey, &id);
    assert_eq!(journey.text(), "");
    journey.click("composer-remove-notes.md");
    journey.set_edit_text("Fix the header at 390px");
    journey.click("queue-edit-save");
    journey.flow.until_sent_as("sessions.queue.release", &id);
    journey
        .flow
        .until("the saved text replaces the queue row", |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .queued_messages
                .iter()
                .any(|row| row.id == id && row.text == "Fix the header at 390px")
                .then_some(())
        });
    let calls = journey.calls("sessions.queue.update");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"]["expected"],
        json!({"text":"Fix the header", "attachments":[notes, shot.clone()]})
    );
    assert_eq!(calls[0]["params"]["attachments"], json!([shot]));
    assert_eq!(journey.text(), "");
}

fn send_as_new(journey: &mut Journey, draft: &str) {
    journey.running("Keep running");
    journey.type_text(draft);
    let id = queue(journey, vec![]);
    edit(journey, &id);
    journey.set_edit_text("Fix the header at 390px");
    journey.flow.call::<SessionsQueueRemove>(
        serde_json::from_value(json!({"sessionId":"session-6", "queueId":id}))
            .expect("remove queue entry"),
    );
    journey
        .flow
        .until("the remote removal reaches the editor", |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .queued_messages
                .is_empty()
                .then_some(())
        });
    journey.click("queue-edit-save");
    journey.held("Fix the header at 390px");
    assert_eq!(
        journey.edit_text().as_deref(),
        Some("Fix the header at 390px")
    );
}

#[gpui::test]
fn undo_returns_send_as_new_to_the_inline_queued_editor(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    send_as_new(&mut journey, "");
    journey.click("composer-undo");
    let input = journey.composer();
    journey.flow.until("Undo ends the hold", |workspace, cx| {
        (live_value(workspace, cx)?.session.sending.is_empty()
            && input.read(cx).queued_input(cx).is_some())
        .then_some(())
    });
    assert_eq!(
        journey.edit_text().as_deref(),
        Some("Fix the header at 390px")
    );
    assert_eq!(journey.text(), "");
}

#[gpui::test]
fn undo_returns_send_as_new_to_its_row_without_replacing_the_composer_draft(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    send_as_new(&mut journey, "My own draft");
    journey.click("composer-undo");
    journey
        .flow
        .until("Undo removes only the new-send hold", |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .sending
                .is_empty()
                .then_some(())
        });
    assert_eq!(
        journey.edit_text().as_deref(),
        Some("Fix the header at 390px")
    );
    assert_eq!(journey.text(), "My own draft");
}

#[gpui::test]
fn send_as_new_ends_the_queued_edit_only_after_the_undo_window(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    send_as_new(&mut journey, "");
    let input = journey.composer();
    journey.elapse_undo();
    journey.flow.until(
        "the Undo window accepts the new message and ends the edit",
        |workspace, cx| {
            let host = live_value(workspace, cx)?;
            let accepted = user_texts(host)
                .iter()
                .any(|text| text == "Fix the header at 390px")
                || host
                    .session
                    .queued_messages
                    .iter()
                    .any(|row| row.text == "Fix the header at 390px");
            (accepted && input.read(cx).queued_input(cx).is_none()).then_some(())
        },
    );
    assert_eq!(journey.text(), "");
}

#[gpui::test]
fn steering_locks_a_queue_row_until_stop_pauses_the_queue(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    journey.running("Keep running");
    let id = queue(&mut journey, vec![]);
    journey
        .transport
        .next("sessions.queue.steer", transport::Outcome::Receipt, false);
    journey.press(&format!("steer-backend-{id}"));
    journey.flow.until_sent_as("sessions.queue.steer", &id);
    journey.press(&format!("steer-backend-{id}"));
    assert!(
        !journey.shows(&format!("edit-backend-{id}"))
            && !journey.shows(&format!("remove-backend-{id}")),
        "a steering row offers no Edit or Remove"
    );
    assert_eq!(journey.calls("sessions.queue.steer").len(), 1);
    assert!(journey.calls("sessions.queue.hold").is_empty());
    assert!(journey.calls("sessions.queue.remove").is_empty());
    journey.flow.stop();
    journey
        .flow
        .until("Stop gives the queued row back", |workspace, cx| {
            (live_value(workspace, cx)?.session.queue_status
                == Some(minicode_connection::minicode_protocol::sessions::QueueStatus::Paused))
            .then_some(())
        });
    journey.press(&format!("remove-backend-{id}"));
    journey.flow.until_sent_as("sessions.queue.remove", &id);
}
