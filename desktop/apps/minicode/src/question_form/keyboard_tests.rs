use std::cell::RefCell;
use std::rc::Rc;

use gpui::{KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
use minicode_ui::a11y::Tree;

use super::*;

fn focused(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .and_then(|tree| tree.focused())
        .map(|control| control.name)
}

fn tab_to(cx: &mut VisualTestContext, name: &str) {
    let mut passed = Vec::new();
    for _ in 0..20 {
        cx.update(|window, cx| window.focus_next(cx));
        let now = focused(cx);
        if now.as_deref() == Some(name) {
            return;
        }
        passed.push(now);
    }
    panic!("Tab never reaches {name:?}; it passed {passed:?}");
}

fn press(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("a key"),
    });
    cx.run_until_parked();
}

fn two_questions() -> PendingQuestion {
    serde_json::from_value(serde_json::json!({
        "requestId": "q-1", "title": "Next",
        "questions": [
            { "id": "size", "prompt": "Which size?", "multiSelect": false, "allowCustom": false,
              "options": [{ "id": "small", "label": "Small" }, { "id": "large", "label": "Large" }] },
            { "id": "tone", "prompt": "Which tone?", "multiSelect": false, "allowCustom": false,
              "options": [{ "id": "calm", "label": "Calm" }] }
        ]
    }))
    .expect("a pending question")
}

#[gpui::test]
fn tab_enters_the_options_at_the_highlighted_one_and_reaches_skip_back_and_continue(
    cx: &mut TestAppContext,
) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let answers: Rc<RefCell<Vec<()>>> = Rc::new(RefCell::new(Vec::new()));
    let heard = answers.clone();
    let (form, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        QuestionForm::new(
            two_questions(),
            AnchorSlot::default(),
            AnchorSlot::default(),
            cx,
        )
    });
    cx.update(|_, cx| {
        cx.subscribe(&form, move |_, event: &QuestionFormEvent, _| {
            if let QuestionFormEvent::Answer(_) = event {
                heard.borrow_mut().push(());
            }
        })
        .detach();
    });
    cx.simulate_a11y_activation();
    tab_to(cx, "Small");
    cx.update(|window, cx| window.focus_next(cx));
    assert_ne!(
        focused(cx).as_deref(),
        Some("Large"),
        "only the highlighted option is a Tab stop; arrows move between options"
    );
    tab_to(cx, SKIP);
    press(cx, "enter");
    tab_to(cx, BACK);
    press(cx, "enter");
    tab_to(cx, "Small");
    press(cx, "enter");
    tab_to(cx, CONTINUE);
    press(cx, "enter");
    tab_to(cx, SKIP);
    press(cx, "space");
    assert_eq!(answers.borrow().len(), 1, "skipping the last page answers");
}

#[gpui::test]
fn going_back_from_other_discards_only_reads_that_had_not_finished(cx: &mut TestAppContext) {
    use futures::FutureExt;
    use minicode_ui::draft_files::Bytes;
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let mut prompt = two_questions();
    prompt.questions[1].allow_custom = true;
    let (form, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        QuestionForm::new(prompt, AnchorSlot::default(), AnchorSlot::default(), cx)
    });
    cx.simulate_a11y_activation();
    tab_to(cx, "Small");
    press(cx, "enter");
    tab_to(cx, CONTINUE);
    press(cx, "enter");
    crate::settings::view::control_tests::click_role(cx, "Button", "Other");
    let (finish, read) = futures::channel::oneshot::channel();
    let pending = cx
        .update(|_, cx| cx.spawn(async move |_| read.await.expect("source response")))
        .shared();
    form.update(cx, |form, cx| {
        form.attach(
            vec![
                DraftFile::new(
                    Bytes::Held(std::sync::Arc::new(vec![65])),
                    "ready.txt",
                    None,
                    1,
                ),
                DraftFile::new(
                    Bytes::Deferred {
                        path: "remote-pending".into(),
                        read: pending,
                    },
                    "pending.txt",
                    None,
                    0,
                ),
            ],
            cx,
        )
    });
    crate::settings::view::control_tests::click_role(cx, "Button", BACK);
    form.read_with(cx, |form, _| {
        let files = form
            .pages
            .files
            .get("tone")
            .expect("already held file remains");
        assert_eq!(
            files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            ["ready.txt"]
        );
    });
    finish
        .send(Ok(std::sync::Arc::new(vec![66])))
        .expect("source finishes after Back");
    cx.run_until_parked();
    tab_to(cx, CONTINUE);
    press(cx, "enter");
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("composer-file-ready.txt").is_some());
    assert!(cx.debug_bounds("composer-file-pending.txt").is_none());
    let (finish, read) = futures::channel::oneshot::channel();
    let pending = cx
        .update(|_, cx| cx.spawn(async move |_| read.await.expect("source response")))
        .shared();
    form.update(cx, |form, cx| {
        form.attach(
            vec![DraftFile::new(
                Bytes::Deferred {
                    path: "remote-late-refusal".into(),
                    read: pending,
                },
                "discarded.txt",
                None,
                0,
            )],
            cx,
        )
    });
    crate::settings::view::control_tests::click_role(cx, "Button", "Calm");
    form.read_with(cx, |form, _| {
        assert_eq!(
            form.pages.files["tone"]
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            ["ready.txt"]
        );
    });
    finish
        .send(Err("Synthetic abandoned source refusal".into()))
        .expect("source refuses");
    cx.run_until_parked();
    assert!(form.read_with(cx, |form, _| form.file_notice.is_none()));
}

#[gpui::test]
fn pasting_a_copied_message_into_other_keeps_its_text_at_selection_and_its_files(
    cx: &mut TestAppContext,
) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let prompt = serde_json::from_value(serde_json::json!({
        "requestId":"paste-other", "questions":[{"id":"q", "prompt":"Send evidence", "multiSelect":false, "allowCustom":true, "options":[]}]
    })).expect("question");
    let (form, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        QuestionForm::new(prompt, AnchorSlot::default(), AnchorSlot::default(), cx)
    });
    form.update_in(cx, |form, window, cx| {
        window.focus(&form.other_answer().focus_handle(cx), cx)
    });
    cx.simulate_input("left old");
    form.update(cx, |form, cx| {
        form.set_pending(true, cx);
        form.other
            .update(cx, |field, cx| field.select_range(5..8, cx))
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_json_metadata("restored".into(), serde_json::json!({
        "text":"restored", "minicodeFiles":[{"name":"evidence.txt", "mimeType":"text/plain", "bytes":[104,105]}]
    })));
    cx.simulate_keystrokes("cmd-v");
    form.read_with(cx, |form, cx| {
        assert_eq!(form.other.read(cx).text(), "left restored");
        assert_eq!(form.pages.custom["q"], "left restored");
        let files = &form.pages.files["q"];
        assert_eq!(files.len(), 1);
        assert_eq!(&**files[0].read().expect("held file"), b"hi");
    });
}
