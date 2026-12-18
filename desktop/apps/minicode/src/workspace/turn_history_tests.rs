use super::*;
use crate::session_view::TURN_HISTORY;

const WORKED: &str = "worked-for-agent:prompt";

fn simplified(cx: &mut TestAppContext) -> (Fixture, Entity<SessionView>, &mut VisualTestContext) {
    let (fixture, view, cx) = mounted(cx);
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let feed = view.transcript().feed();
        let tail = feed
            .rows()
            .iter()
            .position(|row| row.key == "agent:prompt#tail")
            .expect("the prompt turn's footer row");
        feed.state().pause_following_tail();
        feed.state().scroll_to_reveal_item(tail);
        cx.notify();
    });
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    minicode_launch::testing::render_frame(cx);
    (fixture, view, cx)
}

fn history_turn(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> Option<String> {
    view.read_with(cx, |view, _| {
        view.transcript().history_turn().map(str::to_owned)
    })
}

fn enter(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("key"),
    });
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
}

#[gpui::test]
fn worked_for_opens_the_turns_history_beside_the_feed_and_escape_returns_to_it(
    cx: &mut TestAppContext,
) {
    let (_fixture, view, cx) = simplified(cx);
    assert!(cx.debug_bounds(TURN_HISTORY).is_none());
    press_debug(cx, WORKED);
    minicode_launch::testing::render_frame(cx);
    let pane = cx
        .debug_bounds(TURN_HISTORY)
        .expect("Worked for opens the turn history");
    assert_eq!(history_turn(&view, cx).as_deref(), Some("agent:prompt"));
    let foot = cx
        .debug_bounds("turn-foot-agent:prompt")
        .expect("the turn's footer stays in the feed");
    assert!(
        foot.right() <= pane.left(),
        "the history opens beside the feed, in Overview's slot: {foot:?} {pane:?}"
    );
    assert!(
        view.read_with(cx, |view, _| !view
            .transcript()
            .history_feed()
            .rows()
            .is_empty()),
        "the history lists the turn's work"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds(TURN_HISTORY).is_none(),
        "Esc closes the history"
    );
    assert_eq!(history_turn(&view, cx), None);
    enter(cx);
    assert!(
        cx.debug_bounds(TURN_HISTORY).is_some(),
        "Esc returned focus to Worked for, so Enter opens the history again"
    );
    press_debug(cx, WORKED);
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds(TURN_HISTORY).is_none(),
        "pressing the selected Worked for closes its history"
    );
}

#[gpui::test]
fn the_overview_and_the_turn_history_take_turns_in_one_slot(cx: &mut TestAppContext) {
    let (fixture, view, cx) = simplified(cx);
    let workspace = fixture.workspace().clone();
    press_debug(cx, WORKED);
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds(TURN_HISTORY).is_some());
    view.update(cx, |_, cx| cx.emit(SessionEvent::ToggleOverview));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    assert!(
        workspace.read_with(cx, |workspace, cx| workspace.overview.read(cx).is_open()),
        "the Overview opens"
    );
    assert_eq!(history_turn(&view, cx), None, "and closes the history");
    assert!(cx.debug_bounds(TURN_HISTORY).is_none());
    assert!(cx.debug_bounds("session-overview").is_some());
    press_debug(cx, WORKED);
    minicode_launch::testing::render_frame(cx);
    assert!(
        workspace.read_with(cx, |workspace, cx| !workspace.overview.read(cx).is_open()),
        "opening the history closes the Overview"
    );
    assert!(cx.debug_bounds("session-overview").is_none());
    assert!(cx.debug_bounds(TURN_HISTORY).is_some());
}

fn publish_fast_catalog(view: &Entity<SessionView>, cx: &mut VisualTestContext) {
    use minicode_app_client::rules::models::ModelCatalogState;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
    use minicode_connection::model_catalogs::ModelCatalogs;
    let (machine, session) = view.read_with(cx, |view, _| {
        (
            view.machine().clone(),
            serde_json::to_value(view.live().value().expect("a loaded session"))
                .expect("a session value"),
        )
    });
    let project = session["projectId"].as_str().expect("a project").to_owned();
    let harness = session["session"]["harness"]
        .as_str()
        .unwrap_or("claude")
        .to_owned();
    let model = session["session"]["model"]
        .as_str()
        .map_or_else(|| format!("{harness}:synthetic"), str::to_owned);
    let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
        "models": { harness.clone(): [{
            "id": model, "harness": harness,
            "name": "Synthetic Model With A Long Descriptive Name For The Footer",
            "settings": [
                {"id": "effort", "label": "Effort", "kind": "select", "value": "high", "options": [
                    {"value": "low", "label": "Low"}, {"value": "high", "label": "High"}
                ]},
                {"id": "fast", "label": "Fast mode", "kind": "select", "value": "false", "options": [
                    {"value": "false", "label": "Off"}, {"value": "true", "label": "On"}
                ]}
            ]
        }]},
        "errors": {}
    }))
    .expect("a catalog");
    cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &machine.machines,
                &machine.id,
                Some(&project),
                ModelCatalogState::default()
                    .read(HarnessId::new(&harness), &catalog)
                    .expect("a read catalog"),
                cx,
            )
        })
    });
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
}

fn click_drawn(id: &'static str, cx: &mut VisualTestContext) {
    let center = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"))
        .center();
    cx.simulate_click(center, gpui::Modifiers::none());
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
}

#[gpui::test]
fn the_history_dragged_to_its_widest_in_a_1000_pt_window_leaves_the_whole_footer_usable(
    cx: &mut TestAppContext,
) {
    use crate::composer::footer::{COMPOSER_FOOTER, NARROWEST_CONVERSATION};
    use crate::composer::{CARD_FAST, MODEL_BUTTON, MODEL_CARD};
    let (_fixture, view, cx) = simplified(cx);
    press_debug(cx, WORKED);
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds(TURN_HISTORY).is_some(),
        "Worked for opens the history"
    );
    publish_fast_catalog(&view, cx);
    click_drawn(MODEL_BUTTON, cx);
    click_drawn(CARD_FAST, cx);
    click_drawn(MODEL_BUTTON, cx);
    assert!(
        cx.debug_bounds(MODEL_CARD).is_none(),
        "the button closes its card"
    );
    assert!(
        cx.debug_bounds("composer-model-fast").is_some(),
        "Fast is on"
    );
    cx.simulate_resize(gpui::size(px(1000.), px(800.)));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    let sash = cx
        .debug_bounds("turn-history-resize")
        .expect("the history's sash")
        .center();
    let widest = gpui::point(px(0.), sash.y);
    cx.simulate_mouse_down(sash, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(sash.x - px(3.), sash.y),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    cx.simulate_mouse_move(widest, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_up(widest, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    minicode_launch::testing::render_frame(cx);
    let pane = cx
        .debug_bounds(TURN_HISTORY)
        .expect("the history stays open");
    let dock = cx.debug_bounds("session-dock").expect("the composer dock");
    let footer = cx.debug_bounds(COMPOSER_FOOTER).expect("the footer");
    assert!(
        dock.right() <= pane.left(),
        "the history sits beside the conversation at 1000 pt: {dock:?} {pane:?}"
    );
    assert!(
        dock.size.width >= px(NARROWEST_CONVERSATION - 0.5),
        "the sash stops at the narrowest conversation: {dock:?}"
    );
    assert!(
        cx.debug_bounds("composer-model-name").is_none(),
        "the split conversation uses compact controls even in a 1000-point window: {footer:?}"
    );
    for id in [MODEL_BUTTON, crate::access_picker::ACCESS_PICKER] {
        let control = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"));
        assert!(
            control.left() >= footer.left() && control.right() <= footer.right(),
            "{id} {control:?} falls outside the footer {footer:?}"
        );
    }
    for id in [
        "composer-model-fast",
        "footer-provider-usage",
        "footer-running-terminals",
        "composer-context",
    ] {
        if let Some(control) = cx.debug_bounds(id) {
            assert!(
                control.left() >= footer.left() && control.right() <= footer.right(),
                "{id} {control:?} falls outside the footer {footer:?}"
            );
        }
    }
    click_drawn(MODEL_BUTTON, cx);
    assert!(
        cx.debug_bounds(MODEL_CARD).is_some(),
        "the model button opens its card"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    click_drawn(crate::access_picker::ACCESS_PICKER, cx);
    assert!(
        cx.debug_bounds(crate::access_picker::ACCESS_MENU).is_some(),
        "the access button opens its menu"
    );
}
