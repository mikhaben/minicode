use gpui::{PromptLevel, Styled, TestAppContext, VisualTestContext};

struct Blank;

impl gpui::Render for Blank {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div().size_full()
    }
}

fn ask(answers: &[&str], cx: &mut VisualTestContext) -> futures::channel::oneshot::Receiver<usize> {
    let answer = cx.update(|window, cx| {
        window.prompt(
            PromptLevel::Warning,
            "Archive 2 sessions?",
            Some("They move out of the list."),
            answers,
            cx,
        )
    });
    cx.run_until_parked();
    answer
}

fn press(id: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let located = minicode_ui::locator::located(cx).to_vec();
        let control =
            minicode_ui::locator::find(&located, &minicode_ui::locator::Find::Id(id.into()), None)
                .unwrap_or_else(|| panic!("{id} is drawn"))
                .clone();
        minicode_ui::locator::press(&control, window, cx);
    });
    cx.run_until_parked();
}

fn drawn(id: &str, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        minicode_ui::locator::located(cx)
            .iter()
            .any(|control| control.id.as_deref() == Some(id))
    })
}

fn answered(
    answer: futures::channel::oneshot::Receiver<usize>,
    cx: &mut VisualTestContext,
) -> usize {
    cx.run_until_parked();
    cx.foreground_executor()
        .block_test(answer)
        .expect("the prompt answers")
}

#[gpui::test]
fn a_prompt_draws_as_the_apps_dialog_with_its_own_buttons_and_answers_by_click_and_key(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        super::draw_prompts_as_dialogs(cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| Blank);

    let answer = ask(&["Archive", "Keep"], cx);
    assert!(
        cx.debug_bounds("prompt-modal").is_some(),
        "the app's modal draws the prompt"
    );
    assert!(drawn("prompt-answer-1", cx), "the way-out button");
    press("prompt-answer-0", cx);
    assert_eq!(answered(answer, cx), 0);
    assert!(
        cx.debug_bounds("prompt-modal").is_none(),
        "an answer closes the dialog"
    );

    let answer = ask(&["Archive", "Keep"], cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(answered(answer, cx), 1, "Escape picks the way out");

    let answer = ask(&["Archive", "Keep"], cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(answered(answer, cx), 0, "Enter picks the action");

    let answer = ask(&["Understood"], cx);
    assert!(drawn("prompt-answer-0", cx), "the notice's button");
    assert!(!drawn("prompt-answer-1", cx), "a notice has one button");
    cx.simulate_keystrokes("escape");
    assert_eq!(answered(answer, cx), 0);
}
