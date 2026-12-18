use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::support::mock_fault::wire_error;
use gpui::Focusable;

fn answering(
    cx: &mut gpui::TestAppContext,
) -> (Fixture, Entity<SubagentTab>, &mut gpui::VisualTestContext) {
    let fixture = Fixture::new(cx);
    let mut asking = agent("n1", "running_steer");
    asking["interactions"] = json!([{
        "requestId":"ask-upload", "kind":"question", "title":"Send evidence", "executionId":"exec-n1",
        "questions":[{"id":"evidence", "prompt":"Attach the evidence", "multiSelect":false, "allowCustom":true,
            "options":[{"id":"prepared", "label":"Prepared"}]}]
    }]);
    let value = host(json!([asking]));
    let machine = fixture.machine.clone();
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (tab, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut tab = SubagentTab::new(source(Some("n1"), "g1"), machine, window, cx);
        tab._follow = Task::ready(());
        tab.live = LiveSession::seeded(value);
        tab.synced(cx);
        tab
    });
    cx.simulate_resize(gpui::size(px(1000.), px(900.)));
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    crate::settings::view::control_tests::click_role(cx, "Button", "Other");
    let form = tab.read_with(cx, |tab, _| {
        tab.cards
            .iter()
            .find_map(|card| match &card.shown {
                NativeShown::Question(form) => Some(form.clone()),
                _ => None,
            })
            .expect("question form")
    });
    form.update_in(cx, |form, window, cx| {
        window.focus(&form.other_answer().focus_handle(cx), cx)
    });
    cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata("answer.txt".into(), json!({
        "text":"", "minicodeFiles":[{"name":"answer.txt", "mimeType":"text/plain", "bytes":[104,105]}]
    })));
    cx.simulate_keystrokes("cmd-v");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("composer-file-answer.txt").is_some(),
        "the question's device file is held before answering"
    );
    (fixture, tab, cx)
}

fn continue_is_enabled(cx: &mut gpui::VisualTestContext) -> bool {
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        let tree: serde_json::Value =
            serde_json::from_str(&window.debug_a11y_tree_json().expect("frame")).expect("tree");
        tree["nodes"]
            .as_object()
            .expect("nodes")
            .values()
            .find(|node| node["aria"]["label"] == "Continue")
            .and_then(|node| node["aria"]["on_action"].as_array())
            .is_some_and(|actions| actions.iter().any(|action| action == "Click"))
    })
}

#[gpui::test]
fn a_subagent_question_blocks_repeat_submission_until_its_file_upload_and_answer_settle(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, tab, cx) = answering(cx);
    let control = fixture.faults();
    control.send(json!({"action":"hold", "method":"blobs.upload"}));
    let button = cx
        .debug_bounds(crate::question_form::QUESTION_CONTINUE)
        .expect("Continue");
    assert!(continue_is_enabled(cx));
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    until(cx, "the upload is held", |_| {
        fixture.calls("blobs.upload").len() == 1
    });
    assert!(
        !continue_is_enabled(cx),
        "Continue is disabled during the device-file upload, not only after it"
    );
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(fixture.calls("blobs.upload").len(), 1);
    assert!(fixture.calls("sessions.nativeAgents.answer").is_empty());
    control.send(json!({"action":"release", "method":"blobs.upload"}));
    until(cx, "the synthetic session refuses the answer", |cx| {
        tab.read(cx).error.is_some()
    });
    assert_eq!(fixture.calls("sessions.nativeAgents.answer").len(), 1);
    assert!(
        continue_is_enabled(cx),
        "a definitive refusal allows an explicit retry"
    );
    assert!(cx.debug_bounds("composer-file-answer.txt").is_some());
}

#[gpui::test]
fn a_refused_subagent_question_upload_unlocks_the_same_answer_without_sending_it(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, tab, cx) = answering(cx);
    fixture
        .faults()
        .send(json!({"action":"fail", "method":"blobs.upload", "times":1,
        "error":wire_error("blocked", "Synthetic upload refusal")}));
    let button = cx
        .debug_bounds(crate::question_form::QUESTION_CONTINUE)
        .expect("Continue");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    until(cx, "the upload failure is shown", |cx| {
        tab.read(cx)
            .error
            .as_ref()
            .is_some_and(|error| error.contains("Synthetic upload refusal"))
    });
    assert!(fixture.calls("sessions.nativeAgents.answer").is_empty());
    assert!(continue_is_enabled(cx));
    assert!(cx.debug_bounds("composer-file-answer.txt").is_some());
}

fn other(tab: &Entity<SubagentTab>, cx: &mut gpui::VisualTestContext) -> Entity<QuestionForm> {
    tab.read_with(cx, |tab, _| {
        tab.cards
            .iter()
            .find_map(|card| match &card.shown {
                NativeShown::Question(form) => Some(form.clone()),
                _ => None,
            })
            .expect("question")
    })
}

#[gpui::test]
fn a_pending_subagent_question_rejects_new_text_and_files_until_its_answer_is_refused(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, tab, cx) = answering(cx);
    let control = fixture.faults();
    control.send(json!({"action":"hold", "method":"blobs.upload"}));
    let button = cx
        .debug_bounds(crate::question_form::QUESTION_CONTINUE)
        .expect("Continue");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    until(cx, "upload starts", |_| {
        fixture.calls("blobs.upload").len() == 1
    });
    let form = other(&tab, cx);
    let at = form.read_with(cx, |form, cx| {
        form.other_answer()
            .read(cx)
            .text_bounds()
            .expect("answer field")
            .center()
    });
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.simulate_input("not in the captured answer");
    assert_eq!(
        form.read_with(cx, |form, cx| form
            .other_answer()
            .read(cx)
            .text()
            .to_owned()),
        "",
        "pending native questions reject edits rather than losing them after settlement"
    );
    cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata("late.txt".into(), json!({
        "text":"late text", "minicodeFiles":[{"name":"late.txt", "mimeType":"text/plain", "bytes":[1]}]
    })));
    cx.simulate_keystrokes("cmd-v");
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("composer-file-late.txt").is_none());
    assert!(cx.debug_bounds("composer-file-answer.txt").is_some());
    let remove = cx
        .debug_bounds("composer-remove-answer.txt")
        .expect("Remove file");
    cx.simulate_click(remove.center(), gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("composer-file-answer.txt").is_some(),
        "pending native questions retain their captured files"
    );
    control.send(json!({"action":"release", "method":"blobs.upload"}));
    until(cx, "answer refusal", |cx| tab.read(cx).error.is_some());
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.simulate_input("retry text");
    assert_eq!(
        form.read_with(cx, |form, cx| form
            .other_answer()
            .read(cx)
            .text()
            .to_owned()),
        "retry text"
    );
}

#[gpui::test]
fn a_pending_subagent_question_keeps_its_selected_option_until_settlement(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, tab, cx) = answering(cx);
    let control = fixture.faults();
    control.send(json!({"action":"hold", "method":"blobs.upload"}));
    let prepared = cx
        .debug_bounds("question-option-prepared")
        .expect("Prepared");
    let button = cx
        .debug_bounds(crate::question_form::QUESTION_CONTINUE)
        .expect("Continue");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    until(cx, "upload starts", |_| {
        fixture.calls("blobs.upload").len() == 1
    });
    cx.simulate_click(prepared.center(), gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds(crate::question_form::QUESTION_OTHER_FIELD)
            .is_some(),
        "the pending answer keeps Other selected"
    );
    control.send(json!({"action":"release", "method":"blobs.upload"}));
    until(cx, "answer refusal", |cx| tab.read(cx).error.is_some());
    cx.simulate_click(prepared.center(), gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds(crate::question_form::QUESTION_OTHER_FIELD)
            .is_none(),
        "an explicit correction is available after refusal"
    );
}

#[gpui::test]
fn a_subagent_question_photo_opens_its_own_viewer_and_returns_to_the_answer(
    cx: &mut gpui::TestAppContext,
) {
    let (_fixture, tab, cx) = answering(cx);
    let image = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata("evidence.svg".into(), json!({
        "text":"", "minicodeFiles":[{"name":"evidence.svg", "mimeType":"image/svg+xml", "bytes":image.to_vec()}]
    })));
    cx.simulate_keystrokes("cmd-v");
    let form = other(&tab, cx);
    until(cx, "the question's photo decodes", |cx| {
        form.read_with(cx, |form, _| {
            form.pages()
                .files
                .values()
                .flatten()
                .any(|file| file.name == "evidence.svg" && file.photo.is_some())
        })
    });
    let opener = cx
        .update(|window, cx| window.focused(cx))
        .expect("answer focus");
    crate::settings::view::control_tests::click_role(cx, "Button", "Open evidence.svg full screen");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("viewer-image").is_some(),
        "the child request owns the preview without an open parent conversation"
    );
    cx.simulate_keystrokes("escape");
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("viewer-image").is_none());
    assert!(
        cx.update(|window, _| opener.is_focused(window)),
        "Escape restores the answer's focus"
    );
    crate::settings::view::control_tests::click_role(cx, "Button", "Open evidence.svg full screen");
    crate::settings::view::control_tests::click_role(
        cx,
        "Button",
        crate::photos::CLOSE_VIEWER_LABEL,
    );
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("viewer-image").is_none());
    assert!(cx.debug_bounds("composer-file-evidence.svg").is_some());
    assert!(
        cx.update(|window, _| opener.is_focused(window)),
        "Close returns to the same answer rather than opening a session"
    );
}
