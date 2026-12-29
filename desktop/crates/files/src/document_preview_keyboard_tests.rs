use super::tests::preview;
use super::*;
use minicode_app_core::testing::keyboard::press;

#[gpui::test]
fn the_preview_find_bar_and_properties_work_from_the_keyboard(cx: &mut gpui::TestAppContext) {
    let (preview, cx) = preview(cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_a11y_activation();
    let label = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        preview.read_with(cx, |preview, _| preview.find_label())
    };

    press(cx, "Button", PROPERTIES_LABEL);
    assert!(preview.read_with(cx, |preview, _| preview.properties_open()));
    cx.dispatch_action(Invoke {
        command: FIND.into(),
    });
    cx.simulate_input("apple");
    assert_eq!(label(cx), "1 of 3");
    press(cx, "Button", "Next Match");
    assert_eq!(label(cx), "2 of 3");
    press(cx, "Button", "Previous Match");
    assert_eq!(label(cx), "1 of 3");
    press(cx, "Button", "Match Case");
    assert_eq!(label(cx), "1 of 1", "only the lowercase one");
    press(cx, "Button", "Match Case");
    press(cx, "Button", "Match Whole Word");
    assert_eq!(label(cx), "1 of 3");
    press(cx, "Button", "Use Regular Expression");
    assert_eq!(label(cx), "1 of 3");
    press(cx, "Button", "Close");
    assert!(!preview.read_with(cx, |preview, _| preview.find_open()));
}
