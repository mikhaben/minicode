use super::*;

fn located_ids(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        minicode_ui::locator::located(cx)
            .iter()
            .filter_map(|control| control.id.as_ref().map(|id| id.to_string()))
            .collect()
    })
}

fn press(id: &str, cx: &mut VisualTestContext) {
    located_ids(cx);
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

#[gpui::test]
fn a_first_escape_arms_stop_as_esc_and_a_second_inside_the_window_stops_the_turn(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    follow(&host, true, serde_json::json!({}), cx);
    assert!(cx.debug_bounds("composer-stop").is_some());
    cx.simulate_keystrokes("escape");
    assert_eq!(events(&host, cx), []);
    let armed = cx
        .debug_bounds("composer-stop-armed")
        .expect("first Escape arms Stop");
    let hint = cx
        .debug_bounds("composer-stop-hint")
        .expect("first Escape shows the stop hint");
    assert!(hint.bottom() < armed.top());
    assert!(
        hint.right() <= armed.right() && hint.left() < armed.left(),
        "the hint {hint:?} grows left from the armed Stop {armed:?}"
    );
    let esc = cx
        .debug_bounds("composer-stop-esc")
        .expect("the armed Stop says esc");
    assert!(
        armed.contains(&esc.center()),
        "esc {esc:?} sits inside the armed Stop {armed:?}"
    );
    assert_eq!(cx.debug_bounds("composer-stop-countdown"), Some(armed));
    cx.executor()
        .advance_clock(minicode_app_client::rules::escape_stop::ESCAPE_STOP_WINDOW);
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-stop-hint").is_none());
    assert!(cx.debug_bounds("composer-stop-countdown").is_none());
    assert_eq!(events(&host, cx), []);
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("composer-stop-armed").is_some());
    cx.simulate_keystrokes("escape");
    assert_eq!(events(&host, cx), [ComposerEvent::Stop]);
    assert!(cx.debug_bounds("composer-stop-armed").is_none());
    assert!(cx.debug_bounds("composer-stop-hint").is_none());
    follow(&host, false, serde_json::json!({}), cx);
    assert!(cx.debug_bounds("composer-stop-confirmed").is_some());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-stop-confirmed").is_none());
}

#[gpui::test]
fn after_a_double_escape_stops_a_turn_the_next_one_asks_before_stopping_its_background_work(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let work = serde_json::json!({ "backgroundTasks": ["pnpm dev"] });
    follow(&host, true, work.clone(), cx);
    cx.simulate_keystrokes("escape escape");
    assert_eq!(events(&host, cx), [ComposerEvent::Stop]);
    follow(&host, false, work, cx);
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("composer-stop-armed").is_some());
    assert!(cx.debug_bounds("stop-all-modal").is_none());
    cx.simulate_keystrokes("escape");
    assert!(
        cx.debug_bounds("stop-all-modal").is_some(),
        "the second Escape asks"
    );
    assert_eq!(events(&host, cx), [ComposerEvent::Stop]);
    cx.simulate_keystrokes("escape");
    assert!(
        cx.debug_bounds("stop-all-modal").is_none(),
        "Escape cancels the ask"
    );
    assert!(cx.debug_bounds("composer-stop-armed").is_none());
    assert_eq!(events(&host, cx), [ComposerEvent::Stop]);
    cx.simulate_keystrokes("escape escape");
    assert!(cx.debug_bounds("stop-all-modal").is_some(), "it asks again");
}

#[gpui::test]
fn opencodes_background_work_gets_only_an_ok_since_opencode_cannot_stop_it(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "harness": "opencode", "backgroundTasks": ["pnpm dev"] }),
        cx,
    );
    let stop = cx
        .debug_bounds("composer-stop")
        .expect("OpenCode's Stop")
        .center();
    cx.simulate_click(stop, gpui::Modifiers::none());
    assert!(cx.debug_bounds("stop-all-modal").is_some());
    let ids = located_ids(cx);
    assert!(ids.iter().any(|id| id == "stop-all-ok"), "{ids:?}");
    assert!(!ids.iter().any(|id| id == "stop-all-confirm"), "{ids:?}");
    press("stop-all-ok", cx);
    assert!(cx.debug_bounds("stop-all-modal").is_none());
    assert_eq!(events(&host, cx), []);
}
