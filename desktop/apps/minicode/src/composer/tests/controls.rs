use super::*;
use minicode_ui::a11y::{Control, Tree};

fn controls(cx: &mut VisualTestContext) -> Vec<Control> {
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("a reader tree")
        .controls()
}

#[gpui::test]
fn a_running_turn_on_another_harness_says_which_one_takes_over(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let running = serde_json::json!({
        "model": "claude:opus-5-5",
        "blocks": [{
            "id": "u", "role": "user", "text": "Go",
            "turn": { "runId": "run-1", "state": "running" },
            "turnModel": { "harness": "codex", "id": "codex:gpt-5.4", "name": "GPT-5.4" }
        }]
    });
    follow(&host, true, running, cx);
    super::undo_lock::models_ready(&host, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-harness-switch").is_some());
    let same = serde_json::json!({
        "model": "claude:opus-5-5",
        "blocks": [{
            "id": "u", "role": "user", "text": "Go",
            "turn": { "runId": "run-1", "state": "running" },
            "turnModel": { "harness": "claude", "id": "claude:opus-5-5", "name": "Opus" }
        }]
    });
    follow(&host, true, same, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-harness-switch").is_none());
}

#[gpui::test]
fn a_recalled_phone_attachment_shows_its_phone_mark(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let attachment: Attachment = serde_json::from_value(serde_json::json!({
        "name": "photo.txt", "path": "/synthetic/photo.txt", "mimeType": "text/plain",
        "kind": "file", "size": 4,
        "origin": { "kind": "mobile", "deviceId": "synthetic-phone" }
    }))
    .expect("a phone attachment");
    composer(&host, cx).update(cx, |composer, cx| composer.recall("", vec![attachment], cx));
    assert!(
        controls(cx).contains(&Control::new("Image", composer_files::FROM_A_PHONE)),
        "the draft chip names its phone origin"
    );
}

#[gpui::test]
fn the_note_card_names_its_kind_slug_title_and_removal(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::context::Note;
    let (host, cx) = open(None, cx);
    let note: Note = serde_json::from_value(serde_json::json!({
        "id": "n-1", "slug": "release-plan", "title": "", "body": "Ship it",
        "createdAt": 0, "updatedAt": 0
    }))
    .expect("a note");
    composer(&host, cx).update(cx, |composer, cx| composer.add_note(&note, cx));
    assert!(controls(cx).contains(&Control::new("Button", "Remove note Untitled")));
    let remove = cx
        .debug_bounds("remove-composer-note")
        .expect("the note's remove button");
    cx.simulate_click(remove.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("remove-composer-note").is_none());
}

#[gpui::test]
fn the_mcp_picker_is_a_listbox_with_named_back_and_manage_buttons(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(&host, false, serde_json::json!({}), cx);
    cx.simulate_input("/mcp");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let drawn = controls(cx);
    for wanted in [
        Control::new("ListBox", "MCP servers"),
        Control::new("Button", "Back to the conversation (Esc)"),
        Control::new("Button", "Manage MCP Servers…"),
    ] {
        assert!(drawn.contains(&wanted), "{wanted:?} among {drawn:?}");
    }
}
