use gpui::VisualTestContext;
use minicode_ui::a11y::{Control, Tree};

pub(crate) fn focused(cx: &mut VisualTestContext) -> Option<Control> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .and_then(|tree| tree.focused())
}

pub(crate) fn tab_to(name: &str, cx: &mut VisualTestContext) {
    walk_to("tab", name, cx);
}

fn walk_to(key: &str, name: &str, cx: &mut VisualTestContext) {
    cx.simulate_a11y_activation();
    let mut seen = Vec::new();
    for _ in 0..60 {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        let now = focused(cx);
        if now.as_ref().is_some_and(|control| control.name == name) {
            return;
        }
        seen.push(now.map(|control| format!("{} {:?}", control.role, control.name)));
    }
    panic!("{key} never reaches {name:?}; it visited {seen:?}");
}

pub(crate) fn activate(key: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).expect("a key"),
    });
    cx.run_until_parked();
}
