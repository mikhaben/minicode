use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{
    IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, div, prelude::*,
};
use minicode_connection::minicode_protocol::Method;
use std::rc::Rc;

struct Rig {
    fixture: Fixture,
    input: Entity<Composer>,
    queue: Entity<Queue>,
    _view: Entity<crate::session_view::SessionView>,
}

struct Host {
    input: Entity<Composer>,
    shown: bool,
}
impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .when(self.shown, |body| body.child(self.input.clone()))
    }
}

fn setup(cx: &mut TestAppContext) -> Rig {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        crate::session_view::SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            input.clone(),
            fixture.machine.clone(),
            Rc::new(crate::listing::Clock::system()),
            cx,
        )
    });
    until(cx, "backend queue arrives", |cx| {
        input.read(cx).backend_queue.queue.is_some()
    });
    let queue = input.read_with(cx, |input, _| {
        input.backend_queue.queue.clone().expect("served queue")
    });
    Rig {
        fixture,
        input,
        queue,
        _view: view,
    }
}

fn mount<'a>(rig: &Rig, cx: &'a mut TestAppContext) -> (Entity<Host>, &'a mut VisualTestContext) {
    let (host, cx) = cx.add_window_view(|_, _| Host {
        input: rig.input.clone(),
        shown: true,
    });
    cx.run_until_parked();
    (host, cx)
}

fn open_edit(rig: &Rig, cx: &mut VisualTestContext) -> Entity<Composer> {
    let row = cx
        .debug_bounds("backend-queued-queued-demo")
        .expect("backend row");
    cx.simulate_mouse_move(row.center(), None, Modifiers::none());
    cx.run_until_parked();
    let edit = located("edit-backend-queued-demo", cx);
    cx.simulate_click(edit.center(), Modifiers::none());
    until(cx, "hold confirmed", |cx| {
        rig.queue
            .read(cx)
            .edit
            .as_ref()
            .is_some_and(|edit| matches!(edit.hold, EditHold::Held { .. }))
    });
    rig.queue.read_with(cx, |queue, _| {
        queue.edit.as_ref().expect("open editor").input.clone()
    })
}

fn located(id: &str, cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    minicode_launch::testing::locate(cx, &minicode_ui::locator::Find::Id(id.into()), None)
        .unwrap_or_else(|| panic!("missing control {id}"))
        .bounds
}

#[path = "mention_tests.rs"]
mod mentions;

fn call<M: Method>(
    rig: &Rig,
    params: M::Params,
    cx: &mut TestAppContext,
) -> Task<Result<M::Result, CommandError>> {
    cx.update(|cx| rig.fixture.machine.request::<M>(params, cx))
}

#[gpui::test]
fn a_row_edit_keeps_the_composer_draft_and_saves_against_the_captured_message(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    rig.input
        .update(cx, |input, cx| input.set_text("Unsent draft", cx));
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    assert!(!rig.queue.read_with(cx, |queue, _| {
        queue.edit.as_ref().expect("edit").in_composer
    }));
    rig.queue.update(cx, |queue, cx| {
        let mut other = queue.source.session.queued_messages[0].clone();
        other.id = "other-queued-row".into();
        queue.source.session.queued_messages.push(other);
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let other = located("edit-backend-other-queued-row", cx);
    cx.simulate_click(other.center(), Modifiers::none());
    assert!(
        rig.queue
            .read_with(cx, |queue, _| queue.next_edit.is_none())
    );
    assert!(rig.fixture.calls("sessions.queue.update").is_empty());
    input.update(cx, |input, cx| input.set_text("Revised follow-up", cx));
    cx.update(|window, cx| assert!(input.focus_handle(cx).is_focused(window)));
    cx.simulate_keystrokes("enter");
    until(cx, "edit saved and released", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    assert_eq!(
        rig.input
            .read_with(cx, |input, cx| input.field.read(cx).text().to_owned()),
        "Unsent draft"
    );
    let calls = rig.fixture.calls("sessions.queue.update");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["text"], "Revised follow-up");
    assert_eq!(
        calls[0]["params"]["expected"]["text"],
        "Then check keyboard navigation."
    );
    assert!(
        calls[0]["params"]["attachments"].is_null(),
        "unchanged attachments are omitted"
    );
    assert!(!rig.fixture.calls("sessions.queue.release").is_empty());
    assert_eq!(
        rig.queue
            .read_with(cx, |queue, _| queue.source.session.queued_messages[0]
                .text
                .clone()),
        "Revised follow-up"
    );
}

#[gpui::test]
async fn another_devices_change_requires_a_choice_before_the_edit_can_overwrite_it(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| input.set_text("My edit", cx));
    call::<SessionsQueueUpdate>(
        &rig,
        SessionQueueUpdateParams {
            session_id: "session-rich".into(),
            queue_id: "queued-demo".into(),
            text: "Other device".into(),
            attachments: None,
            expected: None,
            app: None,
        },
        cx,
    )
    .await
    .expect("other version");
    cx.simulate_keystrokes("enter");
    until(cx, "conflict is shown", |cx| {
        rig.queue
            .read(cx)
            .edit
            .as_ref()
            .is_some_and(|edit| edit.conflict.is_some())
    });
    let count = rig.fixture.calls("sessions.queue.update").len();
    cx.simulate_keystrokes("enter");
    assert_eq!(
        rig.fixture.calls("sessions.queue.update").len(),
        count,
        "Enter cannot bypass the conflict choice"
    );
    let mine = cx
        .debug_bounds("queue-keep-mine")
        .expect("explicit conflict choice");
    cx.simulate_click(mine.center(), Modifiers::none());
    let save = cx
        .debug_bounds("queue-edit-save")
        .expect("save chosen edit");
    cx.simulate_click(save.center(), Modifiers::none());
    until(cx, "chosen edit saved", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    let calls = rig.fixture.calls("sessions.queue.update");
    assert_eq!(
        calls.last().expect("replacement")["params"]["expected"]["text"],
        "Other device"
    );
    assert_eq!(
        calls.last().expect("replacement")["params"]["text"],
        "My edit"
    );
}

#[gpui::test]
fn removing_an_emptied_edit_uses_its_baseline_and_never_sends_a_new_message(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| input.set_text("", cx));
    cx.run_until_parked();
    let remove = cx
        .debug_bounds("queue-edit-save")
        .expect("remove emptied message");
    cx.simulate_click(remove.center(), Modifiers::none());
    until(cx, "empty edit removed", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    let calls = rig.fixture.calls("sessions.queue.remove");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"]["expected"]["text"],
        "Then check keyboard navigation."
    );
    assert!(rig.fixture.calls("sessions.send").is_empty());
}

#[gpui::test]
fn an_uncertain_backend_message_blocks_resume_and_restores_files_before_the_remove_reply(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    let file:Attachment=serde_json::from_value(serde_json::json!({"path":"/not-a-local-file/.DS_Store","name":".DS_Store","mimeType":"application/octet-stream","kind":"file","size":4})).expect("machine file");
    rig.queue.update(cx, |queue, cx| {
        queue.source.session.uncertain_queue_ids = vec!["queued-demo".into()];
        queue.source.session.queued_messages[0].attachments = vec![file.clone()];
        cx.notify();
    });
    let (_, cx) = mount(&rig, cx);
    assert!(cx.debug_bounds("resume-backend-queue").is_none());
    assert!(cx.debug_bounds("edit-backend-queued-demo").is_none());
    let discard = cx
        .debug_bounds("discard-backend-queued-demo")
        .expect("explicit uncertain-message discard");
    cx.simulate_click(discard.center(), Modifiers::none());
    let draft = rig.input.read_with(cx, |input, cx| {
        input.draft(cx).expect("whole restored message")
    });
    assert_eq!(draft.text, "Then check keyboard navigation.");
    assert_eq!(draft.files.len(), 1);
    assert_eq!(draft.files[0].backend_attachment(), Some(&file));
    until(cx, "queued copy removed", |_| {
        !rig.fixture.calls("sessions.queue.remove").is_empty()
    });
    assert!(rig.fixture.calls("sessions.queue.resume").is_empty());
}

#[gpui::test]
fn an_inflight_save_that_loses_its_queue_entry_does_not_become_a_new_send(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| {
        input.set_text("Changed while files were reading", cx)
    });
    rig.queue.update(cx, |queue, cx| {
        let edit = queue.edit.as_mut().expect("captured save intent");
        edit.intent = Some(Intent::Existing);
        edit.gone = true;
        queue.save("Changed while files were reading".into(), Vec::new(), cx);
    });
    assert!(rig.fixture.calls("sessions.send").is_empty());
    rig.queue.read_with(cx, |queue, _| {
        assert!(queue.edit.as_ref().is_some_and(|edit| edit.error.is_some()));
    });
}

#[gpui::test]
fn hiding_a_cached_pane_saves_changed_edits_and_releases_untouched_edits(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (host, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| {
        input.set_text("Keep this after a pane switch", cx)
    });
    host.update(cx, |host, cx| {
        host.shown = false;
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    until(cx, "hidden changed edit saved", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    assert_eq!(rig.fixture.calls("sessions.queue.update").len(), 1);
    host.update(cx, |host, cx| {
        host.shown = true;
        cx.notify();
    });
    cx.run_until_parked();
    open_edit(&rig, cx);
    host.update(cx, |host, cx| {
        host.shown = false;
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    until(cx, "hidden unchanged hold released", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    assert_eq!(
        rig.fixture.calls("sessions.queue.update").len(),
        1,
        "an untouched editor never rewrites the message"
    );
    assert!(cx.read(|cx| cx.try_global::<Kept>().is_none_or(|kept| {
        !kept
            .0
            .contains_key(&(rig.fixture.machine.id.clone(), "session-rich".into()))
    })));
}

#[gpui::test]
async fn backend_rows_keep_fifo_order_and_remove_the_captured_row(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let second = call::<SessionsQueue>(
        &rig,
        SessionQueueParams {
            session_id: "session-rich".into(),
            text: "Second in order".into(),
            attachments: Vec::new(),
            presentation: None,
            follow_up: Some(
                minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue,
            ),
            undo_ms: None,
            app: None,
        },
        cx,
    )
    .await
    .expect("second queued message");
    until(cx, "both backend rows arrive", |cx| {
        rig.queue.read(cx).source.session.queued_messages.len() == 2
    });
    cx.update(minicode_ui::locator::start_locating);
    let (_, cx) = mount(&rig, cx);
    let first = located("remove-backend-queued-demo", cx);
    let second_bounds = cx.read(|cx| {
        minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &minicode_ui::locator::Find::Id(format!("remove-backend-{}", second.command_id)),
            None,
        )
        .expect("second row action")
        .bounds
    });
    assert!(
        first.bottom() < second_bounds.top(),
        "FIFO rows: {first:?}, {second_bounds:?}"
    );
    cx.simulate_mouse_move(second_bounds.center(), None, Modifiers::none());
    cx.simulate_click(second_bounds.center(), Modifiers::none());
    until(cx, "second row removed", |cx| {
        rig.queue.read(cx).source.session.queued_messages.len() == 1
    });
    let calls = rig.fixture.calls("sessions.queue.remove");
    assert_eq!(
        calls.last().expect("captured removal")["params"]["queueId"],
        second.command_id
    );
    assert_eq!(
        rig.queue
            .read_with(cx, |queue, _| queue.source.session.queued_messages[0]
                .id
                .clone()),
        "queued-demo"
    );
}

#[gpui::test]
fn resume_and_force_steer_use_the_backend_queue_controls(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let resume = cx
        .debug_bounds("resume-backend-queue")
        .expect("paused queue resume");
    cx.simulate_click(resume.center(), Modifiers::none());
    until(cx, "queue resumes", |cx| {
        !rig.fixture.calls("sessions.queue.resume").is_empty()
            && !rig.queue.read(cx).pending.contains("resume")
    });
    assert!(
        rig.queue
            .read_with(cx, |queue, _| !queue.failures.contains_key("resume"))
    );
    rig.queue.update(cx, |queue, cx| {
        queue.source.session.busy = true;
        queue.source.session.queue_status = Some(QueueStatus::Active);
        queue.source.session.queued_messages[0].follow_up =
            Some(minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("steer-backend-queued-demo").is_none());
    assert!(
        cx.debug_bounds("edit-backend-queued-demo").is_none()
            && cx.debug_bounds("remove-backend-queued-demo").is_none(),
        "a steering row offers Edit or Remove, which the machine refuses while it delivers"
    );
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let states = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("queue tree")
        .controls();
    assert!(states.iter().any(|control| control.name == "Steering…"));
    rig.queue.update(cx, |queue, cx| {
        queue.source.status = minicode_connection::minicode_protocol::sessions::SessionStatus::Running;
        queue.source.run_id = Some("compact".into());
        queue.source.session.blocks.push(
            serde_json::from_value(serde_json::json!({
                "id": "compact", "role": "user", "text": "/compact",
                "compaction": { "origin": "user" }, "turn": { "runId": "compact", "state": "running" }
            })).expect("a running compact block"),
        );
        cx.notify();
    });
    cx.run_until_parked();
    let force = cx.debug_bounds("force-backend-queued-demo");
    cx.simulate_click(force.expect("Force steer").center(), Modifiers::none());
    until(cx, "force steer reaches backend", |_| {
        !rig.fixture.calls("sessions.queue.forceSteer").is_empty()
    });
    assert_eq!(
        rig.fixture.calls("sessions.queue.forceSteer")[0]["params"]["queueId"],
        "queued-demo"
    );
}

#[gpui::test]
async fn an_edit_that_was_delivered_only_sends_again_after_the_explicit_new_message_action(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| {
        use minicode_ui::draft_files::{Bytes, DraftFile};
        let bytes = std::sync::Arc::new(b"a queued attachment".to_vec());
        input.files = vec![DraftFile::new(
            Bytes::Held(bytes.clone()),
            "queued.txt",
            None,
            bytes.len() as u64,
        )];
        input.set_text("A separate follow-up", cx);
    });
    call::<SessionsQueueRemove>(
        &rig,
        SessionQueueRemoveParams {
            session_id: "session-rich".into(),
            queue_id: "queued-demo".into(),
            expected: None,
            app: None,
        },
        cx,
    )
    .await
    .expect("original delivered elsewhere");
    until(cx, "gone edit retained", |cx| {
        rig.queue
            .read(cx)
            .edit
            .as_ref()
            .is_some_and(|edit| edit.gone)
    });
    assert!(rig.fixture.calls("sessions.send").is_empty());
    let send = cx
        .debug_bounds("queue-edit-save")
        .expect("explicit send as new");
    cx.simulate_click(send.center(), Modifiers::none());
    until(cx, "new message has an Undo window", |cx| {
        rig.input.read(cx).held().is_some()
    });
    assert!(
        rig.queue.read_with(cx, |queue, _| queue
            .edit
            .as_ref()
            .is_some_and(|edit| edit.saving)),
        "the queued editor stays open and read-only until the send settles"
    );
    let undo = cx
        .debug_bounds("composer-undo")
        .expect("undo beside the queued editor");
    cx.simulate_click(undo.center(), Modifiers::none());
    until(cx, "Undo restores the queued editor", |cx| {
        rig.input.read(cx).held().is_none()
            && rig
                .queue
                .read(cx)
                .edit
                .as_ref()
                .is_some_and(|edit| !edit.saving)
    });
    assert!(
        rig.input.read_with(cx, |input, cx| input.is_empty(cx)),
        "Undo never copies a queued edit into the separate composer draft"
    );
    assert_eq!(
        input.read_with(cx, |input, cx| input.field.read(cx).text().to_owned()),
        "A separate follow-up"
    );
    assert!(
        input.read_with(cx, |input, _| input.files[0].backend_attachment().is_some()),
        "Undo keeps the acknowledged backend attachment, not its old upload source"
    );
    let send = cx
        .debug_bounds("queue-edit-save")
        .expect("send restored edit");
    cx.simulate_click(send.center(), Modifiers::none());
    until(cx, "new message accepted", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    let calls = rig.fixture.calls("sessions.send");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["params"]["text"], "A separate follow-up");
    assert!(calls[0]["params"]["undoMs"].as_u64().is_some());
    assert_eq!(
        rig.fixture.calls("blobs.upload").len(),
        1,
        "sending an undone edit never uploads its file twice"
    );
}

#[gpui::test]
fn recalling_the_last_turn_saves_an_open_in_composer_edit_first(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    assert!(rig.queue.read_with(cx, |queue, _| {
        queue.edit.as_ref().expect("edit").in_composer
    }));
    input.update(cx, |input, cx| input.set_text("Saved before recall", cx));
    rig.input.update(cx, |composer, cx| {
        composer.recall("The last turn", Vec::new(), cx)
    });
    until(cx, "the edit is saved, then the turn is recalled", |cx| {
        rig.queue.read(cx).edit.is_none() && rig.input.read(cx).is_editing()
    });
    let calls = rig.fixture.calls("sessions.queue.update");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["text"], "Saved before recall");
    assert_eq!(
        rig.input
            .read_with(cx, |input, cx| input.field.read(cx).text().to_owned()),
        "The last turn"
    );
}

#[gpui::test]
async fn a_recalled_turns_image_previews_from_its_machine(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
    let rig = setup(cx);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="16"><path d="M0 0h24v16H0z"/></svg>"#;
    let id = "10000000-0000-4000-8000-000000000002";
    call::<BlobsUpload>(
        &rig,
        BlobUploadParams {
            id: id.into(),
            offset: 0,
            size: svg.len() as u64,
            name: "sent.svg".into(),
            mime_type: "image/svg+xml".into(),
            data: minicode_app_client::rules::blobs::encode_base64(svg),
            app: None,
        },
        cx,
    )
    .await
    .expect("synthetic image upload");
    let attachment: Attachment = serde_json::from_value(serde_json::json!({
        "blobId": id, "name": "sent.svg", "mimeType": "image/svg+xml", "kind": "image", "size": svg.len()
    })).expect("a sent image");
    rig.input.update(cx, |input, cx| {
        input.recall("Look at this", vec![attachment], cx)
    });
    until(cx, "recalled image decoded", |cx| {
        rig.input.read(cx).files[0].photo.is_some()
    });
    assert!(!rig.fixture.calls("blobs.read").is_empty());
    assert_eq!(rig.fixture.calls("blobs.upload").len(), 1);
}

#[gpui::test]
async fn a_queued_image_previews_in_the_row_and_editor_without_reuploading_it(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
    let rig = setup(cx);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="16"><path d="M0 0h24v16H0z"/></svg>"#;
    let id = "10000000-0000-4000-8000-000000000001";
    call::<BlobsUpload>(
        &rig,
        BlobUploadParams {
            id: id.into(),
            offset: 0,
            size: svg.len() as u64,
            name: "queued.svg".into(),
            mime_type: "image/svg+xml".into(),
            data: minicode_app_client::rules::blobs::encode_base64(svg),
            app: None,
        },
        cx,
    )
    .await
    .expect("synthetic image upload");
    let attachment: Attachment = serde_json::from_value(serde_json::json!({
        "blobId": id, "name": "queued.svg", "mimeType": "image/svg+xml", "kind": "image", "size": svg.len()
    })).expect("queued image");
    call::<SessionsQueueUpdate>(
        &rig,
        SessionQueueUpdateParams {
            session_id: "session-rich".into(),
            queue_id: "queued-demo".into(),
            text: "Then check keyboard navigation.".into(),
            attachments: Some(vec![attachment]),
            expected: None,
            app: None,
        },
        cx,
    )
    .await
    .expect("queue image");
    until(cx, "queued image decoded", |cx| {
        rig.queue
            .read(cx)
            .images
            .values()
            .any(|load| matches!(load, minicode_ui::photos::ImageLoad::Ready(_)))
    });
    let (_, cx) = mount(&rig, cx);
    let photo = cx
        .debug_bounds("queued-file-queued-demo-0")
        .expect("small queued photo");
    cx.simulate_mouse_move(photo.center(), None, Modifiers::none());
    cx.simulate_click(photo.center(), Modifiers::none());
    assert!(rig.input.read_with(cx, |input, _| input.viewing.is_some()));
    rig.input.update(cx, |input, cx| {
        input.viewing = None;
        cx.notify();
    });
    let input = open_edit(&rig, cx);
    assert!(input.read_with(cx, |input, _| input.files[0].photo.is_some()));
    let shown = cx
        .debug_bounds("composer-file-face-queued.svg")
        .expect("editable photo preview");
    cx.simulate_mouse_move(shown.center(), None, Modifiers::none());
    cx.simulate_click(shown.center(), Modifiers::none());
    assert!(input.read_with(cx, |input, _| input.viewing.is_some()));
    cx.simulate_keystrokes("escape");
    until(
        cx,
        "photo viewer closes without cancelling the edit",
        |cx| input.read(cx).viewing.is_none(),
    );
    assert!(rig.queue.read_with(cx, |queue, _| queue.edit.is_some()));
    input.update(cx, |input, cx| {
        input.set_text("Updated with its original photo", cx)
    });
    cx.simulate_keystrokes("enter");
    until(cx, "photo edit saved", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    assert_eq!(
        rig.fixture.calls("blobs.upload").len(),
        1,
        "an existing attachment is never uploaded again"
    );
    let updates = rig.fixture.calls("sessions.queue.update");
    assert!(updates.last().expect("text-only update")["params"]["attachments"].is_null());
}

#[gpui::test]
fn an_unconfirmed_hold_never_becomes_an_update_retry(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    open_edit(&rig, cx);
    rig.queue.update(cx, |queue, cx| {
        let edit = queue.edit.as_ref().expect("held edit");
        let expected = QueuedMessageBaseline {
            text: edit.message.text.clone(),
            attachments: edit.message.attachments.clone(),
        };
        queue.completed_save(
            "queued-demo",
            Save::Update {
                text: "Not dispatched".into(),
                files: None,
                expected,
            },
            SaveResult::HoldFailed(CommandError::Uncertain {
                command_id: "only-a-hold".into(),
            }),
            cx,
        );
    });
    rig.queue.read_with(cx, |queue, _| {
        let edit = queue
            .edit
            .as_ref()
            .expect("edit kept after an unconfirmed hold");
        assert!(
            edit.attempt.is_none(),
            "a hold command must never be retried as an update"
        );
        assert!(!edit.saving);
        assert!(edit.error.is_some());
    });
    assert!(rig.fixture.calls("sessions.queue.update").is_empty());
}

#[gpui::test]
fn completion_in_a_row_editor_never_saves_the_partial_token_or_changes_the_composer_draft(
    cx: &mut TestAppContext,
) {
    let rig = setup(cx);
    rig.input
        .update(cx, |input, cx| input.set_text("Separate draft", cx));
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    cx.simulate_input("é then /rev");
    until(cx, "queued editor skills arrive", |cx| {
        input
            .read(cx)
            .menus()
            .read(cx)
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "review")
    });
    assert!(
        cx.debug_bounds(crate::composer_menus::SKILL_PICKER)
            .is_some()
    );
    cx.simulate_keystrokes("enter");
    assert!(
        rig.fixture.calls("sessions.queue.update").is_empty(),
        "Enter must insert the completion instead of saving the partial token"
    );
    cx.simulate_input("now");
    assert_eq!(
        input.read_with(cx, |input, cx| input.field.read(cx).text().to_owned()),
        "é then /review now"
    );
    assert_eq!(
        rig.input
            .read_with(cx, |input, cx| input.field.read(cx).text().to_owned()),
        "Separate draft"
    );
    assert!(rig.queue.read_with(cx, |queue, _| queue.edit.is_some()));
}

#[gpui::test]
fn a_backend_folder_is_not_rejected_as_a_new_remote_folder(cx: &mut TestAppContext) {
    use minicode_ui::draft_files::{Bytes, DraftFile, FOLDER_MIME};
    let rig = setup(cx);
    let mut remote = rig.fixture.machine.clone();
    remote.id = minicode_connection::machines::MachineId("synthetic-peer".into());
    let file: Attachment = serde_json::from_value(serde_json::json!({
        "path": "/not-a-local-folder", "name": "folder", "kind": "file", "mimeType": FOLDER_MIME, "size": 0
    })).expect("backend folder");
    assert!(
        crate::composer_files::remote_folder(&remote, &[DraftFile::from_attachment(file)])
            .is_none()
    );
    let local = DraftFile::new(
        Bytes::Held(std::sync::Arc::new(Vec::new())),
        "folder",
        Some(FOLDER_MIME),
        0,
    );
    assert!(crate::composer_files::remote_folder(&remote, &[local]).is_some());
}

#[gpui::test]
async fn replacing_a_backend_path_with_a_device_file_saves_its_new_metadata(
    cx: &mut TestAppContext,
) {
    use minicode_ui::draft_files::{Bytes, DraftFile};
    let rig = setup(cx);
    let path = "/not-a-local-file/metadata.txt";
    let old: Attachment = serde_json::from_value(serde_json::json!({ "path": path, "name": "old.txt", "mimeType": "text/plain", "kind": "file", "size": 1 })).expect("backend file");
    call::<SessionsQueueUpdate>(
        &rig,
        SessionQueueUpdateParams {
            session_id: "session-rich".into(),
            queue_id: "queued-demo".into(),
            text: "Then check keyboard navigation.".into(),
            attachments: Some(vec![old]),
            expected: None,
            app: None,
        },
        cx,
    )
    .await
    .expect("queued backend file");
    until(cx, "backend path arrives", |cx| {
        !rig.queue.read(cx).source.session.queued_messages[0]
            .attachments
            .is_empty()
    });
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| {
        input.files = vec![DraftFile::new(
            Bytes::Path(path.into()),
            "metadata.txt",
            Some("text/plain"),
            2,
        )];
        cx.notify();
    });
    cx.simulate_keystrokes("enter");
    until(cx, "replacement saved", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    let calls = rig.fixture.calls("sessions.queue.update");
    assert_eq!(
        calls.len(),
        2,
        "a device file is a new attachment even when its path matches the previous backend file"
    );
    assert_eq!(calls[1]["params"]["attachments"][0]["size"], 2);
    assert_eq!(calls[1]["params"]["attachments"][0]["name"], "metadata.txt");
    assert!(
        rig.fixture.calls("blobs.upload").is_empty(),
        "a local path is sent by reference without reading it"
    );
}

#[gpui::test]
fn under_reduced_motion_a_saved_row_shows_without_its_flash(cx: &mut TestAppContext) {
    let rig = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_, cx) = mount(&rig, cx);
    while cx.update(|window, cx| window.simulate_next_frame(cx)) > 0 {
        cx.run_until_parked();
    }
    rig.queue.update(cx, |queue, cx| {
        queue.saved = Some("queued-demo".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("backend-queued-queued-demo").is_some());
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
}

#[gpui::test]
fn the_in_composer_edit_offers_access_and_add_files_opens_the_file_dialog(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    assert!(
        rig.queue.read_with(cx, |queue, _| queue
            .edit
            .as_ref()
            .is_some_and(|edit| edit.in_composer)),
        "an empty composer takes the edit"
    );
    until(cx, "the editor's model and access controls", |cx| {
        input.read(cx).access_picker().is_some()
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(crate::access_picker::ACCESS_PICKER)
            .is_some(),
        "Access sits beside the model while editing a queued message"
    );
    let add = cx
        .debug_bounds("queue-edit-add-files")
        .expect("the editor's Add files button");
    cx.simulate_click(add.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths(), "Add files opens file selection");
    assert!(
        cx.debug_bounds("composer-plus-menu").is_none(),
        "with no mode menu between"
    );
}

#[gpui::test]
fn emptying_a_queued_edit_turns_its_finish_button_into_a_danger_remove(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| input.set_text("", cx));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let remove = cx
        .debug_bounds("queue-edit-save")
        .expect("the emptied edit's Remove");
    let soft = cx.update(|_, cx| minicode_ui::theme(cx).failed_soft);
    let painted = cx.update(|window, _| {
        window.painted_quads().iter().any(|quad| {
            let scale = window.scale_factor();
            let center = quad.bounds.center();
            quad.background.as_solid() == Some(soft)
                && remove.contains(&gpui::point(
                    gpui::px(center.x.0 / scale),
                    gpui::px(center.y.0 / scale),
                ))
        })
    });
    assert!(painted, "Remove paints the failed-soft danger fill");
}

#[gpui::test]
fn the_composer_edit_orders_stop_cancel_save_at_matching_heights(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    open_edit(&rig, cx);
    rig.input.update(cx, |input, cx| {
        input.busy = true;
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let stop = cx
        .debug_bounds("composer-stop")
        .expect("Stop while working");
    let cancel = cx.debug_bounds("queue-edit-cancel").expect("Cancel edit");
    let save = cx.debug_bounds("queue-edit-save").expect("Save");
    assert_eq!(
        (stop.size.height, cancel.size.height, save.size.height),
        (gpui::px(26.), gpui::px(26.), gpui::px(26.))
    );
    assert_eq!(cancel.left() - stop.right(), gpui::px(6.));
    assert_eq!(save.left() - cancel.right(), gpui::px(6.));
    rig.input.update(cx, |input, cx| {
        input.busy = false;
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("composer-stop").is_none());
}

#[gpui::test]
fn the_inline_edit_saves_on_the_files_row_above_the_text(cx: &mut TestAppContext) {
    let rig = setup(cx);
    rig.input
        .update(cx, |input, cx| input.set_text("Separate draft", cx));
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    input.update(cx, |input, cx| {
        let file: Attachment = serde_json::from_value(serde_json::json!({"path":"/synthetic/spec.txt","name":"spec.txt","kind":"file","mimeType":"text/plain","size":3})).expect("synthetic file");
        input.files = vec![minicode_ui::draft_files::DraftFile::from_attachment(file)];
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let files = cx
        .debug_bounds("queue-edit-files-row")
        .expect("files strip");
    let save = cx.debug_bounds("queue-edit-save").expect("Save");
    let text = cx.debug_bounds("queue-edit-text-row").expect("text row");
    assert!(files.contains(&save.center()));
    assert!(files.bottom() <= text.top());
    let chip = cx
        .debug_bounds("composer-file-spec.txt")
        .expect("editable chip");
    let plus = cx.debug_bounds("queue-edit-add-files").expect("add files");
    assert!(chip.right() <= plus.left() && plus.right() < save.left());
}
