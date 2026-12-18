use super::*;

pub(super) fn models_ready(host: &Entity<Host>, cx: &mut VisualTestContext) {
    use minicode_app_client::rules::models::ModelCatalogState;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_connection::model_catalogs::ModelCatalogs;
    let machine = composer(host, cx).read_with(cx, |composer, _| composer.machine.clone());
    let catalog = serde_json::from_value(serde_json::json!({
        "models": {"claude": [
            {"id": "claude:opus-5-5", "harness": "claude", "name": "Claude Opus 5.5"},
            {"id": "claude:haiku-5-5", "harness": "claude", "name": "Claude Haiku 5.5"}
        ]},
        "errors": {}
    }))
    .expect("a catalog");
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &machine.machines,
                &machine.id,
                Some("p"),
                ModelCatalogState::default()
                    .read(HarnessId::new("claude"), &catalog)
                    .expect("a read catalog"),
                cx,
            )
        })
    });
    cx.run_until_parked();
}

fn session(sending: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "model": "claude:opus-5-5", "sending": sending })
}

fn hold_a_send(host: &Entity<Host>, cx: &mut VisualTestContext) {
    let until = SystemTimeMs::now() + 60_000;
    let held = session(serde_json::json!([
        { "id": "cmd-1", "method": "send", "text": "ship it", "until": until }
    ]));
    composer(host, cx).update(cx, |composer, cx| composer.sent("cmd-1".into(), cx));
    follow(host, false, held, cx);
    models_ready(host, cx);
    assert!(cx.debug_bounds("composer-undo").is_some());
}

fn sends(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<ComposerEvent> {
    events(host, cx)
        .into_iter()
        .filter(|event| matches!(event, ComposerEvent::Send { .. }))
        .collect()
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn while_a_send_waits_for_undo_the_field_types_but_enter_sends_nothing(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    hold_a_send(&host, cx);
    cx.simulate_input("next thought");
    cx.simulate_keystrokes("enter cmd-enter");
    assert_eq!(sends(&host, cx), []);
    assert_eq!(
        draft(&host, cx).map(|draft| draft.text),
        Some("next thought".into())
    );
    follow(&host, false, session(serde_json::json!([])), cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(
        sends(&host, cx),
        [ComposerEvent::Send {
            text: "next thought".into(),
            opposite: false,
            attachments: Vec::new(),
        }]
    );
}

#[gpui::test]
fn while_a_send_waits_for_undo_the_toolbar_and_attachments_are_inert(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    hold_a_send(&host, cx);
    click("composer-plus", cx);
    assert!(cx.debug_bounds("composer-plus-menu").is_none());
    let dir = tempfile::tempdir().expect("a temporary folder");
    let zone = cx
        .debug_bounds("composer-drop")
        .expect("the drop zone")
        .center();
    let drop = |cx: &mut VisualTestContext| {
        cx.simulate_event(FileDropEvent::Entered {
            position: zone,
            paths: ExternalPaths(vec![file_at(&dir, "notes.txt")].into()),
        });
        cx.simulate_event(FileDropEvent::Submit { position: zone });
        cx.run_until_parked();
    };
    drop(cx);
    assert!(composer(&host, cx).read_with(cx, |composer, _| composer.files().is_empty()));
    follow(&host, false, session(serde_json::json!([])), cx);
    click("composer-plus", cx);
    assert!(cx.debug_bounds("composer-plus-menu").is_some());
    drop(cx);
    assert_eq!(
        composer(&host, cx).read_with(cx, |composer, _| composer.files().len()),
        1
    );
}

fn settle_first_layout(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        if cx.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
            return;
        }
        cx.run_until_parked();
    }
    panic!("the composer keeps asking for display frames after its first layout");
}

#[gpui::test]
fn the_undo_ring_counts_down_on_the_motion_clock_and_stays_full_under_reduced_motion(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let until = SystemTimeMs::now() + 2_500;
    let held = serde_json::json!({ "sending": [
        { "id": "cmd-1", "method": "send", "text": "ship it", "until": until }
    ]});
    follow(&host, false, held, cx);
    settle_first_layout(cx);
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| composer.sent("cmd-1".into(), cx));
    cx.run_until_parked();
    assert!(
        cx.update(|_, cx| minicode_ui::motion::running(cx)),
        "the ring counts down on the motion clock"
    );
    assert_eq!(
        cx.update(|window, cx| window.simulate_next_frame(cx)),
        0,
        "the ring asks for no display-rate frames"
    );
    cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.refresh();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(minicode_ui::motion::TICK * 3);
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-undo").is_some());
    assert!(!cx.update(|_, cx| minicode_ui::motion::running(cx)));
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
    assert_eq!(crate::composer::stop::ring_left(until, true), 1.);
    assert!(crate::composer::stop::ring_left(until, false) < 1.);
}

#[gpui::test]
fn a_held_send_redraws_the_window_at_the_motion_clocks_rate_not_the_displays(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let until = SystemTimeMs::now() + 60_000;
    let held = serde_json::json!({ "sending": [
        { "id": "cmd-1", "method": "send", "text": "ship it", "until": until }
    ]});
    follow(&host, false, held, cx);
    settle_first_layout(cx);
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| composer.sent("cmd-1".into(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-undo").is_some());
    gpui::frame_stats::enable();
    let _before = gpui::frame_stats::take();
    let vsync = std::time::Duration::from_secs(1) / 120;
    let mut display_rate_requests = 0;
    for _ in 0..120 {
        cx.executor().advance_clock(vsync);
        display_rate_requests += cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    let frames = gpui::frame_stats::take().frames;
    let ticks = (std::time::Duration::from_secs(1).as_millis()
        / minicode_ui::motion::TICK.as_millis()) as u32;
    assert!(
        display_rate_requests == 0 && (ticks - 1..=ticks + 1).contains(&frames),
        "one second of a 120 Hz display drew {frames} frames, {display_rate_requests} of them asked for the next display frame; the motion clock ticks {ticks} times"
    );
}
