use super::*;
use crate::composer::queued::view::first_line_mentions;

const WIRE: &str = "Ask [@@Nightly triage](automation:nightly) to file it";
const SHOWN: &str = "Ask @@Nightly triage to file it";

fn field_text(input: &Entity<Composer>, cx: &mut VisualTestContext) -> String {
    input.read_with(cx, |input, cx| input.field.read(cx).text().to_owned())
}

fn outgoing(input: &Entity<Composer>, cx: &mut VisualTestContext) -> String {
    input.read_with(cx, |input, cx| {
        input.menus.read(cx).outgoing(input.field.read(cx).text())
    })
}

#[test]
fn a_queued_row_draws_the_mention_as_its_name_without_the_wire_form() {
    let (shown, names) = first_line_mentions(&format!("{WIRE}\nsecond line"));
    assert_eq!(shown, "Ask Nightly triage to file it");
    assert_eq!(names, std::iter::once(4..18).collect::<Vec<_>>());
}

#[gpui::test]
async fn a_queued_mention_edits_as_its_name_and_saves_the_one_picked(cx: &mut TestAppContext) {
    let rig = setup(cx);
    call::<SessionsQueueUpdate>(
        &rig,
        SessionQueueUpdateParams {
            session_id: "session-rich".into(),
            queue_id: "queued-demo".into(),
            text: WIRE.into(),
            attachments: None,
            expected: None,
            app: None,
        },
        cx,
    )
    .await
    .expect("the queued message names an automation");
    until(cx, "the row carries the mention", |cx| {
        rig.queue
            .read(cx)
            .source
            .session
            .queued_messages
            .first()
            .is_some_and(|message| message.text == WIRE)
    });
    let (_, cx) = mount(&rig, cx);
    let input = open_edit(&rig, cx);
    assert_eq!(field_text(&input, cx), SHOWN);
    assert!(
        !rig.queue.read_with(cx, |queue, cx| queue.edit_changed(cx)),
        "an untouched mention is not an edit"
    );
    input.update(cx, |input, cx| {
        let text = format!("{} today", input.field.read(cx).text());
        input.field.update(cx, |field, cx| field.set_text(text, cx));
    });
    cx.run_until_parked();
    assert_eq!(outgoing(&input, cx), format!("{WIRE} today"));
    cx.simulate_keystrokes("enter");
    until(cx, "the edit is saved", |cx| {
        rig.queue.read(cx).edit.is_none()
    });
    let calls = rig.fixture.calls("sessions.queue.update");
    assert_eq!(
        calls.last().expect("the saved edit")["params"]["text"],
        format!("{WIRE} today")
    );
}

#[gpui::test]
fn an_edited_last_turn_shows_the_name_and_resends_the_one_picked(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    rig.input
        .update(cx, |composer, cx| composer.recall(WIRE, Vec::new(), cx));
    cx.run_until_parked();
    assert!(rig.input.read_with(cx, |input, _| input.is_editing()));
    assert_eq!(field_text(&rig.input, cx), SHOWN);
    assert_eq!(outgoing(&rig.input, cx), WIRE);
}

#[gpui::test]
fn a_restored_draft_shows_the_name_and_sends_the_one_picked(cx: &mut TestAppContext) {
    let rig = setup(cx);
    let (_, cx) = mount(&rig, cx);
    rig.input
        .update(cx, |composer, cx| composer.set_text(WIRE, cx));
    let draft = rig
        .input
        .read_with(cx, |input, cx| input.draft(cx))
        .expect("a typed draft");
    assert_eq!(draft.text, SHOWN);
    let machine = rig.fixture.machine.clone();
    let reopened = cx.new(|cx| Composer::new(Some(draft.clone()), false, machine, cx));
    assert_eq!(field_text(&reopened, cx), SHOWN);
    assert_eq!(outgoing(&reopened, cx), WIRE);
    let machine = rig.fixture.machine.clone();
    let undone = cx.new(|cx| Composer::new(None, false, machine, cx));
    undone.update(cx, |input, cx| input.restore_draft(draft, cx));
    assert_eq!(field_text(&undone, cx), SHOWN);
    assert_eq!(outgoing(&undone, cx), WIRE);
}
