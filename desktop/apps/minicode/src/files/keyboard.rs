use gpui::{KeyUpEvent, Keystroke, VisualTestContext};
use minicode_ui::a11y::{Control, Tree};

const MOST_STOPS: usize = 200;

pub(crate) fn focused(cx: &mut VisualTestContext) -> Option<Control> {
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| Tree::read(window).expect("a reader is connected").focused())
}

pub(crate) fn tab_to(cx: &mut VisualTestContext, role: &str, name: &str) {
    let wanted = Control::new(role, name);
    let mut visited = Vec::new();
    for _ in 0..MOST_STOPS {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        let now = focused(cx);
        if now.as_ref() == Some(&wanted) {
            return;
        }
        visited.extend(now);
    }
    panic!("{MOST_STOPS} Tab presses never reach {role} {name:?}; they stop at {visited:?}");
}

pub(crate) fn key(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("a key name"),
    });
    cx.run_until_parked();
}

pub(crate) fn press(cx: &mut VisualTestContext, role: &str, name: &str) {
    tab_to(cx, role, name);
    key(cx, "enter");
}
