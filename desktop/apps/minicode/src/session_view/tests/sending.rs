use super::*;

#[gpui::test]
fn sending_to_an_unknown_machine_uses_the_action_notice_and_restores_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    let text = "Keep this message when the machine is gone";
    opened.view.update(opened.cx, |view, cx| {
        view.composer()
            .update(cx, |input, cx| input.set_text(text, cx));
        view.send(text.to_owned(), false, Vec::new(), cx);
    });
    opened.cx.run_until_parked();
    opened.view.read_with(opened.cx, |view, cx| {
        assert!(
            !view
                .error()
                .is_some_and(|error| error.starts_with("Sending failed:")),
            "the send failure does not replace the fixture's offline read notice"
        );
        assert_eq!(
            view.composer()
                .read(cx)
                .draft(cx)
                .expect("restored draft")
                .text,
            text
        );
    });
    assert!(opened.events.borrow().iter().any(|event| matches!(
        event,
        SessionEvent::SendNotice(notice) if notice.reason.contains("machine")
            && notice.details.contains("atlas")
    )));
}
