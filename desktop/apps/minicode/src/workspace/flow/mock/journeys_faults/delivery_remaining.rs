use super::*;
use gpui::Focusable;

fn cancels(flow: &Flow) -> usize {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains("\"method\":\"sessions.cancel\""))
        .count()
}

fn escape_twice(flow: &mut Flow) {
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    flow.cx
        .update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
    flow.cx.simulate_keystrokes("escape");
    assert!(
        composer.read_with(flow.cx, |composer, cx| composer.is_armed(cx)),
        "the first Escape arms Stop"
    );
    flow.cx.simulate_keystrokes("escape");
    flow.cx.run_until_parked();
}

#[gpui::test]
fn escape_retries_a_stop_deferred_until_the_run_starts_when_its_cancel_fails(
    cx: &mut TestAppContext,
) {
    let hold = json!({ "action": "hold", "method": "sessions.send" });
    let refuse = json!({ "action": "fail", "method": "sessions.cancel", "error": wire_error("unavailable", "The daemon refused the stop") });
    let Some((mut flow, control, _server, _runtime)) = faulted_flow(cx, &[hold, refuse]) else {
        return;
    };
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(crate::device::UNDO_SEND, "0")
            .expect("Undo send off")
    });
    restored(&mut flow);
    flow.send("Keep running");
    flow.until_action("the send shows Stop", ComposerPrimaryAction::Stop);
    escape_twice(&mut flow);
    assert_eq!(cancels(&flow), 0, "the stop waits for the run to start");
    control.send(json!({ "action": "release", "method": "sessions.send" }));
    let sent = flow.sent.clone();
    let count = move || {
        sent.frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter(|frame| frame.contains("\"method\":\"sessions.cancel\""))
            .count()
    };
    let first = count.clone();
    flow.until(
        "the deferred cancel goes once the run starts",
        move |_, _| (first() == 1).then_some(()),
    );
    flow.until_action("the refused stop leaves Stop", ComposerPrimaryAction::Stop);
    escape_twice(&mut flow);
    flow.until("Escape sends the stop again", move |_, _| {
        (count() == 2).then_some(())
    });
    flow.until_action("the stopped turn ends", ComposerPrimaryAction::Send);
}
