use super::*;

pub(crate) fn press_by_keyboard(cx: &mut gpui::VisualTestContext, name: &str) {
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.activate_window());
    let mut visited = Vec::new();
    for _ in 0..60 {
        cx.update(|window, cx| window.focus_next(cx));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let focused = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name);
        if focused.as_deref() == Some(name) {
            let enter = gpui::Keystroke::parse("enter").expect("a keystroke");
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: enter.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke: enter });
            cx.run_until_parked();
            return;
        }
        visited.push(focused);
    }
    panic!("Tab never reaches {name}; it visits {visited:?}");
}

pub(crate) fn press_selector_by_keyboard(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    cx.simulate_a11y_activation();
    cx.update(|window, _| {
        window.activate_window();
        window.refresh();
    });
    cx.run_until_parked();
    let count = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("tree")
            .tab_stop_count()
    });
    for _ in 0..=count {
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.refresh();
        });
        cx.run_until_parked();
        let target = cx.debug_bounds(selector).expect(selector);
        let focused = cx.update(|window, _| {
            let tree = minicode_ui::a11y::Tree::read(window).expect("tree");
            let id = tree.focused_id();
            tree.measurements()
                .into_iter()
                .find(|node| Some(&node.id) == id.as_ref())
        });
        if focused.is_some_and(|node| {
            (node.bounds[0] as f32 - f32::from(target.left())).abs() < 1.
                && (node.bounds[1] as f32 - f32::from(target.top())).abs() < 1.
                && (node.bounds[2] as f32 - f32::from(target.size.width)).abs() < 1.
        }) {
            let key = gpui::Keystroke::parse("enter").expect("Enter");
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: key.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke: key });
            cx.run_until_parked();
            return;
        }
    }
    panic!("Tab never reaches {selector}");
}

#[gpui::test]
fn enter_on_a_focused_batch_opens_and_folds_its_steps(cx: &mut gpui::TestAppContext) {
    let (live, cx) = drawn(cx, worked_session());
    let summary = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .find_map(|item| match item {
                Item::Batch(batch) => Some(batch.summary.to_string()),
                _ => None,
            })
            .expect("a batch")
    });
    assert!(cx.debug_bounds("step-t1").is_none());
    press_by_keyboard(cx, &summary);
    assert!(
        cx.debug_bounds("step-t1").is_some(),
        "Enter opened the batch"
    );
    press_by_keyboard(cx, &summary);
    assert!(
        cx.debug_bounds("step-t1").is_none(),
        "Enter folded it again"
    );
}

#[gpui::test]
fn the_recorded_output_opens_and_closes_from_the_keyboard(cx: &mut gpui::TestAppContext) {
    let (_live, cx) = drawn(cx, background_session(Some("built in 4s")));
    press_by_keyboard(cx, "Recorded output: pnpm build");
    assert!(cx.debug_bounds("output-panel").is_some(), "Enter opened it");
    press_by_keyboard(cx, "Close recorded output");
    assert!(cx.debug_bounds("output-panel").is_none(), "Enter closed it");
}
