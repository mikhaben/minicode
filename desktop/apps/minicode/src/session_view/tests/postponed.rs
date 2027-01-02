use super::*;

const TWO: [&str; 2] = ["q-a", "q-b"];

fn questions(states: [&str; 2]) -> Vec<SessionNote> {
    TWO.into_iter()
        .zip(states)
        .map(|(id, state)| note(id, "question", state, json!({ "choices": ["Yes", "No"] })))
        .collect()
}

fn apply(opened: &mut Opened, states: [&str; 2]) {
    opened.view.update(opened.cx, |view, cx| {
        view.pins
            .update(cx, |pins, cx| pins.apply(questions(states), cx));
    });
    settle(opened.cx);
}

fn open_card(opened: &mut Opened) -> Option<&'static str> {
    TWO.into_iter().find(|id| {
        opened
            .cx
            .debug_bounds(format!("question-option-sticky-note:{id}-choice-0").leak())
            .is_some()
    })
}

fn names(opened: &mut Opened) -> Vec<String> {
    opened.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessibility tree")
            .controls()
            .into_iter()
            .map(|control| control.name)
            .collect()
    })
}

#[gpui::test]
fn later_moves_on_then_folds_to_one_line_that_still_takes_an_answer(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.simulate_a11y_activation();
    let recorder = asked_async(&mut opened, questions(["open", "open"]));
    assert!(names(&mut opened).iter().any(|name| name == "Later"));
    click(opened.cx, "question-skip-sticky-note:q-a");
    assert_eq!(
        recorder.calls.borrow().as_slice(),
        [PinCall::Postpone {
            note_id: "q-a".into()
        }]
    );
    apply(&mut opened, ["postponed", "open"]);
    assert_eq!(open_card(&mut opened), Some("q-b"));

    apply(&mut opened, ["postponed", "postponed"]);
    assert_eq!(open_card(&mut opened), None);
    assert!(
        names(&mut opened)
            .iter()
            .any(|name| name == "Expand 2 waiting: Prompt for q-a")
    );

    click(opened.cx, "question-collapse-sticky-note:q-a");
    settle(opened.cx);
    assert_eq!(open_card(&mut opened), Some("q-a"));
    click(opened.cx, "question-skip-sticky-note:q-a");
    settle(opened.cx);
    assert_eq!(open_card(&mut opened), None, "Later folds it again");
    assert_eq!(
        recorder.calls.borrow().len(),
        1,
        "the agent already knows it is postponed"
    );

    click(opened.cx, "question-collapse-sticky-note:q-a");
    settle(opened.cx);
    *recorder.answer.borrow_mut() = Some(CallError::Failed("Network timeout".into()));
    click(opened.cx, "question-option-sticky-note:q-a-choice-0");
    settle(opened.cx);
    assert_eq!(
        recorder.calls.borrow().last(),
        Some(&PinCall::Respond {
            note_id: "q-a".into(),
            action: PinAction::Answer,
            text: None,
            choices: vec!["Yes".into()],
        })
    );
    apply(&mut opened, ["postponed", "postponed"]);
    assert!(
        opened
            .cx
            .debug_bounds("question-error-sticky-note:q-a")
            .is_some(),
        "a late answer that failed keeps its error while the question waits"
    );
}

#[gpui::test]
fn other_is_the_third_button_and_opens_its_field_below(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    let recorder = asked_async(&mut opened, questions(["open", "answered"]));
    let bounds = |opened: &mut Opened, selector: &'static str| {
        opened.cx.debug_bounds(selector).expect("a shown control")
    };
    let second = bounds(&mut opened, "question-option-choice-1");
    let other = bounds(&mut opened, "question-option-__custom__");
    assert_eq!(
        (other.top(), other.size.height),
        (second.top(), second.size.height)
    );
    assert!(other.left() >= second.right());

    click(opened.cx, "question-option-__custom__");
    settle(opened.cx);
    let field = bounds(&mut opened, "question-other-field");
    let other = bounds(&mut opened, "question-option-__custom__");
    assert!(field.top() >= other.bottom());
    assert!(
        opened
            .cx
            .debug_bounds("question-continue-sticky-note:q-a")
            .is_some()
    );
    click(opened.cx, "question-option-__custom__");
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("question-other-field").is_none());
    assert!(recorder.calls.borrow().is_empty());
}
