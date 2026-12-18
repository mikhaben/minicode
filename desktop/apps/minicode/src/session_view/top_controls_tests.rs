use super::*;

#[gpui::test]
fn the_empty_heading_names_its_project_and_keeps_the_question_with_it(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(json!([])), cx);
        view.empty_project.picker.update(cx, |picker, cx| {
            picker.set_projects(
                vec![crate::project_picker::PickerProject {
                    path: "/work/atlas".into(),
                    label: "Atlas".into(),
                    mark: crate::project_picker::plain_mark("/work/atlas"),
                    listed: true,
                }],
                cx,
            );
            picker.set_cwd("/work/atlas".into(), None, cx);
        });
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("project-picker-label-Atlas")
            .is_some(),
        "the heading draws the project name, not just its mark"
    );
    for width in [280., 900.] {
        opened.cx.simulate_resize(gpui::size(px(width), px(600.)));
        for (label, selector) in [
            ("Atlas", "project-picker-label-Atlas"),
            (
                "An exceptionally long project name that must end before the question mark",
                "project-picker-label-An exceptionally long project name that must end before the question mark",
            ),
        ] {
            opened.view.update(opened.cx, |view, cx| {
                view.empty_project.picker.update(cx, |picker, cx| {
                    picker.set_projects(
                        vec![crate::project_picker::PickerProject {
                            path: "/work/atlas".into(),
                            label: label.into(),
                            mark: crate::project_picker::plain_mark("/work/atlas"),
                            listed: true,
                        }],
                        cx,
                    )
                });
            });
            settle(opened.cx);
            let heading = opened.cx.debug_bounds("empty-heading").expect("heading");
            let name = opened.cx.debug_bounds(selector).expect("name");
            let question = opened
                .cx
                .debug_bounds("empty-heading-question")
                .expect("question");
            assert!(
                name.size.width > px(0.),
                "the name stays visible at {width}"
            );
            assert!(
                name.right() == question.left(),
                "the question follows the name: {name:?} {question:?}"
            );
            assert!(
                question.right() <= heading.right(),
                "the question stays inside the heading at {width}: {question:?} {heading:?}"
            );
        }
    }
}

#[gpui::test]
fn at_the_top_of_a_narrow_pane_the_first_prompt_starts_below_the_floating_controls(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.simulate_resize(gpui::size(px(560.), px(480.)));
    opened.view.update(opened.cx, |view, cx| {
        view.step(long_conversation(), cx);
        view.transcript()
            .feed()
            .state()
            .scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
    });
    settle(opened.cx);
    let controls = opened
        .cx
        .debug_bounds("transcript-top-controls")
        .expect("the prompt history and overview controls are drawn");
    assert!(
        opened.cx.debug_bounds("prompt-history").is_some(),
        "three prompts show the prompt history pill"
    );
    let first = opened
        .cx
        .debug_bounds("bubble-user:u0")
        .expect("the first prompt is drawn");
    assert!(
        !first.intersects(&controls),
        "{first:?} sits under {controls:?}"
    );
}
