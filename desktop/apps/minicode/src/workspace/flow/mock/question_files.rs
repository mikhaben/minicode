use gpui::Modifiers;

use super::*;
use crate::question_form::{QUESTION_ATTACH, QUESTION_CONTINUE};

fn press(flow: &mut Flow, selector: &'static str) {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let bounds = flow
        .cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    flow.cx.simulate_click(bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

#[gpui::test]
fn a_file_picked_for_other_goes_to_the_daemon_with_the_answer(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    flow.until("the session's model catalog is ready", |workspace, cx| {
        (open_view(workspace)
            .read(cx)
            .composer()
            .read(cx)
            .models_phase(cx)
            == Some(minicode_app_client::rules::models::CatalogPhase::Ready))
        .then_some(())
    });
    flow.send("Ask a question before the change");
    let approval = flow.approval();
    flow.allow(approval);
    flow.until("the turn asks its question", |workspace, cx| {
        (!open_view(workspace).read(cx).question_forms().is_empty()).then_some(())
    });
    let dir = tempfile::tempdir().expect("a temp dir");
    let picked = dir.path().join("answer-notes.txt");
    std::fs::write(&picked, "notes").expect("a temp file");
    press(&mut flow, "question-option-__custom__");
    press(&mut flow, QUESTION_ATTACH);
    flow.cx
        .simulate_path_prompt_response(|_| Some(vec![picked]));
    flow.cx.run_until_parked();
    press(&mut flow, QUESTION_CONTINUE);
    flow.until_sent_with(
        "\"method\":\"sessions.answer\"",
        &["\"files\":{\"next\":[", "answer-notes.txt"],
    );
    flow.until("the answered question closes", |workspace, cx| {
        open_view(workspace)
            .read(cx)
            .question_forms()
            .is_empty()
            .then_some(())
    });
}
