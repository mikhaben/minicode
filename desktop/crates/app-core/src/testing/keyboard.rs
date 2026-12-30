use gpui::{KeyUpEvent, Keystroke, VisualTestContext};
use minicode_ui::a11y::{Control, Tree};

const MOST_STOPS: usize = 200;

pub fn focused(cx: &mut VisualTestContext) -> Option<Control> {
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| Tree::read(window).expect("a reader is connected").focused())
}

pub fn tab_to(cx: &mut VisualTestContext, role: &str, name: &str) {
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

pub fn key(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("a key name"),
    });
    cx.run_until_parked();
}

pub fn press(cx: &mut VisualTestContext, role: &str, name: &str) {
    tab_to(cx, role, name);
    key(cx, "enter");
}

pub fn tab_activate(cx: &mut VisualTestContext, role: &str, name: &str, key: &str) {
    keyboard_activate(cx, Some(role), name, key, "tab");
}

pub fn shift_tab_activate(cx: &mut VisualTestContext, role: &str, name: &str, key: &str) {
    keyboard_activate(cx, Some(role), name, key, "shift-tab");
}

pub fn keyboard_activate(
    cx: &mut VisualTestContext,
    role: Option<&str>,
    name: &str,
    key: &str,
    step: &str,
) {
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| Tree::read(window).expect("reader").controls());
    let role = controls
        .iter()
        .find(|control| control.name == name && role.is_none_or(|role| control.role == role))
        .unwrap_or_else(|| panic!("{role:?} {name} must be drawn: {controls:?}"))
        .role
        .as_str();
    let limit = controls.len() * 2 + 1;
    let mut visited = std::collections::BTreeSet::new();
    cx.update(|window, cx| {
        if !window.focus_is_drawn() {
            window.focus_next(cx);
        }
    });
    for _ in 0..limit {
        let focused = cx.update(|window, _| Tree::read(window).expect("reader").focused());
        if let Some(control) = &focused {
            visited.insert(format!("{} {}", control.role, control.name));
        }
        if focused.is_some_and(|control| control.name == name && control.role == role) {
            cx.simulate_keystrokes(key);
            cx.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse(key).expect("activation key"),
            });
            cx.run_until_parked();
            return;
        }
        cx.simulate_keystrokes(step);
    }
    panic!("{step} must reach {role} {name}; visited {visited:?}");
}
