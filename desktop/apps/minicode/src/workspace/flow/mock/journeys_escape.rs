use std::time::Duration;

use gpui::{KeyDownEvent, Keystroke, Modifiers};
use minicode_app_client::rules::escape_stop::ESCAPE_STOP_WINDOW;

use super::journeys::{SAVED, demo_flow};
use super::journeys_deck::requests;
use super::*;
use crate::composer::Composer;

fn running(flow: &mut Flow) -> Entity<Composer> {
    flow.open(SAVED);
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    flow.send("Keep running");
    flow.until_action("a running turn offers Stop", ComposerPrimaryAction::Stop);
    flow.view()
        .read_with(flow.cx, |view, _| view.composer().clone())
}

fn cancels(flow: &Flow) -> usize {
    requests(&flow.sent, "sessions.cancel").len()
}

fn armed(flow: &mut Flow) -> bool {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.cx.debug_bounds("composer-stop-armed").is_some()
}

fn stop_shown(flow: &mut Flow) -> bool {
    armed(flow) || flow.cx.debug_bounds("composer-stop").is_some()
}

fn press(flow: &mut Flow, keystroke: &str, is_held: bool) {
    flow.cx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse(keystroke).expect("a keystroke"),
        is_held,
        prefer_character_input: false,
    });
    flow.cx.run_until_parked();
}

fn draft_text(composer: &Entity<Composer>, flow: &mut Flow) -> String {
    composer.read_with(flow.cx, |composer, cx| {
        composer
            .draft(cx)
            .map(|draft| draft.text)
            .unwrap_or_default()
    })
}

#[gpui::test]
fn an_armed_stop_lapses_after_the_window_and_a_click_stops_at_once(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    running(&mut flow);
    let before = cancels(&flow);
    flow.cx.simulate_keystrokes("escape");
    assert!(armed(&mut flow), "the first Escape arms Stop");
    flow.cx
        .executor()
        .advance_clock(ESCAPE_STOP_WINDOW + Duration::from_millis(1));
    assert!(!armed(&mut flow), "the armed Stop lapses after the window");
    flow.cx.simulate_keystrokes("escape");
    assert!(
        armed(&mut flow),
        "a later Escape arms again rather than stopping"
    );
    assert_eq!(cancels(&flow), before);
    let stop = flow
        .cx
        .debug_bounds("composer-stop-armed")
        .expect("the armed Stop");
    flow.cx.simulate_click(stop.center(), Modifiers::none());
    let sent = flow.sent.clone();
    flow.until("a click stops at once", |_, _| {
        (requests(&sent, "sessions.cancel").len() == before + 1).then_some(())
    });
    assert!(!armed(&mut flow));
}

#[gpui::test]
fn held_modified_and_claimed_escapes_never_arm_or_stop_a_running_turn(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let composer = running(&mut flow);
    let before = cancels(&flow);
    for _ in 0..2 {
        press(&mut flow, "escape", true);
        press(&mut flow, "shift-escape", false);
        press(&mut flow, "cmd-escape", false);
        press(&mut flow, "ctrl-escape", false);
        press(&mut flow, "alt-escape", false);
    }
    assert!(!armed(&mut flow), "held and modified Escapes arm nothing");
    composer.update(flow.cx, |composer, cx| composer.set_text("", cx));
    for _ in 0..2 {
        let plus = flow
            .cx
            .debug_bounds("composer-plus")
            .expect("the composer's + menu");
        flow.cx.simulate_click(plus.center(), Modifiers::none());
        flow.cx.simulate_keystrokes("escape");
    }
    assert!(!armed(&mut flow), "an Escape a menu claims arms nothing");
    assert_eq!(cancels(&flow), before);
    assert!(stop_shown(&mut flow), "the turn still runs");
}

#[gpui::test]
fn a_draft_arms_stop_on_the_first_escape_and_stops_once_on_the_second_without_changing_it(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let composer = running(&mut flow);
    let before = cancels(&flow);
    let draft = "  follow up\n ";
    composer.update(flow.cx, |composer, cx| composer.set_text(draft, cx));
    flow.cx.simulate_keystrokes("escape");
    assert!(armed(&mut flow), "the first Escape arms Stop over a draft");
    assert_eq!(cancels(&flow), before);
    assert_eq!(draft_text(&composer, &mut flow), draft);
    flow.cx.simulate_keystrokes("escape");
    let sent = flow.sent.clone();
    flow.until("the second Escape stops the turn", |_, _| {
        (requests(&sent, "sessions.cancel").len() == before + 1).then_some(())
    });
    assert!(!armed(&mut flow));
    assert_eq!(draft_text(&composer, &mut flow), draft);
    flow.cx.simulate_keystrokes("escape escape");
    assert_eq!(
        cancels(&flow),
        before + 1,
        "a stopped turn is not stopped again"
    );
    assert_eq!(draft_text(&composer, &mut flow), draft);
}

fn model_card_shown(flow: &mut Flow) -> bool {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.cx.debug_bounds("composer-model-card").is_some()
}

fn arm(flow: &mut Flow) {
    flow.cx.simulate_keystrokes("escape");
    assert!(armed(flow), "Escape arms Stop");
}

#[gpui::test]
fn a_pointer_press_another_key_or_a_picker_between_the_presses_disarms_stop(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let workspace = flow.workspace.clone();
    flow.cx.update(|window, cx| {
        crate::window::watch(&workspace, crate::window::state::MAIN, window, cx)
    });
    running(&mut flow);
    let before = cancels(&flow);
    arm(&mut flow);
    let away = gpui::point(gpui::px(600.), gpui::px(240.));
    flow.cx
        .simulate_mouse_down(away, gpui::MouseButton::Left, Modifiers::none());
    flow.cx
        .simulate_mouse_up(away, gpui::MouseButton::Left, Modifiers::none());
    assert!(!armed(&mut flow), "a pointer press disarms Stop");
    arm(&mut flow);
    press(&mut flow, "a", false);
    assert!(!armed(&mut flow), "another key disarms Stop");
    arm(&mut flow);
    let picker = flow
        .cx
        .debug_bounds("composer-model")
        .expect("the composer's model button");
    flow.cx.simulate_click(picker.center(), Modifiers::none());
    assert!(!armed(&mut flow), "opening a picker disarms Stop");
    assert!(model_card_shown(&mut flow), "the model card opens");
    flow.cx.simulate_keystrokes("escape");
    assert!(!model_card_shown(&mut flow), "Escape closes the card");
    assert!(!armed(&mut flow), "the picker's Escape arms nothing");
    assert_eq!(cancels(&flow), before);
    arm(&mut flow);
}
